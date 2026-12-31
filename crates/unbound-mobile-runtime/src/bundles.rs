//! Shared UnityFS AssetBundle registry, `.umesh` model container reader, and base64/path helpers
//! used by both `unbound-android` and `unbound-ios`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result, bail};
use serde_json::json;
use unbound_bundle::bundle::{
    Archive, CrcMismatch, NODE_SERIALIZED, OpenBundle, cache_form, parse_documents_key,
};

fn bundles() -> &'static Mutex<HashMap<u64, Arc<OpenBundle>>> {
    static BUNDLES: OnceLock<Mutex<HashMap<u64, Arc<OpenBundle>>>> = OnceLock::new();
    BUNDLES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn register_archive(archive: Archive) -> String {
    let files: Vec<_> = archive
        .nodes
        .iter()
        .map(|f| {
            json!({
                "path": f.path,
                "serialized": (f.flags & NODE_SERIALIZED) != 0,
            })
        })
        .collect();
    let id = next_id();
    let version = archive.unity_version.clone();
    bundles()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id, Arc::new(OpenBundle::new(archive)));
    json!({ "id": id, "files": files, "unityVersion": version }).to_string()
}

/// Opens a UnityFS archive from bytes, registers it under a fresh handle id, and returns the
/// JSON response expected by `UnityEngine.AssetBundle` (`id`, `files`, `unityVersion`).
pub fn open(data: &[u8], crc: u32) -> Result<String> {
    let archive = Archive::open_slice(data, crc)?;
    Ok(register_archive(archive))
}

/// Opens a UnityFS archive from owned bytes without copying when lazy chunked storage is selected.
pub fn open_owned(data: Vec<u8>, crc: u32) -> Result<String> {
    let archive = Archive::open_bytes(data, crc)?;
    Ok(register_archive(archive))
}

/// Normalizes a bundle path passed by C# (`file://...` URIs, backslashes, or extracted-dir
/// relative paths).
pub fn resolve_bundle_path(raw: &str, data_dir: Option<&Path>) -> PathBuf {
    let stripped = raw
        .strip_prefix("file://localhost/")
        .map(|rest| format!("/{rest}"))
        .unwrap_or_else(|| raw.strip_prefix("file://").unwrap_or(raw).to_string());
    let cleaned = stripped.replace('\\', "/");
    let decoded = percent_decode(&cleaned);
    let candidates = [Some(cleaned.as_str()), decoded.as_deref()];

    for cand in candidates.into_iter().flatten() {
        let direct = PathBuf::from(cand);
        if direct.is_file() {
            return direct;
        }
        if let Some(dir) = data_dir {
            let rel = cand.trim_start_matches('/');
            let local = dir.join(rel);
            if local.is_file() {
                return local;
            }
            let assets_local = dir.join("assets").join(rel);
            if assets_local.is_file() {
                return assets_local;
            }
        }
    }
    PathBuf::from(decoded.unwrap_or(cleaned))
}

