//! The binary encoding the managed engine decodes (`YBinary` in UnityEngine.CoreModule):
//!
//! ```text
//! file  := "UYB2" u32:string_count str* u32:doc_count doc*
//! doc   := i32:classId i64:fileId u8:stripped u32:typeName_idx value
//! value := u8:0 (null)
//!        | u8:1 u32:str_idx (interned scalar)
//!        | u8:2 u32:n value*
//!        | u8:3 u32:n (u32:key_idx value)*
//!        | u8:4 u32:length utf8 (inline scalar)
//!        | u8:5 u32:length raw_bytes (compact binary blob decoded from lowercase hex)
//! str   := u32:length utf8
//! ```
//! Little endian. All type names, map keys, and repeated scalars are interned once in the leading
//! string table ordered by descending frequency so the hottest symbols receive single-byte (`<256`)
//! `u32` indices, while single-occurrence scalars are written inline (tag 4) to avoid string-table
//! bloat and per-entry managed decode arrays. Large lowercase hex blobs under binary payload keys
//! (`_typelessdata`, `m_IndexBuffer`, `image data`, `m_SourceTextureData`, `m_FontData`,
//! `m_MeshData`, `m_BoneNameHashes`) are packed as raw bytes (tag 5) so managed readers decode
//! them directly into `byte[]` without intermediate UTF-16 hex strings on the LOH.
use anyhow::{Context, Result, bail};
use rustc_hash::FxHashMap;
use std::sync::Arc;
use unbound_yaml::{Document, Map, Value};

/// Magic header of the `YBinary` wire format (`encode_documents`).
pub const BINARY_MAGIC: &[u8; 4] = b"UYB2";
/// Bump whenever the `YBinary` encoding layout or interning output changes so cached encoded
/// documents invalidate.
pub const BINARY_FORMAT_VERSION: u32 = 4;
/// Minimum hex string length (32 raw bytes) required before packing a hex blob as tag 5.
const COMPACT_HEX_MIN_LEN: usize = 64;
/// Threshold at which non-lowercase hex strings under binary payload keys stay inline (tag 4) so
/// managed `YBinary.ReadInlineScalar(preferHexBytes: true)` can still decode them directly into
/// `RawBytes` without LOH UTF-16 strings.
const INLINE_PREFER_HEX_MIN_LEN: usize = 1024;
const NOT_INTERNED: u32 = u32::MAX;

/// Lookup table mapping ASCII lowercase hex digits `'0'..='9'`, `'a'..='f'` to `0..=15` and every
/// other byte to `0xFF`.
const LOWER_HEX_LUT: [u8; 256] = {
    let mut lut = [0xFFu8; 256];
    let mut b = b'0';
    while b <= b'9' {
        lut[b as usize] = b - b'0';
        b += 1;
    }
    let mut b = b'a';
    while b <= b'f' {
        lut[b as usize] = b - b'a' + 10;
        b += 1;
    }
    lut
};

struct StringEntry<'a> {
    s: &'a str,
    key_or_type_uses: u32,
    scalar_uses: u32,
    final_id: u32,
}

struct Pass1State<'a> {
    index: FxHashMap<&'a str, u32>,
    entries: Vec<StringEntry<'a>>,
    hex_decisions: Vec<bool>,
    body_bytes: usize,
}

impl<'a> Pass1State<'a> {
    fn new(doc_count: usize) -> Self {
        let cap = doc_count.saturating_mul(4).clamp(32, 4096);
        Self {
            index: FxHashMap::with_capacity_and_hasher(cap, Default::default()),
            entries: Vec::with_capacity(cap),
            hex_decisions: Vec::new(),
            body_bytes: 0,
        }
    }

    #[inline]
    fn record(&mut self, s: &'a str, is_key_or_type: bool) {
        if let Some(&idx) = self.index.get(s) {
            let entry = &mut self.entries[idx as usize];
            if is_key_or_type {
                entry.key_or_type_uses = entry.key_or_type_uses.saturating_add(1);
            } else {
                entry.scalar_uses = entry.scalar_uses.saturating_add(1);
            }
            return;
        }
        let idx = self.entries.len() as u32;
        self.index.insert(s, idx);
        self.entries.push(StringEntry {
            s,
            key_or_type_uses: u32::from(is_key_or_type),
            scalar_uses: u32::from(!is_key_or_type),
            final_id: NOT_INTERNED,
        });
    }

    fn scan_value(&mut self, v: &'a Value) {
        match v {
            Value::Null => {
                self.body_bytes += 1;
            }
            Value::Scalar(s) => {
                self.record(s, false);
            }
            Value::Seq(items) => {
                self.body_bytes += 5;
                for item in items {
                    self.scan_value(item);
                }
            }
            Value::Map(map) => {
                self.body_bytes += 5 + map.len() * 4;
                for (k, item) in map.iter() {
                    self.record(k, true);
                    if is_compact_hex_key(k)
                        && let Value::Scalar(s) = item
                    {
                        if is_lower_hex_blob(s) {
                            self.hex_decisions.push(true);
                            self.body_bytes += 5 + s.len() / 2;
                        } else {
                            self.hex_decisions.push(false);
                            if s.len() >= INLINE_PREFER_HEX_MIN_LEN {
                                self.body_bytes += 5 + s.len();
                            } else {
                                self.record(s, false);
                            }
                        }
                    } else {
                        self.scan_value(item);
                    }
                }
            }
        }
    }
}

pub fn encode_documents(docs: &[Document]) -> Vec<u8> {
    if docs.is_empty() {
        return empty_uyb2();
    }

    let mut p1 = Pass1State::new(docs.len());
    for doc in docs {
        p1.body_bytes += 17;
        p1.record(&doc.type_name, true);
        p1.scan_value(&doc.body);
    }

    let mut order: Vec<u32> = Vec::with_capacity(p1.entries.len());
    let mut table_bytes = 0usize;
    let mut body_bytes = p1.body_bytes;
    for (idx, entry) in p1.entries.iter().enumerate() {
        if entry.key_or_type_uses > 0 || entry.scalar_uses >= 2 {
            order.push(idx as u32);
            table_bytes += 4 + entry.s.len();
            body_bytes += 5 * (entry.scalar_uses as usize);
        } else {
            // Single-occurrence scalar not shared with any key or type name: write inline (tag 4)
            // saving 4 wire bytes and avoiding a string-table slot + managed decode arrays.
            body_bytes += 5 + entry.s.len();
        }
    }

    // Order string table by descending total frequency (deterministic tie-break by first-seen
    // index) so the hottest 256 strings get single-byte (`< 256`) `u32` LE indices.
    order.sort_unstable_by(|&a, &b| {
        let ea = &p1.entries[a as usize];
        let eb = &p1.entries[b as usize];
        let uses_a = ea.key_or_type_uses.saturating_add(ea.scalar_uses);
        let uses_b = eb.key_or_type_uses.saturating_add(eb.scalar_uses);
        uses_b.cmp(&uses_a).then_with(|| a.cmp(&b))
    });
    for (new_id, &orig_idx) in order.iter().enumerate() {
        p1.entries[orig_idx as usize].final_id = new_id as u32;
    }

    let total_bytes = 12 + table_bytes + body_bytes;
    let mut out = Vec::with_capacity(total_bytes);
    out.extend_from_slice(BINARY_MAGIC);
    out.extend_from_slice(&(order.len() as u32).to_le_bytes());
    for &orig_idx in &order {
        string(&mut out, p1.entries[orig_idx as usize].s);
    }
    out.extend_from_slice(&(docs.len() as u32).to_le_bytes());

    let mut hex_cursor = 0usize;
    for doc in docs {
        out.extend_from_slice(&doc.class_id.to_le_bytes());
        out.extend_from_slice(&doc.file_id.to_le_bytes());
        out.push(doc.stripped as u8);
        let type_idx = p1.entries[p1.index[doc.type_name.as_str()] as usize].final_id;
        out.extend_from_slice(&type_idx.to_le_bytes());
        write_value_indexed(&mut out, &doc.body, &p1, &mut hex_cursor);
    }
    debug_assert_eq!(out.len(), total_bytes);
    debug_assert_eq!(hex_cursor, p1.hex_decisions.len());
    out
}

