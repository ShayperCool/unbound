use super::*;

pub(super) fn metadata_stamp(stat: &std::fs::Metadata) -> (u128, u64, u64) {
    let mtime_ns = stat
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    #[cfg(unix)]
    let ino = std::os::unix::fs::MetadataExt::ino(stat);
    #[cfg(not(unix))]
    let ino = 0;
    (mtime_ns, stat.len(), ino)
}

pub(super) fn file_stamp(path: &Path) -> Option<(u128, u64, u64)> {
    let stat = std::fs::metadata(path).ok()?;
    Some(metadata_stamp(&stat))
}

pub(super) fn meta_summary(s: &RuntimeState, file: &Path) -> unbound_assets::meta::MetaSummary {
    let mut meta_path = file.as_os_str().to_owned();
    meta_path.push(".meta");
    let meta_path = PathBuf::from(meta_path);
    let Some((mtime_ns, size, ino)) = file_stamp(&meta_path) else {
        return unbound_assets::meta::MetaSummary::default();
    };
    if mtime_ns != 0
        && let Some((cached_mtime, cached_size, cached_ino, summary)) =
            s.meta_summaries.read_or_recover().get(&meta_path)
        && *cached_mtime == mtime_ns
        && *cached_size == size
        && *cached_ino == ino
    {
        return summary.clone();
    }
    let summary = std::fs::read_to_string(&meta_path)
        .map(|text| unbound_assets::meta::parse_summary(&text))
        .unwrap_or_default();
    if mtime_ns != 0 {
        s.meta_summaries
            .write_or_recover()
            .insert(meta_path, (mtime_ns, size, ino, summary.clone()));
    }
    summary
}

pub(super) fn yaml_fallback_main_file_id(s: &RuntimeState, file: &Path) -> i64 {
    let Some((mtime_ns, size, ino)) = file_stamp(file) else {
        return 0;
    };
    if mtime_ns != 0
        && let Some((cached_mtime, cached_size, cached_ino, id)) =
            s.yaml_main_ids.read_or_recover().get(file)
        && *cached_mtime == mtime_ns
        && *cached_size == size
        && *cached_ino == ino
    {
        return *id;
    }
    let id = (|| -> Option<i64> {
        let (file_size, head, n) = read_header_prefix(file).ok()?;
        if unbound_assets::serialized::looks_like_binary_header(&head[..n], file_size) {
            return Some(0);
        }
        let text = std::fs::read_to_string(file).ok()?;
        unbound_assets::meta::conventional_main_file_id(&text).or_else(|| first_file_id_in(&text))
    })()
    .unwrap_or(0);
    if mtime_ns != 0 {
        s.yaml_main_ids
            .write_or_recover()
            .insert(file.to_path_buf(), (mtime_ns, size, ino, id));
    }
    id
}

