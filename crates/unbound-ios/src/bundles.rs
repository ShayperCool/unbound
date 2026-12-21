//! Thin iOS AssetBundle and `.umesh` dispatch adapter backed by `unbound_mobile_runtime::bundles`.

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

pub use unbound_mobile_runtime::bundles::{close, decode_base64, open, read_stream_slice};

/// Built-in GUID for `unity editor resources`, matching `unbound_runtime::editor_resources::EDITOR_GUID`.
const EDITOR_GUID: &str = "0000000000000000d000000000000000";
/// Relative path under `<Data>/` where standalone builds stage the baked UI Toolkit default theme.
const BAKED_UI_THEME_REL_PATH: &str = "Resources/ui_default_theme.bin";
const BAKED_EDITOR_RESOURCES_MAGIC: &[u8; 4] = b"UER1";
const MAX_BAKED_EDITOR_RESOURCES_BYTES: usize = 64 * 1024 * 1024;

#[derive(Deserialize)]
struct BakedEditorResourcesData {
    paths: BTreeMap<String, (i64, i32)>,
    objects: BTreeMap<i64, Value>,
}

struct BakedEditorResources {
    paths: HashMap<String, (i64, i32)>,
    names: HashMap<String, (i64, i32)>,
    objects: HashMap<i64, Value>,
}

struct CachedBakedEditorResources {
    path: PathBuf,
    len: u64,
    modified: Option<SystemTime>,
    data: Arc<BakedEditorResources>,
}

static BAKED_EDITOR_RESOURCES_CACHE: OnceLock<Mutex<Option<CachedBakedEditorResources>>> =
    OnceLock::new();

fn baked_editor_resources_path(data_dir: &Path) -> Option<PathBuf> {
    let primary = data_dir.join(BAKED_UI_THEME_REL_PATH);
    if primary.is_file() {
        return Some(primary);
    }
    let under_unbound = data_dir.join("unbound").join(BAKED_UI_THEME_REL_PATH);
    if under_unbound.is_file() {
        return Some(under_unbound);
    }
    None
}

fn load_baked_editor_resources(data_dir: &Path) -> Result<Option<Arc<BakedEditorResources>>> {
    let Some(baked_path) = baked_editor_resources_path(data_dir) else {
        return Ok(None);
    };
    let meta = std::fs::metadata(&baked_path)
        .with_context(|| format!("reading metadata of {}", baked_path.display()))?;
    let len = meta.len();
    let modified = meta.modified().ok();

    let cache = BAKED_EDITOR_RESOURCES_CACHE.get_or_init(|| Mutex::new(None));
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = guard.as_ref()
            && cached.path == baked_path
            && cached.len == len
            && cached.modified == modified
        {
            return Ok(Some(Arc::clone(&cached.data)));
        }
    }

    let bytes =
        std::fs::read(&baked_path).with_context(|| format!("reading {}", baked_path.display()))?;
    let raw = unbound_bundle::udoc::decompress_lz4_envelope(
        BAKED_EDITOR_RESOURCES_MAGIC,
        &bytes,
        MAX_BAKED_EDITOR_RESOURCES_BYTES,
    )
    .with_context(|| format!("decoding {}", baked_path.display()))?;
    let parsed: BakedEditorResourcesData = serde_json::from_slice(&raw)
        .with_context(|| format!("parsing {}", baked_path.display()))?;

    let mut names = HashMap::new();
    for (path, &pair) in &parsed.paths {
        let file = path.rsplit('/').next().unwrap_or(path);
        let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
        names.entry(stem.to_string()).or_insert(pair);
    }

    let data = Arc::new(BakedEditorResources {
        paths: parsed.paths.into_iter().collect(),
        names,
        objects: parsed.objects.into_iter().collect(),
    });
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(CachedBakedEditorResources {
        path: baked_path,
        len,
        modified,
        data: Arc::clone(&data),
    });
    Ok(Some(data))
}

