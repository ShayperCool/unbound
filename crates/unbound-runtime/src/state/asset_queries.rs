use super::*;

/// `Assets/A/Resources/B/c.png` → `b/c`; every `Resources` folder on the path gives a key.
pub(super) fn resources_keys(path: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let parts: Vec<&str> = path.split('/').collect();
    for (i, part) in parts.iter().enumerate() {
        if *part == "Resources" && i + 1 < parts.len() {
            let rest = parts[i + 1..].join("/");
            let without_extension = match rest.rfind('.') {
                Some(dot) if !rest[dot..].contains('/') => rest[..dot].to_string(),
                _ => rest,
            };
            keys.push(without_extension.to_lowercase());
        }
    }
    keys
}

/// What the managed side asks about an asset: how it loads.
pub(crate) fn asset_kind(path: &str) -> &'static str {
    if unbound_project::assetdb::is_special_default_imported_folder(path) {
        return "unknown";
    }
    match default_importer(path) {
        "PluginImporter" => return "plugin",
        "NativeFormatImporter" => return "yaml",
        _ => {}
    }
    match path_extension(path).as_str() {
        "prefab" => "prefab",
        "unity" => "scene",
        // A V2 atlas's SpriteAtlasAsset document loads like a native-format file.
        "spriteatlasv2" => "yaml",
        "png" | "jpg" | "jpeg" | "tga" | "psd" | "bmp" | "gif" | "tif" | "tiff" | "exr" | "hdr"
        | "iff" | "pict" | "dds" | "ktx" | "astc" => "texture",
        "wav" | "mp3" | "ogg" | "aif" | "aiff" | "flac" | "mod" | "it" | "s3m" | "xm" => "audio",
        model if unbound_assets::model::is_model_format(model) => "model",
        "txt" | "json" | "bytes" | "xml" | "csv" | "html" | "htm" | "yaml" | "md" | "fnt" => "text",
        "ttf" | "otf" | "ttc" | "dfont" => "font",
        "cs" => "script",
        "shader" | "cginc" | "hlsl" | "shadergraph" => "shader",
        "compute" => "compute",
        "vfx" | "vfxoperator" | "vfxblock" => "vfx",
        "raytrace" => "raytrace",
        // A SpeedTree 7 or 8 tree, which the managed SpeedTreeImporter builds.
        "st" | "spm" => "speedtree",
        "uxml" => "uxml",
        "uss" => "uss",
        "tss" => "tss",
        "mp4" | "webm" | "mov" | "m4v" => "video",
        _ => "unknown",
    }
}

/// The extension of the last name of an asset path, lowercase; empty for a name without one.
pub(super) fn path_extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

/// The file id of an asset file's first object: its main object.
pub(super) fn first_file_id_in(text: &str) -> Option<i64> {
    let header = text.lines().find(|l| l.starts_with("--- "))?;
    header
        .split_whitespace()
        .find_map(|p| p.strip_prefix('&'))
        .and_then(|id| id.parse().ok())
}

#[derive(Clone, Copy)]
pub(super) struct TextureSourceStampEntry {
    pub(super) file_stamp: (u128, u64, u64),
    pub(super) meta_stamp: (u128, u64, u64),
    pub(super) importer_rev: u64,
    pub(super) compress: bool,
    pub(super) header: unbound_assets::texture::TextureSourceHeader,
}

#[derive(Deserialize)]
pub(super) struct AssetInfoRequest<'a> {
    #[serde(borrow)]
    guid: Option<std::borrow::Cow<'a, str>>,
    #[serde(borrow)]
    path: Option<std::borrow::Cow<'a, str>>,
}