/// An asset's importer settings: the importer section of its `.meta`, as one document whose type
/// name is the importer's (`ScriptedImporter`, `TextureImporter`, ...).
pub(super) fn load_importer_settings(guid: &str) -> Result<Vec<u8>> {
    let s = state();
    let db = s.db();
    let asset = db
        .by_guid(Guid::parse(guid).context("bad guid")?)
        .with_context(|| format!("no asset {guid}"))?;
    // The Assets folder and package roots have no .meta: their importer has the default settings.
    let (mut meta, meta_text) = if asset.is_root() {
        (unbound_yaml::Value::Map(Default::default()), None)
    } else {
        let meta_path = format!("{}.meta", asset.file.display());
        let text = std::fs::read_to_string(&meta_path)?;
        let (value, recovered) = unbound_yaml::parse_meta_value_with_recovery(&text)?;
        if recovered {
            tracing::warn!(
                "The GUID inside '{meta_path}' cannot be extracted by the YAML Parser; recovered via string matching and default importer settings."
            );
        }
        (value, Some(text))
    };
    // A .meta holding its GUID alone: the oldest settings of the importers that read those there
    // (a texture's, a sound's), as their imports read them, before a tree's settings apply.
    if unbound_assets::new_meta::names_no_importer(&meta) {
        let name = asset_importer(asset);
        if let (Some(body), Some(map)) = (guid_only_body(s, asset, name), meta.as_map_mut()) {
            map.insert(name, body);
        }
    }
    if !asset.is_folder {
        let summary = meta_text
            .as_deref()
            .map(unbound_assets::meta::parse_summary)
            .unwrap_or_default();
        let registry = s.scripted_extensions.read_or_recover();
        let named = summary.scripted_importer;
        let override_hash = registry
            .as_ref()
            .filter(|r| !r.overrides.is_empty())
            .and_then(|_| summary.importer_override_hash);
        let ext = asset
            .file
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");
        let overridden = named.is_some() && summary.has_importer_override;
        apply_effective_importer_meta_canonical(
            &mut meta,
            &asset.path,
            ext,
            named,
            override_hash,
            overridden,
            registry.as_ref(),
            s.new_meta_measured,
            |guid| {
                Guid::parse(guid)
                    .and_then(|g| db.by_guid(g))
                    .map(|a| a.guid.to_string())
                    .unwrap_or_else(|| guid.to_ascii_lowercase())
            },
        );
    }
    // The maps of SpeedTree 9 trees: the settings the trees give them, which the Editor saves into
    // their .meta files (the texture import reads the same).
    let tree_textures = s.texture_importer.read_or_recover().tree_textures.clone();
    if let Some(applied) = tree_textures.apply(&asset.file, &meta) {
        meta = applied;
    }
    // A plug-in whose .meta has no platform settings gets the ones the Editor gives it.
    if let Some(defaults) = plugin_defaults(asset, &meta) {
        let body = unbound_project::plugin_defaults::with_defaults(&meta, &defaults);
        let doc = unbound_yaml::Document {
            class_id: 0,
            file_id: 0,
            stripped: false,
            type_name: "PluginImporter".into(),
            body,
        };
        return Ok(unbound_scene::encode_documents(&[doc]));
    }
    // A .meta that names no importer (hand-written ones, such as Firebase's manifests) gets the
    // one the Editor picks for the file's extension, with default settings.
    let (type_name, mut body) = meta
        .as_map()
        .and_then(|m| {
            m.iter()
                .find(|(k, _)| k.ends_with("Importer"))
                .map(|(k, v)| (k.to_string(), v.clone()))
        })
        .unwrap_or_else(|| {
            // A ScriptedImporter's name without its section: none imports the file
            // (`with_effective_importer`), the DefaultImporter does.
            let name = match asset_importer(asset) {
                "ScriptedImporter" => "DefaultImporter",
                name => name,
            };
            (
                name.to_string(),
                unbound_yaml::Value::Map(Default::default()),
            )
        });
    if type_name == "PluginImporter" {
        if !s.new_meta_measured {
            unbound_project::plugins::warn_unmeasured_defaults(&s.release);
        }
        unbound_project::plugin_defaults::read_settings(
            &mut body,
            &asset.path,
            unbound_project::plugins::is_managed_assembly(&asset.file),
            s.new_meta.platforms.iter().any(|p| p == "Android"),
        );
    }
    let doc = unbound_yaml::Document {
        class_id: 0,
        file_id: 0,
        stripped: false,
        type_name,
        body,
    };
    Ok(unbound_scene::encode_documents(&[doc]))
}

