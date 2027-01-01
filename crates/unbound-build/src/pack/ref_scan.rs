//! Fast, conservative YAML external `(guid, fileID)` reference scanner shared by build-time
//! optimizations:
//! - Standalone `.udoc` local `fileID` compaction (pins every externally referenced `fileID`).
//! - Animation/avatar-only `.umesh` model mesh stripping (proves when a model is referenced
//!   exclusively by `AnimationClip` / `Avatar` sub-asset `fileID`s).

use rayon::prelude::*;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use unbound_yaml::{Guid, Value};

/// Observed external `fileID` usage for a target asset GUID across scanned YAML files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GuidFileIdUsage {
    /// Every observed reference to this GUID carried a concrete non-zero `fileID` in this set.
    Tracked(BTreeSet<i64>),
    /// At least one reference carried `fileID: 0`, lacked a parseable `fileID`, or came from a
    /// dynamic/untracked context. Callers must conservatively treat all sub-assets/IDs as pinned.
    Unbounded,
}

impl GuidFileIdUsage {
    pub(crate) fn merge_id(&mut self, file_id: i64) {
        if file_id == 0 {
            *self = Self::Unbounded;
            return;
        }
        if let Self::Tracked(set) = self {
            set.insert(file_id);
        }
    }

    pub(crate) fn merge_from(&mut self, other: Self) {
        match (&mut *self, other) {
            (Self::Unbounded, _) => {}
            (_, Self::Unbounded) => *self = Self::Unbounded,
            (Self::Tracked(dst), Self::Tracked(src)) => dst.extend(src),
        }
    }
}

/// Scans `files` in parallel for external `{fileID, guid}` references targeting any GUID in
/// `targets`.
///
/// Each entry in `files` pairs a path with an optional `self_guid` (references to `self_guid` are
/// ignored as self-references, and unindented top-level `guid:` lines in `.meta` headers are
/// ignored).
///
/// When `skip_prefab_bookkeeping` is `true`, references on `m_CorrespondingSourceObject:`,
/// `m_PrefabAsset:`, and `target:` (inside `PrefabInstance.m_Modification.m_Modifications`) lines
/// are skipped because build-time `PrefabInstance` flattening resolves them before standalone
/// `.udoc` runtime loading.
pub(crate) fn scan_files_guid_file_ids(
    files: &[(PathBuf, Option<Guid>)],
    targets: &HashSet<Guid>,
    skip_prefab_bookkeeping: bool,
) -> HashMap<Guid, GuidFileIdUsage> {
    if files.is_empty() || targets.is_empty() {
        return HashMap::new();
    }

    let per_file: Vec<HashMap<Guid, GuidFileIdUsage>> = files
        .par_iter()
        .filter_map(|(path, self_guid)| {
            let bytes = fs::read(path).ok()?;
            let mut local = HashMap::new();
            scan_yaml_bytes_guid_file_ids(
                &bytes,
                *self_guid,
                targets,
                skip_prefab_bookkeeping,
                &mut local,
            );
            (!local.is_empty()).then_some(local)
        })
        .collect();

    let mut merged: HashMap<Guid, GuidFileIdUsage> = HashMap::new();
    for local in per_file {
        for (guid, usage) in local {
            merged
                .entry(guid)
                .and_modify(|e| e.merge_from(usage.clone()))
                .or_insert(usage);
        }
    }
    merged
}