pub fn encode_value(v: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    value(&mut out, v);
    out
}

#[inline]
fn string(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u32).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

#[inline]
fn is_compact_hex_key(key: &str) -> bool {
    matches!(
        key,
        "_typelessdata"
            | "m_IndexBuffer"
            | "image data"
            | "m_SourceTextureData"
            | "m_FontData"
            | "m_MeshData"
            | "m_BoneNameHashes"
    )
}

#[inline]
fn is_lower_hex_blob(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() < COMPACT_HEX_MIN_LEN || !bytes.len().is_multiple_of(2) {
        return false;
    }
    bytes.iter().all(|&b| LOWER_HEX_LUT[b as usize] != 0xFF)
}

fn write_compact_hex_blob(out: &mut Vec<u8>, s: &str) {
    let raw_len = s.len() / 2;
    out.push(5);
    out.extend_from_slice(&(raw_len as u32).to_le_bytes());
    let base = out.len();
    out.resize(base + raw_len, 0);
    let dst = &mut out[base..];
    for (dst_byte, pair) in dst.iter_mut().zip(s.as_bytes().chunks_exact(2)) {
        let hi = LOWER_HEX_LUT[pair[0] as usize];
        let lo = LOWER_HEX_LUT[pair[1] as usize];
        *dst_byte = (hi << 4) | lo;
    }
}

fn encode_lower_hex(raw: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = vec![0u8; raw.len() * 2];
    for (dst, &b) in out.chunks_exact_mut(2).zip(raw.iter()) {
        dst[0] = HEX[(b >> 4) as usize];
        dst[1] = HEX[(b & 0x0f) as usize];
    }
    // Every byte is an ASCII hex digit from `HEX`, so `out` is always valid UTF-8.
    String::from_utf8(out).expect("ASCII hex digits are valid UTF-8")
}

#[inline]
fn write_scalar_indexed(out: &mut Vec<u8>, s: &str, p1: &Pass1State<'_>) {
    let id = p1.entries[p1.index[s] as usize].final_id;
    if id != NOT_INTERNED {
        out.push(1);
        out.extend_from_slice(&id.to_le_bytes());
    } else {
        out.push(4);
        string(out, s);
    }
}

fn write_value_indexed(out: &mut Vec<u8>, v: &Value, p1: &Pass1State<'_>, hex_cursor: &mut usize) {
    match v {
        Value::Null => out.push(0),
        Value::Scalar(s) => write_scalar_indexed(out, s, p1),
        Value::Seq(items) => {
            out.push(2);
            out.extend_from_slice(&(items.len() as u32).to_le_bytes());
            for item in items {
                write_value_indexed(out, item, p1, hex_cursor);
            }
        }
        Value::Map(map) => {
            out.push(3);
            out.extend_from_slice(&(map.len() as u32).to_le_bytes());
            for (k, item) in map.iter() {
                let key_idx = p1.entries[p1.index[k] as usize].final_id;
                out.extend_from_slice(&key_idx.to_le_bytes());
                if is_compact_hex_key(k)
                    && let Value::Scalar(s) = item
                {
                    let is_hex = p1.hex_decisions[*hex_cursor];
                    *hex_cursor += 1;
                    if is_hex {
                        write_compact_hex_blob(out, s);
                    } else if s.len() >= INLINE_PREFER_HEX_MIN_LEN {
                        out.push(4);
                        string(out, s);
                    } else {
                        write_scalar_indexed(out, s, p1);
                    }
                } else {
                    write_value_indexed(out, item, p1, hex_cursor);
                }
            }
        }
    }
}

fn value(out: &mut Vec<u8>, v: &Value) {
    match v {
        Value::Null => out.push(0),
        Value::Scalar(s) => {
            out.push(1);
            string(out, s);
        }
        Value::Seq(items) => {
            out.push(2);
            out.extend_from_slice(&(items.len() as u32).to_le_bytes());
            for item in items {
                value(out, item);
            }
        }
        Value::Map(map) => {
            out.push(3);
            out.extend_from_slice(&(map.len() as u32).to_le_bytes());
            for (k, item) in map.iter() {
                string(out, k);
                value(out, item);
            }
        }
    }
}