/// Conservative fast check for `textures-needing-sprite-id`: returns `true` ONLY when a texture
/// `.meta` is plainly valid YAML with a `TextureImporter:` section (no scripted importer,
/// importer override, conflict markers, document separators, tabs, duplicate keys, multiline
/// scalars, or malformed lines) and definitely does NOT match `SpriteImports.NeedsSpriteId`
/// (`textureType == 8 && spriteMode == 1 && empty spriteID`). Any missing, ambiguous,
/// overridden, or unusual `.meta` returns `false` so managed `SpriteImports.Imported` inspects
/// it via `load_importer_settings` with identical diagnostics.
pub(super) fn texture_meta_definitely_no_sprite_id(meta: &str) -> bool {
    if meta.is_empty() || meta.contains('\t') || meta.contains("<<<<<<<") || meta.contains("---") {
        return false;
    }
    let mut saw_guid = false;
    let mut in_texture = false;
    let mut saw_texture = false;
    let mut in_sprite_sheet = false;
    let mut saw_sprite_sheet = false;
    let mut texture_type: Option<i64> = None;
    let mut sprite_mode: Option<i64> = None;
    let mut saw_sprite_id = false;
    let mut sprite_id_non_empty = false;

    for raw in meta.lines() {
        let line = raw
            .strip_prefix('\u{FEFF}')
            .unwrap_or(raw)
            .trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let trimmed_start = line.trim_start_matches(' ');
        if trimmed_start.starts_with('#') {
            continue;
        }
        // Reject lines that aren't standard YAML mapping or sequence entries (catches multiline
        // scalars and malformed trailing lines so load_importer_settings emits its warning).
        let is_seq_item = trimmed_start == "-" || trimmed_start.starts_with("- ");
        let colon = line.find(':');
        if !is_seq_item && colon.is_none() {
            return false;
        }
        // Reject unclosed quotes and block-scalar indicators so multiline strings cannot spoof
        // or hide keys.
        let mut in_single = false;
        let mut in_double = false;
        let mut prev_backslash = false;
        for b in line.bytes() {
            if in_double {
                if prev_backslash {
                    prev_backslash = false;
                } else if b == b'\\' {
                    prev_backslash = true;
                } else if b == b'"' {
                    in_double = false;
                }
            } else if in_single {
                if b == b'\'' {
                    in_single = false;
                }
            } else if b == b'"' {
                in_double = true;
            } else if b == b'\'' {
                in_single = true;
            }
        }
        if in_single || in_double {
            return false;
        }
        if let Some(pos) = colon {
            let rhs = line[pos + 1..].trim();
            if matches!(rhs, "|" | ">" | "|-" | ">-" | "|+" | ">+") {
                return false;
            }
        }

        if !line.starts_with(' ') {
            in_sprite_sheet = false;
            let trimmed = line.trim_end();
            if trimmed == "TextureImporter:" {
                if saw_texture {
                    return false;
                }
                saw_texture = true;
                in_texture = true;
            } else {
                in_texture = false;
                if trimmed == "ScriptedImporter:"
                    || trimmed == "importerOverride:"
                    || trimmed.starts_with("TextureImporter:")
                {
                    return false;
                }
                if let Some(rest) = trimmed.strip_prefix("guid:")
                    && !rest.trim().is_empty()
                {
                    saw_guid = true;
                }
            }
            continue;
        }
        if !in_texture {
            continue;
        }
        if !line.starts_with("   ") {
            in_sprite_sheet = false;
            if let Some(v) = line.strip_prefix("  textureType:") {
                if texture_type.is_some() {
                    return false;
                }
                let Ok(n) = v.trim().parse::<i64>() else {
                    return false;
                };
                texture_type = Some(n);
            } else if let Some(v) = line.strip_prefix("  spriteMode:") {
                if sprite_mode.is_some() {
                    return false;
                }
                let Ok(n) = v.trim().parse::<i64>() else {
                    return false;
                };
                sprite_mode = Some(n);
            } else if line.trim_end() == "  spriteSheet:" {
                if saw_sprite_sheet {
                    return false;
                }
                saw_sprite_sheet = true;
                in_sprite_sheet = true;
            } else if line.starts_with("  spriteSheet:") {
                return false;
            }
        } else if in_sprite_sheet && let Some(v) = line.strip_prefix("    spriteID:") {
            if saw_sprite_id {
                return false;
            }
            saw_sprite_id = true;
            let val = v.trim();
            let unquoted = val
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
                .or_else(|| val.strip_prefix('"').and_then(|s| s.strip_suffix('"')))
                .unwrap_or(val);
            if !unquoted.is_empty()
                && unquoted != "~"
                && !unquoted.eq_ignore_ascii_case("null")
                && unquoted
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                sprite_id_non_empty = true;
            }
        }
    }
    if !saw_guid || !saw_texture {
        return false;
    }
    match (texture_type, sprite_mode) {
        (Some(t), _) if t != 8 => true,
        (Some(8), Some(m)) if m != 1 => true,
        (Some(8), Some(1)) if sprite_id_non_empty => true,
        _ => false,
    }
}

