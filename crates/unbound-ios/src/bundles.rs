//! Thin iOS AssetBundle and `.umesh` dispatch adapter backed by `unbound_mobile_runtime::bundles`.

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{Mutex, OnceLock};

pub use unbound_mobile_runtime::bundles::{close, decode_base64, open, read_stream_slice};
use unbound_mobile_runtime::editor_resources::handle_editor_resource;
use unbound_mobile_runtime::sprite_geometry::{
    DecodedSpriteTexels, decode_png_or_jpeg_sprite_texels, decode_utex_sprite_texels,
    handle_sprite_geometry,
};

static TRACED_SPRITE_TEXELS: OnceLock<Mutex<Option<(String, DecodedSpriteTexels)>>> =
    OnceLock::new();

pub(crate) fn clear_sprite_texel_cache() -> usize {
    if let Some(cache) = TRACED_SPRITE_TEXELS.get()
        && let Some((_, texels)) = cache.lock().unwrap_or_else(|e| e.into_inner()).take()
    {
        return texels.rgba.as_ref().map_or(0, |b| b.len());
    }
    0
}

pub fn trim_native_caches() -> String {
    let sprite_bytes = clear_sprite_texel_cache();
    let cleared_subdoc = crate::resources::clear_subdoc_index_cache();
    let cleared_editor_resources = unbound_mobile_runtime::editor_resources::clear_cache();
    let open_freed = unbound_mobile_runtime::bundles::evict_all_caches();
    let global_freed = unbound_bundle::bundle::evict_global_block_cache();
    let bundle_freed = open_freed.saturating_add(global_freed);
    let freed = bundle_freed.saturating_add(sprite_bytes);
    json!({
        "freedBytes": freed,
        "openBundleBytes": open_freed,
        "blockCacheBytes": global_freed,
        "spriteTexelBytes": sprite_bytes,
        "clearedSubdocCache": cleared_subdoc,
        "clearedEditorResources": cleared_editor_resources,
    })
    .to_string()
}

