//! The binary encoding the managed engine decodes (`YBinary` in UnityEngine.CoreModule):
//!
//! Current wire format (`UYB3`, little-endian LEB128 varints + map shape table + compact tags):
//!
//! ```text
//! file   := "UYB3"
//!           uvarint:string_count (uvarint:len utf8)*
//!           uvarint:shape_count  (uvarint:key_count uvarint:key_idx*)*
//!           uvarint:doc_count    doc*
//! doc    := uvarint:((zigzag(classId) << 1) | stripped)
//!           svarint:fileId_delta
//!           uvarint:typeName_idx
//!           value
//! value  := 0x00                                 (Null)
//!         | 0x01 uvarint:str_idx                 (InternedScalar)
//!         | 0x02 uvarint:n value*                (Seq)
//!         | 0x03 uvarint:n (uvarint:k value)*    (UnshapedMap)
//!         | 0x04 uvarint:len utf8                (InlineString)
//!         | 0x05 uvarint:len raw_bytes           (RawBytes decoded from lowercase hex)
//!         | 0x06 uvarint:shape_id value*         (ShapedMap)
//!         | 0x07 svarint:i64                     (canonical Int64 scalar)
//!         | 0x08 f32_le                          (canonical non-exponent Float32 scalar)
//!         | 0x09 [u8; 16]                        (32-char lowercase hex GUID)
//!         | 0x0A                                 (EmptyMap {})
//!         | 0x0B                                 (NullRef {fileID: 0})
//!         | 0x0C                                 (Vec3Zero {x: 0, y: 0, z: 0})
//!         | 0x0D                                 (Vec3One  {x: 1, y: 1, z: 1})
//!         | 0x0E                                 (QuatIdentity {x: 0, y: 0, z: 0, w: 1})
//!         | 0x0F                                 (Vec2Zero {x: 0, y: 0})
//!         | 0x10..=0x17 value*(tag-0x10)         (InlineSeq, 0..=7 items)
//!         | 0x20..=0x3F utf8*(tag-0x20)          (ShortInlineString, 0..=31 bytes)
//!         | 0x40..=0x7F                          (HotScalar, str_idx = tag - 0x40)
//!         | 0x80..=0xFF value*                   (HotShapedMap, shape_id = tag - 0x80)
//! ```
//!
//! Legacy `UYB2` payloads remain transparently decoded by [`decode_documents`] and indexed by
//! [`Uyb2DocIndex`].
use anyhow::{Context, Result, bail};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeSet;
use std::sync::Arc;
use unbound_yaml::{Document, Map, Value};

/// Legacy `UYB2` wire magic (retained for backward-compatible decoding and benchmarks).
pub const BINARY_MAGIC_V2: &[u8; 4] = b"UYB2";
/// Current compact `YBinary` wire magic (`encode_documents`).
pub const BINARY_MAGIC: &[u8; 4] = b"UYB3";
/// Bump whenever the `YBinary` encoding layout, interning, or flattened document output changes
/// so cached encoded documents invalidate.
pub const BINARY_FORMAT_VERSION: u32 = 7;

/// Returns true when `bytes` starts with a supported `YBinary` magic (`UYB3` or legacy `UYB2`).
#[inline]
pub fn is_binary_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && (&bytes[..4] == BINARY_MAGIC || &bytes[..4] == BINARY_MAGIC_V2)
}

/// Minimum hex string length (32 raw bytes) required before packing a hex blob under a known
/// binary payload key as tag 5.
const COMPACT_HEX_MIN_LEN: usize = 64;
/// Minimum hex string length (128 raw bytes, safely above SHA-512's 128 hex chars) for packing
/// arbitrary lowercase hex blobs (such as serialized `MonoBehaviour` `byte[]` fields) as tag 5.
const GENERIC_COMPACT_HEX_MIN_LEN: usize = 256;
/// Threshold at which non-lowercase hex strings under binary payload keys stay inline (tag 4) so
/// managed `YBinary.ReadInlineScalar(preferHexBytes: true)` can still decode them directly into
/// `RawBytes` without LOH UTF-16 strings.
const INLINE_PREFER_HEX_MIN_LEN: usize = 1024;
const NOT_INTERNED: u32 = u32::MAX;
const MAX_DEPTH: usize = 128;

// UYB3 value tags.
const TAG_NULL: u8 = 0x00;
const TAG_INTERNED_SCALAR: u8 = 0x01;
const TAG_SEQ: u8 = 0x02;
const TAG_UNSHAPED_MAP: u8 = 0x03;
const TAG_INLINE_STRING: u8 = 0x04;
const TAG_RAW_BYTES: u8 = 0x05;
const TAG_SHAPED_MAP: u8 = 0x06;
const TAG_INT64: u8 = 0x07;
const TAG_FLOAT32: u8 = 0x08;
const TAG_GUID16: u8 = 0x09;
const TAG_EMPTY_MAP: u8 = 0x0A;
const TAG_NULL_REF: u8 = 0x0B;
const TAG_VEC3_ZERO: u8 = 0x0C;
const TAG_VEC3_ONE: u8 = 0x0D;
const TAG_QUAT_IDENTITY: u8 = 0x0E;
const TAG_VEC2_ZERO: u8 = 0x0F;
const TAG_INLINE_SEQ_BASE: u8 = 0x10;
const TAG_INLINE_SEQ_MAX: usize = 7;
const TAG_SHORT_STR_BASE: u8 = 0x20;
const TAG_SHORT_STR_MAX: usize = 31;
const TAG_HOT_SCALAR_BASE: u8 = 0x40;
const TAG_HOT_SCALAR_COUNT: u32 = 64;
const TAG_HOT_SHAPE_BASE: u8 = 0x80;
const TAG_HOT_SHAPE_COUNT: u32 = 128;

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

#[inline]
const fn zigzag_i32(v: i32) -> u32 {
    ((v << 1) ^ (v >> 31)) as u32
}

#[inline]
const fn unzigzag_i32(u: u32) -> i32 {
    ((u >> 1) as i32) ^ -((u & 1) as i32)
}

#[inline]
const fn zigzag_i64(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

#[inline]
const fn unzigzag_i64(u: u64) -> i64 {
    ((u >> 1) as i64) ^ -((u & 1) as i64)
}

#[inline]
fn write_uvarint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(((v as u8) & 0x7F) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

#[inline]
const fn uvarint_len(mut v: u64) -> usize {
    let mut n = 1;
    while v >= 0x80 {
        v >>= 7;
        n += 1;
    }
    n
}

#[inline]
fn read_uvarint_at(bytes: &[u8], pos: &mut usize) -> Result<u64> {
    let mut result = 0u64;
    let mut shift = 0u32;
    for _ in 0..10 {
        let b = *bytes
            .get(*pos)
            .context("unexpected EOF reading UYB3 varint")?;
        *pos += 1;
        if shift == 63 && b > 1 {
            bail!("UYB3 varint overflow");
        }
        result |= u64::from(b & 0x7F) << shift;
        if (b & 0x80) == 0 {
            return Ok(result);
        }
        shift += 7;
    }
    bail!("UYB3 varint exceeds 10 bytes");
}

#[inline]
fn read_uvarint_u32_at(bytes: &[u8], pos: &mut usize) -> Result<u32> {
    let v = read_uvarint_at(bytes, pos)?;
    u32::try_from(v).context("UYB3 u32 varint overflow")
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
            | "m_SelfAndInterCollisionIndices"
            | "m_VirtualParticleIndices"
    )
}

#[inline]
fn is_lower_hex_blob_min(s: &str, min_len: usize) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() < min_len || !bytes.len().is_multiple_of(2) {
        return false;
    }
    bytes.iter().all(|&b| LOWER_HEX_LUT[b as usize] != 0xFF)
}

#[inline]
fn is_lower_hex_blob(s: &str) -> bool {
    is_lower_hex_blob_min(s, COMPACT_HEX_MIN_LEN)
}

#[inline]
fn is_lower_hex_guid32(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() == 32 && bytes.iter().all(|&b| LOWER_HEX_LUT[b as usize] != 0xFF)
}

/// Parses a canonical decimal `i64` whose `i64::to_string()` is guaranteed identical to `s` in
/// both Rust and .NET (`CultureInfo.InvariantCulture`). Rejects `"-0"`, leading zeros (`"01"`),
/// leading `'+'`, and whitespace.
#[inline]
fn parse_canonical_i64(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.is_empty() || b.len() > 20 {
        return None;
    }
    if b.len() == 1 {
        let d = b[0].wrapping_sub(b'0');
        return (d <= 9).then_some(i64::from(d));
    }
    let start = if b[0] == b'-' { 1 } else { 0 };
    if start >= b.len() || b[start] < b'1' || b[start] > b'9' {
        return None;
    }
    if !b[start + 1..].iter().all(u8::is_ascii_digit) {
        return None;
    }
    s.parse::<i64>().ok()
}

/// Parses a canonical non-exponent `f32` whose shortest decimal representation matches `s`
/// identically in both Rust (`f32::to_string`) and .NET (`float.ToString(InvariantCulture)`).
/// Restricts magnitude to `[1e-4, 1e7)` so neither runtime emits scientific notation.
#[inline]
fn parse_canonical_f32(s: &str) -> Option<f32> {
    let b = s.as_bytes();
    if b.len() < 5 || b.len() > 16 || b[0] == b'+' {
        return None;
    }
    let mut has_dot = false;
    for (i, &c) in b.iter().enumerate() {
        match c {
            b'0'..=b'9' => {}
            b'.' => {
                if has_dot {
                    return None;
                }
                has_dot = true;
            }
            b'-' if i == 0 => {}
            _ => return None,
        }
    }
    if !has_dot {
        return None;
    }
    let v = s.parse::<f32>().ok()?;
    if !v.is_finite() {
        return None;
    }
    let abs = v.abs();
    if !(1e-4_f32..1e7_f32).contains(&abs) {
        return None;
    }
    if v.to_string() == s { Some(v) } else { None }
}

/// Computes the exact UYB3 inline byte length for a scalar `s` (when not interned or tag-5 hex).
#[inline]
fn inline_scalar_cost(s: &str) -> usize {
    if let Some(v) = parse_canonical_i64(s) {
        let varint_bytes = uvarint_len(zigzag_i64(v));
        if varint_bytes < s.len() {
            return 1 + varint_bytes;
        }
    }
    if s.len() >= 5 && parse_canonical_f32(s).is_some() {
        return 5;
    }
    if is_lower_hex_guid32(s) {
        return 17;
    }
    if s.len() <= TAG_SHORT_STR_MAX {
        1 + s.len()
    } else {
        1 + uvarint_len(s.len() as u64) + s.len()
    }
}