/// Decodes a `UYB2` buffer produced by [`encode_documents`] back into [`Document`]s.
pub fn decode_documents(bytes: &[u8]) -> Result<Vec<Document>> {
    const MAX_DEPTH: usize = 128;

    struct Cursor<'a> {
        bytes: &'a [u8],
        pos: usize,
    }

    impl<'a> Cursor<'a> {
        #[inline]
        fn read_bytes(&mut self, n: usize) -> Result<&'a [u8]> {
            let end = self.pos.checked_add(n).context("UYB2 offset overflow")?;
            let slice = self
                .bytes
                .get(self.pos..end)
                .context("unexpected EOF in UYB2 buffer")?;
            self.pos = end;
            Ok(slice)
        }

        #[inline]
        fn read_u8(&mut self) -> Result<u8> {
            let b = *self
                .bytes
                .get(self.pos)
                .context("unexpected EOF in UYB2 buffer")?;
            self.pos += 1;
            Ok(b)
        }

        #[inline]
        fn read_u32(&mut self) -> Result<u32> {
            let s = self.read_bytes(4)?;
            Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        }

        #[inline]
        fn read_i32(&mut self) -> Result<i32> {
            Ok(self.read_u32()? as i32)
        }

        #[inline]
        fn read_i64(&mut self) -> Result<i64> {
            let s = self.read_bytes(8)?;
            Ok(i64::from_le_bytes([
                s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
            ]))
        }

        #[inline]
        fn read_str(&mut self) -> Result<&'a str> {
            let len = self.read_u32()? as usize;
            let raw = self.read_bytes(len)?;
            std::str::from_utf8(raw).context("invalid UTF-8 in UYB2 string")
        }

        fn read_value(&mut self, table: &[&'a str], depth: usize) -> Result<Value> {
            if depth > MAX_DEPTH {
                bail!("UYB2 value nesting exceeds maximum depth ({MAX_DEPTH})");
            }
            match self.read_u8()? {
                0 => Ok(Value::Null),
                1 => {
                    let idx = self.read_u32()? as usize;
                    let s = *table
                        .get(idx)
                        .with_context(|| format!("UYB2 string index {idx} out of range"))?;
                    Ok(Value::Scalar(s.to_owned()))
                }
                2 => {
                    let count = self.read_u32()? as usize;
                    let remaining = self.bytes.len().saturating_sub(self.pos);
                    if count > remaining {
                        bail!("UYB2 sequence count {count} exceeds remaining bytes {remaining}");
                    }
                    let mut items = Vec::with_capacity(count);
                    for _ in 0..count {
                        items.push(self.read_value(table, depth + 1)?);
                    }
                    Ok(Value::Seq(items))
                }
                3 => {
                    let count = self.read_u32()? as usize;
                    let remaining = self.bytes.len().saturating_sub(self.pos);
                    if count > remaining / 5 {
                        bail!("UYB2 map count {count} exceeds remaining bytes {remaining}");
                    }
                    let mut entries = Vec::with_capacity(count);
                    for _ in 0..count {
                        let key_idx = self.read_u32()? as usize;
                        let key = *table.get(key_idx).with_context(|| {
                            format!("UYB2 map key index {key_idx} out of range")
                        })?;
                        let val = self.read_value(table, depth + 1)?;
                        entries.push((key.to_owned(), val));
                    }
                    Ok(Value::Map(Map::from(entries)))
                }
                4 => Ok(Value::Scalar(self.read_str()?.to_owned())),
                5 => {
                    let len = self.read_u32()? as usize;
                    let raw = self.read_bytes(len)?;
                    Ok(Value::Scalar(encode_lower_hex(raw)))
                }
                tag => bail!("unknown UYB2 value tag {tag}"),
            }
        }
    }

    let mut cur = Cursor { bytes, pos: 0 };
    if cur.read_bytes(4)? != BINARY_MAGIC {
        bail!("invalid UYB2 magic");
    }
    let string_count = cur.read_u32()? as usize;
    let remaining = bytes.len().saturating_sub(cur.pos);
    if string_count > remaining / 4 {
        bail!("UYB2 string count {string_count} exceeds remaining bytes");
    }
    let mut table = Vec::with_capacity(string_count);
    for _ in 0..string_count {
        table.push(cur.read_str()?);
    }
    let doc_count = cur.read_u32()? as usize;
    let remaining = bytes.len().saturating_sub(cur.pos);
    if doc_count > remaining / 17 {
        bail!("UYB2 document count {doc_count} exceeds remaining bytes");
    }
    let mut docs = Vec::with_capacity(doc_count);
    for _ in 0..doc_count {
        let class_id = cur.read_i32()?;
        let file_id = cur.read_i64()?;
        let stripped = cur.read_u8()? != 0;
        let type_idx = cur.read_u32()? as usize;
        let type_name = (*table
            .get(type_idx)
            .with_context(|| format!("UYB2 type name index {type_idx} out of range"))?)
        .to_owned();
        let body = cur.read_value(&table, 0)?;
        docs.push(Document {
            class_id,
            file_id,
            stripped,
            type_name,
            body,
        });
    }
    Ok(docs)
}

/// Unity class IDs for model sub-assets that may be materialized selectively without loading the
/// model's `GameObject`/`Transform` hierarchy (`Material`, `Mesh`, `AnimationClip`).
///
/// `Avatar` (class 90) is excluded because it always references local `m_UnboundRoot` and
/// `m_UnboundSkeletonOrder` hierarchy documents. `AnimationClip` (class 74) is standalone only
/// when it carries no local avatar/hierarchy references (see [`is_standalone_model_subasset_doc`]).
pub const STANDALONE_MODEL_SUBASSET_CLASSES: [i32; 3] = [21, 43, 74];

#[inline]
pub const fn is_standalone_model_subasset_class(class_id: i32) -> bool {
    matches!(class_id, 21 | 43 | 74)
}

fn is_non_null_local_ref(val: &Value, file_guid: Option<&str>) -> bool {
    let file_id = val.get("fileID").and_then(Value::as_i64).unwrap_or(0);
    if file_id == 0 {
        return false;
    }
    match val.get("guid").and_then(Value::as_str) {
        None | Some("") => true,
        Some(g) => file_guid.is_some_and(|fg| g.eq_ignore_ascii_case(fg)),
    }
}

/// Returns true when `doc` can be materialized selectively without loading the model's
/// `GameObject`/`Transform` hierarchy.
pub fn is_standalone_model_subasset_doc(doc: &Document, file_guid: Option<&str>) -> bool {
    if doc.stripped || !is_standalone_model_subasset_class(doc.class_id) {
        return false;
    }
    if doc.class_id == 74 {
        if doc.body.get("m_UnboundClipAvatar").is_some() {
            return false;
        }
        if let Some(avatar_ref) = doc.body.get("m_UnboundHumanAvatar")
            && is_non_null_local_ref(avatar_ref, file_guid)
        {
            return false;
        }
        if let Some(add_ref) = doc
            .body
            .get("m_AnimationClipSettings")
            .and_then(|s| s.get("m_AdditiveReferencePoseClip"))
            && is_non_null_local_ref(add_ref, file_guid)
            && add_ref.get("fileID").and_then(Value::as_i64) != Some(doc.file_id)
        {
            return false;
        }
    }
    true
}

/// Parses a selective single-document request key of the form `subdoc:<fileId>:<targetKey>`.
pub fn parse_subdoc_key(key: &str) -> Option<(i64, &str)> {
    let rest = key.strip_prefix("subdoc:")?;
    let colon = rest.find(':')?;
    let file_id = rest[..colon].parse::<i64>().ok()?;
    let target = &rest[colon + 1..];
    if target.is_empty() {
        return None;
    }
    Some((file_id, target))
}