pub(crate) fn resolve_ios_sprite_texels(guid_lower: &str) -> Result<DecodedSpriteTexels> {
    let cache = TRACED_SPRITE_TEXELS.get_or_init(|| Mutex::new(None));
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((cached_guid, texels)) = guard.as_ref()
            && cached_guid == guid_lower
        {
            return Ok(texels.clone());
        }
    }
    let path = crate::resources::lookup_packed_texture(guid_lower)
        .map(|m| m.full_path)
        .or_else(|| crate::resources::resolve_asset_raw_guid(guid_lower))
        .with_context(|| format!("sprite-geometry: texture guid `{guid_lower}` not found"))?;
    let bytes = std::fs::read(&path)
        .with_context(|| format!("sprite-geometry: reading {}", path.display()))?;
    let decoded = if unbound_bundle::utex::is_utex(&bytes) {
        decode_utex_sprite_texels(&bytes)?
    } else {
        decode_png_or_jpeg_sprite_texels(&bytes)
            .with_context(|| format!("sprite-geometry: decoding {}", path.display()))?
    };
    *cache.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((guid_lower.to_string(), decoded.clone()));
    Ok(decoded)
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
        "editor-resource" => handle_editor_resource(&data_dir, request, "iOS", |_, _| None),
        "sprite-geometry" => handle_sprite_geometry(request, resolve_ios_sprite_texels),
        "ime-state" => Ok(handle_ime_state()),
        "ime-request" => handle_ime_request(request),
        "bundle-open" => unbound_mobile_runtime::bundles::open_request(request, Some(&data_dir)),
        "bundle-close" => unbound_mobile_runtime::bundles::close_request(request),
        "bundle-trim-caches" | "trim-native-caches" => Ok(trim_native_caches()),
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
        let encoded = unbound_bundle::udoc::compress_lz4_envelope(
            unbound_mobile_runtime::editor_resources::BAKED_EDITOR_RESOURCES_MAGIC,
            &raw,
        )
        .unwrap();
        let baked_file =
            dir.join(unbound_mobile_runtime::editor_resources::BAKED_UI_THEME_REL_PATH);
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
                &serde_json::json!({
                    "guid": unbound_mobile_runtime::editor_resources::EDITOR_GUID,
                    "fileId": 202
                })
                .to_string(),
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
                &serde_json::json!({
                    "guid": unbound_mobile_runtime::editor_resources::EDITOR_GUID,
                    "fileId": 202,
                    "path": "a"
                })
                .to_string(),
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

    #[test]
    fn ios_rpc_sprite_geometry_traces_packed_utex_and_inline_rgba() {
        let _guard = crate::resources::TEST_INDEX_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!(
            "unbound-ios-sprite-geometry-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let tex_dir = dir.join("unbound/assets/textures");
        std::fs::create_dir_all(&tex_dir).unwrap();

        let size = 32u32;
        let mut rgba = vec![0u8; (size * size * 4) as usize];
        for y in 0..size as i32 {
            for x in 0..size as i32 {
                if (x - 16).abs() + (y - 16).abs() <= 10 {
                    let i = ((y as u32 * size + x as u32) * 4) as usize;
                    rgba[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
                }
            }
        }
        let guid = "dddddddddddddddddddddddddddddddd";
        let utex_bytes = unbound_bundle::utex::encode(
            unbound_bundle::utex::UtexFormat::Rgba8,
            true,
            size,
            size,
            &rgba,
        )
        .unwrap();
        std::fs::write(tex_dir.join(format!("{guid}.utex")), utex_bytes).unwrap();
        let index_json = json!({
            "textures": {
                guid: {
                    "pack_path": format!("assets/textures/{guid}.utex"),
                    "width": size,
                    "height": size,
                    "srgb": true
                }
            }
        });
        std::fs::write(
            dir.join("unbound/assets/index.json"),
            index_json.to_string(),
        )
        .unwrap();
        crate::resources::load_from_data_dir(&dir, "6000.0.71f1");

        // 1. Packed iOS .utex GUID resolves through lookup_packed_texture and traces tight mesh.
        let guid_req = json!({
            "guid": guid,
            "rect": [0.0, 0.0, 32.0, 32.0],
            "pivot": [0.5, 0.5],
            "pixelsPerUnit": 100.0,
            "extrude": 1,
            "tight": true,
            "physics": true,
        })
        .to_string();
        let guid_resp: Value =
            serde_json::from_str(&handle_native_call("sprite-geometry", &guid_req).unwrap())
                .unwrap();
        assert!(guid_resp["mesh"]["vertices"].as_array().unwrap().len() >= 4);
        assert!(guid_resp["mesh"]["triangles"].as_array().unwrap().len() >= 6);
        assert!(!guid_resp["physics"].as_array().unwrap().is_empty());

        // 2. Inline base64 RGBA request produces identical geometry.
        let inline_req = json!({
            "rgba": unbound_mobile_runtime::bundles::base64_encode(&rgba),
            "width": size,
            "height": size,
            "window": [0, 0, size, size],
            "rect": [0.0, 0.0, 32.0, 32.0],
            "pivot": [0.5, 0.5],
            "pixelsPerUnit": 100.0,
            "extrude": 1,
            "tight": true,
            "physics": true,
        })
        .to_string();
        let inline_resp: Value =
            serde_json::from_str(&handle_native_call("sprite-geometry", &inline_req).unwrap())
                .unwrap();
        assert_eq!(inline_resp, guid_resp);

        // 3. Unknown GUID fails cleanly.
        let missing_req = json!({
            "guid": "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
            "rect": [0.0, 0.0, 32.0, 32.0],
            "pivot": [0.5, 0.5],
            "pixelsPerUnit": 100.0,
            "extrude": 1,
            "tight": true,
            "physics": false,
        })
        .to_string();
        assert!(handle_native_call("sprite-geometry", &missing_req).is_err());

        // 4. `bundle-trim-caches` evicts TRACED_SPRITE_TEXELS while keeping subsequent traces working.
        let trim_resp: Value =
            serde_json::from_str(&handle_native_call("bundle-trim-caches", "{}").unwrap()).unwrap();
        assert_eq!(
            trim_resp["spriteTexelBytes"].as_u64(),
            Some((size * size * 4) as u64)
        );
        assert!(trim_resp["freedBytes"].as_u64().unwrap_or(0) >= (size * size * 4) as u64);
        let second_trim: Value =
            serde_json::from_str(&handle_native_call("trim-native-caches", "{}").unwrap()).unwrap();
        assert_eq!(second_trim["spriteTexelBytes"].as_u64(), Some(0));
        // Control: sprite-geometry still resolves after cache eviction.
        let after_trim_resp: Value =
            serde_json::from_str(&handle_native_call("sprite-geometry", &guid_req).unwrap())
                .unwrap();
        assert_eq!(after_trim_resp, guid_resp);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