pub fn percent_decode(input: &str) -> Option<String> {
    if !input.contains('%') {
        return None;
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

/// Opens an AssetBundle from a file path starting at byte `offset` using lazy chunked storage
/// when supported (LZ4/uncompressed blocks above threshold, with streaming CRC verification when
/// `crc != 0`).
pub fn open_file(path: &str, offset: u64, crc: u32, data_dir: Option<&Path>) -> Result<String> {
    let resolved = resolve_bundle_path(path, data_dir);
    let archive = Archive::open_file(&resolved, offset, crc)?;
    Ok(register_archive(archive))
}

/// Opens an AssetBundle directly from a byte slice `[offset .. offset + archive_len)` of an
/// already-open file descriptor (e.g. a `Stored` Android APK entry via
/// `AAsset_openFileDescriptor64`) with zero extraction or full-file RAM copy.
pub fn open_file_slice(
    file: std::fs::File,
    offset: u64,
    archive_len: u64,
    crc: u32,
) -> Result<String> {
    let archive = Archive::open_file_slice(file, offset, archive_len, crc)?;
    Ok(register_archive(archive))
}

fn finish_open_request(opened: Result<String>, report_crc: bool) -> Result<String> {
    match opened {
        Err(error) if report_crc => match error.downcast_ref::<CrcMismatch>() {
            Some(m) => Ok(json!({
                "crcMismatch": { "expected": m.expected, "actual": m.actual }
            })
            .to_string()),
            None => Err(error),
        },
        other => other,
    }
}

/// Like [`open_file_slice`], formatting `CrcMismatch` as JSON when `report_crc` is true.
pub fn open_file_slice_request(
    file: std::fs::File,
    offset: u64,
    archive_len: u64,
    crc: u32,
    report_crc: bool,
) -> Result<String> {
    finish_open_request(open_file_slice(file, offset, archive_len, crc), report_crc)
}

/// Unloads an open AssetBundle by id.
pub fn close(id: u64) {
    bundles()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&id);
}

/// Evicts rebuildable decoded-block and serialized-file header index caches across every
/// currently open AssetBundle without closing any bundle or losing incremental closure tracking.
/// Snapshots `Arc<OpenBundle>` handles before releasing the registry mutex so eviction never
/// nests locks with concurrent bundle opens, closes, or reads.
pub fn evict_all_caches() -> usize {
    let open: Vec<Arc<OpenBundle>> = {
        let guard = bundles().lock().unwrap_or_else(|e| e.into_inner());
        guard.values().cloned().collect()
    };
    let mut freed = 0usize;
    for bundle in open {
        freed = freed.saturating_add(bundle.evict_caches());
    }
    freed
}

/// Handles `Native.Call("bundle-trim-caches", request)`: evicts open-bundle serialized-file
/// indices and decoded-block caches as well as any remaining entries in the global UnityFS
/// decoded-block LRU cache.
pub fn trim_caches_request() -> String {
    let open_freed = evict_all_caches();
    let global_freed = unbound_bundle::bundle::evict_global_block_cache();
    let freed = open_freed.saturating_add(global_freed);
    json!({ "freedBytes": freed }).to_string()
}

/// Copies a byte range `[offset..offset+size]` from an entry inside an open AssetBundle (used for
/// FSB5 `.resource` / `.resS` audio streams referenced by `AudioClip.ReadSerialized`).
pub fn read_stream_slice(
    bundle_id: u64,
    stream_name: &str,
    offset: usize,
    size: usize,
) -> Result<Vec<u8>> {
    let bundle = bundles()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&bundle_id)
        .cloned()
        .with_context(|| format!("AssetBundle {bundle_id} is not open"))?;
    let bytes = bundle
        .archive
        .stream(stream_name, offset, size)
        .with_context(|| {
        format!(
            "stream '{stream_name}' slice {offset}..{} out of bounds in AssetBundle {bundle_id}",
            offset.saturating_add(size)
        )
    })?;
    Ok(bytes.into_owned())
}

/// Handles `Native.Call("bundle-open", request)`.
pub fn open_request(request: &str, data_dir: Option<&Path>) -> Result<String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Request {
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        offset: u64,
        #[serde(default)]
        data: Option<String>,
        #[serde(default)]
        crc: u32,
        #[serde(default)]
        report_crc: bool,
    }
    let r: Request = serde_json::from_str(request)?;
    let opened = match (r.path, r.data) {
        (Some(path), _) => open_file(&path, r.offset, r.crc, data_dir),
        (None, Some(data)) => {
            let bytes = decode_base64(&data).context("bundle data is not valid base64")?;
            open_owned(bytes, r.crc)
        }
        _ => bail!("bundle-open needs a path or data"),
    };
    finish_open_request(opened, r.report_crc)
}

/// Handles `Native.Call("bundle-close", request)`.
pub fn close_request(request: &str) -> Result<String> {
    let id = serde_json::from_str::<serde_json::Value>(request)
        .ok()
        .and_then(|v| v.get("id").and_then(|x| x.as_u64()))
        .unwrap_or(0);
    if id != 0 {
        close(id);
    }
    Ok("{}".to_string())
}