pub(super) fn asset_info_json(s: &RuntimeState, request: &str) -> Result<String> {
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct AssetInfoResponse<'a> {
        guid: String,
        path: &'a str,
        file: &'a Path,
        kind: &'static str,
        main_file_id: i64,
        importer: Option<&'a str>,
        importer_file_id: i64,
        listed_kind: &'static str,
        importer_override: bool,
        managed: bool,
    }
    let r: AssetInfoRequest<'_> = serde_json::from_str(request)?;
    let db = s.db();
    let asset = match (r.guid.as_deref(), r.path.as_deref()) {
        (Some(guid), _) => db.by_guid(Guid::parse(guid).context("bad guid")?),
        (None, Some(path)) => db.by_path(path),
        _ => None,
    }
    .with_context(|| {
        format!(
            "no asset {}",
            r.guid.as_deref().or(r.path.as_deref()).unwrap_or("")
        )
    })?;
    let summary = (!asset.is_folder).then(|| meta_summary(s, &asset.file));
    let (kind, importer) = effective_kind_with_summary(s, asset, summary.as_ref());
    let main = if kind == "yaml" {
        summary
            .as_ref()
            .and_then(|m| m.main_object_file_id)
            .unwrap_or_else(|| yaml_fallback_main_file_id(s, &asset.file))
    } else {
        0
    };
    let importer_override = summary.as_ref().is_some_and(|m| m.has_importer_override);
    let resp = AssetInfoResponse {
        guid: asset.guid.to_string(),
        path: &asset.path,
        file: &asset.file,
        kind,
        main_file_id: main,
        importer: importer.as_ref().map(|(guid, _)| guid.as_str()),
        importer_file_id: importer.as_ref().map_or(0, |(_, id)| *id),
        // What the asset is without its ScriptedImporter, and whether its .meta sets an
        // importer override (the managed side decides whether that importer imports it).
        listed_kind: listed_kind(asset),
        importer_override,
        managed: kind == "plugin" && unbound_project::plugins::is_managed_assembly(&asset.file),
    };
    Ok(serde_json::to_string(&resp)?)
}

pub(super) fn meta_summary_from_asset(
    asset: &unbound_project::assetdb::Asset,
) -> unbound_assets::meta::MetaSummary {
    let scripted_importer = asset
        .info
        .scripted_importer
        .as_ref()
        .filter(|(guid, file_id)| unbound_assets::meta::runs_as_scripted_importer(guid, *file_id))
        .cloned();
    unbound_assets::meta::MetaSummary {
        scripted_importer,
        has_importer_override: asset.info.has_importer_override,
        importer_override_hash: asset.info.importer_override_hash.clone(),
        main_object_file_id: asset.info.main_object_file_id,
    }
}

pub(super) fn asset_list_json(s: &RuntimeState) -> Result<String> {
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct AssetListEntry<'a> {
        guid: String,
        path: &'a str,
        file: &'a Path,
        kind: &'static str,
        importer: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        meta_importer: Option<&'a str>,
        labels: &'a [String],
        bundle: &'a str,
        variant: &'a str,
        effective_kind: &'static str,
        main_file_id: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        importer_guid: Option<String>,
        importer_file_id: i64,
        importer_override: bool,
        info_complete: bool,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        alias_guids: Vec<String>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        alias_paths: Vec<String>,
    }
    let db = s.db();
    let list: Vec<AssetListEntry<'_>> = db
        .iter()
        .enumerate()
        .map(|(idx, a)| {
            let summary = (!a.is_folder).then(|| meta_summary_from_asset(a));
            let (effective_kind, importer_script) =
                effective_kind_with_summary(s, a, summary.as_ref());
            let main_file_id = if effective_kind == "yaml" {
                summary
                    .as_ref()
                    .and_then(|m| m.main_object_file_id)
                    .unwrap_or(0)
            } else {
                0
            };
            let info_complete =
                effective_kind != "plugin" && (effective_kind != "yaml" || main_file_id != 0);
            let alias_guids: Vec<String> = db
                .alias_guids_for_index(idx)
                .iter()
                .filter(|&&g| g != a.guid)
                .map(ToString::to_string)
                .collect();
            let alias_paths = db.alias_paths_for_path(&a.path);
            AssetListEntry {
                guid: a.guid.to_string(),
                path: &a.path,
                file: &a.file,
                kind: listed_kind(a),
                importer: asset_importer(a),
                meta_importer: a.importer.as_deref(),
                labels: &a.labels,
                bundle: &a.bundle.name,
                variant: &a.bundle.variant,
                effective_kind,
                main_file_id,
                importer_guid: importer_script.as_ref().map(|(g, _)| g.clone()),
                importer_file_id: importer_script.as_ref().map_or(0, |(_, id)| *id),
                importer_override: summary.as_ref().is_some_and(|m| m.has_importer_override),
                info_complete,
                alias_guids,
                alias_paths,
            }
        })
        .collect();
    Ok(serde_json::to_string(&list)?)
}