fn handle_editor_resource(data_dir: &Path, request: &str) -> Result<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Request {
        path: Option<String>,
        path_id: Option<i64>,
        name: Option<String>,
        guid: Option<String>,
        file_id: Option<i64>,
    }

    let r: Request = serde_json::from_str(request)?;
    let baked = load_baked_editor_resources(data_dir)?;

    if let Some(guid) = r.guid {
        anyhow::ensure!(
            r.path.is_none() && r.path_id.is_none(),
            "an editor resource request by guid takes a fileId, not a path or a path id"
        );
        let file_id = r
            .file_id
            .context("an editor resource request by guid needs a fileId")?;
        if !guid.eq_ignore_ascii_case(EDITOR_GUID) {
            bail!("built-in editor resource guid `{guid}` is not bundled on iOS");
        }
        let obj = baked
            .as_deref()
            .and_then(|b| b.objects.get(&file_id))
            .with_context(|| format!("baked editor resource object {file_id} not found"))?;
        return Ok(obj.to_string());
    }
    if let Some(path) = r.path {
        let key = path.replace('\\', "/").to_lowercase();
        let reply = match baked.as_deref().and_then(|b| b.paths.get(&key)) {
            Some(&(id, class_id)) => json!({ "pathId": id, "classId": class_id }),
            None => Value::Null,
        };
        return Ok(reply.to_string());
    }
    if let Some(name) = r.name {
        let key = name.to_lowercase();
        let reply = match baked.as_deref().and_then(|b| b.names.get(&key)) {
            Some(&(id, class_id)) => json!({ "pathId": id, "classId": class_id }),
            None => Value::Null,
        };
        return Ok(reply.to_string());
    }
    let id = r
        .path_id
        .context("an editor resource request needs a path or a path id")?;
    let obj = baked
        .as_deref()
        .and_then(|b| b.objects.get(&id))
        .with_context(|| format!("baked editor resource object {id} not found"))?;
    Ok(obj.to_string())
}

fn handle_ime_state() -> String {
    json!({
        "available": false,
        "silent": true,
        "composition": "",
        "cursor": Value::Null,
        "selected": false,
    })
    .to_string()
}

fn handle_ime_request(request: &str) -> Result<String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ImeRequest {
        #[allow(dead_code)]
        enabled: bool,
        position: [f32; 2],
    }
    let r: ImeRequest = serde_json::from_str(request)?;
    if !r.position.iter().all(|v| v.is_finite()) {
        bail!("ime-request: the position {:?} is not finite", r.position);
    }
    Ok("{}".to_string())
}

/// Dispatches an iOS native control call (`bundle-open`, `bundle-close`, `bundle-cache-form`,
/// `model-mesh`, `model-messages`, `upload-model-mesh`, `editor-resource`, `ime-state`,
/// `ime-request`, and `audio-*`).
pub fn handle_native_call(method: &str, request: &str) -> Result<String> {
    if let Some(audio_res) = crate::audio::handle_audio_call(method, request) {
        return audio_res;
    }
    let data_dir = crate::resources::bundle_data_dir();
    match method {
        "editor-resource" => handle_editor_resource(&data_dir, request),
        "ime-state" => Ok(handle_ime_state()),
        "ime-request" => handle_ime_request(request),
        "bundle-open" => unbound_mobile_runtime::bundles::open_request(request, Some(&data_dir)),
        "bundle-close" => unbound_mobile_runtime::bundles::close_request(request),
        "bundle-cache-form" => unbound_mobile_runtime::bundles::cache_form_request(request),
        "model-mesh" => {
            let models_dir = data_dir.join("unbound/assets/models");
            unbound_mobile_runtime::bundles::model_mesh_request(request, &models_dir)
        }
        "upload-model-mesh" => {
            #[derive(serde::Deserialize)]
            struct UploadModelMeshReq {
                handle: u64,
                guid: String,
                #[serde(default)]
                index: usize,
            }
            let models_dir = data_dir.join("unbound/assets/models");
            let uploaded = serde_json::from_str::<UploadModelMeshReq>(request)
                .map_err(anyhow::Error::from)
                .and_then(|r| {
                    let guid = r.guid.to_ascii_lowercase();
                    let umesh_path = models_dir.join(format!("{guid}.umesh"));
                    let payload =
                        unbound_bundle::umesh::read_mesh_payload_from_file(&umesh_path, r.index)?;
                    let owned = unbound_render::ffi::parse_umesh_payload_to_owned_mesh(
                        &payload,
                        unbound_mobile_runtime::bundles::decode_base64,
                    )?;
                    crate::unified_render::upload_imported_mesh(r.handle, owned);
                    Ok(())
                });
            match uploaded {
                Ok(()) => Ok("{}".to_string()),
                Err(err) => {
                    crate::ios_log_error(&format!("upload-model-mesh fallback ({err:#})"));
                    Ok("false".to_string())
                }
            }
        }
        "lighting-data" => unbound_mobile_runtime::lighting::lighting_data_request(
            request,
            crate::resources::resolve_asset_raw_guid,
        ),
        other => {
            if let Some(common_res) =
                unbound_mobile_runtime::rpc::handle_common_mobile_call(other, request)
            {
                return common_res;
            }
            crate::ios_log_error(&format!("unsupported iOS native RPC method: {other}"));
            anyhow::bail!("unsupported iOS native RPC method: {other}")
        }
    }
}