/// Recognizes the five ultra-common canonical Unity struct/ref maps for 1-byte UYB3 encoding.
#[inline]
fn canonical_map_tag(map: &Map) -> Option<u8> {
    match map.0.as_slice() {
        [(k0, Value::Scalar(v0))] if k0 == "fileID" && v0 == "0" => Some(TAG_NULL_REF),
        [(k0, Value::Scalar(v0)), (k1, Value::Scalar(v1))]
            if k0 == "x" && k1 == "y" && v0 == "0" && v1 == "0" =>
        {
            Some(TAG_VEC2_ZERO)
        }
        [
            (k0, Value::Scalar(v0)),
            (k1, Value::Scalar(v1)),
            (k2, Value::Scalar(v2)),
        ] if k0 == "x" && k1 == "y" && k2 == "z" => {
            if v0 == "0" && v1 == "0" && v2 == "0" {
                Some(TAG_VEC3_ZERO)
            } else if v0 == "1" && v1 == "1" && v2 == "1" {
                Some(TAG_VEC3_ONE)
            } else {
                None
            }
        }
        [
            (k0, Value::Scalar(v0)),
            (k1, Value::Scalar(v1)),
            (k2, Value::Scalar(v2)),
            (k3, Value::Scalar(v3)),
        ] if k0 == "x"
            && k1 == "y"
            && k2 == "z"
            && k3 == "w"
            && v0 == "0"
            && v1 == "0"
            && v2 == "0"
            && v3 == "1" =>
        {
            Some(TAG_QUAT_IDENTITY)
        }
        _ => None,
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

fn append_decoded_lower_hex(out: &mut Vec<u8>, s: &str) {
    let raw_len = s.len() / 2;
    let base = out.len();
    out.resize(base + raw_len, 0);
    let dst = &mut out[base..];
    for (dst_byte, pair) in dst.iter_mut().zip(s.as_bytes().chunks_exact(2)) {
        let hi = LOWER_HEX_LUT[pair[0] as usize];
        let lo = LOWER_HEX_LUT[pair[1] as usize];
        *dst_byte = (hi << 4) | lo;
    }
}

// =============================================================================
// Standalone Editor-Only Field Compaction (opt-in for standalone player builds)
// =============================================================================

#[inline]
fn is_null_object_ref(val: &Value) -> bool {
    let Some(map) = val.as_map() else {
        return false;
    };
    let file_id = map
        .get("fileID")
        .and_then(Value::as_i64)
        .unwrap_or(i64::MIN);
    if file_id != 0 {
        return false;
    }
    match map.get("guid").and_then(Value::as_str) {
        None | Some("") | Some("00000000000000000000000000000000") => true,
        Some(_) => false,
    }
}

const GAME_OBJECT_CLASS_ID: i32 = 1;
const TRANSFORM_CLASS_ID: i32 = 4;
const ANIMATOR_CONTROLLER_CLASS_ID: i32 = 91;
const MONO_BEHAVIOUR_CLASS_ID: i32 = 114;
const RECT_TRANSFORM_CLASS_ID: i32 = 224;
const PREFAB_INSTANCE_CLASS_ID: i32 = 1001;

#[inline]
fn is_animator_graph_node_class(class_id: i32) -> bool {
    matches!(class_id, 206 | 1101 | 1102 | 1107 | 1109)
}

fn collect_local_file_ids(val: &Value, self_guid: Option<&str>, out: &mut Vec<i64>) {
    match val {
        Value::Map(map) => {
            let is_local_guid = match map.get("guid").and_then(Value::as_str) {
                None | Some("") => true,
                Some(g) => self_guid.is_some_and(|sg| g.eq_ignore_ascii_case(sg)),
            };
            if let Some(fid) = map.get("fileID").and_then(Value::as_i64)
                && fid != 0
                && is_local_guid
            {
                out.push(fid);
            }
            for (_, v) in &map.0 {
                collect_local_file_ids(v, self_guid, out);
            }
        }
        Value::Seq(items) => {
            for item in items {
                collect_local_file_ids(item, self_guid, out);
            }
        }
        _ => {}
    }
}

/// Prunes unreachable Editor animator graph sub-documents (`BlendTree` 206,
/// `AnimatorStateTransition` 1101, `AnimatorState` 1102, `AnimatorStateMachine` 1107,
/// `AnimatorTransition` 1109, plus orphaned `StateMachineBehaviour` `MonoBehaviour` 114 docs
/// referenced only by pruned graph nodes) from source-form `.controller` document lists.
///
/// Unity's Animator editor often leaves detached/historical `BlendTree` and `AnimatorState`
/// sub-assets inside `.controller` YAML files after edits. Pruning them for standalone player
/// builds and dependency discovery prevents dead blend trees from inflating packed builds,
/// pulling in unreferenced model clips, or running unnecessary runtime loads.
///
/// Non-graph sub-assets (such as embedded `AnimationClip` 74, `AvatarMask` 319, or standalone
/// `ScriptableObject` 114 sub-assets not owned by pruned graph nodes) are always preserved.
pub fn prune_orphaned_controller_documents(docs: &mut Vec<Document>) {
    prune_orphaned_controller_documents_with_guid(docs, None);
}

/// Like [`prune_orphaned_controller_documents`], additionally treating PPtrs whose `guid`
/// matches `self_guid` (ASCII case-insensitive) as local references within the `.controller`.
pub fn prune_orphaned_controller_documents_with_guid(
    docs: &mut Vec<Document>,
    self_guid: Option<&str>,
) {
    let has_source_controller = docs.iter().any(|d| {
        !d.stripped
            && d.class_id == ANIMATOR_CONTROLLER_CLASS_ID
            && d.body.get("m_Controller").is_none()
    });
    if !has_source_controller || docs.len() <= 1 {
        return;
    }

    let mut id_to_idx: FxHashMap<i64, usize> =
        FxHashMap::with_capacity_and_hasher(docs.len(), Default::default());
    for (idx, doc) in docs.iter().enumerate() {
        if !doc.stripped {
            id_to_idx.entry(doc.file_id).or_insert(idx);
        }
    }

    let mut reachable = vec![false; docs.len()];
    let mut stack: Vec<usize> = Vec::with_capacity(docs.len());
    for (idx, doc) in docs.iter().enumerate() {
        if doc.stripped {
            continue;
        }
        if !is_animator_graph_node_class(doc.class_id) && doc.class_id != MONO_BEHAVIOUR_CLASS_ID {
            reachable[idx] = true;
            stack.push(idx);
        }
    }

    let mut refs_buf: Vec<i64> = Vec::new();
    while let Some(idx) = stack.pop() {
        refs_buf.clear();
        collect_local_file_ids(&docs[idx].body, self_guid, &mut refs_buf);
        for &fid in &refs_buf {
            if let Some(&target) = id_to_idx.get(&fid)
                && !reachable[target]
            {
                reachable[target] = true;
                stack.push(target);
            }
        }
    }

    // Track `MonoBehaviour` (114) documents referenced by unreachable animator graph nodes so we
    // prune orphaned `StateMachineBehaviour`s without touching unrelated standalone sub-assets.
    let mut owned_by_orphan_graph = vec![false; docs.len()];
    for (idx, doc) in docs.iter().enumerate() {
        if doc.stripped || reachable[idx] || !is_animator_graph_node_class(doc.class_id) {
            continue;
        }
        refs_buf.clear();
        collect_local_file_ids(&doc.body, self_guid, &mut refs_buf);
        for &fid in &refs_buf {
            if let Some(&target) = id_to_idx.get(&fid)
                && docs[target].class_id == MONO_BEHAVIOUR_CLASS_ID
            {
                owned_by_orphan_graph[target] = true;
            }
        }
    }

    let mut keep_idx = 0usize;
    docs.retain(|doc| {
        let i = keep_idx;
        keep_idx += 1;
        if doc.stripped || reachable[i] {
            return true;
        }
        if is_animator_graph_node_class(doc.class_id) {
            return false;
        }
        if doc.class_id == MONO_BEHAVIOUR_CLASS_ID && owned_by_orphan_graph[i] {
            return false;
        }
        true
    });
}

/// Strips provably unused editor-only metadata from already-flattened documents before encoding
/// standalone runtime `.udoc` payloads (called AFTER `OnValidate()` in Android/iOS/Desktop
/// builders).
///
/// Preserves every field read by the runtime:
/// - In source-form `.controller` assets (`class_id == 91`): prunes orphaned/unreachable Editor
///   animator graph sub-documents (`BlendTree`, `AnimatorState`, `AnimatorStateMachine`,
///   transitions, and their orphaned `StateMachineBehaviour`s).
/// - On `GameObject` (`class_id == 1`): drops Editor-only `m_Icon` gizmo references (matching
///   Unity player builds, where `GameObject.m_Icon` is never serialized or resolved at runtime).
/// - On `PrefabInstance` (`class_id == 1001`): keeps `m_SourcePrefab`,
///   `m_UnboundMissingPrefabName`, and `m_UnboundMissingPrefabRoot` (needed for scene creation
///   ordering and missing-prefab diagnostics), dropping already-applied `m_Modification` trees
///   and editor header fields.
/// - On all other objects: drops `m_PrefabAsset`, `m_EditorHideFlags`, and
///   `m_EditorClassIdentifier` (never read anywhere at runtime), plus default-zero
///   `m_ObjectHideFlags: 0`, `m_PrefabInstance: {fileID: 0}`, and
///   `m_CorrespondingSourceObject: {fileID: 0}` (preserving all non-zero values).
pub fn strip_standalone_editor_fields(docs: &mut Vec<Document>) {
    strip_standalone_editor_fields_with_guid(docs, None);
}

/// Like [`strip_standalone_editor_fields`], passing the asset's own GUID so `.controller`
/// pruning treats self-GUID PPtrs (`{fileID: X, guid: <self_guid>}`) as local references.
///
/// Preserves scene-only `PrefabInstance` creation-order and non-default
/// `m_CorrespondingSourceObject` links (`Loading.ObjectGraph.cs`). For non-scene standalone assets
/// (`.prefab`, `.asset`, `.controller`, etc.), prefer [`strip_standalone_asset_editor_fields`].
pub fn strip_standalone_editor_fields_with_guid(docs: &mut Vec<Document>, self_guid: Option<&str>) {
    strip_standalone_editor_fields_inner(docs, self_guid, true);
}

/// Like [`strip_standalone_editor_fields_with_guid`], tailored for non-scene standalone assets
/// (`.prefab`, `.asset`, `.mat`, `.controller`, `.anim`, etc.) where Unity runtime never queries
/// scene `PrefabInstance` creation ordering or `PrefabSourceObjects`:
/// - Drops all `m_PrefabInstance` and `m_CorrespondingSourceObject` fields.
/// - Drops non-missing `PrefabInstance` (`class_id == 1001` without `m_UnboundMissingPrefabName`)
///   documents.
/// - Drops Editor-only `Transform` / `RectTransform` fields (`m_LocalEulerAnglesHint`, and
///   default-zero `m_ConstrainProportionsScale: 0`).
pub fn strip_standalone_asset_editor_fields(docs: &mut Vec<Document>, self_guid: Option<&str>) {
    strip_standalone_editor_fields_inner(docs, self_guid, false);
}

fn strip_standalone_editor_fields_inner(
    docs: &mut Vec<Document>,
    self_guid: Option<&str>,
    is_scene: bool,
) {
    prune_orphaned_controller_documents_with_guid(docs, self_guid);
    if !is_scene {
        docs.retain(|doc| {
            doc.stripped
                || doc.class_id != PREFAB_INSTANCE_CLASS_ID
                || doc.body.get("m_UnboundMissingPrefabName").is_some()
        });
    }
    for doc in docs.iter_mut() {
        if doc.stripped {
            continue;
        }
        let doc_file_id = doc.file_id;
        let Some(map) = doc.body.as_map_mut() else {
            continue;
        };
        if doc.class_id == PREFAB_INSTANCE_CLASS_ID {
            map.0.retain(|(k, _)| {
                matches!(
                    k.as_str(),
                    "m_SourcePrefab" | "m_UnboundMissingPrefabName" | "m_UnboundMissingPrefabRoot"
                )
            });
            continue;
        }
        let is_game_object = doc.class_id == GAME_OBJECT_CLASS_ID;
        let is_transform =
            doc.class_id == TRANSFORM_CLASS_ID || doc.class_id == RECT_TRANSFORM_CLASS_ID;
        // On scenes, `Loading.ObjectGraph.cs` only reads `m_CorrespondingSourceObject` when
        // `m_PrefabInstance.fileID != 0` and `doc.file_id != ((source_id ^ prefab_id) & i64::MAX)`
        // (hash-collision disambiguation for `PrefabSourceObjects`).
        let drop_scene_source_obj = if is_scene {
            let prefab_id = map
                .get("m_PrefabInstance")
                .and_then(|v| v.get("fileID"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            if prefab_id == 0 {
                true
            } else {
                let source_id = map
                    .get("m_CorrespondingSourceObject")
                    .and_then(|v| v.get("fileID"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                source_id == 0 || doc_file_id == ((source_id ^ prefab_id) & i64::MAX)
            }
        } else {
            true
        };
        // Strip `base` and `replay` from `m_UnboundModificationLayers` (used only for Editor/build-time
        // prefab modification replay; already baked by `BuildDocumentValidator` before standalone packing).
        // Preserve `fields` timestamps if non-empty for `[FormerlySerializedAs]` precedence.
        let mut drop_empty_mod_layers = false;
        if let Some((_, Value::Map(mod_layers))) = map
            .0
            .iter_mut()
            .find(|(k, _)| k == crate::flatten::MODIFICATION_LAYERS)
        {
            mod_layers.0.retain(|(k, _)| k != "base" && k != "replay");
            drop_empty_mod_layers = mod_layers.0.is_empty();
        }
        map.0.retain(|(k, v)| match k.as_str() {
            "m_PrefabAsset" | "m_EditorHideFlags" | "m_EditorClassIdentifier" => false,
            "m_Icon" if is_game_object => false,
            "m_LocalEulerAnglesHint" if is_transform => false,
            "m_ConstrainProportionsScale" if is_transform => {
                !matches!(v, Value::Scalar(s) if s == "0")
            }
            "m_ObjectHideFlags" => !matches!(v, Value::Scalar(s) if s == "0"),
            "m_PrefabInstance" => is_scene && !is_null_object_ref(v),
            "m_CorrespondingSourceObject" => {
                is_scene && !drop_scene_source_obj && !is_null_object_ref(v)
            }
            k if drop_empty_mod_layers && k == crate::flatten::MODIFICATION_LAYERS => false,
            _ => true,
        });
    }
}

/// Renumbers unpinned large internal `fileID`s in a standalone non-scene document set
/// (`.prefab`, `.controller`, `.asset`, etc.) to compact sequential integers `1, 2, 3, ...` in
/// document order and remaps all local `ObjectRef` maps (`{fileID: X}` or
/// `{fileID: X, guid: <self_guid>, ...}`) within `docs`.
///
/// Any `fileID` in `pinned_file_ids`, already compact (`1..=16383`), `0`, or belonging to a
/// stripped document is preserved untouched. If `docs` contains duplicate non-stripped `fileID`s,
/// compaction is conservatively skipped.
pub fn compact_standalone_local_file_ids(
    docs: &mut [Document],
    self_guid: Option<&str>,
    pinned_file_ids: &BTreeSet<i64>,
) {
    if docs.len() <= 1 {
        return;
    }
    const ALREADY_COMPACT_MAX: i64 = 16_383;

    let mut seen_ids: FxHashSet<i64> =
        FxHashSet::with_capacity_and_hasher(docs.len(), Default::default());
    let mut occupied: FxHashSet<i64> =
        FxHashSet::with_capacity_and_hasher(docs.len() + pinned_file_ids.len(), Default::default());
    occupied.extend(pinned_file_ids.iter().copied());

    for doc in docs.iter() {
        if doc.stripped {
            occupied.insert(doc.file_id);
            continue;
        }
        if !seen_ids.insert(doc.file_id) {
            return;
        }
        if doc.file_id == 0
            || pinned_file_ids.contains(&doc.file_id)
            || (1..=ALREADY_COMPACT_MAX).contains(&doc.file_id)
        {
            occupied.insert(doc.file_id);
        }
    }

    let mut remap: FxHashMap<i64, i64> =
        FxHashMap::with_capacity_and_hasher(docs.len(), Default::default());
    let mut next_id: i64 = 1;
    for doc in docs.iter() {
        if doc.stripped
            || doc.file_id == 0
            || pinned_file_ids.contains(&doc.file_id)
            || (1..=ALREADY_COMPACT_MAX).contains(&doc.file_id)
        {
            continue;
        }
        while occupied.contains(&next_id) {
            next_id += 1;
        }
        occupied.insert(next_id);
        remap.insert(doc.file_id, next_id);
        next_id += 1;
    }
    if remap.is_empty() {
        return;
    }

    for doc in docs.iter_mut() {
        if !doc.stripped
            && let Some(&new_id) = remap.get(&doc.file_id)
        {
            doc.file_id = new_id;
        }
        remap_local_object_refs(&mut doc.body, self_guid, &remap);
    }
}

fn remap_local_object_refs(val: &mut Value, self_guid: Option<&str>, remap: &FxHashMap<i64, i64>) {
    match val {
        Value::Map(map) => {
            if (1..=3).contains(&map.0.len())
                && map
                    .0
                    .iter()
                    .all(|(k, _)| matches!(k.as_str(), "fileID" | "guid" | "type"))
            {
                let mut file_id_idx: Option<usize> = None;
                let mut is_local = true;
                for (i, (k, v)) in map.0.iter().enumerate() {
                    if k == "fileID" {
                        file_id_idx = Some(i);
                    } else if k == "guid" {
                        is_local = match v.as_str() {
                            None | Some("") | Some("00000000000000000000000000000000") => true,
                            Some(g) => self_guid.is_some_and(|sg| g.eq_ignore_ascii_case(sg)),
                        };
                    }
                }
                if is_local
                    && let Some(idx) = file_id_idx
                    && let Some(old_id) = map.0[idx].1.as_i64()
                    && let Some(&new_id) = remap.get(&old_id)
                {
                    map.0[idx].1 = Value::Scalar(new_id.to_string());
                    return;
                }
            }
            for (_, v) in &mut map.0 {
                remap_local_object_refs(v, self_guid, remap);
            }
        }
        Value::Seq(items) => {
            for item in items {
                remap_local_object_refs(item, self_guid, remap);
            }
        }
        _ => {}
    }
}

// =============================================================================
// UYB3 Encoder
// =============================================================================

struct StringEntry<'a> {
    s: &'a str,
    key_or_type_uses: u32,
    scalar_uses: u32,
    final_id: u32,
}

struct ShapeEntry {
    keys: Vec<u32>,
    uses: u32,
    final_id: u32,
}

struct V3Pass1<'a> {
    index: FxHashMap<&'a str, u32>,
    entries: Vec<StringEntry<'a>>,
    shape_index: FxHashMap<Vec<u32>, u32>,
    shapes: Vec<ShapeEntry>,
    /// Per-map decision in traversal order (`NOT_INTERNED` = canonical/empty, else raw shape idx).
    map_shapes: Vec<u32>,
    /// Per-hex-candidate decision in traversal order (`true` = tag 5 RawBytes).
    hex_decisions: Vec<bool>,
    /// Total raw byte payloads from `Value::Bytes` so the output buffer can be pre-sized.
    raw_bytes_total: usize,
}

impl<'a> V3Pass1<'a> {
    fn new(doc_count: usize) -> Self {
        let cap = doc_count.saturating_mul(4).clamp(32, 4096);
        Self {
            index: FxHashMap::with_capacity_and_hasher(cap, Default::default()),
            entries: Vec::with_capacity(cap),
            shape_index: FxHashMap::with_capacity_and_hasher(64, Default::default()),
            shapes: Vec::with_capacity(64),
            map_shapes: Vec::with_capacity(doc_count.saturating_mul(4)),
            hex_decisions: Vec::new(),
            raw_bytes_total: 0,
        }
    }

    #[inline]
    fn record(&mut self, s: &'a str, is_key_or_type: bool) -> u32 {
        if let Some(&idx) = self.index.get(s) {
            let entry = &mut self.entries[idx as usize];
            if is_key_or_type {
                entry.key_or_type_uses = entry.key_or_type_uses.saturating_add(1);
            } else {
                entry.scalar_uses = entry.scalar_uses.saturating_add(1);
            }
            return idx;
        }
        let idx = self.entries.len() as u32;
        self.index.insert(s, idx);
        self.entries.push(StringEntry {
            s,
            key_or_type_uses: u32::from(is_key_or_type),
            scalar_uses: u32::from(!is_key_or_type),
            final_id: NOT_INTERNED,
        });
        idx
    }

    fn scan_scalar(&mut self, s: &'a str, compact_hex_key: bool) {
        if compact_hex_key {
            if is_lower_hex_blob(s) {
                self.hex_decisions.push(true);
                return;
            }
            self.hex_decisions.push(false);
            if s.len() >= INLINE_PREFER_HEX_MIN_LEN {
                return;
            }
        } else if s.len() >= GENERIC_COMPACT_HEX_MIN_LEN {
            if is_lower_hex_blob_min(s, GENERIC_COMPACT_HEX_MIN_LEN) {
                self.hex_decisions.push(true);
                return;
            }
            self.hex_decisions.push(false);
        }
        self.record(s, false);
    }

    fn scan_value(&mut self, v: &'a Value) {
        match v {
            Value::Null => {}
            Value::Scalar(s) => self.scan_scalar(s, false),
            Value::Bytes(raw) => {
                self.raw_bytes_total = self.raw_bytes_total.saturating_add(raw.len() + 6);
            }
            Value::Seq(items) => {
                for item in items {
                    self.scan_value(item);
                }
            }
            Value::Map(map) => {
                if map.is_empty() || canonical_map_tag(map).is_some() {
                    return;
                }
                let mut key_ids = Vec::with_capacity(map.len());
                for (k, _) in map.iter() {
                    key_ids.push(self.record(k, true));
                }
                let shape_slot = if let Some(&existing) = self.shape_index.get(&key_ids) {
                    self.shapes[existing as usize].uses =
                        self.shapes[existing as usize].uses.saturating_add(1);
                    existing
                } else {
                    let id = self.shapes.len() as u32;
                    self.shape_index.insert(key_ids.clone(), id);
                    self.shapes.push(ShapeEntry {
                        keys: key_ids,
                        uses: 1,
                        final_id: NOT_INTERNED,
                    });
                    id
                };
                self.map_shapes.push(shape_slot);
                for (k, item) in map.iter() {
                    if let Value::Scalar(s) = item {
                        self.scan_scalar(s, is_compact_hex_key(k));
                    } else {
                        self.scan_value(item);
                    }
                }
            }
        }
    }
}

#[inline]
fn write_v3_inline_string(out: &mut Vec<u8>, s: &str) {
    if s.len() <= TAG_SHORT_STR_MAX {
        out.push(TAG_SHORT_STR_BASE + s.len() as u8);
        out.extend_from_slice(s.as_bytes());
    } else {
        out.push(TAG_INLINE_STRING);
        write_uvarint(out, s.len() as u64);
        out.extend_from_slice(s.as_bytes());
    }
}

#[inline]
fn write_v3_uninterned_scalar(out: &mut Vec<u8>, s: &str) {
    if let Some(v) = parse_canonical_i64(s) {
        let zz = zigzag_i64(v);
        if uvarint_len(zz) < s.len() {
            out.push(TAG_INT64);
            write_uvarint(out, zz);
            return;
        }
    }
    if s.len() >= 5
        && let Some(v) = parse_canonical_f32(s)
    {
        out.push(TAG_FLOAT32);
        out.extend_from_slice(&v.to_le_bytes());
        return;
    }
    if is_lower_hex_guid32(s) {
        out.push(TAG_GUID16);
        append_decoded_lower_hex(out, s);
        return;
    }
    write_v3_inline_string(out, s);
}

#[inline]
fn write_v3_raw_bytes_hex(out: &mut Vec<u8>, s: &str) {
    out.push(TAG_RAW_BYTES);
    write_uvarint(out, (s.len() / 2) as u64);
    append_decoded_lower_hex(out, s);
}

#[inline]
fn write_v3_scalar(
    out: &mut Vec<u8>,
    s: &str,
    compact_hex_key: bool,
    p1: &V3Pass1<'_>,
    hex_cursor: &mut usize,
) {
    if compact_hex_key {
        let is_hex = p1.hex_decisions[*hex_cursor];
        *hex_cursor += 1;
        if is_hex {
            write_v3_raw_bytes_hex(out, s);
            return;
        }
        if s.len() >= INLINE_PREFER_HEX_MIN_LEN {
            out.push(TAG_INLINE_STRING);
            write_uvarint(out, s.len() as u64);
            out.extend_from_slice(s.as_bytes());
            return;
        }
    } else if s.len() >= GENERIC_COMPACT_HEX_MIN_LEN {
        let is_hex = p1.hex_decisions[*hex_cursor];
        *hex_cursor += 1;
        if is_hex {
            write_v3_raw_bytes_hex(out, s);
            return;
        }
    }
    let id = p1.entries[p1.index[s] as usize].final_id;
    if id != NOT_INTERNED {
        if id < TAG_HOT_SCALAR_COUNT {
            out.push(TAG_HOT_SCALAR_BASE + id as u8);
        } else {
            out.push(TAG_INTERNED_SCALAR);
            write_uvarint(out, u64::from(id));
        }
    } else {
        write_v3_uninterned_scalar(out, s);
    }
}

fn write_v3_value(
    out: &mut Vec<u8>,
    v: &Value,
    p1: &V3Pass1<'_>,
    map_cursor: &mut usize,
    hex_cursor: &mut usize,
) {
    match v {
        Value::Null => out.push(TAG_NULL),
        Value::Scalar(s) => write_v3_scalar(out, s, false, p1, hex_cursor),
        Value::Bytes(raw) => {
            out.push(TAG_RAW_BYTES);
            write_uvarint(out, raw.len() as u64);
            out.extend_from_slice(raw);
        }
        Value::Seq(items) => {
            if items.len() <= TAG_INLINE_SEQ_MAX {
                out.push(TAG_INLINE_SEQ_BASE + items.len() as u8);
            } else {
                out.push(TAG_SEQ);
                write_uvarint(out, items.len() as u64);
            }
            for item in items {
                write_v3_value(out, item, p1, map_cursor, hex_cursor);
            }
        }
        Value::Map(map) => {
            if map.is_empty() {
                out.push(TAG_EMPTY_MAP);
                return;
            }
            if let Some(tag) = canonical_map_tag(map) {
                out.push(tag);
                return;
            }
            let raw_shape_idx = p1.map_shapes[*map_cursor];
            *map_cursor += 1;
            let shape_id = p1.shapes[raw_shape_idx as usize].final_id;
            if shape_id != NOT_INTERNED {
                if shape_id < TAG_HOT_SHAPE_COUNT {
                    out.push(TAG_HOT_SHAPE_BASE + shape_id as u8);
                } else {
                    out.push(TAG_SHAPED_MAP);
                    write_uvarint(out, u64::from(shape_id));
                }
                for (k, item) in map.iter() {
                    if let Value::Scalar(s) = item {
                        write_v3_scalar(out, s, is_compact_hex_key(k), p1, hex_cursor);
                    } else {
                        write_v3_value(out, item, p1, map_cursor, hex_cursor);
                    }
                }
            } else {
                out.push(TAG_UNSHAPED_MAP);
                write_uvarint(out, map.len() as u64);
                for (k, item) in map.iter() {
                    let key_idx = p1.entries[p1.index[k] as usize].final_id;
                    write_uvarint(out, u64::from(key_idx));
                    if let Value::Scalar(s) = item {
                        write_v3_scalar(out, s, is_compact_hex_key(k), p1, hex_cursor);
                    } else {
                        write_v3_value(out, item, p1, map_cursor, hex_cursor);
                    }
                }
            }
        }
    }
}

/// Encodes `docs` into the compact `UYB3` binary wire format (LEB128 varints, map shape table,
/// single-byte hot scalar/shape/short-string/canonical-struct tags, and lossless typed primitives).
pub fn encode_documents(docs: &[Document]) -> Vec<u8> {
    if docs.is_empty() {
        return empty_uyb2();
    }

    let mut p1 = V3Pass1::new(docs.len());
    for doc in docs {
        p1.record(&doc.type_name, true);
        p1.scan_value(&doc.body);
    }

    // Decide which strings enter the string table:
    // - All keys and type names always enter the string table.
    // - Scalar-only strings enter when repeated and smaller interned than inline.
    let mut string_order: Vec<u32> = Vec::with_capacity(p1.entries.len());
    for (idx, entry) in p1.entries.iter().enumerate() {
        if entry.key_or_type_uses > 0 {
            string_order.push(idx as u32);
        } else if entry.scalar_uses >= 2 {
            let uses = entry.scalar_uses as usize;
            let inline_cost = inline_scalar_cost(entry.s);
            let table_cost = uvarint_len(entry.s.len() as u64) + entry.s.len();
            let intern_est = table_cost + uses * if uses >= 4 { 1 } else { 2 };
            if intern_est < uses * inline_cost {
                string_order.push(idx as u32);
            }
        }
    }

    // Sort string table so the 64 hottest SCALAR values occupy single-byte HotScalar slots 0..63,
    // followed by less-frequent scalars, followed by key/type-only strings (referenced once per
    // shape in the shape table rather than per-map in the body).
    string_order.sort_unstable_by(|&a, &b| {
        let ea = &p1.entries[a as usize];
        let eb = &p1.entries[b as usize];
        let has_scalar_a = ea.scalar_uses > 0;
        let has_scalar_b = eb.scalar_uses > 0;
        has_scalar_b
            .cmp(&has_scalar_a)
            .then_with(|| eb.scalar_uses.cmp(&ea.scalar_uses))
            .then_with(|| eb.key_or_type_uses.cmp(&ea.key_or_type_uses))
            .then_with(|| a.cmp(&b))
    });
    for (new_id, &orig_idx) in string_order.iter().enumerate() {
        p1.entries[orig_idx as usize].final_id = new_id as u32;
    }

    // Assign shape IDs to every map key layout occurring >= 2 times, ordered by descending use
    // count so the top 128 shapes encode as a single byte (0x80..=0xFF).
    let mut shape_order: Vec<u32> = Vec::new();
    for (idx, shape) in p1.shapes.iter().enumerate() {
        if shape.uses >= 2 {
            shape_order.push(idx as u32);
        }
    }
    shape_order.sort_unstable_by(|&a, &b| {
        p1.shapes[b as usize]
            .uses
            .cmp(&p1.shapes[a as usize].uses)
            .then_with(|| a.cmp(&b))
    });
    for (new_id, &orig_idx) in shape_order.iter().enumerate() {
        p1.shapes[orig_idx as usize].final_id = new_id as u32;
    }

    let mut out = Vec::with_capacity(
        docs.len()
            .saturating_mul(64)
            .saturating_add(p1.raw_bytes_total)
            .max(256),
    );
    out.extend_from_slice(BINARY_MAGIC);
    write_uvarint(&mut out, string_order.len() as u64);
    for &orig_idx in &string_order {
        let s = p1.entries[orig_idx as usize].s;
        write_uvarint(&mut out, s.len() as u64);
        out.extend_from_slice(s.as_bytes());
    }
    write_uvarint(&mut out, shape_order.len() as u64);
    for &orig_idx in &shape_order {
        let shape = &p1.shapes[orig_idx as usize];
        write_uvarint(&mut out, shape.keys.len() as u64);
        for &raw_key_idx in &shape.keys {
            let final_key_idx = p1.entries[raw_key_idx as usize].final_id;
            write_uvarint(&mut out, u64::from(final_key_idx));
        }
    }

    write_uvarint(&mut out, docs.len() as u64);
    let mut prev_file_id = 0i64;
    let mut map_cursor = 0usize;
    let mut hex_cursor = 0usize;
    for doc in docs {
        let class_and_flags = (u64::from(zigzag_i32(doc.class_id)) << 1) | u64::from(doc.stripped);
        write_uvarint(&mut out, class_and_flags);
        let delta = doc.file_id.wrapping_sub(prev_file_id);
        prev_file_id = doc.file_id;
        write_uvarint(&mut out, zigzag_i64(delta));
        let type_idx = p1.entries[p1.index[doc.type_name.as_str()] as usize].final_id;
        write_uvarint(&mut out, u64::from(type_idx));
        write_v3_value(&mut out, &doc.body, &p1, &mut map_cursor, &mut hex_cursor);
    }
    debug_assert_eq!(map_cursor, p1.map_shapes.len());
    debug_assert_eq!(hex_cursor, p1.hex_decisions.len());
    out
}

// =============================================================================
// Legacy UYB2 Encoder (retained for backward-compat testing & ratio benchmarks)
// =============================================================================

struct V2Pass1<'a> {
    index: FxHashMap<&'a str, u32>,
    entries: Vec<StringEntry<'a>>,
    hex_decisions: Vec<bool>,
    body_bytes: usize,
}

impl<'a> V2Pass1<'a> {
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
            Value::Null => self.body_bytes += 1,
            Value::Scalar(s) => self.record(s, false),
            Value::Bytes(raw) => self.body_bytes += 5 + raw.len(),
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

/// Encodes `docs` into the legacy `UYB2` binary wire format (retained for backward-compatibility
/// tests and direct `UYB2` vs `UYB3` compaction benchmarks).
pub fn encode_documents_v2(docs: &[Document]) -> Vec<u8> {
    if docs.is_empty() {
        let mut out = Vec::with_capacity(12);
        out.extend_from_slice(BINARY_MAGIC_V2);
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        return out;
    }

    let mut p1 = V2Pass1::new(docs.len());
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
            body_bytes += 5 + entry.s.len();
        }
    }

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
    out.extend_from_slice(BINARY_MAGIC_V2);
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
        write_v2_value_indexed(&mut out, &doc.body, &p1, &mut hex_cursor);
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

fn write_v2_compact_hex_blob(out: &mut Vec<u8>, s: &str) {
    let raw_len = s.len() / 2;
    out.push(5);
    out.extend_from_slice(&(raw_len as u32).to_le_bytes());
    append_decoded_lower_hex(out, s);
}

#[inline]
fn write_v2_scalar_indexed(out: &mut Vec<u8>, s: &str, p1: &V2Pass1<'_>) {
    let id = p1.entries[p1.index[s] as usize].final_id;
    if id != NOT_INTERNED {
        out.push(1);
        out.extend_from_slice(&id.to_le_bytes());
    } else {
        out.push(4);
        string(out, s);
    }
}

fn write_v2_value_indexed(out: &mut Vec<u8>, v: &Value, p1: &V2Pass1<'_>, hex_cursor: &mut usize) {
    match v {
        Value::Null => out.push(0),
        Value::Scalar(s) => write_v2_scalar_indexed(out, s, p1),
        Value::Bytes(raw) => {
            out.push(5);
            out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
            out.extend_from_slice(raw);
        }
        Value::Seq(items) => {
            out.push(2);
            out.extend_from_slice(&(items.len() as u32).to_le_bytes());
            for item in items {
                write_v2_value_indexed(out, item, p1, hex_cursor);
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
                        write_v2_compact_hex_blob(out, s);
                    } else if s.len() >= INLINE_PREFER_HEX_MIN_LEN {
                        out.push(4);
                        string(out, s);
                    } else {
                        write_v2_scalar_indexed(out, s, p1);
                    }
                } else {
                    write_v2_value_indexed(out, item, p1, hex_cursor);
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
        Value::Bytes(raw) => {
            out.push(1);
            string(out, &encode_lower_hex(raw));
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

// =============================================================================
// Decoder (transparently supports both UYB3 and legacy UYB2)
// =============================================================================

/// Decodes a `UYB3` or legacy `UYB2` buffer produced by [`encode_documents`] back into
/// [`Document`]s.
pub fn decode_documents(bytes: &[u8]) -> Result<Vec<Document>> {
    if bytes.len() < 4 {
        bail!("truncated YBinary header ({} bytes)", bytes.len());
    }
    if &bytes[..4] == BINARY_MAGIC {
        return decode_documents_v3(bytes);
    }
    if &bytes[..4] == BINARY_MAGIC_V2 {
        return decode_documents_v2(bytes);
    }
    bail!("invalid YBinary magic");
}

fn decode_documents_v3(bytes: &[u8]) -> Result<Vec<Document>> {
    fn read_value<'a>(
        bytes: &'a [u8],
        pos: &mut usize,
        table: &[&'a str],
        shapes: &[Vec<&'a str>],
        depth: usize,
    ) -> Result<Value> {
        if depth > MAX_DEPTH {
            bail!("UYB3 value nesting exceeds maximum depth ({MAX_DEPTH})");
        }
        let tag = read_u8_at(bytes, pos)?;
        match tag {
            TAG_NULL => Ok(Value::Null),
            TAG_INTERNED_SCALAR => {
                let idx = read_uvarint_u32_at(bytes, pos)? as usize;
                let s = *table
                    .get(idx)
                    .with_context(|| format!("UYB3 string index {idx} out of range"))?;
                Ok(Value::Scalar(s.to_owned()))
            }
            TAG_SEQ => {
                let count = read_uvarint_u32_at(bytes, pos)? as usize;
                let remaining = bytes.len().saturating_sub(*pos);
                if count > remaining {
                    bail!("UYB3 sequence count {count} exceeds remaining bytes {remaining}");
                }
                let mut items = Vec::with_capacity(count);
                for _ in 0..count {
                    items.push(read_value(bytes, pos, table, shapes, depth + 1)?);
                }
                Ok(Value::Seq(items))
            }
            TAG_UNSHAPED_MAP => {
                let count = read_uvarint_u32_at(bytes, pos)? as usize;
                let remaining = bytes.len().saturating_sub(*pos);
                if count > remaining / 2 {
                    bail!("UYB3 map count {count} exceeds remaining bytes {remaining}");
                }
                let mut entries = Vec::with_capacity(count);
                for _ in 0..count {
                    let key_idx = read_uvarint_u32_at(bytes, pos)? as usize;
                    let key = *table
                        .get(key_idx)
                        .with_context(|| format!("UYB3 map key index {key_idx} out of range"))?;
                    let val = read_value(bytes, pos, table, shapes, depth + 1)?;
                    entries.push((key.to_owned(), val));
                }
                Ok(Value::Map(Map::from(entries)))
            }
            TAG_INLINE_STRING => {
                let len = read_uvarint_u32_at(bytes, pos)? as usize;
                let end = pos.checked_add(len).context("UYB3 offset overflow")?;
                let raw = bytes
                    .get(*pos..end)
                    .context("unexpected EOF in UYB3 inline string")?;
                *pos = end;
                let s = std::str::from_utf8(raw).context("invalid UTF-8 in UYB3 string")?;
                Ok(Value::Scalar(s.to_owned()))
            }
            TAG_RAW_BYTES => {
                let len = read_uvarint_u32_at(bytes, pos)? as usize;
                let end = pos.checked_add(len).context("UYB3 offset overflow")?;
                let raw = bytes
                    .get(*pos..end)
                    .context("unexpected EOF in UYB3 raw bytes")?;
                *pos = end;
                Ok(Value::Scalar(encode_lower_hex(raw)))
            }
            TAG_SHAPED_MAP => {
                let sid = read_uvarint_u32_at(bytes, pos)? as usize;
                let shape = shapes
                    .get(sid)
                    .with_context(|| format!("UYB3 shape index {sid} out of range"))?;
                let mut entries = Vec::with_capacity(shape.len());
                for &key in shape {
                    let val = read_value(bytes, pos, table, shapes, depth + 1)?;
                    entries.push((key.to_owned(), val));
                }
                Ok(Value::Map(Map::from(entries)))
            }
            TAG_INT64 => {
                let v = unzigzag_i64(read_uvarint_at(bytes, pos)?);
                Ok(Value::Scalar(v.to_string()))
            }
            TAG_FLOAT32 => {
                let end = pos.checked_add(4).context("UYB3 offset overflow")?;
                let raw = bytes
                    .get(*pos..end)
                    .context("unexpected EOF in UYB3 float32")?;
                *pos = end;
                let v = f32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
                Ok(Value::Scalar(v.to_string()))
            }
            TAG_GUID16 => {
                let end = pos.checked_add(16).context("UYB3 offset overflow")?;
                let raw = bytes
                    .get(*pos..end)
                    .context("unexpected EOF in UYB3 guid16")?;
                *pos = end;
                Ok(Value::Scalar(encode_lower_hex(raw)))
            }
            TAG_EMPTY_MAP => Ok(Value::Map(Map::default())),
            TAG_NULL_REF => Ok(Value::Map(Map::from(vec![(
                "fileID".to_owned(),
                Value::Scalar("0".to_owned()),
            )]))),
            TAG_VEC3_ZERO => Ok(Value::Map(Map::from(vec![
                ("x".to_owned(), Value::Scalar("0".to_owned())),
                ("y".to_owned(), Value::Scalar("0".to_owned())),
                ("z".to_owned(), Value::Scalar("0".to_owned())),
            ]))),
            TAG_VEC3_ONE => Ok(Value::Map(Map::from(vec![
                ("x".to_owned(), Value::Scalar("1".to_owned())),
                ("y".to_owned(), Value::Scalar("1".to_owned())),
                ("z".to_owned(), Value::Scalar("1".to_owned())),
            ]))),
            TAG_QUAT_IDENTITY => Ok(Value::Map(Map::from(vec![
                ("x".to_owned(), Value::Scalar("0".to_owned())),
                ("y".to_owned(), Value::Scalar("0".to_owned())),
                ("z".to_owned(), Value::Scalar("0".to_owned())),
                ("w".to_owned(), Value::Scalar("1".to_owned())),
            ]))),
            TAG_VEC2_ZERO => Ok(Value::Map(Map::from(vec![
                ("x".to_owned(), Value::Scalar("0".to_owned())),
                ("y".to_owned(), Value::Scalar("0".to_owned())),
            ]))),
            0x10..=0x17 => {
                let count = (tag - TAG_INLINE_SEQ_BASE) as usize;
                let mut items = Vec::with_capacity(count);
                for _ in 0..count {
                    items.push(read_value(bytes, pos, table, shapes, depth + 1)?);
                }
                Ok(Value::Seq(items))
            }
            0x20..=0x3F => {
                let len = (tag - TAG_SHORT_STR_BASE) as usize;
                let end = pos.checked_add(len).context("UYB3 offset overflow")?;
                let raw = bytes
                    .get(*pos..end)
                    .context("unexpected EOF in UYB3 short string")?;
                *pos = end;
                let s = std::str::from_utf8(raw).context("invalid UTF-8 in UYB3 string")?;
                Ok(Value::Scalar(s.to_owned()))
            }
            0x40..=0x7F => {
                let idx = (tag - TAG_HOT_SCALAR_BASE) as usize;
                let s = *table
                    .get(idx)
                    .with_context(|| format!("UYB3 hot scalar index {idx} out of range"))?;
                Ok(Value::Scalar(s.to_owned()))
            }
            0x80..=0xFF => {
                let sid = (tag - TAG_HOT_SHAPE_BASE) as usize;
                let shape = shapes
                    .get(sid)
                    .with_context(|| format!("UYB3 hot shape index {sid} out of range"))?;
                let mut entries = Vec::with_capacity(shape.len());
                for &key in shape {
                    let val = read_value(bytes, pos, table, shapes, depth + 1)?;
                    entries.push((key.to_owned(), val));
                }
                Ok(Value::Map(Map::from(entries)))
            }
            other => bail!("unknown UYB3 value tag 0x{other:02x}"),
        }
    }

    let mut pos = 4usize;
    let string_count = read_uvarint_u32_at(bytes, &mut pos)? as usize;
    let remaining = bytes.len().saturating_sub(pos);
    if string_count > remaining {
        bail!("UYB3 string count {string_count} exceeds remaining bytes");
    }
    let mut table = Vec::with_capacity(string_count);
    for _ in 0..string_count {
        let len = read_uvarint_u32_at(bytes, &mut pos)? as usize;
        let end = pos.checked_add(len).context("UYB3 offset overflow")?;
        let raw = bytes
            .get(pos..end)
            .context("unexpected EOF in UYB3 string table")?;
        pos = end;
        table.push(std::str::from_utf8(raw).context("invalid UTF-8 in UYB3 string table")?);
    }

    let shape_count = read_uvarint_u32_at(bytes, &mut pos)? as usize;
    let remaining = bytes.len().saturating_sub(pos);
    if shape_count > remaining {
        bail!("UYB3 shape count {shape_count} exceeds remaining bytes");
    }
    let mut shapes: Vec<Vec<&str>> = Vec::with_capacity(shape_count);
    for _ in 0..shape_count {
        let key_count = read_uvarint_u32_at(bytes, &mut pos)? as usize;
        let remaining = bytes.len().saturating_sub(pos);
        if key_count > remaining {
            bail!("UYB3 shape key count {key_count} exceeds remaining bytes");
        }
        let mut keys = Vec::with_capacity(key_count);
        for _ in 0..key_count {
            let key_idx = read_uvarint_u32_at(bytes, &mut pos)? as usize;
            let key = *table
                .get(key_idx)
                .with_context(|| format!("UYB3 shape key index {key_idx} out of range"))?;
            keys.push(key);
        }
        shapes.push(keys);
    }

    let doc_count = read_uvarint_u32_at(bytes, &mut pos)? as usize;
    let remaining = bytes.len().saturating_sub(pos);
    if doc_count > remaining / 4 {
        bail!("UYB3 document count {doc_count} exceeds remaining bytes");
    }
    let mut docs = Vec::with_capacity(doc_count);
    let mut prev_file_id = 0i64;
    for _ in 0..doc_count {
        let class_and_flags = read_uvarint_at(bytes, &mut pos)?;
        let stripped = (class_and_flags & 1) != 0;
        let class_u32 = u32::try_from(class_and_flags >> 1).context("UYB3 class_id overflow")?;
        let class_id = unzigzag_i32(class_u32);
        let delta = unzigzag_i64(read_uvarint_at(bytes, &mut pos)?);
        let file_id = prev_file_id.wrapping_add(delta);
        prev_file_id = file_id;
        let type_idx = read_uvarint_u32_at(bytes, &mut pos)? as usize;
        let type_name = (*table
            .get(type_idx)
            .with_context(|| format!("UYB3 type name index {type_idx} out of range"))?)
        .to_owned();
        let body = read_value(bytes, &mut pos, &table, &shapes, 0)?;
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

fn decode_documents_v2(bytes: &[u8]) -> Result<Vec<Document>> {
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

    let mut cur = Cursor { bytes, pos: 4 };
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

/// Formats a 16-byte GUID into its canonical 32-char lowercase hex string.
#[inline]
pub fn format_guid16_lower(bytes: &[u8; 16]) -> String {
    encode_lower_hex(bytes)
}

#[inline]
fn parse_hex_guid32(s: &str) -> Option<[u8; 16]> {
    let raw = s.as_bytes();
    if raw.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    let mut i = 0;
    while i < 16 {
        let hi = hex_nibble(raw[i * 2])?;
        let lo = hex_nibble(raw[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
        i += 1;
    }
    Some(out)
}

#[inline]
const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Extracts all unique 16-byte GUIDs referenced anywhere in a `UYB3` or `UYB2` binary document
/// buffer without allocating a [`Document`] or [`Value`] AST, preserving first-seen discovery order.
pub fn extract_uyb_guids(bytes: &[u8]) -> Result<Vec<[u8; 16]>> {
    if bytes.len() < 4 {
        bail!("truncated YBinary header ({} bytes)", bytes.len());
    }
    if &bytes[..4] == BINARY_MAGIC {
        return extract_uyb3_guids(bytes);
    }
    if &bytes[..4] == BINARY_MAGIC_V2 {
        return extract_uyb2_guids(bytes);
    }
    bail!("invalid YBinary magic");
}

fn extract_uyb3_guids(bytes: &[u8]) -> Result<Vec<[u8; 16]>> {
    #[inline]
    fn record(guid: [u8; 16], seen: &mut FxHashSet<[u8; 16]>, out: &mut Vec<[u8; 16]>) {
        if seen.insert(guid) {
            out.push(guid);
        }
    }

    fn walk_v3_value(
        bytes: &[u8],
        pos: &mut usize,
        table_guids: &[Option<[u8; 16]>],
        shapes: &[usize],
        seen: &mut FxHashSet<[u8; 16]>,
        out: &mut Vec<[u8; 16]>,
        depth: usize,
    ) -> Result<()> {
        if depth > MAX_DEPTH {
            bail!("UYB3 value nesting exceeds maximum depth ({MAX_DEPTH})");
        }
        let tag = read_u8_at(bytes, pos)?;
        match tag {
            TAG_NULL | TAG_EMPTY_MAP | TAG_NULL_REF | TAG_VEC3_ZERO | TAG_VEC3_ONE
            | TAG_QUAT_IDENTITY | TAG_VEC2_ZERO => Ok(()),
            0x40..=0x7F => {
                let idx = (tag - TAG_HOT_SCALAR_BASE) as usize;
                let g = *table_guids
                    .get(idx)
                    .with_context(|| format!("UYB3 hot scalar index {idx} out of range"))?;
                if let Some(guid) = g {
                    record(guid, seen, out);
                }
                Ok(())
            }
            TAG_INTERNED_SCALAR => {
                let idx = read_uvarint_u32_at(bytes, pos)? as usize;
                let g = *table_guids
                    .get(idx)
                    .with_context(|| format!("UYB3 string index {idx} out of range"))?;
                if let Some(guid) = g {
                    record(guid, seen, out);
                }
                Ok(())
            }
            TAG_INT64 => {
                let _ = read_uvarint_at(bytes, pos)?;
                Ok(())
            }
            TAG_FLOAT32 => {
                let end = pos.checked_add(4).context("UYB3 offset overflow")?;
                if end > bytes.len() {
                    bail!("unexpected EOF in UYB3 float32");
                }
                *pos = end;
                Ok(())
            }
            TAG_GUID16 => {
                let end = pos.checked_add(16).context("UYB3 offset overflow")?;
                let raw = bytes
                    .get(*pos..end)
                    .context("unexpected EOF in UYB3 guid16")?;
                *pos = end;
                let mut g = [0u8; 16];
                g.copy_from_slice(raw);
                record(g, seen, out);
                Ok(())
            }
            TAG_SEQ => {
                let count = read_uvarint_u32_at(bytes, pos)? as usize;
                let remaining = bytes.len().saturating_sub(*pos);
                if count > remaining {
                    bail!("UYB3 sequence count {count} exceeds remaining bytes {remaining}");
                }
                for _ in 0..count {
                    walk_v3_value(bytes, pos, table_guids, shapes, seen, out, depth + 1)?;
                }
                Ok(())
            }
            0x10..=0x17 => {
                let count = (tag - TAG_INLINE_SEQ_BASE) as usize;
                for _ in 0..count {
                    walk_v3_value(bytes, pos, table_guids, shapes, seen, out, depth + 1)?;
                }
                Ok(())
            }
            TAG_UNSHAPED_MAP => {
                let count = read_uvarint_u32_at(bytes, pos)? as usize;
                let remaining = bytes.len().saturating_sub(*pos);
                if count > remaining / 2 {
                    bail!("UYB3 map count {count} exceeds remaining bytes {remaining}");
                }
                for _ in 0..count {
                    let key_idx = read_uvarint_u32_at(bytes, pos)? as usize;
                    if key_idx >= table_guids.len() {
                        bail!("UYB3 map key index {key_idx} out of range");
                    }
                    walk_v3_value(bytes, pos, table_guids, shapes, seen, out, depth + 1)?;
                }
                Ok(())
            }
            TAG_INLINE_STRING => {
                let len = read_uvarint_u32_at(bytes, pos)? as usize;
                let end = pos.checked_add(len).context("UYB3 offset overflow")?;
                let raw = bytes
                    .get(*pos..end)
                    .context("unexpected EOF in UYB3 inline string")?;
                *pos = end;
                if len == 32
                    && let Ok(s) = std::str::from_utf8(raw)
                    && let Some(g) = parse_hex_guid32(s)
                {
                    record(g, seen, out);
                }
                Ok(())
            }
            TAG_RAW_BYTES => {
                let len = read_uvarint_u32_at(bytes, pos)? as usize;
                let end = pos.checked_add(len).context("UYB3 offset overflow")?;
                if end > bytes.len() {
                    bail!("unexpected EOF in UYB3 raw bytes");
                }
                *pos = end;
                Ok(())
            }
            0x20..=0x3F => {
                let len = (tag - TAG_SHORT_STR_BASE) as usize;
                let end = pos.checked_add(len).context("UYB3 offset overflow")?;
                if end > bytes.len() {
                    bail!("unexpected EOF in UYB3 short string");
                }
                *pos = end;
                Ok(())
            }
            TAG_SHAPED_MAP => {
                let sid = read_uvarint_u32_at(bytes, pos)? as usize;
                let field_count = *shapes
                    .get(sid)
                    .with_context(|| format!("UYB3 shape index {sid} out of range"))?;
                for _ in 0..field_count {
                    walk_v3_value(bytes, pos, table_guids, shapes, seen, out, depth + 1)?;
                }
                Ok(())
            }
            0x80..=0xFF => {
                let sid = (tag - TAG_HOT_SHAPE_BASE) as usize;
                let field_count = *shapes
                    .get(sid)
                    .with_context(|| format!("UYB3 hot shape index {sid} out of range"))?;
                for _ in 0..field_count {
                    walk_v3_value(bytes, pos, table_guids, shapes, seen, out, depth + 1)?;
                }
                Ok(())
            }
            other => bail!("unknown UYB3 value tag 0x{other:02x}"),
        }
    }

    let mut pos = 4usize;
    let string_count = read_uvarint_u32_at(bytes, &mut pos)? as usize;
    let remaining = bytes.len().saturating_sub(pos);
    if string_count > remaining {
        bail!("UYB3 string count {string_count} exceeds remaining bytes");
    }
    let mut table_guids: Vec<Option<[u8; 16]>> = Vec::with_capacity(string_count);
    for _ in 0..string_count {
        let len = read_uvarint_u32_at(bytes, &mut pos)? as usize;
        let end = pos.checked_add(len).context("UYB3 offset overflow")?;
        let raw = bytes
            .get(pos..end)
            .context("unexpected EOF in UYB3 string table")?;
        pos = end;
        let parsed = if len == 32 {
            std::str::from_utf8(raw).ok().and_then(parse_hex_guid32)
        } else {
            None
        };
        table_guids.push(parsed);
    }

    let shape_count = read_uvarint_u32_at(bytes, &mut pos)? as usize;
    let remaining = bytes.len().saturating_sub(pos);
    if shape_count > remaining {
        bail!("UYB3 shape count {shape_count} exceeds remaining bytes");
    }
    let mut shapes: Vec<usize> = Vec::with_capacity(shape_count);
    for _ in 0..shape_count {
        let key_count = read_uvarint_u32_at(bytes, &mut pos)? as usize;
        let remaining = bytes.len().saturating_sub(pos);
        if key_count > remaining {
            bail!("UYB3 shape key count {key_count} exceeds remaining bytes");
        }
        for _ in 0..key_count {
            let key_idx = read_uvarint_u32_at(bytes, &mut pos)? as usize;
            if key_idx >= table_guids.len() {
                bail!("UYB3 shape key index {key_idx} out of range");
            }
        }
        shapes.push(key_count);
    }

    let doc_count = read_uvarint_u32_at(bytes, &mut pos)? as usize;
    let remaining = bytes.len().saturating_sub(pos);
    if doc_count > remaining / 4 {
        bail!("UYB3 document count {doc_count} exceeds remaining bytes");
    }
    let mut seen: FxHashSet<[u8; 16]> = FxHashSet::default();
    let mut out: Vec<[u8; 16]> = Vec::new();
    for _ in 0..doc_count {
        let _class_and_flags = read_uvarint_at(bytes, &mut pos)?;
        let _delta = read_uvarint_at(bytes, &mut pos)?;
        let type_idx = read_uvarint_u32_at(bytes, &mut pos)? as usize;
        if type_idx >= table_guids.len() {
            bail!("UYB3 type name index {type_idx} out of range");
        }
        walk_v3_value(
            bytes,
            &mut pos,
            &table_guids,
            &shapes,
            &mut seen,
            &mut out,
            0,
        )?;
    }
    Ok(out)
}

fn extract_uyb2_guids(bytes: &[u8]) -> Result<Vec<[u8; 16]>> {
    #[inline]
    fn record(guid: [u8; 16], seen: &mut FxHashSet<[u8; 16]>, out: &mut Vec<[u8; 16]>) {
        if seen.insert(guid) {
            out.push(guid);
        }
    }

    fn walk_v2_value(
        bytes: &[u8],
        pos: &mut usize,
        table_guids: &[Option<[u8; 16]>],
        seen: &mut FxHashSet<[u8; 16]>,
        out: &mut Vec<[u8; 16]>,
        depth: usize,
    ) -> Result<()> {
        if depth > MAX_DEPTH {
            bail!("UYB2 value nesting exceeds maximum depth ({MAX_DEPTH})");
        }
        match read_u8_at(bytes, pos)? {
            0 => Ok(()),
            1 => {
                let idx = read_u32_at(bytes, pos)? as usize;
                let g = *table_guids
                    .get(idx)
                    .with_context(|| format!("UYB2 string index {idx} out of range"))?;
                if let Some(guid) = g {
                    record(guid, seen, out);
                }
                Ok(())
            }
            2 => {
                let count = read_u32_at(bytes, pos)? as usize;
                let remaining = bytes.len().saturating_sub(*pos);
                if count > remaining {
                    bail!("UYB2 sequence count {count} exceeds remaining bytes {remaining}");
                }
                for _ in 0..count {
                    walk_v2_value(bytes, pos, table_guids, seen, out, depth + 1)?;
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
                    let key_idx = read_u32_at(bytes, pos)? as usize;
                    if key_idx >= table_guids.len() {
                        bail!("UYB2 map key index {key_idx} out of range");
                    }
                    walk_v2_value(bytes, pos, table_guids, seen, out, depth + 1)?;
                }
                Ok(())
            }
            4 => {
                let len = read_u32_at(bytes, pos)? as usize;
                let end = pos.checked_add(len).context("UYB2 offset overflow")?;
                let raw = bytes
                    .get(*pos..end)
                    .context("unexpected EOF in UYB2 inline string")?;
                *pos = end;
                if len == 32
                    && let Ok(s) = std::str::from_utf8(raw)
                    && let Some(g) = parse_hex_guid32(s)
                {
                    record(g, seen, out);
                }
                Ok(())
            }
            5 => {
                let len = read_u32_at(bytes, pos)? as usize;
                let end = pos.checked_add(len).context("UYB2 offset overflow")?;
                if end > bytes.len() {
                    bail!("unexpected EOF in UYB2 raw bytes");
                }
                *pos = end;
                Ok(())
            }
            tag => bail!("unknown UYB2 value tag {tag}"),
        }
    }

    let mut pos = 4usize;
    let string_count = read_u32_at(bytes, &mut pos)? as usize;
    let remaining = bytes.len().saturating_sub(pos);
    if string_count > remaining / 4 {
        bail!("UYB2 string count {string_count} exceeds remaining bytes");
    }
    let mut table_guids: Vec<Option<[u8; 16]>> = Vec::with_capacity(string_count);
    for _ in 0..string_count {
        let len = read_u32_at(bytes, &mut pos)? as usize;
        let end = pos.checked_add(len).context("UYB2 offset overflow")?;
        let raw = bytes
            .get(pos..end)
            .context("unexpected EOF in UYB2 string table")?;
        pos = end;
        let parsed = if len == 32 {
            std::str::from_utf8(raw).ok().and_then(parse_hex_guid32)
        } else {
            None
        };
        table_guids.push(parsed);
    }
    let doc_count = read_u32_at(bytes, &mut pos)? as usize;
    let remaining = bytes.len().saturating_sub(pos);
    if doc_count > remaining / 17 {
        bail!("UYB2 document count {doc_count} exceeds remaining bytes");
    }
    let mut seen: FxHashSet<[u8; 16]> = FxHashSet::default();
    let mut out: Vec<[u8; 16]> = Vec::new();
    for _ in 0..doc_count {
        let _class_id = read_i32_at(bytes, &mut pos)?;
        let _file_id = read_i64_at(bytes, &mut pos)?;
        let _stripped = read_u8_at(bytes, &mut pos)?;
        let type_idx = read_u32_at(bytes, &mut pos)? as usize;
        if type_idx >= table_guids.len() {
            bail!("UYB2 type name index {type_idx} out of range");
        }
        walk_v2_value(bytes, &mut pos, &table_guids, &mut seen, &mut out, 0)?;
    }
    Ok(out)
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

/// Minimal valid `UYB3` payload representing zero documents.
pub fn empty_uyb2() -> Vec<u8> {
    let mut out = Vec::with_capacity(7);
    out.extend_from_slice(BINARY_MAGIC);
    out.push(0); // string_count = 0
    out.push(0); // shape_count = 0
    out.push(0); // doc_count = 0
    out
}

#[derive(Clone, Copy, Debug)]
struct UybDocSpan {
    class_id: i32,
    stripped: bool,
    type_idx: u32,
    body_start: usize,
    body_end: usize,
}

/// Byte-range index over a raw `UYB3` or legacy `UYB2` buffer enabling O(1) single-document
/// extraction without decoding unrelated documents or allocating UTF-8/UTF-16 strings for skipped
/// entries.
pub struct Uyb2DocIndex {
    is_v3: bool,
    bytes: Vec<u8>,
    strings: Vec<(u32, u32)>,
    shapes: Vec<Vec<u32>>,
    docs: FxHashMap<i64, UybDocSpan>,
}

impl Uyb2DocIndex {
    /// Scans `bytes` once to record string-table byte spans, optional shape table, and per-document
    /// byte ranges for both `UYB3` and legacy `UYB2` buffers.
    pub fn build(bytes: Vec<u8>) -> Result<Self> {
        if bytes.get(0..4) == Some(BINARY_MAGIC.as_slice()) {
            return Self::build_v3(bytes);
        }
        if bytes.get(0..4) == Some(BINARY_MAGIC_V2.as_slice()) {
            return Self::build_v2(bytes);
        }
        bail!("invalid YBinary magic");
    }

    fn build_v3(bytes: Vec<u8>) -> Result<Self> {
        let mut pos = 4usize;
        let string_count = read_uvarint_u32_at(&bytes, &mut pos)? as usize;
        let remaining = bytes.len().saturating_sub(pos);
        if string_count > remaining {
            bail!("UYB3 string count {string_count} exceeds remaining bytes");
        }
        let mut strings = Vec::with_capacity(string_count);
        for _ in 0..string_count {
            let len = read_uvarint_u32_at(&bytes, &mut pos)? as usize;
            let start = pos;
            let end = pos
                .checked_add(len)
                .context("UYB3 string offset overflow")?;
            if end > bytes.len() {
                bail!("unexpected EOF in UYB3 string table");
            }
            strings.push((start as u32, len as u32));
            pos = end;
        }
        let shape_count = read_uvarint_u32_at(&bytes, &mut pos)? as usize;
        let remaining = bytes.len().saturating_sub(pos);
        if shape_count > remaining {
            bail!("UYB3 shape count {shape_count} exceeds remaining bytes");
        }
        let mut shapes = Vec::with_capacity(shape_count);
        for _ in 0..shape_count {
            let key_count = read_uvarint_u32_at(&bytes, &mut pos)? as usize;
            let remaining = bytes.len().saturating_sub(pos);
            if key_count > remaining {
                bail!("UYB3 shape key count {key_count} exceeds remaining bytes");
            }
            let mut keys = Vec::with_capacity(key_count);
            for _ in 0..key_count {
                let key_idx = read_uvarint_u32_at(&bytes, &mut pos)?;
                if (key_idx as usize) >= strings.len() {
                    bail!("UYB3 shape key index {key_idx} out of range");
                }
                keys.push(key_idx);
            }
            shapes.push(keys);
        }
        let doc_count = read_uvarint_u32_at(&bytes, &mut pos)? as usize;
        let remaining = bytes.len().saturating_sub(pos);
        if doc_count > remaining / 4 {
            bail!("UYB3 document count {doc_count} exceeds remaining bytes");
        }
        let mut docs = FxHashMap::with_capacity_and_hasher(doc_count, Default::default());
        let mut prev_file_id = 0i64;
        for _ in 0..doc_count {
            let class_and_flags = read_uvarint_at(&bytes, &mut pos)?;
            let stripped = (class_and_flags & 1) != 0;
            let class_u32 =
                u32::try_from(class_and_flags >> 1).context("UYB3 class_id overflow")?;
            let class_id = unzigzag_i32(class_u32);
            let delta = unzigzag_i64(read_uvarint_at(&bytes, &mut pos)?);
            let file_id = prev_file_id.wrapping_add(delta);
            prev_file_id = file_id;
            let type_idx = read_uvarint_u32_at(&bytes, &mut pos)?;
            if (type_idx as usize) >= strings.len() {
                bail!("UYB3 type name index {type_idx} out of range");
            }
            let body_start = pos;
            skip_v3_value_at(&bytes, &mut pos, &shapes, 0, MAX_DEPTH)?;
            let body_end = pos;
            if !stripped {
                docs.entry(file_id).or_insert(UybDocSpan {
                    class_id,
                    stripped: false,
                    type_idx,
                    body_start,
                    body_end,
                });
            }
        }
        Ok(Self {
            is_v3: true,
            bytes,
            strings,
            shapes,
            docs,
        })
    }

    fn build_v2(bytes: Vec<u8>) -> Result<Self> {
        let mut pos = 4usize;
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
            skip_v2_value_at(&bytes, &mut pos, 0, MAX_DEPTH)?;
            let body_end = pos;
            if !stripped {
                docs.entry(file_id).or_insert(UybDocSpan {
                    class_id,
                    stripped: false,
                    type_idx,
                    body_start,
                    body_end,
                });
            }
        }
        Ok(Self {
            is_v3: false,
            bytes,
            strings,
            shapes: Vec::new(),
            docs,
        })
    }

    #[inline]
    pub fn byte_len(&self) -> usize {
        self.bytes.len()
    }

    /// Extracts a single non-stripped document matching `file_id` (and optional `allowed_classes`)
    /// into a self-contained 1-document payload (`UYB3` or `UYB2` matching the source buffer) with
    /// minimal remapped tables. Returns `Ok(None)` when `file_id` is absent, stripped, or outside
    /// `allowed_classes`.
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

        if self.is_v3 {
            self.extract_single_document_v3(file_id, span)
        } else {
            self.extract_single_document_v2(file_id, span)
        }
    }

    fn extract_single_document_v3(
        &self,
        file_id: i64,
        span: UybDocSpan,
    ) -> Result<Option<Vec<u8>>> {
        let mut str_remap: FxHashMap<u32, u32> =
            FxHashMap::with_capacity_and_hasher(32, Default::default());
        let mut used_strings: Vec<(u32, u32)> = Vec::with_capacity(32);
        let mut shape_remap: FxHashMap<u32, u32> =
            FxHashMap::with_capacity_and_hasher(16, Default::default());
        let mut used_shapes: Vec<Vec<u32>> = Vec::with_capacity(16);

        let mut intern_str = |old_idx: u32| -> Result<u32> {
            if let Some(&new_idx) = str_remap.get(&old_idx) {
                return Ok(new_idx);
            }
            let &(start, len) = self
                .strings
                .get(old_idx as usize)
                .with_context(|| format!("UYB3 string index {old_idx} out of range"))?;
            let new_idx = used_strings.len() as u32;
            used_strings.push((start, len));
            str_remap.insert(old_idx, new_idx);
            Ok(new_idx)
        };

        let mut body_out = Vec::with_capacity(span.body_end.saturating_sub(span.body_start) + 24);
        let class_and_flags = u64::from(zigzag_i32(span.class_id)) << 1;
        write_uvarint(&mut body_out, class_and_flags);
        write_uvarint(&mut body_out, zigzag_i64(file_id));
        let new_type_idx = intern_str(span.type_idx)?;
        write_uvarint(&mut body_out, u64::from(new_type_idx));

        let mut pos = span.body_start;
        remap_v3_value_at(
            &self.bytes,
            &mut pos,
            span.body_end,
            &self.shapes,
            &mut body_out,
            &mut intern_str,
            &mut shape_remap,
            &mut used_shapes,
            0,
            MAX_DEPTH,
        )?;

        let mut out = Vec::with_capacity(body_out.len() + used_strings.len() * 16 + 32);
        out.extend_from_slice(BINARY_MAGIC);
        write_uvarint(&mut out, used_strings.len() as u64);
        for (start, len) in used_strings {
            write_uvarint(&mut out, u64::from(len));
            let s = start as usize;
            out.extend_from_slice(&self.bytes[s..s + len as usize]);
        }
        write_uvarint(&mut out, used_shapes.len() as u64);
        for shape in used_shapes {
            write_uvarint(&mut out, shape.len() as u64);
            for k in shape {
                write_uvarint(&mut out, u64::from(k));
            }
        }
        write_uvarint(&mut out, 1);
        out.extend_from_slice(&body_out);
        Ok(Some(out))
    }

    fn extract_single_document_v2(
        &self,
        file_id: i64,
        span: UybDocSpan,
    ) -> Result<Option<Vec<u8>>> {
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
        remap_v2_value_at(
            &self.bytes,
            &mut pos,
            span.body_end,
            &mut body_out,
            &mut intern,
            0,
            MAX_DEPTH,
        )?;

        let mut out = Vec::with_capacity(12 + used_string_bytes + body_out.len());
        out.extend_from_slice(BINARY_MAGIC_V2);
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
/// model) avoid re-reading, re-decompressing, and re-scanning the underlying `YBinary` payload.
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
    let b = *bytes
        .get(*pos)
        .context("unexpected EOF in YBinary buffer")?;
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

fn skip_v3_value_at(
    bytes: &[u8],
    pos: &mut usize,
    shapes: &[Vec<u32>],
    depth: usize,
    max_depth: usize,
) -> Result<()> {
    if depth > max_depth {
        bail!("UYB3 value nesting exceeds maximum depth ({max_depth})");
    }
    let tag = read_u8_at(bytes, pos)?;
    match tag {
        TAG_NULL
        | TAG_EMPTY_MAP
        | TAG_NULL_REF
        | TAG_VEC3_ZERO
        | TAG_VEC3_ONE
        | TAG_QUAT_IDENTITY
        | TAG_VEC2_ZERO
        | 0x40..=0x7F => Ok(()),
        TAG_INTERNED_SCALAR => {
            let _ = read_uvarint_u32_at(bytes, pos)?;
            Ok(())
        }
        TAG_INT64 => {
            let _ = read_uvarint_at(bytes, pos)?;
            Ok(())
        }
        TAG_FLOAT32 => {
            let end = pos.checked_add(4).context("UYB3 offset overflow")?;
            if end > bytes.len() {
                bail!("unexpected EOF in UYB3 float32");
            }
            *pos = end;
            Ok(())
        }
        TAG_GUID16 => {
            let end = pos.checked_add(16).context("UYB3 offset overflow")?;
            if end > bytes.len() {
                bail!("unexpected EOF in UYB3 guid16");
            }
            *pos = end;
            Ok(())
        }
        TAG_SEQ => {
            let count = read_uvarint_u32_at(bytes, pos)? as usize;
            let remaining = bytes.len().saturating_sub(*pos);
            if count > remaining {
                bail!("UYB3 sequence count {count} exceeds remaining bytes {remaining}");
            }
            for _ in 0..count {
                skip_v3_value_at(bytes, pos, shapes, depth + 1, max_depth)?;
            }
            Ok(())
        }
        0x10..=0x17 => {
            let count = (tag - TAG_INLINE_SEQ_BASE) as usize;
            for _ in 0..count {
                skip_v3_value_at(bytes, pos, shapes, depth + 1, max_depth)?;
            }
            Ok(())
        }
        TAG_UNSHAPED_MAP => {
            let count = read_uvarint_u32_at(bytes, pos)? as usize;
            let remaining = bytes.len().saturating_sub(*pos);
            if count > remaining / 2 {
                bail!("UYB3 map count {count} exceeds remaining bytes {remaining}");
            }
            for _ in 0..count {
                let _ = read_uvarint_u32_at(bytes, pos)?;
                skip_v3_value_at(bytes, pos, shapes, depth + 1, max_depth)?;
            }
            Ok(())
        }
        TAG_INLINE_STRING | TAG_RAW_BYTES => {
            let len = read_uvarint_u32_at(bytes, pos)? as usize;
            let end = pos.checked_add(len).context("UYB3 offset overflow")?;
            if end > bytes.len() {
                bail!("unexpected EOF in UYB3 inline payload");
            }
            *pos = end;
            Ok(())
        }
        0x20..=0x3F => {
            let len = (tag - TAG_SHORT_STR_BASE) as usize;
            let end = pos.checked_add(len).context("UYB3 offset overflow")?;
            if end > bytes.len() {
                bail!("unexpected EOF in UYB3 short string");
            }
            *pos = end;
            Ok(())
        }
        TAG_SHAPED_MAP => {
            let sid = read_uvarint_u32_at(bytes, pos)? as usize;
            let shape = shapes
                .get(sid)
                .with_context(|| format!("UYB3 shape index {sid} out of range"))?;
            for _ in 0..shape.len() {
                skip_v3_value_at(bytes, pos, shapes, depth + 1, max_depth)?;
            }
            Ok(())
        }
        0x80..=0xFF => {
            let sid = (tag - TAG_HOT_SHAPE_BASE) as usize;
            let shape = shapes
                .get(sid)
                .with_context(|| format!("UYB3 hot shape index {sid} out of range"))?;
            for _ in 0..shape.len() {
                skip_v3_value_at(bytes, pos, shapes, depth + 1, max_depth)?;
            }
            Ok(())
        }
        other => bail!("unknown UYB3 value tag 0x{other:02x}"),
    }
}

#[allow(clippy::too_many_arguments)]
fn remap_v3_value_at<F>(
    bytes: &[u8],
    pos: &mut usize,
    limit: usize,
    src_shapes: &[Vec<u32>],
    out: &mut Vec<u8>,
    intern_str: &mut F,
    shape_remap: &mut FxHashMap<u32, u32>,
    used_shapes: &mut Vec<Vec<u32>>,
    depth: usize,
    max_depth: usize,
) -> Result<()>
where
    F: FnMut(u32) -> Result<u32>,
{
    if depth > max_depth {
        bail!("UYB3 value nesting exceeds maximum depth ({max_depth})");
    }
    if *pos >= limit {
        bail!("unexpected EOF in UYB3 document span");
    }
    let tag = read_u8_at(bytes, pos)?;
    match tag {
        TAG_NULL | TAG_EMPTY_MAP | TAG_NULL_REF | TAG_VEC3_ZERO | TAG_VEC3_ONE
        | TAG_QUAT_IDENTITY | TAG_VEC2_ZERO => {
            out.push(tag);
            Ok(())
        }
        TAG_INTERNED_SCALAR | 0x40..=0x7F => {
            let old_idx = if tag == TAG_INTERNED_SCALAR {
                read_uvarint_u32_at(bytes, pos)?
            } else {
                u32::from(tag - TAG_HOT_SCALAR_BASE)
            };
            let new_idx = intern_str(old_idx)?;
            if new_idx < TAG_HOT_SCALAR_COUNT {
                out.push(TAG_HOT_SCALAR_BASE + new_idx as u8);
            } else {
                out.push(TAG_INTERNED_SCALAR);
                write_uvarint(out, u64::from(new_idx));
            }
            Ok(())
        }
        TAG_INT64 => {
            let v = read_uvarint_at(bytes, pos)?;
            out.push(TAG_INT64);
            write_uvarint(out, v);
            Ok(())
        }
        TAG_FLOAT32 => {
            let end = pos.checked_add(4).context("UYB3 offset overflow")?;
            if end > limit {
                bail!("unexpected EOF in UYB3 float32");
            }
            out.push(TAG_FLOAT32);
            out.extend_from_slice(&bytes[*pos..end]);
            *pos = end;
            Ok(())
        }
        TAG_GUID16 => {
            let end = pos.checked_add(16).context("UYB3 offset overflow")?;
            if end > limit {
                bail!("unexpected EOF in UYB3 guid16");
            }
            out.push(TAG_GUID16);
            out.extend_from_slice(&bytes[*pos..end]);
            *pos = end;
            Ok(())
        }
        TAG_SEQ => {
            let count = read_uvarint_u32_at(bytes, pos)?;
            out.push(TAG_SEQ);
            write_uvarint(out, u64::from(count));
            for _ in 0..count {
                remap_v3_value_at(
                    bytes,
                    pos,
                    limit,
                    src_shapes,
                    out,
                    intern_str,
                    shape_remap,
                    used_shapes,
                    depth + 1,
                    max_depth,
                )?;
            }
            Ok(())
        }
        0x10..=0x17 => {
            let count = (tag - TAG_INLINE_SEQ_BASE) as usize;
            out.push(tag);
            for _ in 0..count {
                remap_v3_value_at(
                    bytes,
                    pos,
                    limit,
                    src_shapes,
                    out,
                    intern_str,
                    shape_remap,
                    used_shapes,
                    depth + 1,
                    max_depth,
                )?;
            }
            Ok(())
        }
        TAG_UNSHAPED_MAP => {
            let count = read_uvarint_u32_at(bytes, pos)?;
            out.push(TAG_UNSHAPED_MAP);
            write_uvarint(out, u64::from(count));
            for _ in 0..count {
                let old_k = read_uvarint_u32_at(bytes, pos)?;
                let new_k = intern_str(old_k)?;
                write_uvarint(out, u64::from(new_k));
                remap_v3_value_at(
                    bytes,
                    pos,
                    limit,
                    src_shapes,
                    out,
                    intern_str,
                    shape_remap,
                    used_shapes,
                    depth + 1,
                    max_depth,
                )?;
            }
            Ok(())
        }
        TAG_INLINE_STRING | TAG_RAW_BYTES => {
            let len = read_uvarint_u32_at(bytes, pos)? as usize;
            let end = pos.checked_add(len).context("UYB3 offset overflow")?;
            if end > limit {
                bail!("unexpected EOF in UYB3 inline payload");
            }
            out.push(tag);
            write_uvarint(out, len as u64);
            out.extend_from_slice(&bytes[*pos..end]);
            *pos = end;
            Ok(())
        }
        0x20..=0x3F => {
            let len = (tag - TAG_SHORT_STR_BASE) as usize;
            let end = pos.checked_add(len).context("UYB3 offset overflow")?;
            if end > limit {
                bail!("unexpected EOF in UYB3 short string");
            }
            out.push(tag);
            out.extend_from_slice(&bytes[*pos..end]);
            *pos = end;
            Ok(())
        }
        TAG_SHAPED_MAP | 0x80..=0xFF => {
            let old_sid = if tag == TAG_SHAPED_MAP {
                read_uvarint_u32_at(bytes, pos)?
            } else {
                u32::from(tag - TAG_HOT_SHAPE_BASE)
            };
            let shape_len = src_shapes
                .get(old_sid as usize)
                .with_context(|| format!("UYB3 shape index {old_sid} out of range"))?
                .len();
            let new_sid = if let Some(&mapped) = shape_remap.get(&old_sid) {
                mapped
            } else {
                let mut remapped_keys = Vec::with_capacity(shape_len);
                for &old_k in &src_shapes[old_sid as usize] {
                    remapped_keys.push(intern_str(old_k)?);
                }
                let id = used_shapes.len() as u32;
                used_shapes.push(remapped_keys);
                shape_remap.insert(old_sid, id);
                id
            };
            if new_sid < TAG_HOT_SHAPE_COUNT {
                out.push(TAG_HOT_SHAPE_BASE + new_sid as u8);
            } else {
                out.push(TAG_SHAPED_MAP);
                write_uvarint(out, u64::from(new_sid));
            }
            for _ in 0..shape_len {
                remap_v3_value_at(
                    bytes,
                    pos,
                    limit,
                    src_shapes,
                    out,
                    intern_str,
                    shape_remap,
                    used_shapes,
                    depth + 1,
                    max_depth,
                )?;
            }
            Ok(())
        }
        other => bail!("unknown UYB3 value tag 0x{other:02x}"),
    }
}

fn skip_v2_value_at(bytes: &[u8], pos: &mut usize, depth: usize, max_depth: usize) -> Result<()> {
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
                skip_v2_value_at(bytes, pos, depth + 1, max_depth)?;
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
                skip_v2_value_at(bytes, pos, depth + 1, max_depth)?;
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

fn remap_v2_value_at<F>(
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
                remap_v2_value_at(bytes, pos, limit, out, intern, depth + 1, max_depth)?;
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
                remap_v2_value_at(bytes, pos, limit, out, intern, depth + 1, max_depth)?;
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
        assert_eq!(&encoded[..4], BINARY_MAGIC);
        let decoded = decode_documents(&encoded).unwrap();
        assert_eq!(decoded, docs);

        // Legacy UYB2 payload must also decode identically.
        let encoded_v2 = encode_documents_v2(&docs);
        assert_eq!(&encoded_v2[..4], BINARY_MAGIC_V2);
        assert_eq!(decode_documents(&encoded_v2).unwrap(), docs);
    }

    #[test]
    fn compact_binary_hex_blobs_halve_payload_and_round_trip() {
        let hex_blob = "0123456789abcdef".repeat(32); // 512 hex chars -> 256 raw bytes
        let uppercase_hex = "0123456789ABCDEF".repeat(8); // uppercase under compact key must stay string
        let generic_hex = "deadbeefcafebabe".repeat(32); // 512 hex chars under user key -> tag 5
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
                ("m_UserSerializedBytes".into(), Value::Scalar(generic_hex)),
            ])),
        }];
        let encoded = encode_documents(&docs);
        assert!(
            encoded.len() < hex_blob.len() * 2 + 128,
            "expected compact binary encoding smaller than raw hex strings, got {}",
            encoded.len()
        );
        let decoded = decode_documents(&encoded).unwrap();
        assert_eq!(decoded, docs);
    }

    #[test]
    fn uyb3_typed_primitives_preserve_non_canonical_strings_and_edge_cases() {
        let docs = vec![
            Document {
                class_id: -1,
                file_id: i64::MIN,
                stripped: true,
                type_name: "CustomNegative".into(),
                body: Value::Map(Map::default()),
            },
            Document {
                class_id: 114,
                file_id: i64::MAX,
                stripped: false,
                type_name: "MonoBehaviour".into(),
                body: Value::Map(Map::from(vec![
                    ("zero".into(), Value::Scalar("0".into())),
                    ("neg_zero".into(), Value::Scalar("-0".into())),
                    ("neg_zero_f".into(), Value::Scalar("-0.0".into())),
                    ("plus_one".into(), Value::Scalar("+1".into())),
                    ("padded_int".into(), Value::Scalar("007".into())),
                    ("trailing_zero_f".into(), Value::Scalar("1.50".into())),
                    ("tiny_f".into(), Value::Scalar("0.00005".into())),
                    ("sci_f".into(), Value::Scalar("1e-5".into())),
                    ("exact_f".into(), Value::Scalar("0.34202015".into())),
                    ("neg_exact_f".into(), Value::Scalar("-0.70710677".into())),
                    ("big_i64".into(), Value::Scalar("919132149155446097".into())),
                    ("min_i64".into(), Value::Scalar(i64::MIN.to_string())),
                    ("max_i64".into(), Value::Scalar(i64::MAX.to_string())),
                    (
                        "u64_overflow".into(),
                        Value::Scalar("18446744073709551615".into()),
                    ),
                    (
                        "unique_guid".into(),
                        Value::Scalar("0123456789abcdef0123456789abcdef".into()),
                    ),
                    (
                        "upper_guid".into(),
                        Value::Scalar("0123456789ABCDEF0123456789ABCDEF".into()),
                    ),
                    ("empty_str".into(), Value::Scalar(String::new())),
                    ("utf8".into(), Value::Scalar("Уровень_🎮_日本語".into())),
                    (
                        "null_ref".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar("0".into()),
                        )])),
                    ),
                    (
                        "vec2_zero".into(),
                        Value::Map(Map::from(vec![
                            ("x".into(), Value::Scalar("0".into())),
                            ("y".into(), Value::Scalar("0".into())),
                        ])),
                    ),
                    (
                        "vec3_zero".into(),
                        Value::Map(Map::from(vec![
                            ("x".into(), Value::Scalar("0".into())),
                            ("y".into(), Value::Scalar("0".into())),
                            ("z".into(), Value::Scalar("0".into())),
                        ])),
                    ),
                    (
                        "vec3_one".into(),
                        Value::Map(Map::from(vec![
                            ("x".into(), Value::Scalar("1".into())),
                            ("y".into(), Value::Scalar("1".into())),
                            ("z".into(), Value::Scalar("1".into())),
                        ])),
                    ),
                    (
                        "quat_id".into(),
                        Value::Map(Map::from(vec![
                            ("x".into(), Value::Scalar("0".into())),
                            ("y".into(), Value::Scalar("0".into())),
                            ("z".into(), Value::Scalar("0".into())),
                            ("w".into(), Value::Scalar("1".into())),
                        ])),
                    ),
                    (
                        "long_seq".into(),
                        Value::Seq((0..12).map(|i| Value::Scalar(i.to_string())).collect()),
                    ),
                ])),
            },
        ];

        let encoded = encode_documents(&docs);
        let decoded = decode_documents(&encoded).unwrap();
        assert_eq!(decoded, docs);
    }

    #[test]
    fn uyb2_doc_index_extracts_single_standalone_document_from_both_v3_and_v2() {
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
                        "m_Pos".into(),
                        Value::Map(Map::from(vec![
                            ("x".into(), Value::Scalar("0".into())),
                            ("y".into(), Value::Scalar("0".into())),
                            ("z".into(), Value::Scalar("0".into())),
                        ])),
                    ),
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

        for encoded in [encode_documents(&docs), encode_documents_v2(&docs)] {
            let index = Uyb2DocIndex::build(encoded).unwrap();
            assert!(
                index
                    .extract_single_document(100000, Some(&STANDALONE_MODEL_SUBASSET_CLASSES))
                    .unwrap()
                    .is_none()
            );
            assert!(
                index
                    .extract_single_document(9000000, Some(&STANDALONE_MODEL_SUBASSET_CLASSES))
                    .unwrap()
                    .is_none()
            );
            assert!(
                index
                    .extract_single_document(7400000, Some(&STANDALONE_MODEL_SUBASSET_CLASSES))
                    .unwrap()
                    .is_none()
            );
            assert!(
                index
                    .extract_single_document(9999999, Some(&STANDALONE_MODEL_SUBASSET_CLASSES))
                    .unwrap()
                    .is_none()
            );
            let extracted = index
                .extract_single_document(4300000, Some(&STANDALONE_MODEL_SUBASSET_CLASSES))
                .unwrap()
                .expect("mesh document should extract");
            let decoded = decode_documents(&extracted).unwrap();
            assert_eq!(decoded, vec![docs[1].clone()]);
        }
    }

    #[test]
    fn strip_standalone_editor_fields_prunes_dead_metadata_and_keeps_runtime_fields() {
        let mut docs = vec![
            Document {
                class_id: 1001,
                file_id: 500,
                stripped: false,
                type_name: "PrefabInstance".into(),
                body: Value::Map(Map::from(vec![
                    ("m_ObjectHideFlags".into(), Value::Scalar("0".into())),
                    ("serializedVersion".into(), Value::Scalar("2".into())),
                    (
                        "m_Modification".into(),
                        Value::Map(Map::from(vec![(
                            "m_Modifications".into(),
                            Value::Seq(vec![Value::Scalar("huge override list".into())]),
                        )])),
                    ),
                    (
                        "m_SourcePrefab".into(),
                        Value::Map(Map::from(vec![
                            ("fileID".into(), Value::Scalar("100100000".into())),
                            (
                                "guid".into(),
                                Value::Scalar("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
                            ),
                            ("type".into(), Value::Scalar("3".into())),
                        ])),
                    ),
                    (
                        "m_UnboundMissingPrefabName".into(),
                        Value::Scalar("MissingFoo".into()),
                    ),
                ])),
            },
            Document {
                class_id: 114,
                file_id: 1001,
                stripped: false,
                type_name: "MonoBehaviour".into(),
                body: Value::Map(Map::from(vec![
                    ("m_ObjectHideFlags".into(), Value::Scalar("0".into())),
                    (
                        "m_CorrespondingSourceObject".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar("0".into()),
                        )])),
                    ),
                    (
                        "m_PrefabInstance".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar("0".into()),
                        )])),
                    ),
                    (
                        "m_PrefabAsset".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar("0".into()),
                        )])),
                    ),
                    ("m_EditorHideFlags".into(), Value::Scalar("0".into())),
                    (
                        "m_EditorClassIdentifier".into(),
                        Value::Scalar("MyAsm::MyType".into()),
                    ),
                    ("m_Enabled".into(), Value::Scalar("1".into())),
                ])),
            },
            Document {
                class_id: 4,
                file_id: 1002,
                stripped: false,
                type_name: "Transform".into(),
                body: Value::Map(Map::from(vec![
                    // Non-zero hideFlags, non-zero PrefabInstance & CorrespondingSourceObject MUST stay!
                    ("m_ObjectHideFlags".into(), Value::Scalar("1".into())),
                    (
                        "m_PrefabInstance".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar("500".into()),
                        )])),
                    ),
                    (
                        "m_CorrespondingSourceObject".into(),
                        Value::Map(Map::from(vec![
                            ("fileID".into(), Value::Scalar("400000".into())),
                            (
                                "guid".into(),
                                Value::Scalar("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
                            ),
                            ("type".into(), Value::Scalar("3".into())),
                        ])),
                    ),
                    (
                        "m_PrefabAsset".into(),
                        Value::Map(Map::from(vec![
                            ("fileID".into(), Value::Scalar("100100000".into())),
                            (
                                "guid".into(),
                                Value::Scalar("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
                            ),
                            ("type".into(), Value::Scalar("3".into())),
                        ])),
                    ),
                ])),
            },
        ];

        strip_standalone_editor_fields(&mut docs);

        // PrefabInstance dropped m_Modification but preserved m_SourcePrefab & missing-prefab fields.
        assert!(docs[0].body.get("m_Modification").is_none());
        assert!(docs[0].body.get("m_SourcePrefab").is_some());
        assert_eq!(
            docs[0]
                .body
                .get("m_UnboundMissingPrefabName")
                .and_then(Value::as_str),
            Some("MissingFoo")
        );

        // MonoBehaviour dropped zero/editor-only fields and kept runtime field.
        assert!(docs[1].body.get("m_ObjectHideFlags").is_none());
        assert!(docs[1].body.get("m_CorrespondingSourceObject").is_none());
        assert!(docs[1].body.get("m_PrefabInstance").is_none());
        assert!(docs[1].body.get("m_PrefabAsset").is_none());
        assert!(docs[1].body.get("m_EditorHideFlags").is_none());
        assert!(docs[1].body.get("m_EditorClassIdentifier").is_none());
        assert_eq!(
            docs[1].body.get("m_Enabled").and_then(Value::as_str),
            Some("1")
        );

        // Control: non-zero m_ObjectHideFlags, m_PrefabInstance, and m_CorrespondingSourceObject
        // are strictly preserved, while m_PrefabAsset is stripped.
        assert_eq!(
            docs[2]
                .body
                .get("m_ObjectHideFlags")
                .and_then(Value::as_str),
            Some("1")
        );
        assert_eq!(
            docs[2]
                .body
                .get("m_PrefabInstance")
                .and_then(|v| v.get("fileID"))
                .and_then(Value::as_i64),
            Some(500)
        );
        assert_eq!(
            docs[2]
                .body
                .get("m_CorrespondingSourceObject")
                .and_then(|v| v.get("fileID"))
                .and_then(Value::as_i64),
            Some(400000)
        );
        assert!(docs[2].body.get("m_PrefabAsset").is_none());
    }

    #[test]
    fn strip_standalone_editor_fields_drops_gameobject_icon_and_keeps_monobehaviour_icon() {
        let mut docs = vec![
            Document {
                class_id: 1,
                file_id: 100,
                stripped: false,
                type_name: "GameObject".into(),
                body: Value::Map(Map::from(vec![
                    ("m_Name".into(), Value::Scalar("Marker".into())),
                    (
                        "m_Icon".into(),
                        Value::Map(Map::from(vec![
                            ("fileID".into(), Value::Scalar("4422084297763085224".into())),
                            (
                                "guid".into(),
                                Value::Scalar("0000000000000000d000000000000000".into()),
                            ),
                            ("type".into(), Value::Scalar("0".into())),
                        ])),
                    ),
                ])),
            },
            Document {
                class_id: 114,
                file_id: 200,
                stripped: false,
                type_name: "MonoBehaviour".into(),
                body: Value::Map(Map::from(vec![
                    ("m_Enabled".into(), Value::Scalar("1".into())),
                    (
                        "m_Icon".into(),
                        Value::Map(Map::from(vec![
                            ("fileID".into(), Value::Scalar("2800000".into())),
                            (
                                "guid".into(),
                                Value::Scalar("11111111111111111111111111111111".into()),
                            ),
                            ("type".into(), Value::Scalar("3".into())),
                        ])),
                    ),
                ])),
            },
        ];

        strip_standalone_editor_fields(&mut docs);

        assert!(
            docs[0].body.get("m_Icon").is_none(),
            "GameObject.m_Icon is Editor-only and must be stripped for standalone builds"
        );
        assert_eq!(
            docs[1]
                .body
                .get("m_Icon")
                .and_then(|v| v.get("fileID"))
                .and_then(Value::as_i64),
            Some(2800000),
            "control: user MonoBehaviour.m_Icon serialized field must be preserved"
        );
    }

    #[test]
    fn prune_orphaned_controller_documents_removes_dead_graph_nodes_and_keeps_reachable_and_non_graph_subassets()
     {
        let local_ref = |fid: i64| {
            Value::Map(Map::from(vec![(
                "fileID".into(),
                Value::Scalar(fid.to_string()),
            )]))
        };
        let ext_ref = |fid: i64, guid: &str| {
            Value::Map(Map::from(vec![
                ("fileID".into(), Value::Scalar(fid.to_string())),
                ("guid".into(), Value::Scalar(guid.into())),
                ("type".into(), Value::Scalar("3".into())),
            ]))
        };

        let mut docs = vec![
            // Root AnimatorController (91)
            Document {
                class_id: 91,
                file_id: 9100000,
                stripped: false,
                type_name: "AnimatorController".into(),
                body: Value::Map(Map::from(vec![
                    ("m_Name".into(), Value::Scalar("Hero".into())),
                    (
                        "m_AnimatorLayers".into(),
                        Value::Seq(vec![
                            Value::Map(Map::from(vec![
                                ("m_Name".into(), Value::Scalar("Base Layer".into())),
                                ("m_StateMachine".into(), local_ref(100)),
                            ])),
                            Value::Map(Map::from(vec![
                                ("m_Name".into(), Value::Scalar("Synced Layer".into())),
                                ("m_SyncedLayerIndex".into(), Value::Scalar("0".into())),
                                (
                                    "m_Motions".into(),
                                    Value::Seq(vec![Value::Map(Map::from(vec![
                                        ("m_State".into(), local_ref(101)),
                                        ("m_Motion".into(), local_ref(202)),
                                    ]))]),
                                ),
                            ])),
                        ]),
                    ),
                ])),
            },
            // Reachable StateMachine (1107) -> State 101 + Transition 300 -> State 102
            Document {
                class_id: 1107,
                file_id: 100,
                stripped: false,
                type_name: "AnimatorStateMachine".into(),
                body: Value::Map(Map::from(vec![
                    ("m_DefaultState".into(), local_ref(101)),
                    (
                        "m_ChildStates".into(),
                        Value::Seq(vec![
                            Value::Map(Map::from(vec![("m_State".into(), local_ref(101))])),
                            Value::Map(Map::from(vec![("m_State".into(), local_ref(102))])),
                        ]),
                    ),
                ])),
            },
            // Reachable State (1102) -> outer BlendTree 200 + Transition 300 + SMB 400
            Document {
                class_id: 1102,
                file_id: 101,
                stripped: false,
                type_name: "AnimatorState".into(),
                body: Value::Map(Map::from(vec![
                    ("m_Motion".into(), local_ref(200)),
                    ("m_Transitions".into(), Value::Seq(vec![local_ref(300)])),
                    (
                        "m_StateMachineBehaviours".into(),
                        Value::Seq(vec![local_ref(400)]),
                    ),
                ])),
            },
            Document {
                class_id: 1102,
                file_id: 102,
                stripped: false,
                type_name: "AnimatorState".into(),
                body: Value::Map(Map::from(vec![(
                    "m_Name".into(),
                    Value::Scalar("Jump".into()),
                )])),
            },
            // Reachable outer BlendTree (206) -> nested BlendTree 201
            Document {
                class_id: 206,
                file_id: 200,
                stripped: false,
                type_name: "BlendTree".into(),
                body: Value::Map(Map::from(vec![(
                    "m_Childs".into(),
                    Value::Seq(vec![Value::Map(Map::from(vec![(
                        "m_Motion".into(),
                        local_ref(201),
                    )]))]),
                )])),
            },
            // Reachable nested BlendTree (206) -> external FBX clip
            Document {
                class_id: 206,
                file_id: 201,
                stripped: false,
                type_name: "BlendTree".into(),
                body: Value::Map(Map::from(vec![(
                    "m_Childs".into(),
                    Value::Seq(vec![Value::Map(Map::from(vec![(
                        "m_Motion".into(),
                        ext_ref(7400002, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
                    )]))]),
                )])),
            },
            // Reachable synced-layer BlendTree (206)
            Document {
                class_id: 206,
                file_id: 202,
                stripped: false,
                type_name: "BlendTree".into(),
                body: Value::Map(Map::from(vec![(
                    "m_Name".into(),
                    Value::Scalar("Synced".into()),
                )])),
            },
            // Reachable Transition (1101)
            Document {
                class_id: 1101,
                file_id: 300,
                stripped: false,
                type_name: "AnimatorStateTransition".into(),
                body: Value::Map(Map::from(vec![("m_DstState".into(), local_ref(102))])),
            },
            // Reachable StateMachineBehaviour (114)
            Document {
                class_id: 114,
                file_id: 400,
                stripped: false,
                type_name: "MonoBehaviour".into(),
                body: Value::Map(Map::from(vec![(
                    "m_Enabled".into(),
                    Value::Scalar("1".into()),
                )])),
            },
            // Non-graph sub-assets that must ALWAYS be preserved: AnimationClip (74), AvatarMask (319),
            // and an unowned ScriptableObject (114) sub-asset.
            Document {
                class_id: 74,
                file_id: 700,
                stripped: false,
                type_name: "AnimationClip".into(),
                body: Value::Map(Map::from(vec![(
                    "m_Name".into(),
                    Value::Scalar("Embedded".into()),
                )])),
            },
            Document {
                class_id: 319,
                file_id: 701,
                stripped: false,
                type_name: "AvatarMask".into(),
                body: Value::Map(Map::from(vec![(
                    "m_Name".into(),
                    Value::Scalar("UpperBody".into()),
                )])),
            },
            Document {
                class_id: 114,
                file_id: 702,
                stripped: false,
                type_name: "MonoBehaviour".into(),
                body: Value::Map(Map::from(vec![(
                    "m_Name".into(),
                    Value::Scalar("Metadata".into()),
                )])),
            },
            // Orphaned BlendTree (206) -> child orphaned BlendTree (206)
            Document {
                class_id: 206,
                file_id: 900,
                stripped: false,
                type_name: "BlendTree".into(),
                body: Value::Map(Map::from(vec![(
                    "m_Childs".into(),
                    Value::Seq(vec![Value::Map(Map::from(vec![(
                        "m_Motion".into(),
                        local_ref(901),
                    )]))]),
                )])),
            },
            Document {
                class_id: 206,
                file_id: 901,
                stripped: false,
                type_name: "BlendTree".into(),
                body: Value::Map(Map::from(vec![(
                    "m_Childs".into(),
                    Value::Seq(vec![Value::Map(Map::from(vec![(
                        "m_Motion".into(),
                        ext_ref(7400000, "deaddeaddeaddeaddeaddeaddeaddead"),
                    )]))]),
                )])),
            },
            // Orphaned State (1102) -> orphaned SMB (114) + orphaned Transition (1101)
            Document {
                class_id: 1102,
                file_id: 902,
                stripped: false,
                type_name: "AnimatorState".into(),
                body: Value::Map(Map::from(vec![
                    ("m_Transitions".into(), Value::Seq(vec![local_ref(904)])),
                    (
                        "m_StateMachineBehaviours".into(),
                        Value::Seq(vec![local_ref(903)]),
                    ),
                ])),
            },
            Document {
                class_id: 114,
                file_id: 903,
                stripped: false,
                type_name: "MonoBehaviour".into(),
                body: Value::Map(Map::from(vec![(
                    "m_Enabled".into(),
                    Value::Scalar("1".into()),
                )])),
            },
            Document {
                class_id: 1101,
                file_id: 904,
                stripped: false,
                type_name: "AnimatorStateTransition".into(),
                body: Value::Map(Map::from(vec![("m_DstState".into(), local_ref(101))])),
            },
        ];

        strip_standalone_editor_fields(&mut docs);

        let kept: Vec<i64> = docs.iter().map(|d| d.file_id).collect();
        assert_eq!(
            kept,
            vec![
                9100000, 100, 101, 102, 200, 201, 202, 300, 400, 700, 701, 702
            ],
            "orphaned animator graph nodes and their orphaned SMBs must be pruned while keeping reachable graph nodes and non-graph sub-assets"
        );

        // Idempotency control.
        strip_standalone_editor_fields(&mut docs);
        let kept_again: Vec<i64> = docs.iter().map(|d| d.file_id).collect();
        assert_eq!(kept_again, kept);
    }

    #[test]
    fn prune_orphaned_controller_documents_with_guid_preserves_self_guid_references() {
        let self_guid = "abcdef0123456789abcdef0123456789";
        let self_ref = |fid: i64| {
            Value::Map(Map::from(vec![
                ("fileID".into(), Value::Scalar(fid.to_string())),
                ("guid".into(), Value::Scalar(self_guid.to_ascii_uppercase())),
                ("type".into(), Value::Scalar("2".into())),
            ]))
        };
        let mut docs = vec![
            Document {
                class_id: 91,
                file_id: 9100000,
                stripped: false,
                type_name: "AnimatorController".into(),
                body: Value::Map(Map::from(vec![(
                    "m_AnimatorLayers".into(),
                    Value::Seq(vec![Value::Map(Map::from(vec![(
                        "m_StateMachine".into(),
                        self_ref(100),
                    )]))]),
                )])),
            },
            Document {
                class_id: 1107,
                file_id: 100,
                stripped: false,
                type_name: "AnimatorStateMachine".into(),
                body: Value::Map(Map::from(vec![("m_DefaultState".into(), self_ref(101))])),
            },
            Document {
                class_id: 1102,
                file_id: 101,
                stripped: false,
                type_name: "AnimatorState".into(),
                body: Value::Map(Map::from(vec![("m_Motion".into(), self_ref(200))])),
            },
            Document {
                class_id: 206,
                file_id: 200,
                stripped: false,
                type_name: "BlendTree".into(),
                body: Value::Map(Map::from(vec![(
                    "m_Name".into(),
                    Value::Scalar("SelfRefBT".into()),
                )])),
            },
            Document {
                class_id: 206,
                file_id: 999,
                stripped: false,
                type_name: "BlendTree".into(),
                body: Value::Map(Map::from(vec![(
                    "m_Name".into(),
                    Value::Scalar("OrphanBT".into()),
                )])),
            },
        ];

        strip_standalone_editor_fields_with_guid(&mut docs, Some(self_guid));
        let kept: Vec<i64> = docs.iter().map(|d| d.file_id).collect();
        assert_eq!(kept, vec![9100000, 100, 101, 200]);
    }

    #[test]
    fn uyb3_shrinks_realistic_scene_dramatically_vs_uyb2() {
        let mut docs = Vec::with_capacity(1200);
        for i in 0..400i64 {
            let go_id = 100_000 + i * 10;
            let tr_id = go_id + 1;
            let mr_id = go_id + 2;
            docs.push(Document {
                class_id: 1,
                file_id: go_id,
                stripped: false,
                type_name: "GameObject".into(),
                body: Value::Map(Map::from(vec![
                    ("m_ObjectHideFlags".into(), Value::Scalar("0".into())),
                    (
                        "m_CorrespondingSourceObject".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar("0".into()),
                        )])),
                    ),
                    (
                        "m_PrefabInstance".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar("0".into()),
                        )])),
                    ),
                    (
                        "m_PrefabAsset".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar("0".into()),
                        )])),
                    ),
                    ("serializedVersion".into(), Value::Scalar("6".into())),
                    (
                        "m_Component".into(),
                        Value::Seq(vec![
                            Value::Map(Map::from(vec![(
                                "component".into(),
                                Value::Map(Map::from(vec![(
                                    "fileID".into(),
                                    Value::Scalar(tr_id.to_string()),
                                )])),
                            )])),
                            Value::Map(Map::from(vec![(
                                "component".into(),
                                Value::Map(Map::from(vec![(
                                    "fileID".into(),
                                    Value::Scalar(mr_id.to_string()),
                                )])),
                            )])),
                        ]),
                    ),
                    ("m_Layer".into(), Value::Scalar("0".into())),
                    ("m_Name".into(), Value::Scalar(format!("Prop_{i:04}"))),
                    ("m_TagString".into(), Value::Scalar("Untagged".into())),
                    ("m_IsActive".into(), Value::Scalar("1".into())),
                ])),
            });
            docs.push(Document {
                class_id: 4,
                file_id: tr_id,
                stripped: false,
                type_name: "Transform".into(),
                body: Value::Map(Map::from(vec![
                    ("m_ObjectHideFlags".into(), Value::Scalar("0".into())),
                    (
                        "m_GameObject".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar(go_id.to_string()),
                        )])),
                    ),
                    (
                        "m_LocalRotation".into(),
                        Value::Map(Map::from(vec![
                            ("x".into(), Value::Scalar("0".into())),
                            ("y".into(), Value::Scalar("0".into())),
                            ("z".into(), Value::Scalar("0".into())),
                            ("w".into(), Value::Scalar("1".into())),
                        ])),
                    ),
                    (
                        "m_LocalPosition".into(),
                        Value::Map(Map::from(vec![
                            ("x".into(), Value::Scalar(format!("{:.4}", i as f32 * 1.25))),
                            ("y".into(), Value::Scalar("0".into())),
                            (
                                "z".into(),
                                Value::Scalar(format!("{:.4}", (i % 17) as f32 * 2.5)),
                            ),
                        ])),
                    ),
                    (
                        "m_LocalScale".into(),
                        Value::Map(Map::from(vec![
                            ("x".into(), Value::Scalar("1".into())),
                            ("y".into(), Value::Scalar("1".into())),
                            ("z".into(), Value::Scalar("1".into())),
                        ])),
                    ),
                    ("m_Children".into(), Value::Seq(Vec::new())),
                    (
                        "m_Father".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar("0".into()),
                        )])),
                    ),
                ])),
            });
            docs.push(Document {
                class_id: 23,
                file_id: mr_id,
                stripped: false,
                type_name: "MeshRenderer".into(),
                body: Value::Map(Map::from(vec![
                    ("m_ObjectHideFlags".into(), Value::Scalar("0".into())),
                    (
                        "m_GameObject".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar(go_id.to_string()),
                        )])),
                    ),
                    ("m_Enabled".into(), Value::Scalar("1".into())),
                    ("m_CastShadows".into(), Value::Scalar("1".into())),
                    ("m_ReceiveShadows".into(), Value::Scalar("1".into())),
                    ("m_DynamicOccludee".into(), Value::Scalar("1".into())),
                    ("m_StaticShadowCaster".into(), Value::Scalar("0".into())),
                    ("m_MotionVectors".into(), Value::Scalar("1".into())),
                    ("m_LightProbeUsage".into(), Value::Scalar("1".into())),
                    ("m_ReflectionProbeUsage".into(), Value::Scalar("1".into())),
                    (
                        "m_Materials".into(),
                        Value::Seq(vec![Value::Map(Map::from(vec![
                            ("fileID".into(), Value::Scalar("2100000".into())),
                            (
                                "guid".into(),
                                Value::Scalar("11112222333344445555666677778888".into()),
                            ),
                            ("type".into(), Value::Scalar("2".into())),
                        ]))]),
                    ),
                ])),
            });
        }

        let v2 = encode_documents_v2(&docs);
        let v3 = encode_documents(&docs);
        assert_eq!(decode_documents(&v3).unwrap(), docs);
        assert!(
            v3.len() * 100 < v2.len() * 35,
            "expected UYB3 ({}) to achieve >65% raw size reduction vs UYB2 ({})",
            v3.len(),
            v2.len()
        );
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
    fn large_scene_uyb3_roundtrip_and_index_extraction() {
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
        assert_eq!(decoded, docs);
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
    fn decode_documents_rejects_corrupt_and_truncated_uyb2_and_uyb3() {
        assert!(decode_documents(b"BAD!").is_err());
        assert!(decode_documents(b"UYB2").is_err());
        assert!(decode_documents(b"UYB3").is_err());
        // Huge string_count exceeding remaining bytes must error cleanly without OOM.
        let mut huge_strings = b"UYB2".to_vec();
        huge_strings.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_documents(&huge_strings).is_err());
        let mut huge_v3 = b"UYB3".to_vec();
        write_uvarint(&mut huge_v3, u64::from(u32::MAX));
        assert!(decode_documents(&huge_v3).is_err());
        // Huge doc_count exceeding remaining bytes must error cleanly without OOM.
        let mut huge_docs = b"UYB3".to_vec();
        huge_docs.push(0); // string_count = 0
        huge_docs.push(0); // shape_count = 0
        write_uvarint(&mut huge_docs, u64::from(u32::MAX));
        assert!(decode_documents(&huge_docs).is_err());
        // Unknown reserved UYB3 tag (0x1F) must error cleanly.
        let mut bad_tag = b"UYB3".to_vec();
        bad_tag.push(1); // string_count = 1
        bad_tag.push(1);
        bad_tag.push(b'T');
        bad_tag.push(0); // shape_count = 0
        bad_tag.push(1); // doc_count = 1
        bad_tag.push(2); // class_id=1, stripped=0
        bad_tag.push(2); // file_id=1
        bad_tag.push(0); // type_idx=0
        bad_tag.push(0x1F); // reserved tag
        assert!(decode_documents(&bad_tag).is_err());
    }

    #[test]
    fn uyb3_handles_empty_shared_key_scalar_hex_boundaries_and_utf8() {
        let empty_enc = encode_documents(&[]);
        assert_eq!(empty_enc, empty_uyb2());
        assert!(decode_documents(&empty_enc).unwrap().is_empty());

        let hex_62 = "ab".repeat(31);
        let hex_64 = "cd".repeat(32);
        let odd_long_hex = format!("{}a", "ef".repeat(520));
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
                ("_typelessdata".into(), Value::Scalar(hex_62)),
                ("m_FontData".into(), Value::Scalar(hex_64)),
                ("m_MeshData".into(), Value::Scalar(odd_long_hex)),
                ("m_Utf8Once".into(), Value::Scalar(utf8_once)),
                ("m_Utf8Rep1".into(), Value::Scalar(utf8_rep.clone())),
                ("m_Utf8Rep2".into(), Value::Scalar(utf8_rep)),
            ])),
        }];

        let encoded = encode_documents(&docs);
        assert_eq!(decode_documents(&encoded).unwrap(), docs);
    }

    #[test]
    fn extract_uyb_guids_reads_uyb3_and_uyb2_without_ast_and_deduplicates() {
        let g1 = "0123456789abcdef0123456789abcdef";
        let g2 = "fedcba9876543210fedcba9876543210";
        let g3_upper = "AABBCCDDEEFF00112233445566778899";
        let g3_lower = "aabbccddeeff00112233445566778899";
        let not_a_guid = "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"; // 32 non-hex chars
        let short_hex = "0123456789abcdef"; // 16 hex chars

        let docs = vec![
            Document {
                class_id: 21,
                file_id: 2100000,
                stripped: false,
                type_name: "Material".into(),
                body: Value::Map(Map::from(vec![
                    (
                        "m_Texture".into(),
                        Value::Map(Map::from(vec![
                            ("fileID".into(), Value::Scalar("2800000".into())),
                            ("guid".into(), Value::Scalar(g1.into())),
                            ("type".into(), Value::Scalar("3".into())),
                        ])),
                    ),
                    (
                        "m_Second".into(),
                        Value::Map(Map::from(vec![
                            ("fileID".into(), Value::Scalar("2800000".into())),
                            ("guid".into(), Value::Scalar(g2.into())),
                            ("type".into(), Value::Scalar("3".into())),
                        ])),
                    ),
                    ("m_Repeated1".into(), Value::Scalar(g1.into())),
                    ("m_Repeated2".into(), Value::Scalar(g1.into())),
                    ("m_UpperGuid".into(), Value::Scalar(g3_upper.into())),
                    ("m_NotGuid".into(), Value::Scalar(not_a_guid.into())),
                    ("m_ShortHex".into(), Value::Scalar(short_hex.into())),
                ])),
            },
            Document {
                class_id: 114,
                file_id: 11400000,
                stripped: false,
                type_name: "MonoBehaviour".into(),
                body: Value::Map(Map::from(vec![(
                    "m_Refs".into(),
                    Value::Seq(vec![
                        Value::Scalar(g2.into()),
                        Value::Scalar(g3_lower.into()),
                    ]),
                )])),
            },
        ];

        for encoded in [encode_documents(&docs), encode_documents_v2(&docs)] {
            let extracted: Vec<String> = extract_uyb_guids(&encoded)
                .unwrap()
                .iter()
                .map(format_guid16_lower)
                .collect();
            assert_eq!(extracted, vec![g1, g2, g3_lower]);
        }

        // Empty docs return empty list; corrupt/truncated payloads error cleanly.
        assert!(extract_uyb_guids(&empty_uyb2()).unwrap().is_empty());
        assert!(extract_uyb_guids(b"BAD!").is_err());
        assert!(extract_uyb_guids(b"UYB3").is_err());
        assert!(extract_uyb_guids(b"UYB2").is_err());
    }

    #[test]
    fn strip_standalone_scene_vs_asset_and_transform_editor_fields() {
        let prefab_id = 500i64;
        let source_id = 400_000i64;
        let derived_file_id = (source_id ^ prefab_id) & i64::MAX;

        let make_docs = || {
            vec![
                Document {
                    class_id: 1001,
                    file_id: prefab_id,
                    stripped: false,
                    type_name: "PrefabInstance".into(),
                    body: Value::Map(Map::from(vec![(
                        "m_SourcePrefab".into(),
                        Value::Map(Map::from(vec![
                            ("fileID".into(), Value::Scalar("100100000".into())),
                            (
                                "guid".into(),
                                Value::Scalar("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
                            ),
                            ("type".into(), Value::Scalar("3".into())),
                        ])),
                    )])),
                },
                Document {
                    class_id: 1001,
                    file_id: 501,
                    stripped: false,
                    type_name: "PrefabInstance".into(),
                    body: Value::Map(Map::from(vec![(
                        "m_UnboundMissingPrefabName".into(),
                        Value::Scalar("MissingAsset".into()),
                    )])),
                },
                // Derived fileID == (source_id ^ prefab_id) & i64::MAX -> redundant on scene!
                Document {
                    class_id: 4,
                    file_id: derived_file_id,
                    stripped: false,
                    type_name: "Transform".into(),
                    body: Value::Map(Map::from(vec![
                        (
                            "m_PrefabInstance".into(),
                            Value::Map(Map::from(vec![(
                                "fileID".into(),
                                Value::Scalar(prefab_id.to_string()),
                            )])),
                        ),
                        (
                            "m_CorrespondingSourceObject".into(),
                            Value::Map(Map::from(vec![(
                                "fileID".into(),
                                Value::Scalar(source_id.to_string()),
                            )])),
                        ),
                        (
                            "m_LocalEulerAnglesHint".into(),
                            Value::Map(Map::from(vec![
                                ("x".into(), Value::Scalar("15".into())),
                                ("y".into(), Value::Scalar("30".into())),
                                ("z".into(), Value::Scalar("45".into())),
                            ])),
                        ),
                        (
                            "m_ConstrainProportionsScale".into(),
                            Value::Scalar("0".into()),
                        ),
                    ])),
                },
                // Collided fileID != (source_id ^ prefab_id) & i64::MAX -> kept on scene, dropped on asset!
                Document {
                    class_id: 224,
                    file_id: derived_file_id + 1,
                    stripped: false,
                    type_name: "RectTransform".into(),
                    body: Value::Map(Map::from(vec![
                        (
                            "m_PrefabInstance".into(),
                            Value::Map(Map::from(vec![(
                                "fileID".into(),
                                Value::Scalar(prefab_id.to_string()),
                            )])),
                        ),
                        (
                            "m_CorrespondingSourceObject".into(),
                            Value::Map(Map::from(vec![(
                                "fileID".into(),
                                Value::Scalar(source_id.to_string()),
                            )])),
                        ),
                        (
                            "m_LocalEulerAnglesHint".into(),
                            Value::Map(Map::from(vec![
                                ("x".into(), Value::Scalar("0".into())),
                                ("y".into(), Value::Scalar("0".into())),
                                ("z".into(), Value::Scalar("0".into())),
                            ])),
                        ),
                        (
                            "m_ConstrainProportionsScale".into(),
                            Value::Scalar("1".into()),
                        ),
                    ])),
                },
            ]
        };

        // Scene mode: keeps PrefabInstance docs, keeps m_PrefabInstance, drops redundant
        // m_CorrespondingSourceObject while preserving collision-disambiguated one, drops
        // m_LocalEulerAnglesHint and zero m_ConstrainProportionsScale.
        let mut scene_docs = make_docs();
        strip_standalone_editor_fields(&mut scene_docs);
        assert_eq!(scene_docs.len(), 4);
        assert!(scene_docs[2].body.get("m_PrefabInstance").is_some());
        assert!(
            scene_docs[2]
                .body
                .get("m_CorrespondingSourceObject")
                .is_none(),
            "redundant scene m_CorrespondingSourceObject should be stripped"
        );
        assert!(scene_docs[2].body.get("m_LocalEulerAnglesHint").is_none());
        assert!(
            scene_docs[2]
                .body
                .get("m_ConstrainProportionsScale")
                .is_none()
        );
        assert!(
            scene_docs[3]
                .body
                .get("m_CorrespondingSourceObject")
                .is_some(),
            "collision-disambiguated scene m_CorrespondingSourceObject must be kept"
        );
        assert!(scene_docs[3].body.get("m_LocalEulerAnglesHint").is_none());
        assert_eq!(
            scene_docs[3]
                .body
                .get("m_ConstrainProportionsScale")
                .and_then(Value::as_str),
            Some("1")
        );

        // Asset mode: drops non-missing PrefabInstance doc, keeps missing-prefab doc, drops all
        // m_PrefabInstance and m_CorrespondingSourceObject links.
        let mut asset_docs = make_docs();
        strip_standalone_asset_editor_fields(&mut asset_docs, None);
        assert_eq!(asset_docs.len(), 3);
        assert_eq!(asset_docs[0].file_id, 501);
        assert!(asset_docs[1].body.get("m_PrefabInstance").is_none());
        assert!(
            asset_docs[1]
                .body
                .get("m_CorrespondingSourceObject")
                .is_none()
        );
        assert!(asset_docs[2].body.get("m_PrefabInstance").is_none());
        assert!(
            asset_docs[2]
                .body
                .get("m_CorrespondingSourceObject")
                .is_none()
        );
    }

    #[test]
    fn compact_standalone_local_file_ids_remaps_unpinned_and_preserves_pinned_and_external() {
        let self_guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let other_guid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let root_id = 7_111_111_111_111_111_111i64;
        let child_go_id = 7_222_222_222_222_222_222i64;
        let child_tr_id = -7_333_333_333_333_333_333i64;

        let mut docs = vec![
            Document {
                class_id: 1,
                file_id: root_id,
                stripped: false,
                type_name: "GameObject".into(),
                body: Value::Map(Map::from(vec![(
                    "m_Component".into(),
                    Value::Seq(vec![Value::Map(Map::from(vec![(
                        "component".into(),
                        Value::Map(Map::from(vec![(
                            "fileID".into(),
                            Value::Scalar(child_tr_id.to_string()),
                        )])),
                    )]))]),
                )])),
            },
            Document {
                class_id: 1,
                file_id: child_go_id,
                stripped: false,
                type_name: "GameObject".into(),
                body: Value::Map(Map::from(vec![
                    // Self-GUID ref to unpinned sibling -> remapped.
                    (
                        "m_SelfSibling".into(),
                        Value::Map(Map::from(vec![
                            ("fileID".into(), Value::Scalar(child_tr_id.to_string())),
                            ("guid".into(), Value::Scalar(self_guid.into())),
                            ("type".into(), Value::Scalar("3".into())),
                        ])),
                    ),
                    // External-GUID ref with matching numeric fileID -> MUST NOT be remapped.
                    (
                        "m_ExternalRef".into(),
                        Value::Map(Map::from(vec![
                            ("fileID".into(), Value::Scalar(child_tr_id.to_string())),
                            ("guid".into(), Value::Scalar(other_guid.into())),
                            ("type".into(), Value::Scalar("3".into())),
                        ])),
                    ),
                    // Non-ObjectRef struct with extra key -> MUST NOT be remapped.
                    (
                        "m_UserStruct".into(),
                        Value::Map(Map::from(vec![
                            ("fileID".into(), Value::Scalar(child_tr_id.to_string())),
                            ("extra".into(), Value::Scalar("keep".into())),
                        ])),
                    ),
                ])),
            },
            Document {
                class_id: 4,
                file_id: child_tr_id,
                stripped: false,
                type_name: "Transform".into(),
                body: Value::Map(Map::from(vec![(
                    "m_GameObject".into(),
                    Value::Map(Map::from(vec![(
                        "fileID".into(),
                        Value::Scalar(child_go_id.to_string()),
                    )])),
                )])),
            },
        ];

        let pinned = BTreeSet::from([root_id]);
        compact_standalone_local_file_ids(&mut docs, Some(self_guid), &pinned);

        assert_eq!(docs[0].file_id, root_id, "pinned root fileID must stay");
        assert_eq!(docs[1].file_id, 1);
        assert_eq!(docs[2].file_id, 2);

        // Local ref from root -> child_tr remapped to 2.
        assert_eq!(
            docs[0]
                .body
                .get("m_Component")
                .and_then(Value::as_seq)
                .unwrap()[0]
                .get("component")
                .and_then(|v| v.get("fileID"))
                .and_then(Value::as_i64),
            Some(2)
        );
        // Self-GUID ref remapped to 2; external GUID ref & user struct untouched.
        assert_eq!(
            docs[1]
                .body
                .get("m_SelfSibling")
                .and_then(|v| v.get("fileID"))
                .and_then(Value::as_i64),
            Some(2)
        );
        assert_eq!(
            docs[1]
                .body
                .get("m_ExternalRef")
                .and_then(|v| v.get("fileID"))
                .and_then(Value::as_i64),
            Some(child_tr_id)
        );
        assert_eq!(
            docs[1]
                .body
                .get("m_UserStruct")
                .and_then(|v| v.get("fileID"))
                .and_then(Value::as_i64),
            Some(child_tr_id)
        );
        // Local ref from child_tr -> child_go remapped to 1.
        assert_eq!(
            docs[2]
                .body
                .get("m_GameObject")
                .and_then(|v| v.get("fileID"))
                .and_then(Value::as_i64),
            Some(1)
        );

        // Round-trip through UYB3 encode/decode.
        let encoded = encode_documents(&docs);
        assert_eq!(decode_documents(&encoded).unwrap(), docs);
    }

    #[test]
    fn value_bytes_encodes_byte_identically_to_hex_blobs_in_uyb3_and_uyb2() {
        let large: Vec<u8> = (0..4096usize).map(|i| (i * 37 + 11) as u8).collect();
        let small: Vec<u8> = vec![0xde, 0xad, 0xbe, 0xef];
        let hex_doc = Document {
            class_id: 28,
            file_id: 100,
            stripped: false,
            type_name: "Texture2D".into(),
            body: Value::Map(Map::from(vec![
                ("m_Name".into(), Value::Scalar("Atlas".into())),
                (
                    "image data".into(),
                    Value::Scalar(unbound_yaml::to_lower_hex(&large)),
                ),
            ])),
        };
        let bytes_doc = Document {
            class_id: 28,
            file_id: 100,
            stripped: false,
            type_name: "Texture2D".into(),
            body: Value::Map(Map::from(vec![
                ("m_Name".into(), Value::Scalar("Atlas".into())),
                ("image data".into(), Value::Bytes(large.clone())),
            ])),
        };

        // Wire output for large binary blobs is byte-identical between Value::Bytes and hex Scalar.
        let v3_hex = encode_documents(std::slice::from_ref(&hex_doc));
        let v3_bytes = encode_documents(std::slice::from_ref(&bytes_doc));
        assert_eq!(v3_bytes, v3_hex, "UYB3 output must be byte-identical");
        assert_eq!(decode_documents(&v3_bytes).unwrap(), vec![hex_doc.clone()]);

        let v2_hex = encode_documents_v2(std::slice::from_ref(&hex_doc));
        let v2_bytes = encode_documents_v2(std::slice::from_ref(&bytes_doc));
        assert_eq!(v2_bytes, v2_hex, "UYB2 output must be byte-identical");
        assert_eq!(decode_documents(&v2_bytes).unwrap(), vec![hex_doc]);

        // Edge cases: empty and short (< 32B) Value::Bytes round-trip cleanly in UYB3 and UYB2.
        let edge_doc = Document {
            class_id: 43,
            file_id: 200,
            stripped: false,
            type_name: "Mesh".into(),
            body: Value::Map(Map::from(vec![
                ("empty".into(), Value::Bytes(Vec::new())),
                ("short".into(), Value::Bytes(small.clone())),
            ])),
        };
        let expected_edge = Document {
            class_id: 43,
            file_id: 200,
            stripped: false,
            type_name: "Mesh".into(),
            body: Value::Map(Map::from(vec![
                ("empty".into(), Value::Scalar(String::new())),
                ("short".into(), Value::Scalar("deadbeef".into())),
            ])),
        };
        assert_eq!(
            decode_documents(&encode_documents(std::slice::from_ref(&edge_doc))).unwrap(),
            vec![expected_edge.clone()]
        );
        assert_eq!(
            decode_documents(&encode_documents_v2(std::slice::from_ref(&edge_doc))).unwrap(),
            vec![expected_edge]
        );
        assert_eq!(
            encode_value(&Value::Bytes(small)),
            encode_value(&Value::Scalar("deadbeef".into()))
        );
    }

    #[test]
    fn managed_reference_v1_scriptable_object_round_trips_through_strip_compact_and_uyb3() {
        let yaml = r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!114 &11400000
MonoBehaviour:
  m_ObjectHideFlags: 0
  m_CorrespondingSourceObject: {fileID: 0}
  m_PrefabInstance: {fileID: 0}
  m_PrefabAsset: {fileID: 0}
  m_GameObject: {fileID: 0}
  m_Enabled: 1
  m_EditorHideFlags: 0
  m_Script: {fileID: 11500000, guid: a07b5cd0b1b829245bc8c4b6978793e8, type: 3}
  m_Name: TestSettings
  m_EditorClassIdentifier: 
  m_StartupSelectors:
  - id: 0
  - id: 1
  m_StringDatabase:
    id: 5
  references:
    version: 1
    00000000:
      type: {class: FirstSelector, ns: Test.Settings, asm: Test.Asm}
      data:
        m_Arg: -lang=
    00000001:
      type: {class: SecondSelector, ns: Test.Settings, asm: Test.Asm}
    00000005:
      type: {class: StringDb, ns: Test.Settings, asm: Test.Asm}
      data:
        m_DefaultTableReference:
          m_TableCollectionName: UI
        m_UseFallback: 1
        m_Nested:
          id: 10
    0000000A:
      type: {class: NestedConfig, ns: Test.Settings, asm: Test.Asm}
      data:
        m_Code: en
"#;
        let mut docs = unbound_yaml::parse_documents(yaml).expect("parse v1 managed-ref yaml");
        assert_eq!(docs.len(), 1);
        let asset_guid = "1234567890abcdef1234567890abcdef";
        strip_standalone_asset_editor_fields(&mut docs, Some(asset_guid));
        let mut pinned = BTreeSet::new();
        pinned.insert(11400000);
        compact_standalone_local_file_ids(&mut docs, Some(asset_guid), &pinned);

        let encoded = encode_documents(&docs);
        let decoded = decode_documents(&encoded).expect("decode UYB3");
        assert_eq!(decoded, docs);

        let body = &decoded[0].body;
        assert_eq!(
            body.get("m_StringDatabase")
                .and_then(|v| v.get("id"))
                .and_then(Value::as_i64),
            Some(5)
        );
        let refs = body
            .get("references")
            .expect("references table must survive");
        assert_eq!(refs.get("version").and_then(Value::as_i64), Some(1));
        let entry5 = refs
            .get("00000005")
            .expect("hex-keyed v1 entry 00000005 must survive");
        assert_eq!(
            entry5
                .get("data")
                .and_then(|v| v.get("m_DefaultTableReference"))
                .and_then(|v| v.get("m_TableCollectionName"))
                .and_then(Value::as_str),
            Some("UI")
        );
        assert_eq!(
            entry5
                .get("data")
                .and_then(|v| v.get("m_Nested"))
                .and_then(|v| v.get("id"))
                .and_then(Value::as_i64),
            Some(10)
        );
        let entry_a = refs
            .get("0000000A")
            .expect("uppercase hex v1 entry 0000000A must survive");
        assert_eq!(
            entry_a
                .get("data")
                .and_then(|v| v.get("m_Code"))
                .and_then(Value::as_str),
            Some("en")
        );
    }
}