/// Scans a single YAML, `.meta`, `.udoc` (`UYB2`/`UYB3`/`UDZ1`/`UDZ2`), or binary Unity
/// `SerializedFile` byte buffer for references targeting GUIDs in `targets`.
pub(crate) fn scan_yaml_bytes_guid_file_ids(
    bytes: &[u8],
    self_guid: Option<Guid>,
    targets: &HashSet<Guid>,
    skip_prefab_bookkeeping: bool,
    out: &mut HashMap<Guid, GuidFileIdUsage>,
) {
    if bytes.is_empty() || targets.is_empty() {
        return;
    }
    if unbound_bundle::udoc::is_udoc(bytes) {
        if let Ok(raw) = unbound_bundle::udoc::decode_cow(bytes)
            && let Ok(docs) = unbound_scene::decode_documents(&raw)
        {
            for doc in &docs {
                scan_value_guid_file_ids(
                    &doc.body,
                    doc.class_id,
                    self_guid,
                    targets,
                    skip_prefab_bookkeeping,
                    out,
                );
            }
        }
        return;
    }
    // Binary Unity SerializedFile (e.g. force-binary `.asset`/`.prefab`/`.unity`): inspect its
    // external table and conservatively pin any referenced target GUID as `Unbounded`.
    let probe_len = bytes.len().min(512);
    if bytes[..probe_len].contains(&0) {
        if let Ok(sf) = unbound_bundle::serialized::SerializedFile::parse(bytes) {
            for ext in &sf.externals {
                if ext.guid == [0u8; 16] {
                    continue;
                }
                if let Some(guid) = Guid::parse(&ext.guid_hex())
                    && Some(guid) != self_guid
                    && targets.contains(&guid)
                {
                    out.insert(guid, GuidFileIdUsage::Unbounded);
                }
            }
        }
        return;
    }

    const NEEDLE: &[u8] = b"guid:";
    let mut pos = 0usize;
    let mut current_class_id: Option<i32> = None;
    let mut header_scan_pos = 0usize;
    while pos + NEEDLE.len() < bytes.len() {
        let Some(rel) = find_subslice(&bytes[pos..], NEEDLE) else {
            break;
        };
        let key_start = pos + rel;
        pos = key_start + NEEDLE.len();

        // Require key boundary before `guid:` (avoid matching `my_guid:` etc.).
        if key_start > 0 {
            let prev = bytes[key_start - 1];
            if prev.is_ascii_alphanumeric() || prev == b'_' {
                continue;
            }
        }
        // Skip unindented column-0 `guid:` header lines (`.meta` own-GUID declaration).
        if key_start == 0 || bytes[key_start - 1] == b'\n' || bytes[key_start - 1] == b'\r' {
            continue;
        }

        // Parse 32-hex GUID immediately following `guid:`.
        let mut gpos = pos;
        while gpos < bytes.len() && matches!(bytes[gpos], b' ' | b'\t') {
            gpos += 1;
        }
        if gpos + 32 > bytes.len() {
            continue;
        }
        let Ok(guid_str) = std::str::from_utf8(&bytes[gpos..gpos + 32]) else {
            continue;
        };
        // Ensure the 32 hex chars aren't a prefix of a longer hex token/identifier.
        if gpos + 32 < bytes.len() {
            let next = bytes[gpos + 32];
            if next.is_ascii_alphanumeric() || next == b'_' {
                continue;
            }
        }
        let Some(guid) = Guid::parse(guid_str) else {
            continue;
        };
        if Some(guid) == self_guid || !targets.contains(&guid) {
            continue;
        }

        let line_start = find_line_start(bytes, key_start);
        let line_end = find_line_end(bytes, gpos + 32);
        let line = &bytes[line_start..line_end];

        if skip_prefab_bookkeeping {
            if let Some(cid) = last_yaml_doc_class_id(&bytes[header_scan_pos..line_start]) {
                current_class_id = Some(cid);
            }
            header_scan_pos = line_start;
            if is_prefab_bookkeeping_line(line, current_class_id) {
                continue;
            }
        }

        // Extract `fileID:` from the enclosing `{...}` flow map on the same line, else same line
        // (when not containing flow braces), else immediately preceding or following block line.
        let file_id = extract_file_id_near_guid(bytes, line_start, line_end, key_start);
        let entry = out
            .entry(guid)
            .or_insert_with(|| GuidFileIdUsage::Tracked(BTreeSet::new()));
        match file_id {
            Some(fid) => entry.merge_id(fid),
            None => *entry = GuidFileIdUsage::Unbounded,
        }
    }

    // Unity Addressables `AssetReference` (`m_AssetGUID:`) and `AddressableAssetGroup` entries
    // (`m_GUID:`) serialize bare 32-hex GUID strings without a `fileID:`. Conservatively mark any
    // matching target GUID as `Unbounded` so Addressables-referenced models/sub-assets are never
    // pruned.
    for needle in [b"m_AssetGUID:".as_slice(), b"m_GUID:".as_slice()] {
        let mut apos = 0usize;
        while apos + needle.len() < bytes.len() {
            let Some(rel) = find_subslice(&bytes[apos..], needle) else {
                break;
            };
            let key_start = apos + rel;
            apos = key_start + needle.len();
            if key_start > 0 {
                let prev = bytes[key_start - 1];
                if prev.is_ascii_alphanumeric() || prev == b'_' {
                    continue;
                }
            }
            let mut gpos = apos;
            while gpos < bytes.len() && matches!(bytes[gpos], b' ' | b'\t' | b'"' | b'\'') {
                gpos += 1;
            }
            if gpos + 32 > bytes.len() {
                continue;
            }
            let Ok(guid_str) = std::str::from_utf8(&bytes[gpos..gpos + 32]) else {
                continue;
            };
            if gpos + 32 < bytes.len() {
                let next = bytes[gpos + 32];
                if next.is_ascii_alphanumeric() || next == b'_' {
                    continue;
                }
            }
            if let Some(guid) = Guid::parse(guid_str)
                && Some(guid) != self_guid
                && targets.contains(&guid)
            {
                out.insert(guid, GuidFileIdUsage::Unbounded);
            }
        }
    }
}

