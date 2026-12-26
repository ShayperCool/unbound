//! Shared baked built-in & editor resource lookup (`Resources/ui_default_theme.bin`, `UER1`)
//! for mobile standalone runtimes (`unbound-android` and `unbound-ios`).
//!
//! Serves `editor-resource` RPC calls for UI Toolkit default theme assets (`EDITOR_GUID`) and
//! baked built-in resource records such as `GameSkin` of `unity default resources`
//! (`DEFAULT_GUID`) and `unity_builtin_extra` (`EXTRA_GUID`).

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

/// Built-in GUID for `unity editor resources`, matching `unbound_runtime::editor_resources::EDITOR_GUID`.
pub const EDITOR_GUID: &str = "0000000000000000d000000000000000";
/// Built-in GUID for `unity default resources`, matching `unbound_runtime::editor_resources::DEFAULT_GUID`.
pub const DEFAULT_GUID: &str = "0000000000000000e000000000000000";
/// Built-in GUID for `unity_builtin_extra`, matching `unbound_runtime::editor_resources::EXTRA_GUID`.
pub const EXTRA_GUID: &str = "0000000000000000f000000000000000";

/// Relative path under `<data_dir>/` (or APK `assets/unbound/`) for the baked built-in/editor
/// resource subset.
pub const BAKED_UI_THEME_REL_PATH: &str = "Resources/ui_default_theme.bin";
pub const BAKED_EDITOR_RESOURCES_MAGIC: &[u8; 4] = b"UER1";
pub const MAX_BAKED_EDITOR_RESOURCES_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default, Serialize, Deserialize)]
pub struct BakedEditorResourcesData {
    #[serde(default)]
    pub paths: BTreeMap<String, (i64, i32)>,
    #[serde(default)]
    pub objects: BTreeMap<i64, Value>,
    /// Additional built-in resource records keyed by lowercase built-in GUID (`DEFAULT_GUID`,
    /// `EXTRA_GUID`) -> `file_id` -> `{ "classId": i32, "fields": { ... } }`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub builtins: BTreeMap<String, BTreeMap<i64, Value>>,
}

struct BakedEditorResources {
    paths: HashMap<String, (i64, i32)>,
    names: HashMap<String, (i64, i32)>,
    objects: HashMap<i64, Value>,
    builtins: HashMap<String, HashMap<i64, Value>>,
}

struct CachedBakedEditorResources {
    data_dir: PathBuf,
    source_path: Option<PathBuf>,
    len: u64,
    modified: Option<SystemTime>,
    data: Arc<BakedEditorResources>,
}

static BAKED_EDITOR_RESOURCES_CACHE: OnceLock<Mutex<Option<CachedBakedEditorResources>>> =
    OnceLock::new();

/// Evicts the cached parsed `Resources/ui_default_theme.bin` tree from native RAM (for example on
/// mobile `LowMemory` trim). Subsequent `editor-resource` calls reload it lazily from disk/APK.
/// Returns `true` if a cached entry was released.
pub fn clear_cache() -> bool {
    BAKED_EDITOR_RESOURCES_CACHE
        .get()
        .and_then(|m| m.lock().ok())
        .and_then(|mut guard| guard.take())
        .is_some()
}

/// Returns whether a parsed baked editor-resources tree is currently retained in RAM.
pub fn is_cached() -> bool {
    BAKED_EDITOR_RESOURCES_CACHE
        .get()
        .and_then(|m| m.lock().ok())
        .is_some_and(|guard| guard.is_some())
}

fn baked_editor_resources_disk_path(data_dir: &Path) -> Option<PathBuf> {
    if data_dir.as_os_str().is_empty() {
        return None;
    }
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

fn decode_baked_editor_resources(bytes: &[u8], label: &str) -> Result<Arc<BakedEditorResources>> {
    let raw = unbound_bundle::udoc::decompress_lz4_envelope(
        BAKED_EDITOR_RESOURCES_MAGIC,
        bytes,
        MAX_BAKED_EDITOR_RESOURCES_BYTES,
    )
    .with_context(|| format!("decoding {label}"))?;
    let parsed: BakedEditorResourcesData =
        serde_json::from_slice(&raw).with_context(|| format!("parsing {label}"))?;
    let mut names = HashMap::new();
    for (path, &pair) in &parsed.paths {
        let file = path.rsplit('/').next().unwrap_or(path);
        let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
        names.entry(stem.to_string()).or_insert(pair);
    }
    let builtins = parsed
        .builtins
        .into_iter()
        .map(|(guid, objs)| (guid.to_ascii_lowercase(), objs.into_iter().collect()))
        .collect();
    Ok(Arc::new(BakedEditorResources {
        paths: parsed.paths.into_iter().collect(),
        names,
        objects: parsed.objects.into_iter().collect(),
        builtins,
    }))
}

fn load_baked_editor_resources<F>(
    data_dir: &Path,
    fallback_read: F,
) -> Result<Option<Arc<BakedEditorResources>>>
where
    F: FnOnce(&str, &Path) -> Option<Vec<u8>>,
{
    let cache = BAKED_EDITOR_RESOURCES_CACHE.get_or_init(|| Mutex::new(None));

    if let Some(baked_path) = baked_editor_resources_disk_path(data_dir) {
        let meta = std::fs::metadata(&baked_path)
            .with_context(|| format!("reading metadata of {}", baked_path.display()))?;
        let len = meta.len();
        let modified = meta.modified().ok();
        {
            let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(cached) = guard.as_ref()
                && cached.data_dir == data_dir
                && cached.source_path.as_deref() == Some(baked_path.as_path())
                && cached.len == len
                && cached.modified == modified
            {
                return Ok(Some(Arc::clone(&cached.data)));
            }
        }
        let bytes = std::fs::read(&baked_path)
            .with_context(|| format!("reading {}", baked_path.display()))?;
        let data = decode_baked_editor_resources(&bytes, &baked_path.display().to_string())?;
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(CachedBakedEditorResources {
            data_dir: data_dir.to_path_buf(),
            source_path: Some(baked_path),
            len,
            modified,
            data: Arc::clone(&data),
        });
        return Ok(Some(data));
    }

    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = guard.as_ref()
            && cached.data_dir == data_dir
            && cached.source_path.is_none()
        {
            return Ok(Some(Arc::clone(&cached.data)));
        }
    }
    let primary = data_dir.join(BAKED_UI_THEME_REL_PATH);
    let Some(bytes) = fallback_read(BAKED_UI_THEME_REL_PATH, &primary) else {
        return Ok(None);
    };
    let len = bytes.len() as u64;
    let data = decode_baked_editor_resources(&bytes, BAKED_UI_THEME_REL_PATH)?;
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(CachedBakedEditorResources {
        data_dir: data_dir.to_path_buf(),
        source_path: None,
        len,
        modified: None,
        data: Arc::clone(&data),
    });
    Ok(Some(data))
}