/// Opens an AssetBundle from a file path starting at byte `offset`.
pub fn open_file(path: &str, offset: u64, crc: u32) -> Result<String> {
    let data_dir = crate::resources::bundle_data_dir();
    unbound_mobile_runtime::bundles::open_file(path, offset, crc, Some(&data_dir))
}

/// Decodes a serialized file inside a loaded AssetBundle (or a packed `.umesh` model container
/// when `key` begins with `"umesh:"`) into `YBinary` encoded documents.
pub fn load_documents(key: &str) -> Result<Vec<u8>> {
    if key.starts_with("umesh:") {
        let unbound_dir = crate::resources::bundle_data_dir().join("unbound");
        return unbound_mobile_runtime::bundles::load_umesh_documents(key, &unbound_dir);
    }
    unbound_mobile_runtime::bundles::documents(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
            assert!(!doc_bytes.is_empty());
            let close_req = json!({ "id": id }).to_string();
            handle_native_call("bundle-close", &close_req).unwrap();
            assert!(load_documents(&format!("bundle:{id}/{file_path}")).is_err());
        }
    }

    #[test]
    fn model_messages_and_umesh_validation_contracts() {
        let msg = handle_native_call("model-messages", r#"{"guid":"abc"}"#).unwrap();
        let val: serde_json::Value = serde_json::from_str(&msg).unwrap();
        assert!(val.is_object());
        assert_eq!(val["errors"].as_array().map(Vec::len), Some(0));
        assert_eq!(val["warnings"].as_array().map(Vec::len), Some(0));
        assert!(handle_native_call("model-mesh", r#"{"guid":"../etc/passwd","index":0}"#).is_err());
        assert!(handle_native_call("model-mesh", r#"{"guid":"","index":0}"#).is_err());
    }

    #[test]
    fn unknown_ios_rpc_fails_explicitly_and_clipboard_and_upload_model_mesh_work() {
        let err = handle_native_call("nonexistent-ios-rpc", "{}").unwrap_err();
        assert!(
            err.to_string().contains("unsupported iOS native RPC"),
            "unexpected error: {err:#}"
        );

        handle_native_call("clipboard-set", r#"{"text":"ios-clip"}"#).unwrap();
        let clip: serde_json::Value =
            serde_json::from_str(&handle_native_call("clipboard-get", "{}").unwrap()).unwrap();
        assert_eq!(clip["text"], "ios-clip");

        // Valid .umesh upload returns "{}" instead of hardcoded "false".
        let _guard = crate::resources::TEST_INDEX_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("unbound-ios-umesh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let models_dir = dir.join("unbound/assets/models");
        std::fs::create_dir_all(&models_dir).unwrap();
        let guid = "1234567890abcdef1234567890abcdef";
        let pos: Vec<u8> = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
            .iter()
            .flat_map(|f| f.to_le_bytes())
            .collect();
        let idx: Vec<u8> = [0u32, 1, 2].iter().flat_map(|i| i.to_le_bytes()).collect();
        let mesh_json = serde_json::json!({
            "positions": unbound_mobile_runtime::bundles::base64_encode(&pos),
            "submeshes": [unbound_mobile_runtime::bundles::base64_encode(&idx)],
        })
        .to_string();
        let umesh_bytes =
            unbound_bundle::umesh::encode(100000, &[0u8; 4], &[mesh_json.into_bytes()]).unwrap();
        std::fs::write(models_dir.join(format!("{guid}.umesh")), umesh_bytes).unwrap();
        crate::resources::load_from_data_dir(&dir, "6000.0.71f1");

        let uploaded = handle_native_call(
            "upload-model-mesh",
            &serde_json::json!({ "handle": 7, "guid": guid, "index": 0 }).to_string(),
        )
        .unwrap();
        assert_eq!(uploaded, "{}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ime_state_and_ime_request_match_desktop_contract() {
        let state_str = handle_native_call("ime-state", "{}").unwrap();
        let state: serde_json::Value = serde_json::from_str(&state_str).unwrap();
        assert_eq!(state["available"], false);
        assert_eq!(state["silent"], true);
        assert_eq!(state["composition"], "");
        assert!(state["cursor"].is_null());
        assert_eq!(state["selected"], false);

        assert_eq!(
            handle_native_call("ime-request", r#"{"enabled":true,"position":[12.5,24.0]}"#)
                .unwrap(),
            "{}"
        );
        // Malformed / unknown-field requests must fail explicitly.
        assert!(handle_native_call("ime-request", r#"{"enabled":true,"extra":1}"#).is_err());
        assert!(handle_native_call("ime-request", r#"{"enabled":true}"#).is_err());
    }

    #[test]
    fn editor_resource_resolves_baked_ui_theme_and_handles_absent_bundle() {
        let _guard = crate::resources::TEST_INDEX_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir =
            std::env::temp_dir().join(format!("unbound-ios-editor-res-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::resources::load_from_data_dir(&dir, "6000.0.71f1");

        // Without a baked theme file, path/name lookups return JSON null (not "unsupported RPC"),
        // while direct pathId lookups report missing object.
        assert_eq!(
            handle_native_call(
                "editor-resource",
                r#"{"path":"StyleSheets/Generated/Default.tss.asset"}"#,
            )
            .unwrap(),
            "null"
        );
        assert_eq!(
            handle_native_call("editor-resource", r#"{"name":"default.tss"}"#).unwrap(),
            "null"
        );
        assert!(handle_native_call("editor-resource", r#"{"pathId":101}"#).is_err());

        // Stage a valid UER1 baked UI default theme under Data/Resources/ui_default_theme.bin.
        let payload = serde_json::json!({
            "paths": {
                "stylesheets/generated/default.tss.asset": [101, 114],
                "builtin skins/darkskin/images/toggle on.png": [202, 28],
            },
            "objects": {
                "101": { "classId": 114, "fields": { "m_Name": "Default" } },
                "202": { "classId": 28, "fields": { "m_Name": "toggle on" } },
            }
        });
        let raw = serde_json::to_vec(&payload).unwrap();
        let encoded =
            unbound_bundle::udoc::compress_lz4_envelope(BAKED_EDITOR_RESOURCES_MAGIC, &raw)
                .unwrap();
        let baked_file = dir.join(BAKED_UI_THEME_REL_PATH);
        std::fs::create_dir_all(baked_file.parent().unwrap()).unwrap();
        std::fs::write(&baked_file, encoded).unwrap();

        // Case-insensitive + backslash path lookup returns {pathId, classId}.
        let by_path: serde_json::Value = serde_json::from_str(
            &handle_native_call(
                "editor-resource",
                r#"{"path":"StyleSheets\\Generated\\Default.tss.asset"}"#,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(by_path["pathId"], 101);
        assert_eq!(by_path["classId"], 114);

        // Bare stem name lookup matches desktop find_by_name semantics.
        let by_name: serde_json::Value = serde_json::from_str(
            &handle_native_call("editor-resource", r#"{"name":"Toggle On"}"#).unwrap(),
        )
        .unwrap();
        assert_eq!(by_name["pathId"], 202);
        assert_eq!(by_name["classId"], 28);

        // Missing path still returns null.
        assert_eq!(
            handle_native_call(
                "editor-resource",
                r#"{"path":"StyleSheets/DoesNotExist.uss"}"#
            )
            .unwrap(),
            "null"
        );

        // Direct pathId and EDITOR_GUID + fileId lookups return the baked object.
        let obj: serde_json::Value = serde_json::from_str(
            &handle_native_call("editor-resource", r#"{"pathId":101}"#).unwrap(),
        )
        .unwrap();
        assert_eq!(obj["classId"], 114);
        assert_eq!(obj["fields"]["m_Name"], "Default");

        let by_guid: serde_json::Value = serde_json::from_str(
            &handle_native_call(
                "editor-resource",
                &serde_json::json!({ "guid": EDITOR_GUID, "fileId": 202 }).to_string(),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(by_guid["classId"], 28);
        assert_eq!(by_guid["fields"]["m_Name"], "toggle on");

        // Invalid request combinations fail explicitly.
        assert!(
            handle_native_call(
                "editor-resource",
                &serde_json::json!({ "guid": EDITOR_GUID, "fileId": 202, "path": "a" }).to_string(),
            )
            .is_err()
        );
        assert!(
            handle_native_call(
                "editor-resource",
                r#"{"guid":"0000000000000000f000000000000000","fileId":10308}"#,
            )
            .is_err()
        );
        assert!(handle_native_call("editor-resource", "{}").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