/// Batch native filter for `SpriteImports.Imported`: scans `.meta` files in parallel and returns
/// only the input paths that may need a Single sprite ID (preserving input order).
pub(super) fn textures_needing_sprite_id(request: &str) -> Result<String> {
    use rayon::prelude::*;

    #[derive(serde::Deserialize)]
    struct Request {
        paths: Vec<String>,
    }
    let Request { paths } = serde_json::from_str(request)?;
    if paths.is_empty() {
        return Ok(json!({ "paths": [] }).to_string());
    }
    let s = state();
    let db = s.db();
    let tree_textures = s.texture_importer.read_or_recover().tree_textures.clone();
    let check = |path: &String| -> bool {
        let Some(asset) = db.by_path(path) else {
            return true;
        };
        if asset.is_root() || !tree_textures.trees(&asset.file).is_empty() {
            return true;
        }
        let mut meta_path = asset.file.as_os_str().to_os_string();
        meta_path.push(".meta");
        match std::fs::read_to_string(meta_path) {
            Ok(text) => !texture_meta_definitely_no_sprite_id(&text),
            Err(_) => true,
        }
    };
    let candidates: Vec<String> = if paths.len() >= 32 {
        paths.par_iter().filter(|p| check(p)).cloned().collect()
    } else {
        paths.iter().filter(|p| check(p)).cloned().collect()
    };
    Ok(json!({ "paths": candidates }).to_string())
}

/// The settings the Editor gives a plug-in whose `.meta` has no platform settings (its GUID alone,
/// a section without them, another importer's section: Unity imports every plug-in with the
/// PluginImporter); None for another asset or a `.meta` that has them.
pub(super) fn plugin_defaults(
    asset: &unbound_project::assetdb::Asset,
    meta: &unbound_yaml::Value,
) -> Option<unbound_project::plugin_defaults::Defaults> {
    if asset.is_root()
        || importer_of_path(&asset.path) != Some("PluginImporter")
        || unbound_project::plugin_defaults::has_platform_settings(meta)
    {
        return None;
    }
    let s = state();
    if !s.new_meta_measured {
        unbound_project::plugins::warn_unmeasured_defaults(&s.release);
    }
    let managed = unbound_project::plugins::is_managed_assembly(&asset.file);
    let android = s.new_meta.platforms.iter().any(|p| p == "Android");
    unbound_project::plugin_defaults::defaults(&asset.path, managed, android)
}

/// The `plugin-meta-section` answer (`{"section": ...}`) for the asset at the request's `path`: ""
/// for a `.meta` with platform settings, and in a release family whose files are not measured.
pub(super) fn plugin_default_section(request: &str) -> Result<String> {
    #[derive(serde::Deserialize)]
    struct Request {
        path: String,
    }
    let Request { path } = serde_json::from_str(request)?;
    let none = || Ok(json!({ "section": "" }).to_string());
    let s = state();
    let db = s.db();
    // An asset the database does not list or a .meta that does not read: its labels are written
    // into it as it is.
    let Some(asset) = db.by_path(&path) else {
        return none();
    };
    let Some(meta) = std::fs::read_to_string(format!("{}.meta", asset.file.display()))
        .ok()
        .and_then(|text| unbound_yaml::parse_meta_value(&text).ok())
    else {
        return none();
    };
    let defaults = match plugin_defaults(asset, &meta) {
        Some(defaults) if s.new_meta_measured => defaults,
        _ => return none(),
    };
    if !unbound_project::plugin_defaults::section_holds_only_defaults(&meta, &defaults) {
        tracing::warn!(
            "Unbound: {path}.meta is written without the platform settings the Editor adds: its importer section holds settings Unbound does not write into the Editor's section"
        );
        return none();
    }
    if !s.new_meta.platforms.iter().any(|p| p == "Android")
        && unbound_project::plugin_defaults::kind(&path, false)
            == Some(unbound_project::plugin_defaults::Kind::SharedObject)
    {
        tracing::warn!(
            "Unbound: {path}.meta is written without the settings the Android module gives a shared object: what the Editor writes without the module installed is not known"
        );
    }
    Ok(json!({ "section": defaults.section() }).to_string())
}