/// Handles an `editor-resource` JSON RPC request from managed code against the baked `UER1` bundle
/// in `data_dir` (or read via `fallback_read`, such as Android's APK AssetManager).
pub fn handle_editor_resource<F>(
    data_dir: &Path,
    request: &str,
    platform: &str,
    fallback_read: F,
) -> Result<String>
where
    F: FnOnce(&str, &Path) -> Option<Vec<u8>>,
{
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
    let baked = load_baked_editor_resources(data_dir, fallback_read)?;

    if let Some(guid) = r.guid {
        anyhow::ensure!(
            r.path.is_none() && r.path_id.is_none(),
            "an editor resource request by guid takes a fileId, not a path or a path id"
        );
        let file_id = r
            .file_id
            .context("an editor resource request by guid needs a fileId")?;
        let guid_lower = guid.to_ascii_lowercase();
        let obj = if guid_lower == EDITOR_GUID {
            baked.as_deref().and_then(|b| {
                b.objects
                    .get(&file_id)
                    .or_else(|| b.builtins.get(EDITOR_GUID).and_then(|m| m.get(&file_id)))
            })
        } else if guid_lower == DEFAULT_GUID || guid_lower == EXTRA_GUID {
            baked
                .as_deref()
                .and_then(|b| b.builtins.get(&guid_lower))
                .and_then(|m| m.get(&file_id))
        } else {
            bail!(
                "`{guid}` is not a built-in resource file (unity editor resources, unity default \
                 resources or unity_builtin_extra)"
            );
        };
        let obj = obj.with_context(|| {
            format!("baked built-in resource `{guid_lower}` object {file_id} is not bundled on {platform}")
        })?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_editor_resource_resolves_editor_and_default_gameskin_records() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_mobile_editor_res_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let baked_file = dir.join(BAKED_UI_THEME_REL_PATH);
        std::fs::create_dir_all(baked_file.parent().unwrap()).unwrap();

        let payload = json!({
            "paths": {
                "stylesheets/generated/default.tss.asset": [101, 114]
            },
            "objects": {
                "101": { "classId": 114, "fields": { "m_Name": "Default" } }
            },
            "builtins": {
                DEFAULT_GUID: {
                    "11000": {
                        "classId": 114,
                        "fields": {
                            "m_Name": "GameSkin",
                            "m_Font": { "fileID": 10102, "guid": DEFAULT_GUID }
                        }
                    }
                }
            }
        });
        let raw = serde_json::to_vec(&payload).unwrap();
        let encoded =
            unbound_bundle::udoc::compress_lz4_envelope(BAKED_EDITOR_RESOURCES_MAGIC, &raw)
                .unwrap();
        std::fs::write(&baked_file, encoded).unwrap();

        let skin: Value = serde_json::from_str(
            &handle_editor_resource(
                &dir,
                &json!({ "guid": DEFAULT_GUID.to_uppercase(), "fileId": 11000 }).to_string(),
                "Test",
                |_, _| None,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(skin["classId"], 114);
        assert_eq!(skin["fields"]["m_Name"], "GameSkin");

        let theme: Value = serde_json::from_str(
            &handle_editor_resource(
                &dir,
                &json!({ "guid": EDITOR_GUID, "fileId": 101 }).to_string(),
                "Test",
                |_, _| None,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(theme["fields"]["m_Name"], "Default");

        // Missing object in a valid built-in GUID fails loudly naming guid and fileId.
        let err = handle_editor_resource(
            &dir,
            &json!({ "guid": DEFAULT_GUID, "fileId": 99999 }).to_string(),
            "Test",
            |_, _| None,
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("99999"));

        // Non-built-in GUID fails explicitly.
        let err = handle_editor_resource(
            &dir,
            r#"{"guid":"0123456789abcdef0123456789abcdef","fileId":11000}"#,
            "Test",
            |_, _| None,
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("not a built-in resource file"));

        // Low-memory cache eviction drops the resident parsed tree and lazily reloads on demand.
        assert!(is_cached());
        assert!(clear_cache());
        assert!(!is_cached());
        assert!(!clear_cache());
        let reloaded: Value = serde_json::from_str(
            &handle_editor_resource(
                &dir,
                &json!({ "guid": DEFAULT_GUID, "fileId": 11000 }).to_string(),
                "Test",
                |_, _| None,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(reloaded["fields"]["m_Name"], "GameSkin");
        assert!(is_cached());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