fn scan_value_guid_file_ids(
    value: &Value,
    class_id: i32,
    self_guid: Option<Guid>,
    targets: &HashSet<Guid>,
    skip_prefab_bookkeeping: bool,
    out: &mut HashMap<Guid, GuidFileIdUsage>,
) {
    match value {
        Value::Map(map) => {
            if let Some(guid_str) = map.get("guid").and_then(Value::as_str)
                && let Some(guid) = Guid::parse(guid_str)
                && Some(guid) != self_guid
                && targets.contains(&guid)
            {
                let fid = map.get("fileID").and_then(|v| {
                    v.as_i64()
                        .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
                });
                let entry = out
                    .entry(guid)
                    .or_insert_with(|| GuidFileIdUsage::Tracked(BTreeSet::new()));
                match fid {
                    Some(id) => entry.merge_id(id),
                    None => *entry = GuidFileIdUsage::Unbounded,
                }
            }
            for key in ["m_AssetGUID", "m_GUID"] {
                if let Some(guid_str) = map.get(key).and_then(Value::as_str)
                    && let Some(guid) = Guid::parse(guid_str)
                    && Some(guid) != self_guid
                    && targets.contains(&guid)
                {
                    out.insert(guid, GuidFileIdUsage::Unbounded);
                }
            }
            for (k, v) in &map.0 {
                if skip_prefab_bookkeeping
                    && (k == "m_CorrespondingSourceObject"
                        || k == "m_PrefabAsset"
                        || (class_id == 1001 && k == "target"))
                {
                    continue;
                }
                scan_value_guid_file_ids(
                    v,
                    class_id,
                    self_guid,
                    targets,
                    skip_prefab_bookkeeping,
                    out,
                );
            }
        }
        Value::Seq(items) => {
            for item in items {
                scan_value_guid_file_ids(
                    item,
                    class_id,
                    self_guid,
                    targets,
                    skip_prefab_bookkeeping,
                    out,
                );
            }
        }
        Value::Null | Value::Scalar(_) | Value::Bytes(_) => {}
    }
}

fn last_yaml_doc_class_id(slice: &[u8]) -> Option<i32> {
    const HDR: &[u8] = b"--- !u!";
    let mut off = 0usize;
    let mut found = None;
    while off + HDR.len() < slice.len() {
        let Some(rel) = find_subslice(&slice[off..], HDR) else {
            break;
        };
        let pos = off + rel;
        off = pos + HDR.len();
        if pos > 0 && !matches!(slice[pos - 1], b'\n' | b'\r') {
            continue;
        }
        let start = off;
        let mut end = start;
        if end < slice.len() && slice[end] == b'-' {
            end += 1;
        }
        let digits_start = end;
        while end < slice.len() && slice[end].is_ascii_digit() {
            end += 1;
        }
        if end > digits_start
            && let Ok(s) = std::str::from_utf8(&slice[start..end])
            && let Ok(cid) = s.parse::<i32>()
        {
            found = Some(cid);
        }
    }
    found
}