/// A new `.meta`'s importer section: its text after the format version and GUID lines.
pub(super) fn meta_section(
    importer: unbound_assets::new_meta::NewImporter,
    asset: &Path,
    context: &unbound_assets::new_meta::MetaContext,
) -> String {
    let text = unbound_assets::new_meta::text(importer, unbound_yaml::Guid(1), asset, context);
    text.splitn(3, '\n').nth(2).unwrap_or("").to_string()
}

/// The section a `.meta` holding its asset's GUID alone gets when the Editor writes it again: the
/// one a new asset of its kind gets, for the importers measured (matches the
/// Unity 6000.0.71f1 Editor, tests/projects/scenesave label-metas `labelled.*`, `cleared.*`). The
/// texture and audio importers write the values of their oldest version there instead, and the
/// other importers are not measured: "" for those.
pub(super) fn label_meta_section(request: &str) -> Result<String> {
    #[derive(serde::Deserialize)]
    struct Request {
        path: String,
    }
    let Request { path } = serde_json::from_str(request)?;
    let s = state();
    let db = s.db();
    let section = db
        .by_path(&path)
        .filter(|asset| {
            s.new_meta_measured
                && (asset.is_folder
                    || (!is_rejected_uitk(s, &asset.file)
                        && !unbound_project::assetdb::is_special_default_imported_folder(
                            &asset.path,
                        )))
        })
        .and_then(|asset| {
            label_section_of(
                &asset.file,
                asset.is_folder,
                asset_importer(asset),
                &s.new_meta,
                || guid_only_cube(s, asset),
            )
        })
        .unwrap_or_default();
    Ok(json!({ "section": section }).to_string())
}

/// The section a GUID-only `.meta` of `file` (whose importer is `importer`) gets when it is
/// written again: the oldest settings of the importers that read those there, where the asset
/// reads them ([`guid_only_body_of`]: not a streaming asset, nor a texture whose cube map layout
/// is not measured), else a new asset's section where that is measured.
pub(super) fn label_section_of(
    file: &Path,
    is_folder: bool,
    importer: &str,
    context: &unbound_assets::new_meta::MetaContext,
    cube: impl FnOnce() -> bool,
) -> Option<String> {
    let kind = label_meta_importer(file, is_folder)?;
    match unbound_assets::new_meta::guid_only_section(kind, context) {
        Some(section) => guid_only_body_of(file, importer, context, cube).map(|_| section),
        None => Some(meta_section(kind, file, context)),
    }
}

/// The oldest settings an importer reads from a `.meta` of `asset` that names none, where they
/// are measured ([`unbound_assets::new_meta::guid_only_section`]), as `name`'s section.
pub(super) fn guid_only_body(
    s: &RuntimeState,
    asset: &unbound_project::assetdb::Asset,
    name: &str,
) -> Option<unbound_yaml::Value> {
    if !s.new_meta_measured || asset.is_folder {
        return None;
    }
    guid_only_body_of(&asset.file, name, &s.new_meta, || guid_only_cube(s, asset))
}

/// [`guid_only_body`] of `file`, `cube` telling whether a texture takes its oldest settings.
pub(super) fn guid_only_body_of(
    file: &Path,
    name: &str,
    context: &unbound_assets::new_meta::MetaContext,
    cube: impl FnOnce() -> bool,
) -> Option<unbound_yaml::Value> {
    let kind = unbound_assets::new_meta::importer_for(file, false)?;
    let section = unbound_assets::new_meta::guid_only_section(kind, context)?;
    let body = unbound_yaml::parse_value(&section)
        .ok()?
        .get(name)
        .cloned()?;
    // A texture's only where its import takes them (the same rule, from the image's header).
    if kind == unbound_assets::new_meta::NewImporter::Texture && !cube() {
        return None;
    }
    Some(body)
}