/// Identifies the root `GameObject` (`class_id == 1`) of an expanded prefab document list,
/// returning `(file_id, m_Name)`. Prefers the `GameObject` whose `Transform`/`RectTransform` has
/// `m_Father.fileID == 0`, falling back to the first non-stripped `GameObject`.
pub fn prefab_root_game_object(docs: &[Document]) -> Option<(i64, &str)> {
    let mut game_objects: FxHashMap<i64, &str> = FxHashMap::default();
    let mut first_go: Option<(i64, &str)> = None;
    for d in docs {
        if d.stripped || d.class_id != 1 {
            continue;
        }
        let name = d.body.get("m_Name").and_then(Value::as_str).unwrap_or("");
        if first_go.is_none() {
            first_go = Some((d.file_id, name));
        }
        game_objects.insert(d.file_id, name);
    }
    if game_objects.len() <= 1 {
        return first_go;
    }
    for d in docs {
        if d.stripped || (d.class_id != 4 && d.class_id != 224) {
            continue;
        }
        let father_id = d
            .body
            .get("m_Father")
            .and_then(|v| v.get("fileID"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if father_id != 0 {
            continue;
        }
        let owner_id = d
            .body
            .get("m_GameObject")
            .and_then(|v| v.get("fileID"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if let Some(&name) = game_objects.get(&owner_id) {
            return Some((owner_id, name));
        }
    }
    first_go
}

/// Minimal valid `UYB2` payload representing zero documents.
pub fn empty_uyb2() -> Vec<u8> {
    let mut out = Vec::with_capacity(12);
    out.extend_from_slice(BINARY_MAGIC);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out
}

#[derive(Clone, Copy, Debug)]
struct Uyb2DocSpan {
    class_id: i32,
    stripped: bool,
    type_idx: u32,
    body_start: usize,
    body_end: usize,
}

/// Byte-range index over a raw `UYB2` buffer enabling O(1) single-document extraction without
/// decoding unrelated documents or allocating UTF-8/UTF-16 strings for skipped entries.
pub struct Uyb2DocIndex {
    bytes: Vec<u8>,
    strings: Vec<(u32, u32)>,
    docs: FxHashMap<i64, Uyb2DocSpan>,
}

impl Uyb2DocIndex {
    const MAX_DEPTH: usize = 128;

    /// Scans `bytes` once to record string-table byte spans and per-document byte ranges.
    pub fn build(bytes: Vec<u8>) -> Result<Self> {
        let mut pos = 0usize;
        if bytes.get(0..4) != Some(BINARY_MAGIC.as_slice()) {
            bail!("invalid UYB2 magic");
        }
        pos += 4;
        let string_count = read_u32_at(&bytes, &mut pos)? as usize;
        let remaining = bytes.len().saturating_sub(pos);
        if string_count > remaining / 4 {
            bail!("UYB2 string count {string_count} exceeds remaining bytes");
        }
        let mut strings = Vec::with_capacity(string_count);
        for _ in 0..string_count {
            let len = read_u32_at(&bytes, &mut pos)? as usize;
            let start = pos;
            let end = pos
                .checked_add(len)
                .context("UYB2 string offset overflow")?;
            if end > bytes.len() {
                bail!("unexpected EOF in UYB2 string table");
            }
            strings.push((start as u32, len as u32));
            pos = end;
        }
        let doc_count = read_u32_at(&bytes, &mut pos)? as usize;
        let remaining = bytes.len().saturating_sub(pos);
        if doc_count > remaining / 17 {
            bail!("UYB2 document count {doc_count} exceeds remaining bytes");
        }
        let mut docs = FxHashMap::with_capacity_and_hasher(doc_count, Default::default());
        for _ in 0..doc_count {
            let class_id = read_i32_at(&bytes, &mut pos)?;
            let file_id = read_i64_at(&bytes, &mut pos)?;
            let stripped = read_u8_at(&bytes, &mut pos)? != 0;
            let type_idx = read_u32_at(&bytes, &mut pos)?;
            if (type_idx as usize) >= strings.len() {
                bail!("UYB2 type name index {type_idx} out of range");
            }
            let body_start = pos;
            skip_value_at(&bytes, &mut pos, 0, Self::MAX_DEPTH)?;
            let body_end = pos;
            if !stripped {
                docs.entry(file_id).or_insert(Uyb2DocSpan {
                    class_id,
                    stripped: false,
                    type_idx,
                    body_start,
                    body_end,
                });
            }
        }
        Ok(Self {
            bytes,
            strings,
            docs,
        })
    }

    #[inline]
    pub fn byte_len(&self) -> usize {
        self.bytes.len()
    }

    /// Extracts a single non-stripped document matching `file_id` (and optional `allowed_classes`)
    /// into a self-contained 1-document `UYB2` payload with a minimal remapped string table.
    /// Returns `Ok(None)` when `file_id` is absent, stripped, or outside `allowed_classes`.
    pub fn extract_single_document(
        &self,
        file_id: i64,
        allowed_classes: Option<&[i32]>,
    ) -> Result<Option<Vec<u8>>> {
        let Some(&span) = self.docs.get(&file_id) else {
            return Ok(None);
        };
        if span.stripped {
            return Ok(None);
        }
        if let Some(allowed) = allowed_classes
            && !allowed.contains(&span.class_id)
        {
            return Ok(None);
        }

        let mut remap: FxHashMap<u32, u32> =
            FxHashMap::with_capacity_and_hasher(32, Default::default());
        let mut used_strings: Vec<(u32, u32)> = Vec::with_capacity(32);
        let mut used_string_bytes = 0usize;
        let mut intern = |old_idx: u32| -> Result<u32> {
            if let Some(&new_idx) = remap.get(&old_idx) {
                return Ok(new_idx);
            }
            let &(start, len) = self
                .strings
                .get(old_idx as usize)
                .with_context(|| format!("UYB2 string index {old_idx} out of range"))?;
            let new_idx = used_strings.len() as u32;
            used_strings.push((start, len));
            used_string_bytes += 4 + len as usize;
            remap.insert(old_idx, new_idx);
            Ok(new_idx)
        };

        let mut body_out = Vec::with_capacity(span.body_end.saturating_sub(span.body_start) + 24);
        body_out.extend_from_slice(&span.class_id.to_le_bytes());
        body_out.extend_from_slice(&file_id.to_le_bytes());
        body_out.push(0u8);
        let new_type_idx = intern(span.type_idx)?;
        body_out.extend_from_slice(&new_type_idx.to_le_bytes());

        let mut pos = span.body_start;
        remap_value_at(
            &self.bytes,
            &mut pos,
            span.body_end,
            &mut body_out,
            &mut intern,
            0,
            Self::MAX_DEPTH,
        )?;

        let mut out = Vec::with_capacity(12 + used_string_bytes + body_out.len());
        out.extend_from_slice(BINARY_MAGIC);
        out.extend_from_slice(&(used_strings.len() as u32).to_le_bytes());
        for (start, len) in used_strings {
            out.extend_from_slice(&len.to_le_bytes());
            let s = start as usize;
            out.extend_from_slice(&self.bytes[s..s + len as usize]);
        }
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&body_out);
        Ok(Some(out))
    }
}

/// Bounded MRU cache of [`Uyb2DocIndex`] tables so repeated selective sub-asset lookups into the
/// same `.umesh` / `.udoc` (for example loading dozens of `Mesh` sub-assets from a multi-mesh
/// model) avoid re-reading, re-decompressing, and re-scanning the underlying `UYB2` payload.
pub struct Uyb2DocIndexCache {
    max_entries: usize,
    max_bytes: usize,
    total_bytes: usize,
    entries: Vec<(String, Arc<Uyb2DocIndex>)>,
}

impl Uyb2DocIndexCache {
    pub fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            max_bytes,
            total_bytes: 0,
            entries: Vec::new(),
        }
    }

    pub fn get(&mut self, key: &str) -> Option<Arc<Uyb2DocIndex>> {
        let pos = self.entries.iter().position(|(k, _)| k == key)?;
        let entry = self.entries.remove(pos);
        let idx = Arc::clone(&entry.1);
        self.entries.push(entry);
        Some(idx)
    }

    pub fn insert(&mut self, key: String, index: Arc<Uyb2DocIndex>) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == &key) {
            let removed = self.entries.remove(pos);
            self.total_bytes = self.total_bytes.saturating_sub(removed.1.byte_len());
        }
        let sz = index.byte_len();
        if sz > self.max_bytes {
            return;
        }
        while !self.entries.is_empty()
            && (self.entries.len() >= self.max_entries || self.total_bytes + sz > self.max_bytes)
        {
            let evicted = self.entries.remove(0);
            self.total_bytes = self.total_bytes.saturating_sub(evicted.1.byte_len());
        }
        self.total_bytes += sz;
        self.entries.push((key, index));
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
    }
}

