//! Runtime Unity AssetBundle loader for iOS (`bundle-open`, `bundle-close`, `bundle-cache-form`,
//! and `bundle:<id>/<file>` binary document decoding) powered by `unbound-assets::bundle`
//! (uncompressed, LZ4, LZ4HC, and LZMA UnityFS archives).
use anyhow::{Context, Result, bail};
use serde_json::json;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use unbound_assets::bundle::{Bundle, CrcMismatch, NODE_SERIALIZED};

fn bundles() -> &'static Mutex<HashMap<u64, Arc<Bundle>>> {
    static BUNDLES: OnceLock<Mutex<HashMap<u64, Arc<Bundle>>>> = OnceLock::new();
    BUNDLES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Dispatches an iOS native control call (`bundle-open`, `bundle-close`, `bundle-cache-form`,
/// and `audio-*` control calls).
pub fn handle_native_call(method: &str, request: &str) -> Result<String> {
    if let Some(audio_res) = crate::audio::handle_audio_call(method, request) {
        return audio_res;
    }
    match method {
        "bundle-open" => open_bundle_request(request),
        "bundle-close" => close_bundle_request(request),
        "bundle-cache-form" => bundle_cache_form_request(request),
        "model-mesh" => model_mesh_request(request),
        "model-messages" => Ok("{\"errors\":[]}".to_string()),
        "upload-model-mesh" => Ok("{}".to_string()),
        other => bail!("unsupported iOS native call '{other}'"),
    }
}

fn model_mesh_request(request: &str) -> Result<String> {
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
    let data_dir = crate::gfx::bundle_data_dir();
    let path = data_dir
        .join("unbound/assets/models")
        .join(format!("{guid}.umdl"));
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

/// Opens an AssetBundle from bytes with optional CRC verification.
pub fn open(data: &[u8], crc: u32) -> Result<String> {
    let bundle = Bundle::parse_with_crc(data, crc)?;
    let files: Vec<_> = bundle
        .files
        .iter()
        .map(|f| json!({ "path": f.path, "serialized": f.flags & NODE_SERIALIZED != 0 }))
        .collect();
    let id = next_id();
    let version = bundle.unity_version.clone();
    bundles()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(id, Arc::new(bundle));
    Ok(json!({ "id": id, "files": files, "unityVersion": version }).to_string())
}

/// Opens an AssetBundle from a file path starting at byte `offset`.
pub fn open_file(path: &str, offset: u64, crc: u32) -> Result<String> {
    let data =
        std::fs::read(path).with_context(|| format!("Unable to open archive file: {path}"))?;
    let data = data
        .get(offset as usize..)
        .context("the offset lies past the file's end")?;
    open(data, crc)
}

/// Unloads an open AssetBundle by id.
pub fn close(id: u64) {
    bundles()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(&id);
}

/// Reads a byte slice from a raw resource stream (e.g. `.resS` / `.resource` FSB5 bank) inside
/// an open AssetBundle.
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

/// Decodes a serialized file inside a loaded AssetBundle (or a packed `.umdl` model container
/// when `key` begins with `"umdl:"`) into `YBinary` encoded documents.
/// `key` may be `"umdl:<rel_path>"`, `"bundle:<id>/<file>"`, or `"<id>/<file>"`.
pub fn load_documents(key: &str) -> Result<Vec<u8>> {
    if let Some(rel) = key.strip_prefix("umdl:") {
        let clean = rel.trim_start_matches('/');
        if clean.contains("..") {
            bail!("invalid umdl path");
        }
        let data_dir = crate::gfx::bundle_data_dir();
        let path = data_dir.join("unbound").join(clean);
        return unbound_bundle::umesh::read_docs_blob_from_file(&path)
            .with_context(|| format!("reading packed model documents from {}", path.display()));
    }
    let trimmed = key.strip_prefix("bundle:").unwrap_or(key);
    let (id_str, file) = trimmed
        .split_once('/')
        .context("a bundle document key is bundle:<id>/<file>")?;
    let id: u64 = id_str.parse().context("a bundle id is a number")?;
    let bundle = bundles()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&id)
        .cloned()
        .with_context(|| format!("bundle {id} is not loaded"))?;
    let docs = bundle.documents(file)?;
    Ok(unbound_scene::encode_documents(&docs))
}

fn open_bundle_request(request: &str) -> Result<String> {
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
        (Some(path), _) => open_file(&path, r.offset, r.crc),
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

fn close_bundle_request(request: &str) -> Result<String> {
    #[derive(serde::Deserialize)]
    struct Request {
        id: u64,
    }
    let r: Request = serde_json::from_str(request)?;
    close(r.id);
    Ok("{}".to_string())
}

fn bundle_cache_form_request(request: &str) -> Result<String> {
    #[derive(serde::Deserialize)]
    struct Request {
        source: String,
        dest: String,
        #[serde(default)]
        compress: bool,
    }
    let r: Request = serde_json::from_str(request)?;
    let _ = r.compress;
    let data =
        std::fs::read(&r.source).with_context(|| format!("reading the download {}", r.source))?;
    // Validate the archive before writing it into the cache directory.
    let _ = Bundle::parse(&data)?;
    if let Some(parent) = std::path::Path::new(&r.dest).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(&r.dest, &data).with_context(|| format!("writing {}", r.dest))?;
    Ok(json!({ "required": data.len() as u64, "rewritten": false }).to_string())
}

fn decode_base64(input: &str) -> Result<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if bytes.len() % 4 != 0 {
        bail!("invalid base64 length");
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    for chunk in bytes.chunks_exact(4) {
        let a = val(chunk[0]).context("invalid base64 character")?;
        let b = val(chunk[1]).context("invalid base64 character")?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2]).context("invalid base64 character")?;
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3]).context("invalid base64 character")?;
                out.push((c << 6) | d);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_open_load_documents_and_close_lz4_and_lzma() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/assetbundles/Reference/bundles");
        for kind in ["lz4", "lzma"] {
            let path = root.join(kind).join("things");
            if !path.is_file() {
                continue;
            }
            let req = json!({ "path": path.to_string_lossy() }).to_string();
            let resp_str = handle_native_call("bundle-open", &req).unwrap();
            let resp: serde_json::Value = serde_json::from_str(&resp_str).unwrap();
            let id = resp["id"].as_u64().unwrap();
            let files = resp["files"].as_array().unwrap();
            let serialized = files
                .iter()
                .find(|f| f["serialized"].as_bool() == Some(true))
                .expect("at least one serialized file");
            let file_path = serialized["path"].as_str().unwrap();
            let doc_bytes = load_documents(&format!("bundle:{id}/{file_path}")).unwrap();
            assert!(
                !doc_bytes.is_empty(),
                "{kind} bundle should yield YBinary docs"
            );
            let close_req = json!({ "id": id }).to_string();
            handle_native_call("bundle-close", &close_req).unwrap();
            assert!(load_documents(&format!("bundle:{id}/{file_path}")).is_err());
        }
    }

    #[test]
    fn base64_decoder_roundtrips_standard_vectors() {
        assert_eq!(decode_base64("").unwrap(), b"");
        assert_eq!(decode_base64("SGVsbG8=").unwrap(), b"Hello");
        assert_eq!(decode_base64("Zm9vYmFy").unwrap(), b"foobar");
        assert_eq!(decode_base64("YQ==").unwrap(), b"a");
    }

    #[test]
    fn model_messages_and_umdl_validation_contracts() {
        // `model-messages` must return a JSON object with an `errors` array for Loading.cs.
        let msg = handle_native_call("model-messages", r#"{"guid":"abc"}"#).unwrap();
        let val: serde_json::Value = serde_json::from_str(&msg).unwrap();
        assert!(val.is_object(), "model-messages must return a JSON object");
        assert_eq!(val["errors"].as_array().map(Vec::len), Some(0));

        // Control: invalid/path-traversal model-mesh GUIDs must be rejected loudly.
        assert!(handle_native_call("model-mesh", r#"{"guid":"../etc/passwd","index":0}"#).is_err());
        assert!(handle_native_call("model-mesh", r#"{"guid":"","index":0}"#).is_err());

        // Roundtrip `.umdl` encoding/decoding via unbound_bundle::umesh.
        let docs_blob = b"YBIN_TEST_DOCS";
        let mesh0 = br#"{"name":"TestMesh","positions":[0,0,0,1,0,0,0,1,0]}"#;
        let encoded = unbound_bundle::umesh::encode(4300000, docs_blob, &[mesh0.to_vec()]).unwrap();
        let tmp = std::env::temp_dir().join("unbound_ios_umdl_test.umdl");
        std::fs::write(&tmp, &encoded).unwrap();
        let read_docs = unbound_bundle::umesh::read_docs_blob_from_file(&tmp).unwrap();
        let read_mesh = unbound_bundle::umesh::read_mesh_json_from_file(&tmp, 0).unwrap();
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(read_docs, docs_blob);
        assert_eq!(read_mesh, mesh0);
    }
}