#[inline]
fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    let first = needle[0];
    let mut i = 0usize;
    let limit = haystack.len() - needle.len();
    while i <= limit {
        if haystack[i] == first && &haystack[i..i + needle.len()] == needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[inline]
fn find_line_start(bytes: &[u8], pos: usize) -> usize {
    let mut i = pos;
    while i > 0 && bytes[i - 1] != b'\n' {
        i -= 1;
    }
    i
}

#[inline]
fn find_line_end(bytes: &[u8], pos: usize) -> usize {
    let mut i = pos;
    while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
        i += 1;
    }
    i
}

fn is_prefab_bookkeeping_line(line: &[u8], current_class_id: Option<i32>) -> bool {
    let mut trimmed = line;
    while let Some(&b) = trimmed.first() {
        if matches!(b, b' ' | b'\t' | b'-') {
            trimmed = &trimmed[1..];
        } else {
            break;
        }
    }
    trimmed.starts_with(b"m_CorrespondingSourceObject:")
        || trimmed.starts_with(b"m_PrefabAsset:")
        || (current_class_id == Some(1001) && trimmed.starts_with(b"target:"))
}

// Unity wraps flow mappings at roughly 80 columns. Bound lookups even on non-YAML data.
const FLOW_WRAP_WINDOW: usize = 256;

/// Find the opening brace of a flat Unity flow mapping without crossing a sibling mapping.
fn flow_map_start(bytes: &[u8], key_pos: usize) -> Option<usize> {
    let start = key_pos.saturating_sub(FLOW_WRAP_WINDOW);
    let back = &bytes[start..key_pos];
    let offset = back.iter().rposition(|&b| matches!(b, b'{' | b'}'))?;
    (back[offset] == b'{').then_some(start + offset)
}

/// TMP_FontAsset keeps a source font reference under UNITY_EDITOR even for static atlases.
/// Match the exact field owning this flow map, including when Unity wraps before `guid:`.
/// A runtime `m_SourceFontFile` or any other reference to the same GUID still counts.
pub(crate) fn is_editor_only_reference(bytes: &[u8], guid_pos: usize) -> bool {
    let Some(open) = flow_map_start(bytes, guid_pos) else {
        return false;
    };
    let Some(before_key) = bytes[..open]
        .trim_ascii_end()
        .strip_suffix(b"m_SourceFontFile_EditorRef:")
    else {
        return false;
    };
    before_key
        .iter()
        .rev()
        .take_while(|&&b| b != b'\n')
        .all(u8::is_ascii_whitespace)
}

fn extract_file_id_near_guid(
    bytes: &[u8],
    line_start: usize,
    line_end: usize,
    guid_key_pos: usize,
) -> Option<i64> {
    // 1. If `guid:` sits directly inside an enclosing `{ ... }` flow map (same line OR
    //    line-wrapped across adjacent lines, as Unity's YAML serializer wraps at ~80 columns,
    //    e.g. `m_Motion: {fileID: 1827226128182048838, guid: <32hex>,\n    type: 3}`),
    //    only that enclosing flow map may supply its `fileID`. Never cross an intervening `}`
    //    (backward), `{` (forward), quotes, or a `--- ` YAML document separator, and never
    //    fall through to sibling flow maps.
    let flow_start = flow_map_start(bytes, guid_key_pos);
    let fwd_end = (guid_key_pos + FLOW_WRAP_WINDOW).min(bytes.len());
    let fwd = &bytes[guid_key_pos..fwd_end];
    let flow_end = fwd
        .iter()
        .position(|&b| b == b'}' || b == b'{')
        .and_then(|off| (fwd[off] == b'}').then_some(guid_key_pos + off));
    if let (Some(fs), Some(fe)) = (flow_start, flow_end) {
        let span = &bytes[fs..=fe];
        let newlines = span.iter().filter(|&&b| b == b'\n').count();
        let has_quotes = span.iter().any(|&b| b == b'"' || b == b'\'');
        if newlines <= 2 && !has_quotes && find_subslice(span, b"\n---").is_none() {
            return parse_file_id_in_slice(span);
        }
    }

    // 2. Check the whole current line only when it contains no flow-map braces.
    let line = &bytes[line_start..line_end];
    if !line.contains(&b'{')
        && !line.contains(&b'}')
        && let Some(fid) = parse_file_id_in_slice(line)
    {
        return Some(fid);
    }

    // 3. Block-style YAML mapping: check immediately preceding line, then immediately following line,
    //    only when that line is a standalone sibling `fileID:` mapping entry (never borrowing from
    //    an unrelated flow map on an adjacent line).
    if line_start > 0 {
        let mut prev_end = line_start - 1;
        if prev_end > 0 && bytes[prev_end] == b'\n' {
            prev_end = prev_end.saturating_sub(1);
        }
        while prev_end > 0 && bytes[prev_end] == b'\r' {
            prev_end -= 1;
        }
        let prev_start = find_line_start(bytes, prev_end);
        let prev_slice = &bytes[prev_start..line_start];
        if let Some(fid) = parse_block_file_id_line(prev_slice) {
            return Some(fid);
        }
    }
    if line_end < bytes.len() {
        let mut next_start = line_end;
        while next_start < bytes.len() && matches!(bytes[next_start], b'\r' | b'\n') {
            next_start += 1;
        }
        if next_start < bytes.len() {
            let next_end = find_line_end(bytes, next_start);
            if let Some(fid) = parse_block_file_id_line(&bytes[next_start..next_end]) {
                return Some(fid);
            }
        }
    }

    None
}