/// [`unbound_assets::texture::guid_only_cube_measured`] of the image of a texture whose `.meta`
/// holds its GUID alone, decided once a session, with a warning where it keeps the new-asset
/// settings.
pub(super) fn guid_only_cube(s: &RuntimeState, asset: &unbound_project::assetdb::Asset) -> bool {
    if let Some(&cube) = s.guid_only_cubes.lock_or_recover().get(&asset.guid) {
        return cube;
    }
    use std::io::Read;
    let mut header = Vec::new();
    let limit =
        unbound_assets::texture::guid_only_header_len(&asset.file).map_or(u64::MAX, |n| n as u64);
    let read =
        std::fs::File::open(&asset.file).and_then(|f| f.take(limit).read_to_end(&mut header));
    let size = read
        .ok()
        .and_then(|_| unbound_assets::texture::guid_only_image_size(&asset.file, &header));
    let cube = unbound_assets::texture::guid_only_cube_measured(&asset.file, &header);
    if !cube {
        tracing::warn!(
            "{}: its .meta holds its GUID alone, which the Editor imports as a cube map laid out automatically; that layout is not measured for {}: Unbound keeps the new-asset settings (a 2D texture)",
            asset.path,
            size.map_or(
                "an image whose size its header does not give".into(),
                |(w, h)| format!("a {w}x{h} image")
            )
        );
    }
    s.guid_only_cubes.lock_or_recover().insert(asset.guid, cube);
    cube
}

/// Decides, once a session, whether a texture whose `.meta` holds its GUID alone takes its oldest
/// settings ([`guid_only_cube`]): every path that loads a texture's import calls it, so a
/// texture that does not is reported even when its import is cached.
pub(super) fn note_guid_only_texture(
    s: &RuntimeState,
    asset: &unbound_project::assetdb::Asset,
    meta: &Path,
) {
    if !s.new_meta_measured
        || s.guid_only_cubes
            .lock_or_recover()
            .contains_key(&asset.guid)
    {
        return;
    }
    let guid_only = std::fs::read_to_string(meta)
        .ok()
        .and_then(|text| unbound_yaml::parse_meta_value(&text).ok())
        .is_some_and(|value| unbound_assets::new_meta::names_no_importer(&value));
    if guid_only {
        guid_only_cube(s, asset);
    } else {
        s.guid_only_cubes.lock_or_recover().insert(asset.guid, true);
    }
}

pub(super) fn extension_importer(request: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Request {
        path: String,
    }
    let Request { path } = serde_json::from_str(request)?;
    let s = state();
    let db = s.db();
    let asset = db
        .by_path(&path)
        .with_context(|| format!("no asset {path}"))?;
    use unbound_assets::new_meta::NewImporter;
    let importer = native_importer(&asset.path);
    // The sections measured for a file whose `.meta` names a project's ScriptedImporter that does
    // not import it (tests/projects/importerpick labels.*): the TextScriptImporter's, and the
    // DefaultImporter's for an extension it imports (labels.Unclaimed.qux: one no importer has;
    // `.unity`, `.rsp`, `.pdb`, `.modulecompilationtrigger` and no extension taken alike,
    // unmeasured), the project's ScriptedImporters known.
    let known = s.scripted_extensions.read_or_recover().is_some();
    let kind = match unbound_assets::new_meta::importer_for(&asset.file, asset.is_folder) {
        Some(NewImporter::TextScript) => Some(NewImporter::TextScript),
        Some(NewImporter::Default) | None
            if importer.unwrap_or("DefaultImporter") == "DefaultImporter"
                && known
                && !asset.is_folder =>
        {
            Some(NewImporter::Default)
        }
        _ => None,
    };
    let section = kind
        .filter(|_| s.new_meta_measured)
        .map(|kind| meta_section(kind, &asset.file, &s.new_meta))
        .unwrap_or_default();
    Ok(
        json!({ "importer": importer.unwrap_or("DefaultImporter"), "section": section })
            .to_string(),
    )
}

/// The importer whose new-asset section a GUID-only `.meta` of `file` gets when it is written
/// again: the measured importers that write a new asset's section there (a style sheet measured
/// for UI Toolkit's ScriptedImporters).
pub(super) fn label_meta_importer(
    file: &Path,
    is_folder: bool,
) -> Option<unbound_assets::new_meta::NewImporter> {
    use unbound_assets::new_meta::{NewImporter, importer_for};
    let is_asset = file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("asset"));
    // A YAML asset found on disk names its main object 0 (label-metas `labelled.DataSaved.asset`).
    let importer = if !is_folder && is_asset {
        Some(NewImporter::NativeFormat { main: 0 })
    } else {
        importer_for(file, is_folder)
    };
    importer.filter(|kind| {
        matches!(
            kind,
            NewImporter::Folder
                | NewImporter::Default
                | NewImporter::TextScript
                | NewImporter::NativeFormat { .. }
                | NewImporter::Prefab
                | NewImporter::Shader
                | NewImporter::Scripted { .. }
                | NewImporter::Texture
                | NewImporter::Audio
        )
    })
}