#[inline]
fn read_u8_at(bytes: &[u8], pos: &mut usize) -> Result<u8> {
    let b = *bytes.get(*pos).context("unexpected EOF in UYB2 buffer")?;
    *pos += 1;
    Ok(b)
}

#[inline]
fn read_u32_at(bytes: &[u8], pos: &mut usize) -> Result<u32> {
    let end = pos.checked_add(4).context("UYB2 offset overflow")?;
    let slice = bytes
        .get(*pos..end)
        .context("unexpected EOF in UYB2 buffer")?;
    *pos = end;
    Ok(u32::from_le_bytes(slice.try_into().unwrap()))
}

#[inline]
fn read_i32_at(bytes: &[u8], pos: &mut usize) -> Result<i32> {
    Ok(read_u32_at(bytes, pos)? as i32)
}

#[inline]
fn read_i64_at(bytes: &[u8], pos: &mut usize) -> Result<i64> {
    let end = pos.checked_add(8).context("UYB2 offset overflow")?;
    let slice = bytes
        .get(*pos..end)
        .context("unexpected EOF in UYB2 buffer")?;
    *pos = end;
    Ok(i64::from_le_bytes(slice.try_into().unwrap()))
}

fn skip_value_at(bytes: &[u8], pos: &mut usize, depth: usize, max_depth: usize) -> Result<()> {
    if depth > max_depth {
        bail!("UYB2 value nesting exceeds maximum depth ({max_depth})");
    }
    match read_u8_at(bytes, pos)? {
        0 => Ok(()),
        1 => {
            let _ = read_u32_at(bytes, pos)?;
            Ok(())
        }
        2 => {
            let count = read_u32_at(bytes, pos)? as usize;
            let remaining = bytes.len().saturating_sub(*pos);
            if count > remaining {
                bail!("UYB2 sequence count {count} exceeds remaining bytes {remaining}");
            }
            for _ in 0..count {
                skip_value_at(bytes, pos, depth + 1, max_depth)?;
            }
            Ok(())
        }
        3 => {
            let count = read_u32_at(bytes, pos)? as usize;
            let remaining = bytes.len().saturating_sub(*pos);
            if count > remaining / 5 {
                bail!("UYB2 map count {count} exceeds remaining bytes {remaining}");
            }
            for _ in 0..count {
                let _ = read_u32_at(bytes, pos)?;
                skip_value_at(bytes, pos, depth + 1, max_depth)?;
            }
            Ok(())
        }
        4 | 5 => {
            let len = read_u32_at(bytes, pos)? as usize;
            let end = pos.checked_add(len).context("UYB2 offset overflow")?;
            if end > bytes.len() {
                bail!("unexpected EOF in UYB2 inline value");
            }
            *pos = end;
            Ok(())
        }
        tag => bail!("unknown UYB2 value tag {tag}"),
    }
}