pub(super) fn texture_source_json(s: &RuntimeState, request: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Request<'a> {
        #[serde(borrow)]
        guid: std::borrow::Cow<'a, str>,
    }
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct TextureSourceResponse {
        width: u32,
        height: u32,
        alpha: bool,
        imported_width: u32,
        imported_height: u32,
        compressed_format: Option<i32>,
    }
    let r: Request<'_> = serde_json::from_str(request)?;
    let header = texture_source_header(s, &r.guid)?;
    Ok(serde_json::to_string(&TextureSourceResponse {
        width: header.original_width,
        height: header.original_height,
        alpha: header.has_alpha,
        imported_width: header.width,
        imported_height: header.height,
        compressed_format: header.compressed_format,
    })?)
}

pub(super) fn set_import_settings(s: &RuntimeState, request: &str) -> Result<String> {
    // An AssetPostprocessor's preprocessor changed an asset's import settings: the asset
    // imports with them for the rest of the session (the .meta is not written).
    #[derive(Deserialize)]
    struct Request {
        guid: String,
        importer: String,
        settings: serde_json::Value,
    }
    let r: Request = serde_json::from_str(request)?;
    let guid = Guid::parse(&r.guid).context("bad guid")?;
    let db = s.db();
    let asset = db.by_guid(guid).context("no such asset")?;
    let meta_path = PathBuf::from(format!("{}.meta", asset.file.display()));
    let mut meta = match std::fs::read_to_string(&meta_path) {
        Ok(text) => unbound_yaml::parse_meta_value(&text)?,
        Err(_) => unbound_yaml::Value::Map(Default::default()),
    };
    if let unbound_yaml::Value::Map(map) = &mut meta {
        map.insert(&r.importer, json_to_yaml(&r.settings));
    }
    s.imports.set_settings(&meta_path, meta)?;
    s.texture_source_by_guid.write_or_recover().remove(&guid);
    // A model imported or expanded before keeps no stale import.
    {
        let mut cache = s.models.lock_or_recover();
        cache.invalidate(guid);
        if cache.is_empty() {
            s.models_non_empty.store(false, Ordering::Release);
        }
    }
    s.loader.invalidate(Some(guid));
    crate::imported_prefabs::forget_preprocessed_prefab(Some(guid));
    s.scene_prefetch.lock_or_recover().clear(0);
    s.session_yaml_epoch.fetch_add(1, Ordering::AcqRel);
    Ok("{}".to_string())
}

pub(super) fn clear_import_settings(s: &RuntimeState, request: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Request {
        guid: String,
    }
    let r: Request = serde_json::from_str(request)?;
    let guid = Guid::parse(&r.guid).context("bad guid")?;
    let db = s.db();
    if let Some(asset) = db.by_guid(guid) {
        let meta_path = PathBuf::from(format!("{}.meta", asset.file.display()));
        s.imports.clear_settings(&meta_path);
    }
    s.texture_source_by_guid.write_or_recover().remove(&guid);
    {
        let mut cache = s.models.lock_or_recover();
        cache.invalidate(guid);
        if cache.is_empty() {
            s.models_non_empty.store(false, Ordering::Release);
        }
    }
    s.loader.invalidate(Some(guid));
    crate::imported_prefabs::forget_preprocessed_prefab(Some(guid));
    s.scene_prefetch.lock_or_recover().clear(0);
    s.session_yaml_epoch.fetch_add(1, Ordering::AcqRel);
    Ok("{}".to_string())
}

#[derive(Deserialize)]
pub(super) struct ResourcesRequest {
    pub(super) path: String,
    pub(super) folder: bool,
}