fn parse_block_file_id_line(line: &[u8]) -> Option<i64> {
    if line.contains(&b'{') || line.contains(&b'}') {
        return None;
    }
    let mut trimmed = line;
    while let Some(&b) = trimmed.first() {
        if matches!(b, b' ' | b'\t') {
            trimmed = &trimmed[1..];
        } else {
            break;
        }
    }
    if let Some(rest) = trimmed.strip_prefix(b"-")
        && rest.first().is_some_and(|&b| matches!(b, b' ' | b'\t'))
    {
        trimmed = rest;
        while let Some(&b) = trimmed.first() {
            if matches!(b, b' ' | b'\t') {
                trimmed = &trimmed[1..];
            } else {
                break;
            }
        }
    }
    if !trimmed.starts_with(b"fileID:") {
        return None;
    }
    parse_file_id_in_slice(trimmed)
}

fn parse_file_id_in_slice(slice: &[u8]) -> Option<i64> {
    const FID_KEY: &[u8] = b"fileID:";
    let mut off = 0usize;
    while off + FID_KEY.len() < slice.len() {
        let rel = find_subslice(&slice[off..], FID_KEY)?;
        let key_pos = off + rel;
        off = key_pos + FID_KEY.len();
        if key_pos > 0 {
            let prev = slice[key_pos - 1];
            if prev.is_ascii_alphanumeric() || prev == b'_' {
                continue;
            }
        }
        let mut vpos = off;
        while vpos < slice.len() && matches!(slice[vpos], b' ' | b'\t') {
            vpos += 1;
        }
        let start = vpos;
        if vpos < slice.len() && slice[vpos] == b'-' {
            vpos += 1;
        }
        let digits_start = vpos;
        while vpos < slice.len() && slice[vpos].is_ascii_digit() {
            vpos += 1;
        }
        if vpos == digits_start {
            continue;
        }
        if let Ok(s) = std::str::from_utf8(&slice[start..vpos])
            && let Ok(fid) = s.parse::<i64>()
        {
            return Some(fid);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_flow_block_negative_and_multi_refs_accurately() {
        let g1 = Guid::parse("11111111111111111111111111111111").unwrap();
        let g2 = Guid::parse("22222222222222222222222222222222").unwrap();
        let g3 = Guid::parse("33333333333333333333333333333333").unwrap();
        let self_g = Guid::parse("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
        let targets: HashSet<Guid> = [g1, g2, g3, self_g].into_iter().collect();

        let yaml = br#"%YAML 1.1
guid: 11111111111111111111111111111111
--- !u!114 &11400000
MonoBehaviour:
  m_CorrespondingSourceObject: {fileID: 999999, guid: 11111111111111111111111111111111, type: 3}
  m_Motion: {fileID: -203655887218126122, guid: 11111111111111111111111111111111, type: 3}
  m_Avatar: {guid: 11111111111111111111111111111111, fileID: 9000000, type: 3}
  m_SelfRef: {fileID: 12345, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
  m_BlockRef:
    fileID: 7400000
    guid: 22222222222222222222222222222222
    type: 3
  m_ZeroRef: {fileID: 0, guid: 33333333333333333333333333333333, type: 3}
"#;

        let mut with_skip = HashMap::new();
        scan_yaml_bytes_guid_file_ids(yaml, Some(self_g), &targets, true, &mut with_skip);
        assert_eq!(
            with_skip.get(&g1),
            Some(&GuidFileIdUsage::Tracked(BTreeSet::from([
                -203655887218126122,
                9000000
            ]))),
            "skip_prefab_bookkeeping must ignore m_CorrespondingSourceObject and column-0 meta header"
        );
        assert_eq!(
            with_skip.get(&g2),
            Some(&GuidFileIdUsage::Tracked(BTreeSet::from([7400000])))
        );
        assert_eq!(with_skip.get(&g3), Some(&GuidFileIdUsage::Unbounded));
        assert!(
            !with_skip.contains_key(&self_g),
            "self_guid references must be excluded"
        );

        let mut without_skip = HashMap::new();
        scan_yaml_bytes_guid_file_ids(yaml, Some(self_g), &targets, false, &mut without_skip);
        assert_eq!(
            without_skip.get(&g1),
            Some(&GuidFileIdUsage::Tracked(BTreeSet::from([
                -203655887218126122,
                999999,
                9000000
            ])))
        );
    }

    #[test]
    fn unparseable_guid_without_file_id_becomes_unbounded() {
        let g1 = Guid::parse("44444444444444444444444444444444").unwrap();
        let g2 = Guid::parse("55555555555555555555555555555555").unwrap();
        let targets: HashSet<Guid> = [g1, g2].into_iter().collect();
        let yaml = b"  weirdRef: {guid: 44444444444444444444444444444444}\n  unrelated: {fileID: 999}\n  guid: 55555555555555555555555555555555\n";
        let mut out = HashMap::new();
        scan_yaml_bytes_guid_file_ids(yaml, None, &targets, false, &mut out);
        assert_eq!(out.get(&g1), Some(&GuidFileIdUsage::Unbounded));
        assert_eq!(
            out.get(&g2),
            Some(&GuidFileIdUsage::Unbounded),
            "must not borrow fileID from an unrelated flow map on the preceding line"
        );
    }

    #[test]
    fn skips_binary_files_and_handles_multiple_flow_refs_on_same_line() {
        let g1 = Guid::parse("66666666666666666666666666666666").unwrap();
        let g2 = Guid::parse("77777777777777777777777777777777").unwrap();
        let targets: HashSet<Guid> = [g1, g2].into_iter().collect();

        // Binary buffer containing NUL byte is ignored.
        let mut bin = b"\x00\x01fileID: 123, guid: 66666666666666666666666666666666".to_vec();
        let mut out_bin = HashMap::new();
        scan_yaml_bytes_guid_file_ids(&bin, None, &targets, false, &mut out_bin);
        assert!(out_bin.is_empty());
        bin.clear();

        // Multiple flow maps on one line + prefab bookkeeping lines.
        let yaml = br#"--- !u!1001 &100100000
PrefabInstance:
  m_PrefabAsset: {fileID: 303, guid: 66666666666666666666666666666666, type: 3}
  m_Modification:
    m_Modifications:
    - target: {fileID: 404, guid: 77777777777777777777777777777777, type: 3}
--- !u!114 &11400000
MonoBehaviour:
  m_Items: [{fileID: 101, guid: 66666666666666666666666666666666, type: 3}, {fileID: 202, guid: 77777777777777777777777777777777, type: 3}]
  target: {fileID: 505, guid: 77777777777777777777777777777777, type: 3}
"#;
        let mut out = HashMap::new();
        scan_yaml_bytes_guid_file_ids(yaml, None, &targets, true, &mut out);
        assert_eq!(
            out.get(&g1),
            Some(&GuidFileIdUsage::Tracked(BTreeSet::from([101])))
        );
        assert_eq!(
            out.get(&g2),
            Some(&GuidFileIdUsage::Tracked(BTreeSet::from([202, 505]))),
            "target: must be skipped only inside PrefabInstance (1001), never inside MonoBehaviour (114)"
        );
    }

    #[test]
    fn flow_map_without_file_id_does_not_steal_sibling_flow_map_file_id() {
        let g1 = Guid::parse("88888888888888888888888888888888").unwrap();
        let g2 = Guid::parse("99999999999999999999999999999999").unwrap();
        let targets: HashSet<Guid> = [g1, g2].into_iter().collect();

        let yaml = b"  m_Items: [{fileID: 7400000, guid: 88888888888888888888888888888888, type: 3}, {guid: 99999999999999999999999999999999}]\n";
        let mut out = HashMap::new();
        scan_yaml_bytes_guid_file_ids(yaml, None, &targets, false, &mut out);
        assert_eq!(
            out.get(&g1),
            Some(&GuidFileIdUsage::Tracked(BTreeSet::from([7400000])))
        );
        assert_eq!(
            out.get(&g2),
            Some(&GuidFileIdUsage::Unbounded),
            "sibling flow map without fileID must become Unbounded, never steal 7400000"
        );
    }

    #[test]
    fn scans_udoc_and_binary_serialized_file_references() {
        let g_udoc_target = Guid::parse("abababababababababababababababab").unwrap();
        let g_bin_target = Guid::parse("cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd").unwrap();
        let targets: HashSet<Guid> = [g_udoc_target, g_bin_target].into_iter().collect();

        // 1. Baked `.udoc` (UDZ1/UYB3) payload with a PPtr reference.
        let doc = unbound_yaml::Document {
            class_id: 114,
            file_id: 11400000,
            stripped: false,
            type_name: "MonoBehaviour".to_string(),
            body: Value::Map(unbound_yaml::Map::from(vec![(
                "target".into(),
                Value::Map(unbound_yaml::Map::from(vec![
                    ("fileID".into(), Value::Scalar("4300000".into())),
                    (
                        "guid".into(),
                        Value::Scalar("abababababababababababababababab".into()),
                    ),
                    ("type".into(), Value::Scalar("3".into())),
                ])),
            )])),
        };
        let uyb = unbound_scene::encode_documents(&[doc]);
        let udoc = unbound_bundle::udoc::encode(&uyb).expect("encode udoc");
        let mut out_udoc = HashMap::new();
        scan_yaml_bytes_guid_file_ids(&udoc, None, &targets, true, &mut out_udoc);
        assert_eq!(
            out_udoc.get(&g_udoc_target),
            Some(&GuidFileIdUsage::Tracked(BTreeSet::from([4300000])))
        );

        // 2. Binary Unity `SerializedFile` referencing `g_bin_target` in its externals table.
        let ext_guid_bytes = [0xdc; 16]; // nibble-swapped `cdcd...`
        let written = unbound_bundle::serialized::write_serialized_file(
            "6000.0.71f1",
            13,
            &[unbound_yaml::Document {
                class_id: 114,
                file_id: 11400000,
                stripped: false,
                type_name: "MonoBehaviour".to_string(),
                body: Value::Map(unbound_yaml::Map::from(vec![(
                    "m_Name".into(),
                    Value::Scalar("BinAsset".into()),
                )])),
            }],
            &[unbound_bundle::serialized::External {
                guid: ext_guid_bytes,
                path: "Assets/Model.fbx".to_string(),
            }],
        )
        .expect("write binary SerializedFile");
        let mut out_bin = HashMap::new();
        scan_yaml_bytes_guid_file_ids(&written.bytes, None, &targets, true, &mut out_bin);
        assert_eq!(
            out_bin.get(&g_bin_target),
            Some(&GuidFileIdUsage::Unbounded),
            "binary SerializedFile externals must conservatively pin referenced target GUIDs"
        );
    }

    #[test]
    fn scans_addressables_asset_guid_as_unbounded_in_yaml_and_udoc() {
        let g_yaml = Guid::parse("1234567890abcdef1234567890abcdef").unwrap();
        let g_group = Guid::parse("00112233445566778899aabbccddeeff").unwrap();
        let g_udoc = Guid::parse("fedcba0987654321fedcba0987654321").unwrap();
        let targets: HashSet<Guid> = [g_yaml, g_group, g_udoc].into_iter().collect();

        let yaml = b"%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  modelRef:\n    m_AssetGUID: 1234567890abcdef1234567890abcdef\n    m_SubObjectName: \"\"\n  m_SerializeEntries:\n  - m_GUID: 00112233445566778899aabbccddeeff\n";
        let mut out_yaml = HashMap::new();
        scan_yaml_bytes_guid_file_ids(yaml, None, &targets, true, &mut out_yaml);
        assert_eq!(out_yaml.get(&g_yaml), Some(&GuidFileIdUsage::Unbounded));
        assert_eq!(out_yaml.get(&g_group), Some(&GuidFileIdUsage::Unbounded));

        let doc = unbound_yaml::Document {
            class_id: 114,
            file_id: 11400000,
            stripped: false,
            type_name: "MonoBehaviour".to_string(),
            body: Value::Map(unbound_yaml::Map::from(vec![(
                "modelRef".into(),
                Value::Map(unbound_yaml::Map::from(vec![(
                    "m_AssetGUID".into(),
                    Value::Scalar("fedcba0987654321fedcba0987654321".into()),
                )])),
            )])),
        };
        let uyb = unbound_scene::encode_documents(&[doc]);
        let udoc = unbound_bundle::udoc::encode(&uyb).expect("encode udoc");
        let mut out_udoc = HashMap::new();
        scan_yaml_bytes_guid_file_ids(&udoc, None, &targets, true, &mut out_udoc);
        assert_eq!(out_udoc.get(&g_udoc), Some(&GuidFileIdUsage::Unbounded));
    }

    #[test]
    fn scans_multiline_wrapped_yaml_flow_map_references() {
        let g_wrap_type = Guid::parse("a75284f359ecf1742b7ca45f011e164c").unwrap();
        let g_wrap_guid = Guid::parse("b75284f359ecf1742b7ca45f011e164d").unwrap();
        let g_wrap_three = Guid::parse("c75284f359ecf1742b7ca45f011e164e").unwrap();
        let g_no_fid = Guid::parse("d75284f359ecf1742b7ca45f011e164f").unwrap();
        let targets: HashSet<Guid> = [g_wrap_type, g_wrap_guid, g_wrap_three, g_no_fid]
            .into_iter()
            .collect();

        let yaml = concat!(
            "%YAML 1.1\n",
            "--- !u!1102 &110200001\n",
            "AnimatorState:\n",
            "  m_Motion: {fileID: 1827226128182048838, guid: a75284f359ecf1742b7ca45f011e164c,\n",
            "    type: 3}\n",
            "  m_Mesh: {fileID: -203655887218126122,\n",
            "    guid: b75284f359ecf1742b7ca45f011e164d, type: 3}\n",
            "  m_Alt: {fileID: 4300002,\n",
            "    guid: c75284f359ecf1742b7ca45f011e164e,\n",
            "    type: 3}\n",
            "  m_Bad: {guid: d75284f359ecf1742b7ca45f011e164f,\n",
            "    type: 3}\n",
        );
        let mut out = HashMap::new();
        scan_yaml_bytes_guid_file_ids(yaml.as_bytes(), None, &targets, false, &mut out);
        assert_eq!(
            out.get(&g_wrap_type),
            Some(&GuidFileIdUsage::Tracked(
                [1827226128182048838].into_iter().collect()
            )),
            "wrapped `type: 3}}` on next line must still resolve `fileID`"
        );
        assert_eq!(
            out.get(&g_wrap_guid),
            Some(&GuidFileIdUsage::Tracked(
                [-203655887218126122].into_iter().collect()
            )),
            "wrapped `guid:` on next line inside flow map must still resolve `fileID`"
        );
        assert_eq!(
            out.get(&g_wrap_three),
            Some(&GuidFileIdUsage::Tracked([4300002].into_iter().collect())),
            "3-line wrapped flow map must still resolve `fileID`"
        );
        assert_eq!(
            out.get(&g_no_fid),
            Some(&GuidFileIdUsage::Unbounded),
            "wrapped flow map missing `fileID` must stay Unbounded"
        );
    }
}