/// The importer the Editor uses for a file or folder by its path and extension, what a .meta that
/// names none gets. Every plug-in kind and native-format kind of the list was measured
/// (Unity 6000.0.71f1, tests/projects/defaultasset `asset.plugin.*` and `native.*`) except the
/// native-format `.fontsettings`, `.guiskin`, `.preset`, `.brush`, `.signal` and `.playable`.
pub(super) fn default_importer(path: &str) -> &'static str {
    importer_of_path(path).unwrap_or("DefaultImporter")
}

/// The importer the Editor picks for a path by its extension (and the special root folders); None
/// for an extension the list does not know.
pub(super) fn importer_of_path(path: &str) -> Option<&'static str> {
    if unbound_project::assetdb::is_special_default_imported_folder(path) {
        return Some("DefaultImporter");
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    if name == "package.json" {
        return Some("PackageManifestImporter");
    }
    Some(match path_extension(path).as_str() {
        "txt" | "html" | "htm" | "xml" | "json" | "csv" | "yaml" | "bytes" | "fnt" | "md" => {
            "TextScriptImporter"
        }
        "cs" => "MonoImporter",
        "asmdef" => "AssemblyDefinitionImporter",
        "asmref" => "AssemblyDefinitionReferenceImporter",
        "shader" => "ShaderImporter",
        "compute" => "ComputeShaderImporter",
        "vfx" | "vfxoperator" | "vfxblock" => "VisualEffectImporter",
        "raytrace" => "RayTracingShaderImporter",
        "png" | "jpg" | "jpeg" | "tga" | "psd" | "tif" | "tiff" | "gif" | "bmp" | "exr" | "hdr" => {
            "TextureImporter"
        }
        "dds" | "ktx" | "astc" => "IHVImageFormatImporter",
        "fbx" | "obj" | "dae" | "3ds" | "dxf" | "blend" => "ModelImporter",
        "st" | "spm" => "SpeedTreeImporter",
        "wav" | "mp3" | "ogg" | "aif" | "aiff" | "mod" | "it" | "s3m" | "xm" => "AudioImporter",
        // Native and managed libraries, platform sources and archives, and the folders that are
        // one plug-in each.
        plugin
            if unbound_assets::new_meta::PLUGIN_FILE_EXTENSIONS.contains(&plugin)
                || unbound_assets::new_meta::FOLDER_PLUGIN_EXTENSIONS.contains(&plugin) =>
        {
            "PluginImporter"
        }
        "ttf" | "otf" => "TrueTypeFontImporter",
        "spriteatlasv2" => "SpriteAtlasImporter",
        "prefab" => "PrefabImporter",
        "mat" | "asset" | "anim" | "controller" | "overridecontroller" | "physicmaterial"
        | "physicsmaterial2d" | "mask" | "fontsettings" | "guiskin" | "mixer" | "rendertexture"
        | "flare" | "spriteatlas" | "lighting" | "preset" | "brush" | "terrainlayer" | "signal"
        | "playable" | "shadervariants" | "giparams" | "cubemap" => "NativeFormatImporter",
        "" | "unity" | "rsp" | "modulecompilationtrigger" => "DefaultImporter",
        _ => return None,
    })
}