/// Handles `Native.Call("bundle-cache-form", request)`: writes the downloaded archive to `dest`
/// in cache form (LZ4 when `compress` is true, uncompressed otherwise) and reports required bytes
/// and whether it was rewritten.
pub fn cache_form_request(request: &str) -> Result<String> {
    #[derive(serde::Deserialize)]
    struct Request {
        source: String,
        dest: String,
        #[serde(default)]
        compress: bool,
    }
    let r: Request = serde_json::from_str(request)?;
    let data = std::fs::read(&r.source)
        .with_context(|| format!("reading downloaded bundle {}", r.source))?;
    let form = cache_form(&data, r.compress)?;
    if let Some(parent) = Path::new(&r.dest).parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&r.dest, &form.data)
        .with_context(|| format!("writing cached bundle {}", r.dest))?;
    Ok(json!({ "required": form.required_space, "rewritten": form.rewritten }).to_string())
}

/// Handles `Native.Call("model-mesh", request)` against `<models_dir>/<guid>.umesh`.
pub fn model_mesh_request(request: &str, models_dir: &Path) -> Result<String> {
    #[derive(serde::Deserialize)]
    struct Request {
        guid: String,
        #[serde(default)]
        index: usize,
    }
    let r: Request = serde_json::from_str(request)?;
    let guid = r.guid.trim().to_ascii_lowercase();
    if guid.is_empty()
        || !guid
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || b == b'-' || b == b'_')
    {
        bail!("invalid model-mesh guid");
    }
    let path = models_dir.join(format!("{guid}.umesh"));
    let json_bytes =
        unbound_bundle::umesh::read_mesh_json_from_file(&path, r.index).with_context(|| {
            format!(
                "reading model-mesh {guid}[{}] from {}",
                r.index,
                path.display()
            )
        })?;
    String::from_utf8(json_bytes).context("model-mesh payload is not valid UTF-8")
}

/// Handles `Native.CallBinary("model-clip-curves", request, ...)` against
/// `<models_dir>/<guid>.umesh`, returning canonical `UMC1` binary curve bytes.
pub fn model_clip_curves_request(request: &str, models_dir: &Path) -> Result<Vec<u8>> {
    #[derive(serde::Deserialize)]
    struct Request {
        guid: String,
        #[serde(default)]
        index: usize,
    }
    let r: Request = serde_json::from_str(request)?;
    let guid = r.guid.trim().to_ascii_lowercase();
    if guid.is_empty()
        || !guid
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || b == b'-' || b == b'_')
    {
        bail!("invalid model-clip-curves guid");
    }
    let path = models_dir.join(format!("{guid}.umesh"));
    unbound_bundle::umesh::read_clip_payload_from_file(&path, r.index).with_context(|| {
        format!(
            "reading model-clip-curves {guid}[{}] from {}",
            r.index,
            path.display()
        )
    })
}

/// Loads `YBinary` encoded documents from a packed `.umesh` file (`umesh:<rel_path>`).
pub fn load_umesh_documents(key: &str, unbound_dir: &Path) -> Result<Vec<u8>> {
    let rel = key
        .strip_prefix("umesh:")
        .context("expected umesh:<rel_path> key")?;
    let clean = rel.trim_start_matches('/');
    if clean.contains("..") {
        bail!("invalid umesh path");
    }
    let path = unbound_dir.join(clean);
    unbound_bundle::umesh::read_docs_blob_from_file(&path)
        .with_context(|| format!("reading packed model documents from {}", path.display()))
}

/// Loads and binary-encodes the documents of a serialized file inside an open bundle.
/// Supports `bundle:<id>/<file>` (full), `bundle:header:<id>/<file>` (`AssetBundle` 142 and
/// `MonoScript` 115 only), `bundle:ids:<id>/<file>#id1,id2,...` (selective object decode), and
/// `bundle:closure:<id>/<file>#seed1,seed2,...[|skip1,skip2,...]` (transitive local PPtr closure)
/// matching desktop `unbound-runtime::bundles`.
pub fn documents(key: &str) -> Result<Vec<u8>> {
    let (id, file, mode) = parse_documents_key(key)?;
    let bundle = bundles()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id)
        .cloned()
        .with_context(|| format!("bundle {id} is not loaded"))?;
    let docs = bundle.documents_for_request(file, mode, true)?;
    Ok(unbound_scene::encode_documents(&docs))
}