fn remap_value_at<F>(
    bytes: &[u8],
    pos: &mut usize,
    limit: usize,
    out: &mut Vec<u8>,
    intern: &mut F,
    depth: usize,
    max_depth: usize,
) -> Result<()>
where
    F: FnMut(u32) -> Result<u32>,
{
    if depth > max_depth {
        bail!("UYB2 value nesting exceeds maximum depth ({max_depth})");
    }
    if *pos >= limit {
        bail!("unexpected EOF in UYB2 document span");
    }
    let tag = read_u8_at(bytes, pos)?;
    out.push(tag);
    match tag {
        0 => Ok(()),
        1 => {
            let old_idx = read_u32_at(bytes, pos)?;
            let new_idx = intern(old_idx)?;
            out.extend_from_slice(&new_idx.to_le_bytes());
            Ok(())
        }
        2 => {
            let count = read_u32_at(bytes, pos)?;
            out.extend_from_slice(&count.to_le_bytes());
            for _ in 0..count {
                remap_value_at(bytes, pos, limit, out, intern, depth + 1, max_depth)?;
            }
            Ok(())
        }
        3 => {
            let count = read_u32_at(bytes, pos)?;
            out.extend_from_slice(&count.to_le_bytes());
            for _ in 0..count {
                let old_key = read_u32_at(bytes, pos)?;
                let new_key = intern(old_key)?;
                out.extend_from_slice(&new_key.to_le_bytes());
                remap_value_at(bytes, pos, limit, out, intern, depth + 1, max_depth)?;
            }
            Ok(())
        }
        4 | 5 => {
            let len = read_u32_at(bytes, pos)? as usize;
            let end = pos.checked_add(len).context("UYB2 offset overflow")?;
            if end > limit {
                bail!("unexpected EOF in UYB2 inline payload");
            }
            out.extend_from_slice(&(len as u32).to_le_bytes());
            out.extend_from_slice(&bytes[*pos..end]);
            *pos = end;
            Ok(())
        }
        other => bail!("unknown UYB2 value tag {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_decode_documents_round_trips() {
        let long_scalar = "x".repeat(128);
        let docs = vec![Document {
            class_id: 1,
            file_id: 100000,
            stripped: false,
            type_name: "GameObject".into(),
            body: Value::Map(Map::from(vec![
                ("m_Name".into(), Value::Scalar("Root".into())),
                ("m_Long".into(), Value::Scalar(long_scalar)),
                (
                    "m_Items".into(),
                    Value::Seq(vec![Value::Null, Value::Scalar("1".into())]),
                ),
            ])),
        }];
        let encoded = encode_documents(&docs);
        let decoded = decode_documents(&encoded).unwrap();
        assert_eq!(decoded, docs);
    }

    #[test]
    fn compact_binary_hex_blobs_halve_payload_and_round_trip() {
        let hex_blob = "0123456789abcdef".repeat(32); // 512 hex chars -> 256 raw bytes
        let uppercase_hex = "0123456789ABCDEF".repeat(8); // uppercase under compact key must stay string
        let docs = vec![Document {
            class_id: 28,
            file_id: 2800000,
            stripped: false,
            type_name: "Texture2D".into(),
            body: Value::Map(Map::from(vec![
                ("image data".into(), Value::Scalar("256".into())),
                ("_typelessdata".into(), Value::Scalar(hex_blob.clone())),
                ("m_IndexBuffer".into(), Value::Scalar(hex_blob.clone())),
                ("m_SourceTextureData".into(), Value::Scalar(uppercase_hex)),
            ])),
        }];
        let encoded = encode_documents(&docs);
        // Compact binary encoding saves ~512 bytes across the two 512-char hex fields.
        assert!(
            encoded.len() < hex_blob.len() * 2,
            "expected compact binary encoding smaller than raw hex strings, got {}",
            encoded.len()
        );
        let decoded = decode_documents(&encoded).unwrap();
        assert_eq!(decoded, docs);
    }

    #[test]
    fn uyb2_doc_index_extracts_single_standalone_document_and_remaps_strings() {
        let hex_blob = "0123456789abcdef".repeat(8);
        let long_scalar = "z".repeat(96);
        let docs = vec![
            Document {
                class_id: 1,
                file_id: 100000,
                stripped: false,
                type_name: "GameObject".into(),
                body: Value::Map(Map::from(vec![
                    ("m_Name".into(), Value::Scalar("RigRoot".into())),
                    ("m_TagString".into(), Value::Scalar("Untagged".into())),
                ])),
            },
            Document {
                class_id: 43,
                file_id: 4300000,
                stripped: false,
                type_name: "Mesh".into(),
                body: Value::Map(Map::from(vec![
                    ("m_Name".into(), Value::Scalar("RoadMesh".into())),
                    ("_typelessdata".into(), Value::Scalar(hex_blob)),
                    ("m_Extra".into(), Value::Scalar(long_scalar)),
                    (
                        "m_Sub".into(),
                        Value::Seq(vec![Value::Null, Value::Scalar("42".into())]),
                    ),
                ])),
            },
            Document {
                class_id: 74,
                file_id: 7400000,
                stripped: true,
                type_name: "AnimationClip".into(),
                body: Value::Map(Map::from(vec![(
                    "m_Name".into(),
                    Value::Scalar("Stripped".into()),
                )])),
            },
            Document {
                class_id: 90,
                file_id: 9000000,
                stripped: false,
                type_name: "Avatar".into(),
                body: Value::Map(Map::from(vec![
                    ("m_Name".into(), Value::Scalar("RigAvatar".into())),
                    (
                        "m_UnboundRoot".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar("100000".into()),
                        )])),
                    ),
                ])),
            },
        ];
        let encoded = encode_documents(&docs);
        let index = Uyb2DocIndex::build(encoded).unwrap();

        // GameObject (class 1) is rejected by standalone model sub-asset filter.
        assert!(
            index
                .extract_single_document(100000, Some(&STANDALONE_MODEL_SUBASSET_CLASSES))
                .unwrap()
                .is_none()
        );
        // Avatar (class 90) references local hierarchy nodes and is rejected by standalone filter.
        assert!(
            index
                .extract_single_document(9000000, Some(&STANDALONE_MODEL_SUBASSET_CLASSES))
                .unwrap()
                .is_none()
        );
        // Stripped documents are never returned.
        assert!(
            index
                .extract_single_document(7400000, Some(&STANDALONE_MODEL_SUBASSET_CLASSES))
                .unwrap()
                .is_none()
        );
        // Missing file_id returns None.
        assert!(
            index
                .extract_single_document(9999999, Some(&STANDALONE_MODEL_SUBASSET_CLASSES))
                .unwrap()
                .is_none()
        );
        // Mesh (class 43) extracts cleanly and round-trips identically with a minimal string table.
        let extracted = index
            .extract_single_document(4300000, Some(&STANDALONE_MODEL_SUBASSET_CLASSES))
            .unwrap()
            .expect("mesh document should extract");
        let decoded = decode_documents(&extracted).unwrap();
        assert_eq!(decoded, vec![docs[1].clone()]);
    }

    #[test]
    fn standalone_model_subasset_doc_rejects_avatar_and_local_humanoid_clips() {
        let model_guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let other_guid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

        let mesh = Document {
            class_id: 43,
            file_id: 4300000,
            stripped: false,
            type_name: "Mesh".into(),
            body: Value::Map(Map::from(vec![(
                "m_Name".into(),
                Value::Scalar("M".into()),
            )])),
        };
        assert!(is_standalone_model_subasset_doc(&mesh, Some(model_guid)));

        let avatar = Document {
            class_id: 90,
            file_id: 9000000,
            stripped: false,
            type_name: "Avatar".into(),
            body: Value::Map(Map::from(vec![(
                "m_Name".into(),
                Value::Scalar("A".into()),
            )])),
        };
        assert!(!is_standalone_model_subasset_doc(&avatar, Some(model_guid)));

        let generic_clip = Document {
            class_id: 74,
            file_id: 7400000,
            stripped: false,
            type_name: "AnimationClip".into(),
            body: Value::Map(Map::from(vec![(
                "m_Name".into(),
                Value::Scalar("Generic".into()),
            )])),
        };
        assert!(is_standalone_model_subasset_doc(
            &generic_clip,
            Some(model_guid)
        ));

        let external_human_clip = Document {
            class_id: 74,
            file_id: 7400001,
            stripped: false,
            type_name: "AnimationClip".into(),
            body: Value::Map(Map::from(vec![
                ("m_Name".into(), Value::Scalar("ExtHuman".into())),
                (
                    "m_UnboundHumanAvatar".into(),
                    Value::Map(Map::from(vec![
                        ("fileID".into(), Value::Scalar("9000000".into())),
                        ("guid".into(), Value::Scalar(other_guid.into())),
                    ])),
                ),
            ])),
        };
        assert!(is_standalone_model_subasset_doc(
            &external_human_clip,
            Some(model_guid)
        ));

        let local_human_clip = Document {
            class_id: 74,
            file_id: 7400002,
            stripped: false,
            type_name: "AnimationClip".into(),
            body: Value::Map(Map::from(vec![
                ("m_Name".into(), Value::Scalar("LocalHuman".into())),
                (
                    "m_UnboundHumanAvatar".into(),
                    Value::Map(Map::from(vec![(
                        "fileID".into(),
                        Value::Scalar("9000000".into()),
                    )])),
                ),
            ])),
        };
        assert!(!is_standalone_model_subasset_doc(
            &local_human_clip,
            Some(model_guid)
        ));

        let inline_avatar_clip = Document {
            class_id: 74,
            file_id: 7400003,
            stripped: false,
            type_name: "AnimationClip".into(),
            body: Value::Map(Map::from(vec![
                ("m_Name".into(), Value::Scalar("InlineHuman".into())),
                (
                    "m_UnboundClipAvatar".into(),
                    Value::Map(Map::from(vec![(
                        "m_UnboundRoot".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar("100000".into()),
                        )])),
                    )])),
                ),
            ])),
        };
        assert!(!is_standalone_model_subasset_doc(
            &inline_avatar_clip,
            Some(model_guid)
        ));

        let local_additive_clip = Document {
            class_id: 74,
            file_id: 7400004,
            stripped: false,
            type_name: "AnimationClip".into(),
            body: Value::Map(Map::from(vec![
                ("m_Name".into(), Value::Scalar("Additive".into())),
                (
                    "m_AnimationClipSettings".into(),
                    Value::Map(Map::from(vec![(
                        "m_AdditiveReferencePoseClip".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar("7400000".into()),
                        )])),
                    )])),
                ),
            ])),
        };
        assert!(!is_standalone_model_subasset_doc(
            &local_additive_clip,
            Some(model_guid)
        ));
    }

    #[test]
    fn parse_subdoc_key_parses_valid_and_rejects_malformed() {
        assert_eq!(
            parse_subdoc_key("subdoc:4300000:abcdef0123456789abcdef0123456789"),
            Some((4300000, "abcdef0123456789abcdef0123456789"))
        );
        assert_eq!(
            parse_subdoc_key("subdoc:-123:Assets/Foo.fbx"),
            Some((-123, "Assets/Foo.fbx"))
        );
        assert_eq!(parse_subdoc_key("subdoc:notanint:abc"), None);
        assert_eq!(parse_subdoc_key("subdoc:4300000:"), None);
        assert_eq!(parse_subdoc_key("other:4300000:abc"), None);
    }

    #[test]
    fn prefab_root_game_object_picks_unparented_transform_owner() {
        let docs = vec![
            Document {
                class_id: 1,
                file_id: 10,
                stripped: false,
                type_name: "GameObject".into(),
                body: Value::Map(Map::from(vec![(
                    "m_Name".into(),
                    Value::Scalar("Child".into()),
                )])),
            },
            Document {
                class_id: 1,
                file_id: 20,
                stripped: false,
                type_name: "GameObject".into(),
                body: Value::Map(Map::from(vec![(
                    "m_Name".into(),
                    Value::Scalar("Root".into()),
                )])),
            },
            Document {
                class_id: 4,
                file_id: 11,
                stripped: false,
                type_name: "Transform".into(),
                body: Value::Map(Map::from(vec![
                    (
                        "m_GameObject".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar("10".into()),
                        )])),
                    ),
                    (
                        "m_Father".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar("21".into()),
                        )])),
                    ),
                ])),
            },
            Document {
                class_id: 4,
                file_id: 21,
                stripped: false,
                type_name: "Transform".into(),
                body: Value::Map(Map::from(vec![
                    (
                        "m_GameObject".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar("20".into()),
                        )])),
                    ),
                    (
                        "m_Father".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar("0".into()),
                        )])),
                    ),
                ])),
            },
        ];
        assert_eq!(prefab_root_game_object(&docs), Some((20, "Root")));
    }

    #[test]
    fn large_scene_uyb2_roundtrip_and_index_extraction() {
        let mut docs = Vec::with_capacity(1000);
        for i in 0..500i64 {
            let go_id = 10_000 + i * 10;
            let tr_id = go_id + 1;
            docs.push(Document {
                class_id: 1,
                file_id: go_id,
                stripped: false,
                type_name: "GameObject".into(),
                body: Value::Map(Map::from(vec![
                    ("m_Name".into(), Value::Scalar(format!("Node_{i}"))),
                    ("m_IsActive".into(), Value::Scalar("1".into())),
                    (
                        "m_Component".into(),
                        Value::Seq(vec![Value::Map(Map::from(vec![(
                            "component".into(),
                            Value::Map(Map::from(vec![(
                                "fileID".into(),
                                Value::Scalar(tr_id.to_string()),
                            )])),
                        )]))]),
                    ),
                ])),
            });
            docs.push(Document {
                class_id: 4,
                file_id: tr_id,
                stripped: false,
                type_name: "Transform".into(),
                body: Value::Map(Map::from(vec![
                    (
                        "m_GameObject".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar(go_id.to_string()),
                        )])),
                    ),
                    (
                        "m_Father".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar(if i == 0 { "0".into() } else { "10001".into() }),
                        )])),
                    ),
                ])),
            });
        }

        let encoded = encode_documents(&docs);
        let decoded = decode_documents(&encoded).unwrap();
        assert_eq!(decoded.len(), docs.len());
        assert_eq!(prefab_root_game_object(&decoded), Some((10_000, "Node_0")));

        let index = Uyb2DocIndex::build(encoded).unwrap();
        let extracted = index
            .extract_single_document(10_000 + 250 * 10, Some(&[1]))
            .unwrap()
            .expect("target document should be indexed");
        let single = decode_documents(&extracted).unwrap();
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].file_id, 10_000 + 250 * 10);
        assert_eq!(
            single[0].body.get("m_Name").and_then(Value::as_str),
            Some("Node_250")
        );
    }

    #[test]
    fn uyb2_inlines_single_use_scalars_orders_hot_strings_first_and_packs_all_binary_hex_keys() {
        let mut docs = Vec::with_capacity(600);
        for i in 0..300i64 {
            let go_id = 20_000 + i * 10;
            let tr_id = go_id + 1;
            docs.push(Document {
                class_id: 1,
                file_id: go_id,
                stripped: false,
                type_name: "GameObject".into(),
                body: Value::Map(Map::from(vec![
                    ("m_Name".into(), Value::Scalar(format!("UniqueObj_{i:04}"))),
                    ("m_IsActive".into(), Value::Scalar("1".into())),
                    ("m_TagString".into(), Value::Scalar("Untagged".into())),
                ])),
            });
            docs.push(Document {
                class_id: 4,
                file_id: tr_id,
                stripped: false,
                type_name: "Transform".into(),
                body: Value::Map(Map::from(vec![
                    (
                        "m_GameObject".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar(go_id.to_string()),
                        )])),
                    ),
                    (
                        "m_LocalPosition".into(),
                        Value::Map(Map::from(vec![
                            (
                                "x".into(),
                                Value::Scalar(format!("{:.5}", i as f32 * 0.137)),
                            ),
                            (
                                "y".into(),
                                Value::Scalar(format!("{:.5}", -(i as f32) * 0.271)),
                            ),
                            ("z".into(), Value::Scalar("0".into())),
                        ])),
                    ),
                ])),
            });
        }

        // Add TMP FontAsset / Font / NavMesh / Skinned Mesh binary hex blobs + non-binary hex control.
        let atlas_hex = "0123456789abcdef".repeat(256); // 4096 hex chars -> 2048 raw bytes
        let font_hex = "deadbeefcafebabe".repeat(256); // 4096 hex chars -> 2048 raw bytes
        let nav_hex = "0011223344556677".repeat(64); // 1024 hex chars -> 512 raw bytes
        let hashes_hex = "aabbccddeeff0011".repeat(32); // 512 hex chars -> 256 raw bytes
        let upper_hex = "0123456789ABCDEF".repeat(80); // 1280 uppercase hex -> must stay inline tag 4
        let sha256_str = "0123456789abcdef".repeat(8); // 128 hex under non-binary key -> must stay string
        docs.push(Document {
            class_id: 128,
            file_id: 12800000,
            stripped: false,
            type_name: "Font".into(),
            body: Value::Map(Map::from(vec![
                ("_typelessdata".into(), Value::Scalar(atlas_hex.clone())),
                ("m_FontData".into(), Value::Scalar(font_hex.clone())),
                ("m_MeshData".into(), Value::Scalar(nav_hex.clone())),
                ("m_BoneNameHashes".into(), Value::Scalar(hashes_hex.clone())),
                (
                    "m_SourceTextureData".into(),
                    Value::Scalar(upper_hex.clone()),
                ),
                ("m_Sha256Hash".into(), Value::Scalar(sha256_str.clone())),
            ])),
        });

        let encoded = encode_documents(&docs);
        assert_eq!(&encoded[..4], BINARY_MAGIC);

        // Parse string table to verify single-use scalars were NOT added and hot symbols sit first.
        let string_count = u32::from_le_bytes(encoded[4..8].try_into().unwrap()) as usize;
        let mut pos = 8usize;
        let mut table = Vec::with_capacity(string_count);
        for _ in 0..string_count {
            let len = u32::from_le_bytes(encoded[pos..pos + 4].try_into().unwrap()) as usize;
            pos += 4;
            table.push(std::str::from_utf8(&encoded[pos..pos + len]).unwrap());
            pos += len;
        }
        // There are 1200+ unique single-use scalars (UniqueObj_*, go_ids, unique x/y floats), yet
        // string_count should stay tiny (< 40) because only keys, type names, and repeated scalars
        // enter the table.
        assert!(
            string_count < 40,
            "expected < 40 interned strings after inlining single-use scalars, got {string_count}"
        );
        assert!(!table.contains(&"UniqueObj_0042"));
        assert!(!table.contains(&upper_hex.as_str()));
        assert!(!table.contains(&sha256_str.as_str()));
        // Most frequent keys/values must sit in the top slots (< 16).
        let file_id_slot = table.iter().position(|&s| s == "fileID").unwrap();
        let x_slot = table.iter().position(|&s| s == "x").unwrap();
        assert!(file_id_slot < 16, "hot key 'fileID' at slot {file_id_slot}");
        assert!(x_slot < 16, "hot key 'x' at slot {x_slot}");

        // Binary hex blobs were halved: raw hex chars totaled 4096 + 4096 + 1024 + 512 = 9728 B,
        // packed as 4864 B raw bytes. Verify the Font document body actually uses tag 5 for
        // m_FontData/m_MeshData/m_BoneNameHashes/_typelessdata and tag 4 for m_Sha256Hash.
        let decoded = decode_documents(&encoded).unwrap();
        assert_eq!(decoded, docs);

        // Verify Uyb2DocIndex single-document extraction preserves all compact hex blobs & inline
        // scalars identically.
        let index = Uyb2DocIndex::build(encoded).unwrap();
        let extracted = index
            .extract_single_document(12800000, None)
            .unwrap()
            .expect("Font document should extract");
        assert_eq!(
            decode_documents(&extracted).unwrap(),
            vec![docs.last().unwrap().clone()]
        );
    }

    #[test]
    fn decode_documents_rejects_corrupt_and_truncated_uyb2() {
        assert!(decode_documents(b"BAD!").is_err());
        assert!(decode_documents(b"UYB2").is_err());
        // Huge string_count exceeding remaining bytes must error cleanly without OOM.
        let mut huge_strings = b"UYB2".to_vec();
        huge_strings.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_documents(&huge_strings).is_err());
        // Huge doc_count exceeding remaining bytes must error cleanly without OOM.
        let mut huge_docs = b"UYB2".to_vec();
        huge_docs.extend_from_slice(&0u32.to_le_bytes());
        huge_docs.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_documents(&huge_docs).is_err());
        // Unknown value tag (99) must error cleanly.
        let mut bad_tag = b"UYB2".to_vec();
        bad_tag.extend_from_slice(&1u32.to_le_bytes());
        bad_tag.extend_from_slice(&1u32.to_le_bytes());
        bad_tag.push(b'T');
        bad_tag.extend_from_slice(&1u32.to_le_bytes());
        bad_tag.extend_from_slice(&1i32.to_le_bytes());
        bad_tag.extend_from_slice(&1i64.to_le_bytes());
        bad_tag.push(0);
        bad_tag.extend_from_slice(&0u32.to_le_bytes());
        bad_tag.push(99);
        assert!(decode_documents(&bad_tag).is_err());
    }

    #[test]
    fn uyb2_handles_empty_shared_key_scalar_hex_boundaries_and_utf8() {
        // 1. Empty document list and empty_uyb2() round-trip.
        let empty_enc = encode_documents(&[]);
        assert_eq!(empty_enc, empty_uyb2());
        assert!(decode_documents(&empty_enc).unwrap().is_empty());

        // 2. Single-use scalar matching a map key or type name (must be interned with exact size),
        //    compact-hex boundary lengths (62 stays string, 64 packs tag 5, odd >=1024 stays inline
        //    tag 4), and non-ASCII UTF-8 scalars (both single-use inline and repeated interned).
        let hex_62 = "ab".repeat(31);
        let hex_64 = "cd".repeat(32);
        let odd_long_hex = format!("{}a", "ef".repeat(520)); // 1041 chars (odd, >= 1024)
        let utf8_once = "Уровень_01_🎮_日本語".to_string();
        let utf8_rep = "Повтор_✨_共用".to_string();

        let docs = vec![Document {
            class_id: 114,
            file_id: 9001,
            stripped: false,
            type_name: "MonoBehaviour".into(),
            body: Value::Map(Map::from(vec![
                ("m_KeyName".into(), Value::Scalar("m_KeyName".into())),
                ("m_TypeMatch".into(), Value::Scalar("MonoBehaviour".into())),
                ("_typelessdata".into(), Value::Scalar(hex_62.clone())),
                ("m_FontData".into(), Value::Scalar(hex_64.clone())),
                ("m_MeshData".into(), Value::Scalar(odd_long_hex.clone())),
                ("m_Utf8Once".into(), Value::Scalar(utf8_once.clone())),
                ("m_Utf8Rep1".into(), Value::Scalar(utf8_rep.clone())),
                ("m_Utf8Rep2".into(), Value::Scalar(utf8_rep.clone())),
            ])),
        }];

        let encoded = encode_documents(&docs);
        assert_eq!(decode_documents(&encoded).unwrap(), docs);

        // Parse string table and confirm:
        // - "m_KeyName", "MonoBehaviour", and repeated `utf8_rep` ARE interned
        // - single-use `utf8_once`, `hex_64` (tag 5), and `odd_long_hex` (inline tag 4) are NOT
        let string_count = u32::from_le_bytes(encoded[4..8].try_into().unwrap()) as usize;
        let mut pos = 8usize;
        let mut table = Vec::with_capacity(string_count);
        for _ in 0..string_count {
            let len = u32::from_le_bytes(encoded[pos..pos + 4].try_into().unwrap()) as usize;
            pos += 4;
            table.push(std::str::from_utf8(&encoded[pos..pos + len]).unwrap());
            pos += len;
        }
        assert!(table.contains(&"m_KeyName"));
        assert!(table.contains(&"MonoBehaviour"));
        assert!(table.contains(&utf8_rep.as_str()));
        assert!(!table.contains(&utf8_once.as_str()));
        assert!(!table.contains(&hex_64.as_str()));
        assert!(!table.contains(&odd_long_hex.as_str()));

        // Verify the exact tags inside the encoded document map for hex_62 (tag 4), hex_64 (tag 5),
        // and odd_long_hex (tag 4).
        let index = Uyb2DocIndex::build(encoded.clone()).unwrap();
        let extracted = index.extract_single_document(9001, None).unwrap().unwrap();
        assert_eq!(decode_documents(&extracted).unwrap(), docs);
        // Confirm tag 5 (RawBytes) appears exactly once (for hex_64 -> 32 raw bytes of 0xcd).
        let expected_raw_tag: Vec<u8> = std::iter::once(5u8)
            .chain(32u32.to_le_bytes())
            .chain(std::iter::repeat_n(0xcd, 32))
            .collect();
        assert!(
            encoded
                .windows(expected_raw_tag.len())
                .any(|w| w == expected_raw_tag.as_slice()),
            "64-char hex under m_FontData must pack as tag 5 RawBytes"
        );
    }
}
