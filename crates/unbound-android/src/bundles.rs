//! Runtime UnityFS AssetBundle loader for the standalone Android player (`bundle-open`,
//! `bundle-close`, `bundle-cache-form`, and `bundle:<id>/<file>` serialized document reads).
//!
//! Uses `unbound_bundle::bundle::Bundle` (LZ4 / LZ4HC / LZMA / uncompressed blocks + CRC-32 check
//! + binary `SerializedFile` decoding) so Addressables, Localization tables, and direct
//! `AssetBundle.LoadFromFile*` / `LoadFromMemory*` / `UnityWebRequestAssetBundle` loads match
//! desktop Unbound without duplicating archive parsing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result, bail};
use serde_json::json;
use unbound_bundle::bundle::{Bundle, CrcMismatch, NODE_SERIALIZED, cache_form};

fn bundles() -> &'static Mutex<HashMap<u64, Arc<Bundle>>> {
    static BUNDLES: OnceLock<Mutex<HashMap<u64, Arc<Bundle>>>> = OnceLock::new();
    BUNDLES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn next_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Opens a UnityFS archive from bytes, registers it under a fresh handle id, and returns the
/// JSON response expected by `UnityEngine.AssetBundle` (`id`, `files`, `unityVersion`).
pub fn open(data: &[u8], crc: u32) -> Result<String> {
    let bundle = Bundle::parse_with_crc(data, crc)?;
    let files: Vec<_> = bundle
        .files
        .iter()
        .map(|f| {
            json!({
                "path": f.path,
                "serialized": (f.flags & NODE_SERIALIZED) != 0,
            })
        })
        .collect();
    let id = next_id();
    let version = bundle.unity_version.clone();
    bundles()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id, Arc::new(bundle));
    Ok(json!({ "id": id, "files": files, "unityVersion": version }).to_string())
}

/// Normalizes a bundle path passed by C# (`file://...` URIs, backslashes, or extracted-dir
/// relative paths).
fn resolve_bundle_path(raw: &str, data_dir: Option<&Path>) -> PathBuf {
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

fn percent_decode(input: &str) -> Option<String> {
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

pub fn open_file(path: &str, offset: u64, crc: u32, data_dir: Option<&Path>) -> Result<String> {
    let resolved = resolve_bundle_path(path, data_dir);
    let data = std::fs::read(&resolved)
        .with_context(|| format!("Unable to open archive file: {}", resolved.display()))?;
    let start = usize::try_from(offset).context("the offset lies past the file's end")?;
    let slice = data
        .get(start..)
        .context("the offset lies past the file's end")?;
    open(slice, crc)
}

pub fn close(id: u64) {
    bundles()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&id);
}

/// Copies a byte range `[offset..offset+size]` from an entry inside an open AssetBundle (used for
/// FSB5 `.resource` audio streams referenced by `AudioClip.ReadSerialized`).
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
    let entry = bundle
        .files
        .iter()
        .find(|f| {
            f.path == stream_name
                || f.path
                    .rsplit('/')
                    .next()
                    .is_some_and(|base| base == stream_name)
        })
        .with_context(|| format!("stream '{stream_name}' not found in AssetBundle {bundle_id}"))?;
    let end = offset
        .checked_add(size)
        .context("AssetBundle stream slice overflow")?;
    let slice = entry
        .data
        .get(offset..end)
        .with_context(|| format!("stream '{stream_name}' slice {offset}..{end} out of bounds"))?;
    Ok(slice.to_vec())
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
            open(&bytes, r.crc)
        }
        _ => bail!("bundle-open needs a path or data"),
    };
    match opened {
        Err(error) if r.report_crc => match error.downcast_ref::<CrcMismatch>() {
            Some(m) => Ok(json!({
                "crcMismatch": { "expected": m.expected, "actual": m.actual }
            })
            .to_string()),
            None => Err(error),
        },
        other => other,
    }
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

/// Loads and binary-encodes the documents of a serialized file inside an open bundle
/// (`key` is `<id>/<file>` or `bundle:<id>/<file>`).
pub fn documents(key: &str) -> Result<Vec<u8>> {
    let key = key.strip_prefix("bundle:").unwrap_or(key);
    let (id_str, file) = key
        .split_once('/')
        .context("a bundle document key is bundle:<id>/<file>")?;
    let id: u64 = id_str.parse().context("a bundle id is a number")?;
    let bundle = bundles()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id)
        .cloned()
        .with_context(|| format!("bundle {id} is not loaded"))?;
    let docs = bundle.documents(file)?;
    Ok(unbound_scene::encode_documents(&docs))
}