/// Strict standard base64 decoder shared across mobile bundle & font loaders.
pub fn decode_base64(input: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = [0u8; 4];
    let mut count = 0usize;
    let mut pad = 0usize;
    let mut finished = false;
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if finished {
            bail!("trailing data after base64 padding");
        }
        let val = match b {
            b'A'..=b'Z' => {
                if pad > 0 {
                    bail!("invalid base64 data after padding");
                }
                b - b'A'
            }
            b'a'..=b'z' => {
                if pad > 0 {
                    bail!("invalid base64 data after padding");
                }
                b - b'a' + 26
            }
            b'0'..=b'9' => {
                if pad > 0 {
                    bail!("invalid base64 data after padding");
                }
                b - b'0' + 52
            }
            b'+' => {
                if pad > 0 {
                    bail!("invalid base64 data after padding");
                }
                62
            }
            b'/' => {
                if pad > 0 {
                    bail!("invalid base64 data after padding");
                }
                63
            }
            b'=' => {
                if count < 2 {
                    bail!("invalid base64 padding position");
                }
                pad += 1;
                0
            }
            _ => bail!("invalid base64 byte 0x{b:02x}"),
        };
        buf[count] = val;
        count += 1;
        if count == 4 {
            let n = (u32::from(buf[0]) << 18)
                | (u32::from(buf[1]) << 12)
                | (u32::from(buf[2]) << 6)
                | u32::from(buf[3]);
            out.push(((n >> 16) & 0xff) as u8);
            if pad < 2 {
                out.push(((n >> 8) & 0xff) as u8);
            }
            if pad == 0 {
                out.push((n & 0xff) as u8);
            } else {
                finished = true;
            }
            count = 0;
            pad = 0;
        }
    }
    if count != 0 {
        bail!("truncated base64 input");
    }
    Ok(out)
}