/// Builds a `CompileRequest` for `PlayerBuildInterface.CompilePlayerScripts`, compiling runtime
/// assemblies for the requested `BuildTarget`/`BuildTargetGroup` without `UNITY_EDITOR` (unless
/// `editorScripts` is requested) and with `DevelopmentBuild`/`Assertions`/`extraDefines` applied.
pub(super) fn build_player_compile_request(s: &RuntimeState, request: &str) -> Result<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Request {
        #[serde(default)]
        target: i32,
        #[serde(default)]
        group: i32,
        #[serde(default)]
        options: i32,
        #[serde(default)]
        extra_defines: Vec<String>,
        #[serde(default)]
        editor_scripts: bool,
    }
    let req: Request = serde_json::from_str(request)?;
    let target_name = match req.target {
        13 => "Android",
        9 => "iOS",
        20 => "WebGL",
        _ => match req.group {
            7 => "Android",
            4 => "iOS",
            13 => "WebGL",
            _ => "Standalone",
        },
    };
    let project = Project::open_with_options(
        &s.project_root,
        &unbound_project::OpenOptions {
            skip_non_player_unreplaced_unity: true,
            ..Default::default()
        },
    )
    .with_context(|| format!("opening project at {}", s.project_root.display()))?;
    let plugins = crate::prepare_plugins(&project);
    let mode = if req.editor_scripts {
        unbound_compat::CompileMode::EditorPlayMode
    } else {
        unbound_compat::CompileMode::Player
    };
    let graph = project.script_graph_with_plugins(mode, target_name, &plugins)?;
    let development = (req.options & 1) != 0;
    let assertions = (req.options & 2) != 0;
    let opt = if development {
        unbound_project::CodeOptimization::Debug
    } else {
        unbound_project::CodeOptimization::Release
    };
    let mut compile_req = project.compile_request(&graph, mode, req.editor_scripts, opt);
    compile_req.path_map = crate::view::compile_path_map(&project);
    for asm in &mut compile_req.assemblies {
        // Editor-only IL post-processor assemblies compiled alongside player scripts require
        // their Editor defines intact and must not be stripped or receive player-only defines.
        if !req.editor_scripts && asm.editor_only {
            continue;
        }
        if !req.editor_scripts {
            asm.defines.retain(|d| !d.starts_with("UNITY_EDITOR"));
        }
        if development {
            for d in ["DEVELOPMENT_BUILD", "DEBUG"] {
                if !asm.defines.iter().any(|x| x == d) {
                    asm.defines.push(d.to_string());
                }
            }
        } else {
            asm.defines
                .retain(|d| d != "DEVELOPMENT_BUILD" && d != "DEBUG");
        }
        if assertions && !asm.defines.iter().any(|x| x == "UNITY_ASSERTIONS") {
            asm.defines.push("UNITY_ASSERTIONS".to_string());
        }
        for define in &req.extra_defines {
            let trimmed = define.trim();
            if !trimmed.is_empty() && !asm.defines.iter().any(|x| x == trimmed) {
                asm.defines.push(trimmed.to_string());
            }
        }
    }
    Ok(serde_json::to_string(&compile_req)?)
}

/// Whether a listed asset is a folder of the database: a folder that is not one plug-in.
pub(super) fn is_plain_folder(asset: &unbound_project::assetdb::Asset) -> bool {
    asset.is_folder && !unbound_assets::new_meta::is_folder_plugin(&asset.file)
}

/// Whether the asset's `.meta` sets an importer override, of any importer it names: a project
/// script's, or a precompiled one's that Unbound does not run as a scripted import itself.
#[cfg(test)]
pub(super) fn importer_override_set(asset: &unbound_project::assetdb::Asset) -> bool {
    !asset.is_folder && unbound_assets::meta::has_importer_override(&asset.file)
}

/// The importer of a listed asset: a plain folder's is the DefaultImporter; a file's is the one the
/// Editor picks by its extension, or for an extension the list does not know, the one its `.meta`
/// names (a native-format kind of a package, for one).

pub(super) fn asset_importer(asset: &unbound_project::assetdb::Asset) -> &str {
    if is_plain_folder(asset) {
        return "DefaultImporter";
    }
    importer_of_path(&asset.path)
        .or(asset.importer.as_deref())
        .unwrap_or("DefaultImporter")
}

/// How a listed asset loads: a plain folder; a file of an extension the importer list does not
/// know by the importer its `.meta` names; else by its path (a folder plug-in as a plug-in).
pub(super) fn listed_kind(asset: &unbound_project::assetdb::Asset) -> &'static str {
    if is_plain_folder(asset) {
        return "folder";
    }
    if importer_of_path(&asset.path).is_none() {
        match asset.importer.as_deref() {
            Some("NativeFormatImporter") => return "yaml",
            Some("PluginImporter") => return "plugin",
            _ => {}
        }
    }
    asset_kind(&asset.path)
}