pub(crate) fn decode_base64(input: &str) -> Result<Vec<u8>> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_bundle_path() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/assetbundles/Reference/bundles/lz4/things")
    }

    fn fixture_crc(path: &Path) -> u32 {
        let manifest = std::fs::read_to_string(path.with_extension("manifest")).unwrap();
        manifest
            .lines()
            .find_map(|l| l.strip_prefix("CRC: "))
            .expect("CRC line in manifest")
            .trim()
            .parse()
            .unwrap()
    }

    #[test]
    fn open_file_reads_documents_and_closes_cleanly() {
        let path = fixture_bundle_path();
        let crc = fixture_crc(&path);
        let req = json!({
            "path": path.to_string_lossy(),
            "crc": crc,
            "reportCrc": true,
        })
        .to_string();
        let resp: serde_json::Value =
            serde_json::from_str(&open_request(&req, None).unwrap()).unwrap();
        let id = resp["id"].as_u64().unwrap();
        assert!(id > 0);
        let files = resp["files"].as_array().unwrap();
        assert!(!files.is_empty());
        let serialized_file = files
            .iter()
            .find(|f| f["serialized"].as_bool() == Some(true))
            .expect("serialized file in bundle")["path"]
            .as_str()
            .unwrap();

        let encoded = documents(&format!("bundle:{id}/{serialized_file}")).unwrap();
        assert!(
            !encoded.is_empty(),
            "encoded bundle documents should be non-empty"
        );

        close_request(&json!({ "id": id }).to_string()).unwrap();
        assert!(documents(&format!("bundle:{id}/{serialized_file}")).is_err());
    }

    #[test]
    fn crc_mismatch_reports_expected_and_actual_without_registering() {
        let path = fixture_bundle_path();
        let crc = fixture_crc(&path);
        let req = json!({
            "path": format!("file://{}", path.to_string_lossy()),
            "crc": crc ^ 1,
            "reportCrc": true,
        })
        .to_string();
        let resp: serde_json::Value =
            serde_json::from_str(&open_request(&req, None).unwrap()).unwrap();
        assert_eq!(
            resp["crcMismatch"]["expected"].as_u64(),
            Some(u64::from(crc ^ 1))
        );
        assert_eq!(resp["crcMismatch"]["actual"].as_u64(), Some(u64::from(crc)));
    }

    #[test]
    fn open_from_base64_memory_round_trips() {
        let raw = std::fs::read(fixture_bundle_path()).unwrap();
        let b64 = crate::managed_host::base64_encode_pub(&raw);
        let req = json!({ "data": b64, "crc": 0 }).to_string();
        let resp: serde_json::Value =
            serde_json::from_str(&open_request(&req, None).unwrap()).unwrap();
        let id = resp["id"].as_u64().unwrap();
        assert!(id > 0);
        close(id);
    }

    #[test]
    fn cache_form_handles_lz4_and_uncompressed_and_rejects_bad_base64() {
        let src = fixture_bundle_path();
        let src_len = std::fs::metadata(&src).unwrap().len();
        let tmp_dir =
            std::env::temp_dir().join(format!("unbound_bundle_cache_test_{}", std::process::id()));
        let dst_lz4 = tmp_dir.join("kept_lz4.bundle");
        let dst_raw = tmp_dir.join("uncompressed.bundle");

        // Fixture is already LZ4: compress=true keeps bytes verbatim and required == src_len.
        let r1: serde_json::Value = serde_json::from_str(
            &cache_form_request(
                &json!({
                    "source": src.to_string_lossy(),
                    "dest": dst_lz4.to_string_lossy(),
                    "compress": true,
                })
                .to_string(),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(r1["rewritten"].as_bool(), Some(false));
        assert_eq!(r1["required"].as_u64(), Some(src_len));

        // compress=false rewrites LZ4 into uncompressed streamed blocks.
        let r2: serde_json::Value = serde_json::from_str(
            &cache_form_request(
                &json!({
                    "source": src.to_string_lossy(),
                    "dest": dst_raw.to_string_lossy(),
                    "compress": false,
                })
                .to_string(),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(r2["rewritten"].as_bool(), Some(true));
        let rewritten_bytes = std::fs::read(&dst_raw).unwrap();
        let layout = unbound_bundle::bundle::Layout::read(&rewritten_bytes).unwrap();
        assert!(layout.blocks.iter().all(|b| (b.flags & 0x3f) == 0));

        // Strict base64 padding checks.
        assert!(decode_base64("====").is_err());
        assert!(decode_base64("A===").is_err());
        assert!(decode_base64("AA=A").is_err());
        assert!(decode_base64("AA==AAAA").is_err());
        assert_eq!(decode_base64("SGVsbG8=").unwrap(), b"Hello");

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