/// Standard base64 encoder.
pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_roundtrip_and_invalid_rejected() {
        for sample in [
            b"".as_slice(),
            b"a",
            b"Hello",
            b"foobar",
            b"\x00\xff\x7f\x80",
        ] {
            let enc = base64_encode(sample);
            let dec = decode_base64(&enc).unwrap();
            assert_eq!(dec, sample);
        }
        assert!(decode_base64("SGVsbG8").is_err());
        assert!(decode_base64("===").is_err());
    }

    #[test]
    fn model_mesh_rejects_path_traversal() {
        let dir = Path::new("/nonexistent");
        assert!(model_mesh_request(r#"{"guid":"../etc/passwd","index":0}"#, dir).is_err());
        assert!(model_mesh_request(r#"{"guid":"","index":0}"#, dir).is_err());
    }

    #[test]
    fn model_clip_curves_roundtrips_umesh_v6_and_rejects_path_traversal() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_mobile_rt_clip_curves_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        assert!(model_clip_curves_request(r#"{"guid":"../etc/passwd","index":0}"#, &dir).is_err());
        assert!(model_clip_curves_request(r#"{"guid":"","index":0}"#, &dir).is_err());

        // Build a minimal canonical UMC1 payload with 1 float curve (1 key).
        let mut umc1 = b"UMC1".to_vec();
        umc1.extend_from_slice(&1u32.to_le_bytes()); // record_count = 1
        umc1.push(3u8); // float curve
        umc1.extend_from_slice(&4u32.to_le_bytes());
        umc1.extend_from_slice(b"Root");
        umc1.extend_from_slice(&5u32.to_le_bytes());
        umc1.extend_from_slice(b"Alpha");
        umc1.extend_from_slice(&23i32.to_le_bytes());
        umc1.extend_from_slice(&1u32.to_le_bytes());
        for f in [0.0f32, 1.0, 0.0, 0.0] {
            umc1.extend_from_slice(&f.to_le_bytes());
        }

        let guid = "0123456789abcdef0123456789abcdef";
        let umesh = unbound_bundle::umesh::encode_with_clips(100000, b"UYB2", &[], &[umc1.clone()])
            .unwrap();
        std::fs::write(dir.join(format!("{guid}.umesh")), &umesh).unwrap();

        let got = model_clip_curves_request(
            &format!(r#"{{"guid":"{}","index":0}}"#, guid.to_ascii_uppercase()),
            &dir,
        )
        .unwrap();
        assert_eq!(got, umc1);
        assert!(
            model_clip_curves_request(&format!(r#"{{"guid":"{guid}","index":1}}"#), &dir).is_err()
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bundle_header_and_ids_selective_documents_work() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/assetbundles/Reference/bundles/lz4/things");
        if !path.is_file() {
            return;
        }
        let resp_str = open_file(&path.to_string_lossy(), 0, 0, None).unwrap();
        let resp: serde_json::Value = serde_json::from_str(&resp_str).unwrap();
        let id = resp["id"].as_u64().unwrap();
        let file_path = resp["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["serialized"].as_bool() == Some(true))
            .unwrap()["path"]
            .as_str()
            .unwrap()
            .to_string();

        let header_bytes = documents(&format!("bundle:header:{id}/{file_path}")).unwrap();
        let full_bytes = documents(&format!("bundle:{id}/{file_path}")).unwrap();
        assert!(!header_bytes.is_empty());
        assert!(
            header_bytes.len() <= full_bytes.len(),
            "header documents should not exceed full bundle documents"
        );

        let empty_ids = documents(&format!("bundle:ids:{id}/{file_path}#")).unwrap();
        assert!(!empty_ids.is_empty());
        assert!(documents(&format!("bundle:ids:{id}/{file_path}")).is_err());

        // Closure routing: malformed keys fail cleanly, valid closure decodes fewer bytes than
        // full, and repeating the same closure seed automatically skips already-decoded objects.
        assert!(documents(&format!("bundle:closure:{id}/{file_path}")).is_err());
        assert!(documents(&format!("bundle:closure:{id}/{file_path}#notanid")).is_err());
        assert!(documents(&format!("bundle:closure:{id}/{file_path}#1|badskip")).is_err());
        let arch = Archive::open_file(&path, 0, 0).unwrap();
        let full_docs = arch.documents(&file_path).unwrap();
        let go_id = full_docs.iter().find(|d| d.class_id == 1).unwrap().file_id;
        let first_closure = documents(&format!("bundle:closure:{id}/{file_path}#{go_id}")).unwrap();
        assert!(first_closure.len() < full_bytes.len());
        let repeat_closure =
            documents(&format!("bundle:closure:{id}/{file_path}#{go_id}")).unwrap();
        assert!(
            repeat_closure.len() < first_closure.len(),
            "repeating the same closure seed should skip already-decoded objects natively"
        );
        // Explicit `|skip` syntax is also accepted and honored.
        let explicit_skip =
            documents(&format!("bundle:closure:{id}/{file_path}#{go_id}|{go_id}")).unwrap();
        assert_eq!(explicit_skip, repeat_closure);

        close(id);
        assert!(documents(&format!("bundle:header:{id}/{file_path}")).is_err());
    }

    #[test]
    fn evict_all_caches_clears_open_bundle_indices_and_blocks_while_keeping_reads_working() {
        // 1. Lazy chunked bundle (>256 KiB): verify decoded block cache eviction and re-read.
        let payload: Vec<u8> = (0..(384 * 1024))
            .map(|i| ((i * 29 + 13) & 0xff) as u8)
            .collect();
        let raw_bundle = unbound_bundle::bundle::Bundle {
            unity_version: "6000.0.71f1".into(),
            files: vec![unbound_bundle::bundle::BundleFile {
                path: "CAB-evict-test".into(),
                flags: unbound_bundle::bundle::NODE_SERIALIZED,
                data: payload.clone(),
            }],
        }
        .write();
        let resp: serde_json::Value =
            serde_json::from_str(&open_owned(raw_bundle, 0).unwrap()).unwrap();
        let chunked_id = resp["id"].as_u64().unwrap();

        let before = read_stream_slice(chunked_id, "CAB-evict-test", 0, 64).unwrap();
        assert_eq!(before, &payload[..64]);
        let open_chunked = bundles()
            .lock()
            .unwrap()
            .get(&chunked_id)
            .cloned()
            .expect("chunked bundle registered");
        assert!(
            open_chunked.archive.cached_block_bytes() >= 128 * 1024,
            "expected >= 128 KiB cached before evict_all_caches"
        );

        let freed = evict_all_caches();
        assert!(freed >= 128 * 1024);
        assert_eq!(open_chunked.archive.cached_block_bytes(), 0);

        // Control: subsequent reads after cache eviction succeed transparently.
        let after = read_stream_slice(chunked_id, "CAB-evict-test", 128 * 1024, 64).unwrap();
        assert_eq!(after, &payload[128 * 1024..128 * 1024 + 64]);
        close(chunked_id);

        // 2. Real serialized UnityFS fixture: verify SerializedFileIndex cache clears and rebuilds.
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/assetbundles/Reference/bundles/lz4/things");
        if !path.is_file() {
            return;
        }
        let resp_str = open_file(&path.to_string_lossy(), 0, 0, None).unwrap();
        let resp: serde_json::Value = serde_json::from_str(&resp_str).unwrap();
        let id = resp["id"].as_u64().unwrap();
        let file_path = resp["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["serialized"].as_bool() == Some(true))
            .unwrap()["path"]
            .as_str()
            .unwrap()
            .to_string();

        let header_before = documents(&format!("bundle:header:{id}/{file_path}")).unwrap();
        let open_fixture = bundles()
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .expect("fixture bundle registered");
        assert!(
            open_fixture.cached_serialized_index_count() >= 1,
            "reading bundle:header should populate SerializedFileIndex cache"
        );

        let trim_reply: serde_json::Value = serde_json::from_str(&trim_caches_request()).unwrap();
        assert!(trim_reply["freedBytes"].is_u64());
        assert_eq!(
            open_fixture.cached_serialized_index_count(),
            0,
            "trim_caches_request must evict open bundle SerializedFileIndex caches"
        );

        // Control: subsequent read rebuilds SerializedFileIndex and returns identical bytes.
        let header_after = documents(&format!("bundle:header:{id}/{file_path}")).unwrap();
        assert_eq!(header_after, header_before);
        assert!(open_fixture.cached_serialized_index_count() >= 1);

        close(id);
    }

    #[test]
    fn open_file_slice_request_reads_embedded_bundle_and_reports_crc_mismatch() {
        let payload: Vec<u8> = (0..(300 * 1024usize))
            .map(|i| ((i * 29 + (i >> 8)) & 0xff) as u8)
            .collect();
        let (raw, crc) = unbound_bundle::bundle::Bundle {
            unity_version: "6000.0.71f1".to_string(),
            files: vec![unbound_bundle::bundle::BundleFile {
                path: "CAB-apk-slice".to_string(),
                flags: 0,
                data: payload.clone(),
            }],
        }
        .write_with_compression(2, false)
        .unwrap();

        let prefix = b"SIMULATED-APK-PREFIX-0123456789";
        let suffix = b"SIMULATED-APK-SUFFIX-9876543210";
        let path = std::env::temp_dir().join(format!(
            "unbound_mobile_bundle_slice_{}.apk",
            std::process::id()
        ));
        let mut container = Vec::with_capacity(prefix.len() + raw.len() + suffix.len());
        container.extend_from_slice(prefix);
        container.extend_from_slice(&raw);
        container.extend_from_slice(suffix);
        std::fs::write(&path, &container).unwrap();

        let file = std::fs::File::open(&path).unwrap();
        let reply = open_file_slice_request(file, prefix.len() as u64, raw.len() as u64, crc, true)
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&reply).unwrap();
        let id = parsed["id"].as_u64().unwrap();
        let slice = read_stream_slice(id, "CAB-apk-slice", 128 * 1024 - 16, 64).unwrap();
        assert_eq!(slice, &payload[128 * 1024 - 16..128 * 1024 + 48]);
        close(id);

        // Control: CRC mismatch with report_crc=true returns structured JSON without erroring.
        let file_bad = std::fs::File::open(&path).unwrap();
        let bad_reply = open_file_slice_request(
            file_bad,
            prefix.len() as u64,
            raw.len() as u64,
            crc ^ 1,
            true,
        )
        .unwrap();
        let bad_json: serde_json::Value = serde_json::from_str(&bad_reply).unwrap();
        assert_eq!(
            bad_json["crcMismatch"]["expected"].as_u64(),
            Some((crc ^ 1) as u64)
        );
        assert_eq!(bad_json["crcMismatch"]["actual"].as_u64(), Some(crc as u64));

        let _ = std::fs::remove_file(&path);
    }
}
