//! Native Rust backend for `UnityEditor.Build.Content.ContentBuildInterface`
//! (`ScriptableBuildPipeline` / Addressables content builds).
//!
//! Keeps heavy asset inspection, PPtr remapping, binary `SerializedFile` writing (format 22 with
//! full type trees), `.resS`/`.resource` stream packing, and UnityFS archive compression + CRC32
//! calculation entirely in Rust (`unbound-bundle`), while managed `UnityEditor` provides the thin
//! Unity C# API surface.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result, bail};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use unbound_assets::bundle::{Bundle, BundleFile, NODE_SERIALIZED};
use unbound_assets::serialized::{External, SerializedFile, write_serialized_file};
use unbound_yaml::{Document, Guid, Map, Value};

use crate::models::hex_lower;
use crate::state::RuntimeState;

const BUILTIN_DEFAULT_GUID: &str = "0000000000000000e000000000000000";
const BUILTIN_EXTRA_GUID: &str = "0000000000000000f000000000000000";
const BUILTIN_DEFAULT_PATH: &str = "library/unity default resources";
const BUILTIN_EXTRA_PATH: &str = "resources/unity_builtin_extra";
const SPRITE_ATLAS_CLASS_ID: i32 = 687078895;
/// Imported main `SpriteAtlas` object local identifier for V2 `.spriteatlasv2` assets
/// (`SpriteAtlasImporter`, matching `UnityEngine.U2D.SpriteAtlas.ImportedFileId`).
const SPRITE_ATLAS_V2_FILE_ID: i64 = 100100200;

// --------------------------------------------------------------------------- build sprite atlas index

#[derive(Debug, Clone)]
struct BuildAtlasEntry {
    guid: Guid,
    file_id: i64,
    is_v2: bool,
    tag: String,
    include_in_build: bool,
    is_variant: bool,
    master: Option<Guid>,
    packables: Vec<(Guid, i64)>,
}

/// Lightweight YAML-only index of active build-mode SpriteAtlas assets (V1 `.spriteatlas` and V2
/// `.spriteatlasv2`), cached lazily on [`RuntimeState`] for `inspect_asset` and `write_serialized`.
#[derive(Debug, Default)]
pub(crate) struct BuildAtlasIndex {
    atlases: FxHashMap<Guid, BuildAtlasEntry>,
    /// Active non-variant atlases that pack every sprite of a texture (whole-texture or folder packable).
    texture_all_sprites: FxHashMap<Guid, Vec<Guid>>,
    /// Active non-variant atlases that pack a specific sprite `(tex_guid, sprite_file_id)`.
    specific_sprites: FxHashMap<(Guid, i64), Vec<Guid>>,
}

fn parse_first_yaml_file_id(text: &str, default_id: i64) -> i64 {
    for line in text.lines().take(16) {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("--- !u!")
            && let Some((_, amp)) = rest.split_once('&')
        {
            let digits = amp.split_whitespace().next().unwrap_or("");
            if let Ok(id) = digits.parse::<i64>() {
                return id;
            }
        }
    }
    default_id
}

fn is_sprite_atlas_ext(ext: &str) -> bool {
    ext == "spriteatlas" || ext == "spriteatlasv2"
}

impl BuildAtlasIndex {
    fn build(paths: &[String], db: &unbound_project::AssetDb) -> Self {
        use rayon::prelude::*;
        if paths.is_empty() {
            return Self::default();
        }
        let mut textures_by_path: Vec<(&str, Guid)> = db
            .iter()
            .filter(|a| {
                !a.is_folder
                    && unbound_assets::AssetKind::from_path(&a.file)
                        == Some(unbound_assets::AssetKind::Texture)
            })
            .map(|a| (a.path.as_str(), a.guid))
            .collect();
        textures_by_path.sort_unstable_by(|a, b| a.0.cmp(b.0));

        let parse_one = |path: &String| -> Option<BuildAtlasEntry> {
            let asset = db.by_path(path)?;
            let is_v2 = asset
                .file
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("spriteatlasv2"));
            let bytes = fs::read(&asset.file).ok()?;
            let text = std::str::from_utf8(&bytes).ok()?;
            let file_id = if is_v2 {
                SPRITE_ATLAS_V2_FILE_ID
            } else {
                parse_first_yaml_file_id(text, i64::from(SPRITE_ATLAS_CLASS_ID))
            };
            let def = if is_v2 {
                let meta_path = PathBuf::from(format!("{}.meta", asset.file.display()));
                let meta_val = fs::read_to_string(&meta_path)
                    .ok()
                    .and_then(|m| unbound_yaml::parse_meta_value(&m).ok())
                    .unwrap_or(Value::Null);
                let stem = asset
                    .file
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default();
                match unbound_assets::sprite_atlas::definition::read_v2(text, &meta_val, stem) {
                    Ok(def) => def,
                    Err(err) => {
                        tracing::warn!(
                            "content_build: skipping unreadable V2 SpriteAtlas '{}': {err:#}",
                            asset.path
                        );
                        return None;
                    }
                }
            } else {
                match unbound_assets::sprite_atlas::definition::read_v1(text) {
                    Ok(def) => def,
                    Err(err) => {
                        tracing::warn!(
                            "content_build: skipping unreadable V1 SpriteAtlas '{}': {err:#}",
                            asset.path
                        );
                        return None;
                    }
                }
            };
            let is_variant = def.variant.is_some() || def.variant_without_master;
            let master = def.variant.map(|(m, _)| m);
            let tag = if def.tag.is_empty() {
                def.name
            } else {
                def.tag
            };
            Some(BuildAtlasEntry {
                guid: asset.guid,
                file_id,
                is_v2,
                tag,
                include_in_build: def.include_in_build,
                is_variant,
                master,
                packables: if is_variant {
                    Vec::new()
                } else {
                    def.packables
                },
            })
        };

        let entries: Vec<BuildAtlasEntry> = if paths.len() >= 2 {
            paths.par_iter().filter_map(parse_one).collect()
        } else {
            paths.iter().filter_map(parse_one).collect()
        };

        let mut index = Self::default();
        for entry in entries {
            index.atlases.insert(entry.guid, entry);
        }

        // Resolve empty tags on variants from their master atlas.
        let variant_tags: Vec<(Guid, String)> = index
            .atlases
            .values()
            .filter_map(|e| {
                if !e.is_variant || !e.tag.is_empty() {
                    return None;
                }
                let m = e.master?;
                let master_tag = index.atlases.get(&m)?.tag.clone();
                (!master_tag.is_empty()).then_some((e.guid, master_tag))
            })
            .collect();
        for (g, tag) in variant_tags {
            if let Some(e) = index.atlases.get_mut(&g) {
                e.tag = tag;
            }
        }

        // Populate reverse texture/sprite -> non-variant atlas mappings in sorted asset path order.
        let mut prefix = String::new();
        for path in paths {
            let Some(asset) = db.by_path(path) else {
                continue;
            };
            let Some(entry) = index.atlases.get(&asset.guid) else {
                continue;
            };
            if entry.is_variant {
                continue;
            }
            let atlas_guid = entry.guid;
            for &(p_guid, p_file_id) in &entry.packables {
                let Some(packable) = db.by_guid(p_guid) else {
                    continue;
                };
                if packable.is_folder {
                    prefix.clear();
                    prefix.push_str(&packable.path);
                    prefix.push('/');
                    let start = textures_by_path.partition_point(|(p, _)| *p < prefix.as_str());
                    for &(t_path, tex_guid) in &textures_by_path[start..] {
                        if !t_path.starts_with(prefix.as_str()) {
                            break;
                        }
                        let list = index.texture_all_sprites.entry(tex_guid).or_default();
                        if !list.contains(&atlas_guid) {
                            list.push(atlas_guid);
                        }
                    }
                } else if unbound_assets::AssetKind::from_path(&packable.file)
                    == Some(unbound_assets::AssetKind::Texture)
                {
                    if p_file_id == 2800000 {
                        let list = index.texture_all_sprites.entry(packable.guid).or_default();
                        if !list.contains(&atlas_guid) {
                            list.push(atlas_guid);
                        }
                    } else {
                        let list = index
                            .specific_sprites
                            .entry((packable.guid, p_file_id))
                            .or_default();
                        if !list.contains(&atlas_guid) {
                            list.push(atlas_guid);
                        }
                    }
                }
            }
        }
        index
    }

    fn atlases_for_sprite(&self, tex_guid: Guid, sprite_id: i64) -> Vec<&BuildAtlasEntry> {
        let mut seen = FxHashSet::default();
        let mut out = Vec::new();
        if let Some(list) = self.texture_all_sprites.get(&tex_guid) {
            for g in list {
                if seen.insert(*g)
                    && let Some(e) = self.atlases.get(g)
                {
                    out.push(e);
                }
            }
        }
        if let Some(list) = self.specific_sprites.get(&(tex_guid, sprite_id)) {
            for g in list {
                if seen.insert(*g)
                    && let Some(e) = self.atlases.get(g)
                {
                    out.push(e);
                }
            }
        }
        out
    }

    fn member_sprites_for_atlas(
        &self,
        entry: &BuildAtlasEntry,
        db: &unbound_project::AssetDb,
    ) -> Vec<(Guid, i64)> {
        let packables: &[(Guid, i64)] = if entry.is_variant {
            entry
                .master
                .and_then(|m| self.atlases.get(&m))
                .map(|m| m.packables.as_slice())
                .unwrap_or(&[])
        } else {
            entry.packables.as_slice()
        };
        if packables.is_empty() {
            return Vec::new();
        }
        let mut seen = FxHashSet::default();
        let mut out = Vec::new();
        let mut has_folder = false;
        for &(p_guid, _) in packables {
            if db.by_guid(p_guid).is_some_and(|a| a.is_folder) {
                has_folder = true;
                break;
            }
        }
        let textures_by_path: Vec<(&str, &unbound_project::assetdb::Asset)> = if has_folder {
            let mut list: Vec<_> = db
                .iter()
                .filter(|a| {
                    !a.is_folder
                        && unbound_assets::AssetKind::from_path(&a.file)
                            == Some(unbound_assets::AssetKind::Texture)
                })
                .map(|a| (a.path.as_str(), a))
                .collect();
            list.sort_unstable_by(|a, b| a.0.cmp(b.0));
            list
        } else {
            Vec::new()
        };
        let mut prefix = String::new();
        for &(p_guid, p_file_id) in packables {
            let Some(packable) = db.by_guid(p_guid) else {
                continue;
            };
            if packable.is_folder {
                prefix.clear();
                prefix.push_str(&packable.path);
                prefix.push('/');
                let start = textures_by_path.partition_point(|(p, _)| *p < prefix.as_str());
                for &(t_path, tex_asset) in &textures_by_path[start..] {
                    if !t_path.starts_with(prefix.as_str()) {
                        break;
                    }
                    for sprite_id in parse_texture_meta_sprites(&tex_asset.file) {
                        if seen.insert((tex_asset.guid, sprite_id)) {
                            out.push((tex_asset.guid, sprite_id));
                        }
                    }
                }
            } else if unbound_assets::AssetKind::from_path(&packable.file)
                == Some(unbound_assets::AssetKind::Texture)
            {
                if p_file_id == 2800000 {
                    for sprite_id in parse_texture_meta_sprites(&packable.file) {
                        if seen.insert((packable.guid, sprite_id)) {
                            out.push((packable.guid, sprite_id));
                        }
                    }
                } else if seen.insert((packable.guid, p_file_id)) {
                    out.push((packable.guid, p_file_id));
                }
            }
        }
        out
    }
}

fn get_or_build_atlas_index(s: &RuntimeState) -> Option<Arc<BuildAtlasIndex>> {
    let extensions: &[&str] = if let Some(mode_atlases) = s.build_mode_atlases.as_ref() {
        if mode_atlases.mode.starts_with("Sprite Atlas V2") {
            &[".spriteatlasv2", ".spriteatlas"]
        } else {
            &[".spriteatlas"]
        }
    } else {
        match s.sprite_packer_mode {
            5 | 6 => &[".spriteatlasv2", ".spriteatlas"],
            3 | 4 => &[".spriteatlas"],
            _ => return None,
        }
    };
    if let Ok(guard) = s.build_atlas_index.read()
        && let Some(ref existing) = *guard
    {
        return Some(Arc::clone(existing));
    }
    let db = s.db();
    let mut paths: Vec<String> = db
        .iter()
        .filter(|asset| !asset.is_folder)
        .map(|asset| asset.path.as_str())
        .filter(|path| {
            extensions.iter().any(|ext| {
                path.len() > ext.len()
                    && path.is_char_boundary(path.len() - ext.len())
                    && path[path.len() - ext.len()..].eq_ignore_ascii_case(ext)
            })
        })
        .map(String::from)
        .collect();
    paths.sort();
    if paths.is_empty() {
        return None;
    }
    let built = Arc::new(BuildAtlasIndex::build(&paths, &db));
    if let Ok(mut guard) = s.build_atlas_index.write() {
        let entry = guard.get_or_insert_with(|| Arc::clone(&built));
        return Some(Arc::clone(entry));
    }
    Some(built)
}

fn build_render_data_key(tex_guid: Guid, sprite_file_id: i64) -> Value {
    let v = tex_guid.0;
    let w0 = ((v >> 96) & 0xffff_ffff) as u32;
    let w1 = ((v >> 64) & 0xffff_ffff) as u32;
    let w2 = ((v >> 32) & 0xffff_ffff) as u32;
    let w3 = (v & 0xffff_ffff) as u32;
    Value::Map(Map::from(vec![
        (
            "first".to_string(),
            Value::Map(Map::from(vec![
                ("data[0]".to_string(), scalar(w0)),
                ("data[1]".to_string(), scalar(w1)),
                ("data[2]".to_string(), scalar(w2)),
                ("data[3]".to_string(), scalar(w3)),
            ])),
        ),
        ("second".to_string(), scalar(sprite_file_id)),
    ]))
}

// --------------------------------------------------------------------------- inspect-asset

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InspectAssetRequest {
    #[serde(default)]
    guid: String,
    #[serde(default)]
    scene_path: String,
    #[serde(default)]
    file_path: String,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(Deserialize))]
#[serde(rename_all = "camelCase")]
struct InspectedObject {
    local_id: i64,
    class_id: i32,
    is_main: bool,
    is_representation: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    script_guid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    script_local_id: Option<i64>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(Debug, Deserialize))]
#[serde(rename_all = "camelCase")]
struct InspectedRef {
    source_local_id: i64,
    target_guid: String,
    target_local_id: i64,
    ref_type: i32,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(Deserialize))]
#[serde(rename_all = "camelCase")]
struct InspectAssetResponse {
    guid: String,
    file_type: i32,
    objects: Vec<InspectedObject>,
    references: Vec<InspectedRef>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    is_scripted: bool,
}

fn is_serialized_asset_ext(ext: &str) -> bool {
    matches!(
        ext,
        "asset"
            | "prefab"
            | "unity"
            | "mat"
            | "anim"
            | "controller"
            | "overridecontroller"
            | "physicmaterial"
            | "physicsmaterial"
            | "physicsmaterial2d"
            | "mask"
            | "rendertexture"
            | "spriteatlas"
            | "guiskin"
            | "mixer"
            | "playable"
            | "signal"
            | "lighting"
            | "flare"
            | "cubemap"
            | "fontsettings"
            | "terrainlayer"
            | "brush"
            | "preset"
            | "shadervariants"
    )
}

fn is_texture_ext(ext: &str) -> bool {
    matches!(
        ext,
        "png"
            | "jpg"
            | "jpeg"
            | "tga"
            | "bmp"
            | "psd"
            | "tif"
            | "tiff"
            | "gif"
            | "webp"
            | "exr"
            | "hdr"
    )
}

fn is_audio_ext(ext: &str) -> bool {
    matches!(
        ext,
        "wav" | "ogg" | "mp3" | "aiff" | "aif" | "flac" | "mod" | "xm" | "s3m" | "it"
    )
}

fn is_text_ext(ext: &str) -> bool {
    matches!(
        ext,
        "txt"
            | "json"
            | "xml"
            | "bytes"
            | "html"
            | "htm"
            | "csv"
            | "yaml"
            | "yml"
            | "fnt"
            | "uss"
            | "uxml"
            | "md"
            | "cginc"
            | "hlsl"
            | "glslinc"
    )
}

fn is_model_ext(ext: &str) -> bool {
    unbound_assets::model::EXTENSIONS.contains(&ext)
}

/// Editor-only prefab bookkeeping keys that Unity omits from player and AssetBundle
/// serialization, plus Unbound's internal prefab-flattening provenance annotations.
fn is_editor_prefab_link_key(key: &str) -> bool {
    matches!(
        key,
        "m_CorrespondingSourceObject"
            | "m_PrefabInstance"
            | "m_PrefabAsset"
            | "m_PrefabParentObject"
            | "m_PrefabInternal"
            | "m_UnboundAddedComponentLayers"
            | "m_UnboundModificationLayers"
    )
}

/// Strips top-level editor-only prefab bookkeeping fields from a document body prior to
/// AssetBundle dependency remapping and binary serialization.
fn strip_editor_prefab_links(value: &mut Value) {
    if let Value::Map(map) = value {
        map.0.retain(|(k, _)| !is_editor_prefab_link_key(k));
    }
}

/// Extracts PPtr references from a document body while skipping top-level editor-only prefab
/// provenance keys (matching [`strip_editor_prefab_links`]). Nested user fields with the same
/// names remain intact.
fn extract_doc_pptr_refs(
    source_local_id: i64,
    owner_guid: &str,
    body: &Value,
    out: &mut Vec<InspectedRef>,
) {
    if let Value::Map(map) = body {
        for (k, v) in &map.0 {
            if is_editor_prefab_link_key(k) {
                continue;
            }
            extract_pptr_refs(source_local_id, owner_guid, v, out);
        }
    } else {
        extract_pptr_refs(source_local_id, owner_guid, body, out);
    }
}

fn extract_pptr_refs(
    source_local_id: i64,
    owner_guid: &str,
    value: &Value,
    out: &mut Vec<InspectedRef>,
) {
    match value {
        Value::Seq(items) => {
            for item in items {
                extract_pptr_refs(source_local_id, owner_guid, item, out);
            }
        }
        Value::Map(map) => {
            if let Some(fid_val) = map.get("fileID")
                && let Some(fid_str) = fid_val.as_str()
                && let Ok(fid) = fid_str.parse::<i64>()
                && (map.0.len() == 1 || (map.get("guid").is_some() && map.0.len() <= 3))
            {
                if fid != 0 {
                    let target_guid = map
                        .get("guid")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_ascii_lowercase())
                        .unwrap_or_else(|| owner_guid.to_string());
                    let ref_type = map
                        .get("type")
                        .and_then(Value::as_str)
                        .and_then(|s| s.parse::<i32>().ok())
                        .unwrap_or(if target_guid == owner_guid { 0 } else { 2 });
                    out.push(InspectedRef {
                        source_local_id,
                        target_guid,
                        target_local_id: fid,
                        ref_type,
                    });
                }
                return;
            }
            for (_, v) in &map.0 {
                extract_pptr_refs(source_local_id, owner_guid, v, out);
            }
        }
        _ => {}
    }
}

fn doc_script_ref(doc: &Document) -> (Option<String>, Option<i64>) {
    if doc.class_id != 114 {
        return (None, None);
    }
    let Some(script) = doc.body.get("m_Script") else {
        return (None, None);
    };
    let guid = script
        .get("guid")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());
    let local_id = script
        .get("fileID")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|&id| id != 0);
    (guid, local_id)
}

fn load_yaml_or_binary_docs(s: &RuntimeState, file: &Path) -> Result<Vec<Document>> {
    if file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("asset"))
        && crate::state::is_binary_asset_file(file).unwrap_or(false)
    {
        let bytes = fs::read(file).with_context(|| format!("reading {}", file.display()))?;
        return unbound_assets::serialized::documents(&bytes);
    }
    let (docs, _) = s.loader.load_with_deps(file)?;
    Ok(docs)
}

fn parse_texture_meta_sprites(file: &Path) -> Vec<i64> {
    let meta_path = PathBuf::from(format!("{}.meta", file.display()));
    let Ok(meta_text) = fs::read_to_string(&meta_path) else {
        return Vec::new();
    };
    let Ok(meta) = unbound_yaml::parse_meta_value(&meta_text) else {
        return Vec::new();
    };
    let Some(imp) = meta.get("TextureImporter") else {
        return Vec::new();
    };
    let texture_type = imp
        .get("textureType")
        .and_then(Value::as_str)
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(0);
    if texture_type != 8 {
        return Vec::new();
    }
    let sprite_mode = imp
        .get("spriteMode")
        .and_then(Value::as_str)
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(1);
    let mut ids = Vec::new();
    if sprite_mode == 2 {
        // Multiple sprites: read internalIDToNameTable or spriteSheet.sprites.
        if let Some(Value::Seq(table)) = imp.get("internalIDToNameTable") {
            for entry in table {
                if let Some(first) = entry.get("first").and_then(Value::as_map) {
                    for (k, v) in &first.0 {
                        if k == "213"
                            && let Some(id) = v.as_str().and_then(|s| s.parse::<i64>().ok())
                        {
                            ids.push(id);
                        }
                    }
                }
            }
        }
        if ids.is_empty()
            && let Some(Value::Seq(sprites)) =
                imp.get("spriteSheet").and_then(|ss| ss.get("sprites"))
        {
            for sp in sprites {
                if let Some(id) = sp
                    .get("internalID")
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<i64>().ok())
                    && id != 0
                {
                    ids.push(id);
                }
            }
        }
    }
    if ids.is_empty() {
        ids.push(21300000);
    }
    ids
}

fn is_scripted_asset_in_db(db: &unbound_project::AssetDb, guid: &str) -> bool {
    Guid::parse(guid)
        .and_then(|g| db.by_guid(g))
        .is_some_and(|asset| {
            asset.importer.as_deref() == Some("ScriptedImporter")
                || asset.info.scripted_importer.is_some()
                || asset.info.has_importer_override
        })
}

fn parse_scripted_asset_docs(
    guid: &str,
    yaml: &str,
    res_s_internal: &str,
    res_s_buf: &mut Vec<u8>,
) -> Result<HashMap<i64, Document>> {
    let mut docs = unbound_yaml::parse_documents(yaml)
        .with_context(|| format!("parsing scripted asset YAML for {guid}"))?;
    for d in &mut docs {
        normalize_yaml_doc_for_bundle(d, res_s_internal, res_s_buf);
    }
    let mut by_id = HashMap::with_capacity(docs.len());
    for d in docs {
        by_id.insert(d.file_id, d);
    }
    Ok(by_id)
}

fn resolve_asset_file(
    s: &RuntimeState,
    guid_str: &str,
    scene_path: &str,
    file_path: &str,
) -> Option<(String, PathBuf)> {
    let db = s.db();
    if !guid_str.is_empty()
        && let Some(g) = Guid::parse(guid_str)
        && let Some(asset) = db.by_guid(g)
    {
        return Some((g.to_string(), asset.file.clone()));
    }
    let lookup_path = if !scene_path.is_empty() {
        scene_path
    } else {
        file_path
    };
    if !lookup_path.is_empty() {
        let norm = lookup_path.replace('\\', "/");
        if let Some(asset) = db.by_path(&norm) {
            return Some((asset.guid.to_string(), asset.file.clone()));
        }
        let candidate = PathBuf::from(&norm);
        if candidate.is_absolute() {
            if candidate.is_file() {
                return Some((guid_str.to_ascii_lowercase(), candidate));
            }
        } else {
            let in_root = s.project_root.join(&norm);
            if in_root.is_file() {
                return Some((guid_str.to_ascii_lowercase(), in_root));
            }
        }
    }
    None
}

pub fn inspect_asset(s: &RuntimeState, request: &str) -> Result<String> {
    let req: InspectAssetRequest = serde_json::from_str(request)?;
    let req_guid = req.guid.to_ascii_lowercase();
    if req_guid == BUILTIN_EXTRA_GUID || req_guid == BUILTIN_DEFAULT_GUID {
        return Ok(serde_json::to_string(&inspect_builtin_resource(
            &s.unity_data,
            &req_guid,
        ))?);
    }
    let Some((guid, file)) = resolve_asset_file(s, &req.guid, &req.scene_path, &req.file_path)
    else {
        return Ok(serde_json::to_string(&InspectAssetResponse {
            guid: req_guid,
            file_type: 0,
            objects: Vec::new(),
            references: Vec::new(),
            is_scripted: false,
        })?);
    };

    let ext = file
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let file_type = if is_serialized_asset_ext(&ext) { 2 } else { 3 };
    let mut objects = Vec::new();
    let mut references = Vec::new();
    let is_scripted = !is_serialized_asset_ext(&ext)
        && ext != "shadergraph"
        && ext != "shadersubgraph"
        && ext != "spriteatlasv2"
        && file.is_file()
        && is_scripted_asset_in_db(&s.db(), &guid);

    if is_sprite_atlas_ext(&ext)
        && let Some(atlas_idx) = get_or_build_atlas_index(s)
        && let Some(parsed_guid) = Guid::parse(&guid)
        && let Some(entry) = atlas_idx.atlases.get(&parsed_guid)
    {
        objects.push(InspectedObject {
            local_id: entry.file_id,
            class_id: SPRITE_ATLAS_CLASS_ID,
            is_main: true,
            is_representation: true,
            script_guid: None,
            script_local_id: None,
        });
        if entry.is_variant
            && let Some(master_guid) = entry.master
        {
            let (master_fid, master_ref_type) = atlas_idx
                .atlases
                .get(&master_guid)
                .map(|m| (m.file_id, if m.is_v2 { 3 } else { 2 }))
                .unwrap_or((SPRITE_ATLAS_V2_FILE_ID, 3));
            references.push(InspectedRef {
                source_local_id: entry.file_id,
                target_guid: format!("{:032x}", master_guid.0),
                target_local_id: master_fid,
                ref_type: master_ref_type,
            });
        }
        let db = s.db();
        for (tex_guid, sprite_id) in atlas_idx.member_sprites_for_atlas(entry, &db) {
            references.push(InspectedRef {
                source_local_id: entry.file_id,
                target_guid: format!("{:032x}", tex_guid.0),
                target_local_id: sprite_id,
                ref_type: 0,
            });
        }
    } else if is_serialized_asset_ext(&ext) || ext == "spriteatlasv2" {
        if let Ok(docs) = load_yaml_or_binary_docs(s, &file) {
            let is_prefab = ext == "prefab";
            let is_scene = ext == "unity";
            // For prefabs, identify root GameObject as main representation.
            let mut root_go_id: Option<i64> = None;
            if is_prefab {
                for doc in &docs {
                    if doc.class_id == 4 || doc.class_id == 224 {
                        let father = doc
                            .body
                            .get("m_Father")
                            .and_then(|v| v.get("fileID"))
                            .and_then(Value::as_str)
                            .and_then(|s| s.parse::<i64>().ok())
                            .unwrap_or(0);
                        if father == 0 {
                            root_go_id = doc
                                .body
                                .get("m_GameObject")
                                .and_then(|v| v.get("fileID"))
                                .and_then(Value::as_str)
                                .and_then(|s| s.parse::<i64>().ok());
                            if root_go_id.is_some() {
                                break;
                            }
                        }
                    }
                }
            }
            let mut has_main = false;
            for doc in &docs {
                // Skip PrefabInstance (1001) / SceneRoots (1660057539) editor-only docs.
                if doc.class_id == 1001 || doc.class_id == 1660057539 {
                    continue;
                }
                if is_scene && doc.class_id == 157 {
                    // `m_LightingDataAsset` is Editor-only; its runtime assets (lightmaps,
                    // baked reflection cubemaps) are emitted below and its lighting data is
                    // baked inline into the built scene during `write_serialized`.
                    if let Value::Map(map) = &doc.body {
                        for (k, v) in &map.0 {
                            if k == "m_LightingDataAsset" || is_editor_prefab_link_key(k) {
                                continue;
                            }
                            extract_pptr_refs(doc.file_id, &guid, v, &mut references);
                        }
                    }
                    continue;
                }
                extract_doc_pptr_refs(doc.file_id, &guid, &doc.body, &mut references);
                if is_scene {
                    continue;
                }
                let is_main = if is_prefab {
                    match root_go_id {
                        Some(id) => doc.file_id == id,
                        None => !has_main && doc.class_id == 1,
                    }
                } else {
                    !has_main
                };
                if is_main {
                    has_main = true;
                }
                let is_representation = if is_prefab {
                    is_main
                } else {
                    !matches!(doc.class_id, 1 | 4 | 224) || is_main
                };
                let (script_guid, script_local_id) = doc_script_ref(doc);
                objects.push(InspectedObject {
                    local_id: doc.file_id,
                    class_id: doc.class_id,
                    is_main,
                    is_representation,
                    script_guid,
                    script_local_id,
                });
            }
            if is_scene {
                collect_scene_lighting_data_refs(s, &docs, &mut references);
            }
        }
    } else if is_texture_ext(&ext) {
        let shape = unbound_assets::meta::peek_texture_meta_shape(&file)
            .unwrap_or(unbound_assets::texture::TextureShape::Texture2D);
        let (tex_local_id, tex_class_id) = match shape {
            unbound_assets::texture::TextureShape::Cube => (8900000, 89),
            unbound_assets::texture::TextureShape::Texture2DArray => (18700000, 187),
            unbound_assets::texture::TextureShape::Texture3D => (11700000, 117),
            unbound_assets::texture::TextureShape::Texture2D => (2800000, 28),
        };
        let sprites = if shape == unbound_assets::texture::TextureShape::Texture2D {
            parse_texture_meta_sprites(&file)
        } else {
            Vec::new()
        };
        let atlas_idx = (!sprites.is_empty())
            .then(|| get_or_build_atlas_index(s))
            .flatten();
        let parsed_guid = Guid::parse(&guid);
        let all_sprites_atlas_packed = !sprites.is_empty()
            && atlas_idx.as_deref().is_some_and(|idx| {
                parsed_guid.is_some_and(|g| {
                    sprites
                        .iter()
                        .all(|&sid| !idx.atlases_for_sprite(g, sid).is_empty())
                })
            });
        if !all_sprites_atlas_packed {
            objects.push(InspectedObject {
                local_id: tex_local_id,
                class_id: tex_class_id,
                is_main: true,
                is_representation: true,
                script_guid: None,
                script_local_id: None,
            });
        }
        for (idx_pos, sprite_id) in sprites.into_iter().enumerate() {
            objects.push(InspectedObject {
                local_id: sprite_id,
                class_id: 213,
                is_main: all_sprites_atlas_packed && idx_pos == 0,
                is_representation: true,
                script_guid: None,
                script_local_id: None,
            });
            let packing_atlases = atlas_idx
                .as_deref()
                .and_then(|idx| parsed_guid.map(|g| idx.atlases_for_sprite(g, sprite_id)))
                .unwrap_or_default();
            if packing_atlases.is_empty() {
                references.push(InspectedRef {
                    source_local_id: sprite_id,
                    target_guid: guid.clone(),
                    target_local_id: 2800000,
                    ref_type: 0,
                });
            } else if let Some(direct) = packing_atlases.iter().find(|a| a.include_in_build) {
                references.push(InspectedRef {
                    source_local_id: sprite_id,
                    target_guid: format!("{:032x}", direct.guid.0),
                    target_local_id: direct.file_id,
                    ref_type: if direct.is_v2 { 3 } else { 2 },
                });
            }
        }
    } else if is_audio_ext(&ext) {
        objects.push(InspectedObject {
            local_id: 8300000,
            class_id: 83,
            is_main: true,
            is_representation: true,
            script_guid: None,
            script_local_id: None,
        });
    } else if ext == "shader" {
        objects.push(InspectedObject {
            local_id: 4800000,
            class_id: 48,
            is_main: true,
            is_representation: true,
            script_guid: None,
            script_local_id: None,
        });
    } else if ext == "shadergraph" {
        objects.push(InspectedObject {
            local_id: SHADERGRAPH_MAIN_FILE_ID,
            class_id: 48,
            is_main: true,
            is_representation: true,
            script_guid: None,
            script_local_id: None,
        });
    } else if ext == "compute" {
        objects.push(InspectedObject {
            local_id: 7200000,
            class_id: 72,
            is_main: true,
            is_representation: true,
            script_guid: None,
            script_local_id: None,
        });
    } else if ext == "cs" {
        objects.push(InspectedObject {
            local_id: 11500000,
            class_id: 115,
            is_main: true,
            is_representation: true,
            script_guid: None,
            script_local_id: None,
        });
    } else if ext == "ttf" || ext == "otf" {
        objects.push(InspectedObject {
            local_id: 12800000,
            class_id: 128,
            is_main: true,
            is_representation: true,
            script_guid: None,
            script_local_id: None,
        });
    } else if is_text_ext(&ext) {
        objects.push(InspectedObject {
            local_id: 4900000,
            class_id: 49,
            is_main: true,
            is_representation: true,
            script_guid: None,
            script_local_id: None,
        });
    } else if is_model_ext(&ext) {
        if let Some(parsed_guid) = Guid::parse(&guid)
            && let Ok(docs) = crate::state::model_documents_for_guid(parsed_guid)
        {
            inspect_model_documents(&docs, &guid, &mut objects, &mut references);
        }
        if objects.is_empty() {
            objects.push(InspectedObject {
                local_id: 100000,
                class_id: 1,
                is_main: true,
                is_representation: true,
                script_guid: None,
                script_local_id: None,
            });
        }
    } else if file.is_file() {
        objects.push(InspectedObject {
            local_id: 102900000,
            class_id: 1029,
            is_main: true,
            is_representation: true,
            script_guid: None,
            script_local_id: None,
        });
    }

    Ok(serde_json::to_string(&InspectAssetResponse {
        guid,
        file_type,
        objects,
        references,
        is_scripted,
    })?)
}

// --------------------------------------------------------------------------- write-serialized

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SerializeObjectEntry {
    guid: String,
    local_id: i64,
    #[serde(default)]
    file_type: i32,
    #[serde(default)]
    file_path: String,
    serialization_index: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReferenceMapEntry {
    guid: String,
    local_id: i64,
    internal_file_name: String,
    serialization_index: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BundleAssetEntry {
    address: String,
    #[serde(default)]
    internal_name: String,
    #[serde(default)]
    included_indices: Vec<i64>,
    #[serde(default)]
    preload_indices: Vec<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BundleInfoInput {
    bundle_name: String,
    #[serde(default)]
    is_scene_bundle: bool,
    #[serde(default)]
    assets: Vec<BundleAssetEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScriptMetaInput {
    name: String,
    class_name: String,
    #[serde(default)]
    namespace: String,
    #[serde(default)]
    assembly_name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ValidatedFieldPatchInput {
    file_id: i64,
    fields_yaml: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WriteSerializedRequest {
    output_folder: String,
    file_name: String,
    internal_name: String,
    unity_version: String,
    target_platform: i32,
    #[serde(default)]
    strip_unity_version: bool,
    #[serde(default)]
    scene_path: Option<String>,
    #[serde(default)]
    serialize_objects: Vec<SerializeObjectEntry>,
    #[serde(default)]
    reference_map: Vec<ReferenceMapEntry>,
    #[serde(default)]
    bundle_info: Option<BundleInfoInput>,
    #[serde(default)]
    scripts: HashMap<String, ScriptMetaInput>,
    #[serde(default)]
    scripted_assets: HashMap<String, String>,
    #[serde(default)]
    validated_patches: HashMap<String, Vec<ValidatedFieldPatchInput>>,
    #[serde(default)]
    scene_validated_patches: Vec<ValidatedFieldPatchInput>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ResourceFileOutput {
    file_name: String,
    file_alias: String,
    serialized_file: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SerializedObjectOutput {
    guid: String,
    local_id: i64,
    file_type: i32,
    file_path: String,
    file_name: String,
    offset: u64,
    size: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExternalFileRefOutput {
    file_path: String,
    #[serde(rename = "type")]
    ref_type: i32,
    guid: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WriteSerializedResponse {
    resource_files: Vec<ResourceFileOutput>,
    serialized_objects: Vec<SerializedObjectOutput>,
    external_file_references: Vec<ExternalFileRefOutput>,
}

fn guid_to_external_bytes(hex: &str) -> [u8; 16] {
    let mut out = [0u8; 16];
    let raw = hex.as_bytes();
    let nib = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    };
    for (i, slot) in out.iter_mut().enumerate() {
        if let (Some(&lo_c), Some(&hi_c)) = (raw.get(i * 2), raw.get(i * 2 + 1))
            && let (Some(lo), Some(hi)) = (nib(lo_c), nib(hi_c))
        {
            // External::guid_hex prints low nibble first, high nibble second.
            *slot = (hi << 4) | lo;
        }
    }
    out
}

fn decode_hex_bytes(hex: &str) -> Vec<u8> {
    let raw = hex.as_bytes();
    let nib = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    };
    let mut out = Vec::with_capacity(raw.len() / 2);
    for pair in raw.chunks_exact(2) {
        if let (Some(hi), Some(lo)) = (nib(pair[0]), nib(pair[1])) {
            out.push((hi << 4) | lo);
        }
    }
    out
}

fn strip_shared_assets_suffix(name: &str) -> Option<&str> {
    const SUFFIX: &str = ".sharedassets";
    if name.len() <= SUFFIX.len() {
        return None;
    }
    let split = name.len() - SUFFIX.len();
    if name.is_char_boundary(split) && name[split..].eq_ignore_ascii_case(SUFFIX) {
        Some(&name[..split])
    } else {
        None
    }
}

fn normalize_scene_file_name(raw: &str) -> &str {
    let trimmed = raw.trim();
    let base = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    strip_shared_assets_suffix(base).unwrap_or(base)
}

/// Normalizes YAML-loaded `Texture2D`/`Cubemap`, `AnimationClip`, and `Mesh` documents for binary
/// `SerializedFile` output:
/// - YAML `Texture2D`/`Cubemap` stores pixel bytes in `_typelessdata` and a decimal byte count in
///   `image data`; binary `SerializedFile` expects raw bytes under `image data` (`TypelessData`).
/// - YAML `AnimationClip` carries Editor-only `m_EditorCurves` and `m_EulerEditorCurves` caches
///   that Unity strips from player builds.
/// - YAML `Mesh` stores inline vertex bytes in `m_VertexData._typelessdata` with a byte count in
///   `m_DataSize`; moving those bytes into `.resS` via `m_StreamData` lets `inline_mesh` hydrate
///   them identically to Unity-built bundles.
fn normalize_yaml_doc_for_bundle(
    doc: &mut Document,
    res_s_internal: &str,
    res_s_buf: &mut Vec<u8>,
) {
    strip_editor_prefab_links(&mut doc.body);
    let Value::Map(map) = &mut doc.body else {
        return;
    };
    if doc.class_id == 74 {
        for key in ["m_EditorCurves", "m_EulerEditorCurves"] {
            if let Some((_, val)) = map.0.iter_mut().find(|(k, _)| k == key) {
                *val = Value::Seq(Vec::new());
            }
        }
        compact_clip_keyframes_for_bundle(map);
        return;
    }
    if matches!(doc.class_id, 28 | 89) {
        if let Some(pos) = map.0.iter().position(|(k, _)| k == "_typelessdata") {
            let (_, typeless) = map.0.remove(pos);
            if let Some((_, img)) = map.0.iter_mut().find(|(k, _)| k == "image data") {
                *img = typeless;
            } else {
                map.0.push(("image data".to_string(), typeless));
            }
        }
        return;
    }
    if doc.class_id == 43 {
        let has_stream_path = map
            .get("m_StreamData")
            .and_then(|s| s.get("path"))
            .and_then(Value::as_str)
            .is_some_and(|p| !p.is_empty());
        if has_stream_path {
            return;
        }
        let mut extracted_bytes: Option<Vec<u8>> = None;
        if let Some((_, Value::Map(vdata))) = map.0.iter_mut().find(|(k, _)| k == "m_VertexData")
            && let Some(pos) = vdata.0.iter().position(|(k, _)| k == "_typelessdata")
        {
            let (_, val) = vdata.0.remove(pos);
            match val {
                Value::Bytes(b) => extracted_bytes = Some(b),
                Value::Scalar(h) => extracted_bytes = Some(decode_hex_bytes(&h)),
                _ => {}
            }
            if let Some((_, sz)) = vdata.0.iter_mut().find(|(k, _)| k == "m_DataSize") {
                *sz = scalar(0);
            }
        }
        if let Some(bytes) = extracted_bytes {
            let (offset, size, path) = if !bytes.is_empty() {
                while !res_s_buf.len().is_multiple_of(16) {
                    res_s_buf.push(0);
                }
                let off = res_s_buf.len();
                res_s_buf.extend_from_slice(&bytes);
                (off, bytes.len(), format!("archive:/{res_s_internal}"))
            } else {
                (0, 0, String::new())
            };
            let stream_val = Value::Map(Map::from(vec![
                ("offset".to_string(), scalar(offset)),
                ("size".to_string(), scalar(size)),
                ("path".to_string(), scalar(path)),
            ]));
            if let Some((_, existing)) = map.0.iter_mut().find(|(k, _)| k == "m_StreamData") {
                *existing = stream_val;
            } else {
                map.0.push(("m_StreamData".to_string(), stream_val));
            }
        }
    }
}

/// Strips Editor-only `serializedVersion` and `tangentMode` from `AnimationClip` Hermite
/// keyframes in player bundles, and omits default `weightedMode`/`inWeight`/`outWeight` on
/// unweighted keyframes (`weightedMode == 0`) while preserving weighted Bezier keys verbatim.
fn compact_clip_keyframes_for_bundle(clip_map: &mut Map) {
    for curve_list_key in [
        "m_RotationCurves",
        "m_PositionCurves",
        "m_ScaleCurves",
        "m_EulerCurves",
        "m_FloatCurves",
    ] {
        let Some((_, Value::Seq(curves))) =
            clip_map.0.iter_mut().find(|(k, _)| k == curve_list_key)
        else {
            continue;
        };
        for curve_entry in curves.iter_mut() {
            let Value::Map(entry_map) = curve_entry else {
                continue;
            };
            let Some((_, Value::Map(curve_map))) =
                entry_map.0.iter_mut().find(|(k, _)| k == "curve")
            else {
                continue;
            };
            let Some((_, Value::Seq(frames))) =
                curve_map.0.iter_mut().find(|(k, _)| k == "m_Curve")
            else {
                continue;
            };
            for frame in frames.iter_mut() {
                let Value::Map(kf) = frame else { continue };
                let weighted = kf
                    .get("weightedMode")
                    .and_then(Value::as_i64)
                    .is_some_and(|w| w != 0);
                kf.0.retain(|(k, _)| {
                    if k == "serializedVersion" || k == "tangentMode" {
                        return false;
                    }
                    if !weighted && (k == "weightedMode" || k == "inWeight" || k == "outWeight") {
                        return false;
                    }
                    true
                });
            }
        }
    }
}

fn make_pptr(file_id: i32, path_id: i64) -> Value {
    Value::Map(Map::from(vec![
        ("m_FileID".to_string(), Value::Scalar(file_id.to_string())),
        ("m_PathID".to_string(), Value::Scalar(path_id.to_string())),
    ]))
}

fn scalar<T: ToString>(v: T) -> Value {
    Value::Scalar(v.to_string())
}

fn build_monoscript_doc(path_id: i64, meta: &ScriptMetaInput) -> Document {
    Document {
        class_id: 115,
        file_id: path_id,
        stripped: false,
        type_name: "MonoScript".to_string(),
        body: Value::Map(Map::from(vec![
            ("m_Name".to_string(), scalar(&meta.name)),
            ("m_ClassName".to_string(), scalar(&meta.class_name)),
            ("m_Namespace".to_string(), scalar(&meta.namespace)),
            ("m_AssemblyName".to_string(), scalar(&meta.assembly_name)),
        ])),
    }
}

const BUILD_TARGET_IOS: i32 = 9;
const BUILD_TARGET_ANDROID: i32 = 13;
const BUILD_TARGET_WEBGL: i32 = 20;

fn texture_importer_for_target(
    s: &RuntimeState,
    target_platform: i32,
) -> unbound_assets::texture::TextureImporter {
    let mut importer = s.current_texture_importer();
    // SBP bundle serialization writes the target platform's own GPU block format directly;
    // avoid generating a redundant desktop BC7 fallback during bundle builds.
    importer.compress = false;
    match target_platform {
        BUILD_TARGET_ANDROID => {
            importer.build_target = "Android".to_string();
            importer.normal_maps_xyz = true;
            importer.lighting = s.lighting_encodings("Android");
            importer.mobile_compression_bypass =
                Some(unbound_assets::texture::MobileCompressionBypass::NONE);
        }
        BUILD_TARGET_IOS => {
            importer.build_target = "iPhone".to_string();
            importer.normal_maps_xyz = true;
            importer.lighting = s.lighting_encodings("iOS");
            importer.mobile_compression_bypass =
                Some(unbound_assets::texture::MobileCompressionBypass::NONE);
        }
        BUILD_TARGET_WEBGL => {
            importer.build_target = "WebGL".to_string();
            importer.normal_maps_xyz = false;
            importer.lighting = s.lighting_encodings("WebGL");
        }
        2 | 5 | 19 | 24 => {
            importer.build_target = "Standalone".to_string();
            importer.normal_maps_xyz = false;
            importer.lighting = s.lighting_encodings("Standalone");
        }
        _ => {}
    }
    importer
}

fn is_bundle_decodable_ldr_block_format(format: unbound_assets::texture::BlockFormat) -> bool {
    use unbound_assets::texture::BlockFormat;
    !format.is_astc_hdr() && format != BlockFormat::Bc6h
}

fn block_format_fits_2d_dimensions(
    format: unbound_assets::texture::BlockFormat,
    width: u32,
    height: u32,
    mip_count: usize,
) -> bool {
    if width == 0 || height == 0 || mip_count == 0 {
        return false;
    }
    let full_chain = (u32::BITS - width.max(height).leading_zeros()) as usize;
    if mip_count > full_chain {
        return false;
    }
    let is_pot = width.is_power_of_two() && height.is_power_of_two();
    if format.is_astc() {
        return mip_count == 1 || is_pot;
    }
    if format == unbound_assets::texture::BlockFormat::Etc1 {
        return width % 4 == 0 && height % 4 == 0 && is_pot;
    }
    width % 4 == 0 && height % 4 == 0 && (mip_count == 1 || is_pot)
}

fn expected_compressed_mip_bytes(
    format: unbound_assets::texture::BlockFormat,
    width: u32,
    height: u32,
) -> usize {
    let block = format.footprint() as usize;
    let bytes = format.block_bytes();
    (width as usize).div_ceil(block).max(1) * (height as usize).div_ceil(block).max(1) * bytes
}

fn select_fallback_mobile_block_format(
    imported: &unbound_assets::texture::ImportedTexture,
    target_platform: i32,
    mip_count: usize,
) -> Option<unbound_assets::texture::BlockFormat> {
    use unbound_assets::texture::{BlockFormat, TextureType};
    let s = &imported.settings;
    if imported.format != unbound_assets::texture::TextureFormat::Rgba8
        || s.shape != unbound_assets::texture::TextureShape::Texture2D
        || imported.layers.max(1) != 1
        || s.texture_type == TextureType::Cursor
        || (s.uncompressed && s.explicit_format.is_none())
    {
        return None;
    }

    let auto_compressible_type = matches!(
        s.texture_type,
        TextureType::Default
            | TextureType::NormalMap
            | TextureType::Sprite
            | TextureType::Gui
            | TextureType::Lightmap
    );

    match target_platform {
        BUILD_TARGET_IOS => {
            if let Some(explicit) = s.explicit_format {
                let fmt = BlockFormat::from_unity_format(explicit as i32)?;
                if (fmt.is_astc() || fmt.is_etc())
                    && is_bundle_decodable_ldr_block_format(fmt)
                    && block_format_fits_2d_dimensions(
                        fmt,
                        imported.width,
                        imported.height,
                        mip_count,
                    )
                {
                    return Some(fmt);
                }
                return None;
            }
            if !auto_compressible_type || imported.width < 4 || imported.height < 4 {
                return None;
            }
            let fmt = match s.compression {
                2 => BlockFormat::Astc4x4,
                3 => BlockFormat::Astc8x8,
                _ => BlockFormat::Astc6x6,
            };
            block_format_fits_2d_dimensions(fmt, imported.width, imported.height, mip_count)
                .then_some(fmt)
        }
        BUILD_TARGET_ANDROID => {
            // `TextureImporter` already encodes every measured Android format into
            // `imported.blocks` or `imported.crunched`. Handle remaining mobile-compressed cases
            // that `TextureImporter` leaves uncompressed:
            // (a) explicit Android LDR ETC/ASTC override on NPOT/non-multiple-of-4 textures ->
            //     use the explicit format if dimensions fit, else fall back to LDR ASTC for
            //     mipless textures >= 4x4;
            // (b) automatic mipless NPOT multiple-of-4 textures under ETC default ->
            //     ETC2_RGB / ETC2_RGBA8;
            // (c) automatic mipless non-multiple-of-4 compressed textures -> LDR ASTC.
            if let Some(explicit) = s.explicit_format {
                if let Some(fmt) = BlockFormat::from_unity_format(explicit as i32)
                    && (fmt.is_astc() || fmt.is_etc())
                    && is_bundle_decodable_ldr_block_format(fmt)
                {
                    if block_format_fits_2d_dimensions(
                        fmt,
                        imported.width,
                        imported.height,
                        mip_count,
                    ) {
                        return Some(fmt);
                    }
                    if mip_count == 1 && imported.width >= 4 && imported.height >= 4 {
                        let fallback = match s.compression {
                            2 => BlockFormat::Astc4x4,
                            3 => BlockFormat::Astc8x8,
                            _ => BlockFormat::Astc6x6,
                        };
                        return Some(fallback);
                    }
                }
                return None;
            }
            if !auto_compressible_type
                || mip_count != 1
                || imported.width < 4
                || imported.height < 4
            {
                return None;
            }
            if imported.width % 4 == 0 && imported.height % 4 == 0 {
                let fmt = if imported.has_alpha && s.texture_type != TextureType::NormalMap {
                    BlockFormat::Etc2Rgba8
                } else {
                    BlockFormat::Etc2Rgb
                };
                block_format_fits_2d_dimensions(fmt, imported.width, imported.height, mip_count)
                    .then_some(fmt)
            } else {
                let fmt = match s.compression {
                    2 => BlockFormat::Astc4x4,
                    3 => BlockFormat::Astc8x8,
                    _ => BlockFormat::Astc6x6,
                };
                Some(fmt)
            }
        }
        _ => None,
    }
}

fn encode_bundle_texture_payload(
    imports: &unbound_assets::AssetCache,
    imported: &mut unbound_assets::texture::ImportedTexture,
    file: &Path,
    target_platform: i32,
) -> Result<(i32, usize, Vec<u8>)> {
    let image_count = imported.layers.max(1);
    let is_2d_single = imported.settings.shape == unbound_assets::texture::TextureShape::Texture2D
        && image_count == 1;

    // Fast path: preserve Crunch-compressed payloads (`DXT1Crunched` / `DXT5Crunched` /
    // `ETC_RGB4Crunched` / `ETC2_RGBA8Crunched`) already produced & cached by TextureImporter.
    if is_2d_single
        && !imported.blocks_top_down
        && imported.format == unbound_assets::texture::TextureFormat::Rgba8
        && let Some(ref crunched) = imported.crunched
        && !crunched.data.is_empty()
    {
        let mip_count = imported
            .blocks
            .as_ref()
            .map(|b| b.mips.len())
            .filter(|&n| n > 0)
            .unwrap_or_else(|| imported.stored_mip_count.max(1) as usize);
        return Ok((
            crunched.format.unity_format(),
            mip_count,
            crunched.data.to_vec(),
        ));
    }

    // Fast path: reuse target-compressed GPU blocks already computed & cached by TextureImporter.
    if is_2d_single
        && !imported.blocks_top_down
        && imported.format == unbound_assets::texture::TextureFormat::Rgba8
        && let Some(ref blocks) = imported.blocks
        && is_bundle_decodable_ldr_block_format(blocks.format)
        && block_format_fits_2d_dimensions(
            blocks.format,
            imported.width,
            imported.height,
            blocks.mips.len(),
        )
    {
        let mut sizes_valid = true;
        let mut total_bytes = 0usize;
        for (mip_idx, mip_bytes) in blocks.mips.iter().enumerate() {
            let mw = (imported.width >> mip_idx).max(1);
            let mh = (imported.height >> mip_idx).max(1);
            let expected = expected_compressed_mip_bytes(blocks.format, mw, mh);
            if mip_bytes.len() != expected {
                sizes_valid = false;
                break;
            }
            total_bytes += mip_bytes.len();
        }
        if sizes_valid {
            let mut buf = Vec::with_capacity(total_bytes);
            for mip_bytes in &blocks.mips {
                buf.extend_from_slice(mip_bytes);
            }
            return Ok((blocks.format.unity_format(), blocks.mips.len(), buf));
        }
    }

    imported.ensure_mips(imports)?;
    if imported.mips.is_empty() && imported.width > 0 && imported.height > 0 {
        bail!(
            "imported texture '{}' produced no CPU mip data after ensure_mips",
            file.display()
        );
    }
    let mip_count = (imported.mips.len() / image_count as usize).max(1);

    // Fallback mobile compression path (iOS ASTC/ETC and Android NPOT ETC2/ASTC).
    if is_2d_single
        && let Some(fmt) = select_fallback_mobile_block_format(imported, target_platform, mip_count)
    {
        let quality = imported.settings.compression_quality.clamp(0, 100);
        let expected_total: usize = imported
            .mips
            .iter()
            .map(|mip| expected_compressed_mip_bytes(fmt, mip.width.max(1), mip.height.max(1)))
            .sum();
        let mut buf = Vec::with_capacity(expected_total);
        let mut all_ok = true;
        for mip in &imported.mips {
            if let Some(encoded) = unbound_assets::texture::compress_ldr_block_level(
                &mip.data,
                mip.width.max(1),
                mip.height.max(1),
                fmt,
                quality,
            ) {
                buf.extend_from_slice(&encoded);
            } else {
                all_ok = false;
                break;
            }
        }
        if all_ok {
            return Ok((fmt.unity_format(), mip_count, buf));
        }
    }

    // Uncompressed fallback: use RGB24 (3) for opaque 2D LDR textures unless RGBA32 was
    // explicitly required (or TextureType::Cursor, which requires RGBA32), otherwise RGBA32 (4)
    // or RGBAFloat (20).
    let use_rgb24 = is_2d_single
        && imported.format == unbound_assets::texture::TextureFormat::Rgba8
        && !imported.has_alpha
        && imported.settings.texture_type != unbound_assets::texture::TextureType::Cursor
        && imported.settings.format_alpha != Some(true)
        && imported.settings.explicit_format != Some(4);
    if use_rgb24 {
        let total_px: usize = imported.mips.iter().map(|m| m.data.len() / 4).sum();
        let mut buf = Vec::with_capacity(total_px * 3);
        for mip in &imported.mips {
            for px in mip.data.chunks_exact(4) {
                buf.extend_from_slice(&px[..3]);
            }
        }
        return Ok((3, mip_count, buf));
    }

    let texture_format = match imported.format {
        unbound_assets::texture::TextureFormat::Rgba8 => 4, // RGBA32
        unbound_assets::texture::TextureFormat::Rgba32F => 20, // RGBAFloat
    };
    // `import_cubemap` stores each cubemap face bottom-up to match `ImportedTexture`'s uniform
    // bottom-up CPU mip convention, whereas Unity 6000.0.71f1 AssetBundle Cubemap (class 89)
    // streams, `Cubemap.ReadSerialized`, and GPU `textureSample(texture_cube<f32>, ...)` expect
    // cubemap faces top-down.
    let flip_cube_faces = imported.settings.shape == unbound_assets::texture::TextureShape::Cube;
    let total_bytes: usize = imported.mips.iter().map(|m| m.data.len()).sum();
    let mut buf = Vec::with_capacity(total_bytes);
    for mip in &imported.mips {
        if flip_cube_faces && mip.height > 1 {
            let row_bytes = mip.data.len() / mip.height as usize;
            let start = buf.len();
            buf.extend_from_slice(&mip.data);
            unbound_assets::texture::flip_rows(&mut buf[start..], row_bytes);
        } else {
            buf.extend_from_slice(&mip.data);
        }
    }
    Ok((texture_format, mip_count, buf))
}

fn clamp_bundle_sprite_axis(pos: f32, size: f32, tex_extent: f32) -> (f32, f32) {
    let pos = if pos.is_finite() { pos } else { 0.0 };
    let size = if size.is_finite() { size } else { 0.0 };
    if tex_extent <= 0.0 || !tex_extent.is_finite() {
        return (pos.max(0.0), size.max(1.0));
    }
    let min_size = 1.0_f32.min(tex_extent);
    let max_pos = (tex_extent - min_size).max(0.0);
    let clamped_pos = pos.clamp(0.0, max_pos);
    let max_size = (tex_extent - clamped_pos).max(min_size);
    let clamped_size = size.clamp(min_size, max_size);
    (clamped_pos, clamped_size)
}

fn clamp_bundle_sprite_rect(
    rect: &unbound_assets::sprite::Rect,
    tex_w: f32,
    tex_h: f32,
) -> (f32, f32, f32, f32) {
    let (rx, rw) = clamp_bundle_sprite_axis(rect.x, rect.width, tex_w);
    let (ry, rh) = clamp_bundle_sprite_axis(rect.y, rect.height, tex_h);
    (rx, ry, rw, rh)
}

fn build_texture_document(
    imported: &unbound_assets::texture::ImportedTexture,
    class_id: i32,
    type_name: &str,
    file_id: i64,
    tex_dim: i32,
    texture_format: i32,
    mip_count: usize,
    offset: usize,
    size: usize,
    res_s_name: &str,
) -> Document {
    let image_count = imported.layers.max(1);
    let wrap_mode = |m: unbound_assets::texture::WrapMode| -> i32 {
        match m {
            unbound_assets::texture::WrapMode::Repeat => 0,
            unbound_assets::texture::WrapMode::Clamp => 1,
            unbound_assets::texture::WrapMode::Mirror => 2,
            unbound_assets::texture::WrapMode::MirrorOnce => 3,
        }
    };
    let filter_mode = match imported.filter {
        unbound_assets::texture::FilterMode::Point => 0,
        unbound_assets::texture::FilterMode::Bilinear => 1,
        unbound_assets::texture::FilterMode::Trilinear => 2,
    };

    let tex_body = Value::Map(Map::from(vec![
        ("m_Name".to_string(), scalar(&imported.name)),
        ("m_Width".to_string(), scalar(imported.width)),
        ("m_Height".to_string(), scalar(imported.height)),
        ("m_CompleteImageSize".to_string(), scalar(size)),
        ("m_TextureFormat".to_string(), scalar(texture_format)),
        ("m_MipCount".to_string(), scalar(mip_count)),
        (
            "m_IsReadable".to_string(),
            scalar(u8::from(imported.is_readable)),
        ),
        ("m_ImageCount".to_string(), scalar(image_count)),
        ("m_TextureDimension".to_string(), scalar(tex_dim)),
        (
            "m_TextureSettings".to_string(),
            Value::Map(Map::from(vec![
                ("m_FilterMode".to_string(), scalar(filter_mode)),
                ("m_Aniso".to_string(), scalar(imported.aniso)),
                ("m_MipBias".to_string(), scalar(imported.mip_bias)),
                ("m_WrapU".to_string(), scalar(wrap_mode(imported.wrap_u))),
                ("m_WrapV".to_string(), scalar(wrap_mode(imported.wrap_v))),
                ("m_WrapW".to_string(), scalar(wrap_mode(imported.wrap_w))),
            ])),
        ),
        ("m_LightmapFormat".to_string(), scalar(imported.usage_mode)),
        ("m_ColorSpace".to_string(), scalar(u8::from(imported.srgb))),
        ("image data".to_string(), scalar("")),
        (
            "m_StreamData".to_string(),
            Value::Map(Map::from(vec![
                ("offset".to_string(), scalar(offset)),
                ("size".to_string(), scalar(size)),
                ("path".to_string(), scalar(format!("archive:/{res_s_name}"))),
            ])),
        ),
    ]));
    Document {
        class_id,
        file_id,
        stripped: false,
        type_name: type_name.to_string(),
        body: tex_body,
    }
}

#[cfg(test)]
fn synthesize_texture_and_sprites(
    imports: &unbound_assets::AssetCache,
    importer: &unbound_assets::texture::TextureImporter,
    target_platform: i32,
    file: &Path,
    res_s_name: &str,
) -> Result<(Vec<Document>, Vec<u8>)> {
    synthesize_texture_and_sprites_with_atlas(
        imports,
        importer,
        target_platform,
        file,
        res_s_name,
        None,
        true,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn synthesize_texture_and_sprites_with_atlas(
    imports: &unbound_assets::AssetCache,
    importer: &unbound_assets::texture::TextureImporter,
    target_platform: i32,
    file: &Path,
    res_s_name: &str,
    tex_guid: Option<Guid>,
    need_texture_obj: bool,
    atlas_index: Option<&BuildAtlasIndex>,
) -> Result<(Vec<Document>, Vec<u8>)> {
    let meta = PathBuf::from(format!("{}.meta", file.display()));
    let imported = imports.get_or_import_shallow(importer, file, &meta)?;
    let mut imported =
        std::sync::Arc::try_unwrap(imported).unwrap_or_else(|shared| (*shared).clone());
    let mut docs = Vec::new();

    let (class_id, type_name, file_id, tex_dim) = match imported.settings.shape {
        unbound_assets::texture::TextureShape::Texture2D => (28, "Texture2D", 2800000, 2),
        unbound_assets::texture::TextureShape::Cube => (89, "Cubemap", 8900000, 4),
        unbound_assets::texture::TextureShape::Texture2DArray => {
            bail!(
                "Texture2DArray '{}' is not supported in ContentBuildInterface bundle serialization",
                file.display()
            );
        }
        unbound_assets::texture::TextureShape::Texture3D => {
            bail!(
                "Texture3D '{}' is not supported in ContentBuildInterface bundle serialization",
                file.display()
            );
        }
    };
    let payload = if need_texture_obj {
        let (texture_format, mip_count, payload) =
            encode_bundle_texture_payload(imports, &mut imported, file, target_platform)?;
        let size = payload.len();
        docs.push(build_texture_document(
            &imported,
            class_id,
            type_name,
            file_id,
            tex_dim,
            texture_format,
            mip_count,
            0,
            size,
            res_s_name,
        ));
        payload
    } else {
        Vec::new()
    };

    // Synthesize Sprite sub-assets matching Sprite.Serialized.cs expectations.
    let tex_w = imported.width as f32;
    let tex_h = imported.height as f32;
    for sp in &imported.sprites {
        let ppu = if sp.texture_pixels_per_unit > 0.0 {
            sp.texture_pixels_per_unit
        } else if sp.pixels_per_unit > 0.0 {
            sp.pixels_per_unit
        } else {
            100.0
        };
        let (rx, ry, rw, rh) = clamp_bundle_sprite_rect(&sp.texture_rect, tex_w, tex_h);
        let pivot_x = sp.pivot[0];
        let pivot_y = sp.pivot[1];

        // 4 full-rect quad vertices in sprite local units (origin at pivot).
        let x0 = -pivot_x * rw / ppu;
        let x1 = (1.0 - pivot_x) * rw / ppu;
        let y0 = -pivot_y * rh / ppu;
        let y1 = (1.0 - pivot_y) * rh / ppu;
        let u0 = if tex_w > 0.0 { rx / tex_w } else { 0.0 };
        let u1 = if tex_w > 0.0 { (rx + rw) / tex_w } else { 1.0 };
        let v0 = if tex_h > 0.0 { ry / tex_h } else { 0.0 };
        let v1 = if tex_h > 0.0 { (ry + rh) / tex_h } else { 1.0 };
        let verts: [[f32; 5]; 4] = [
            [x0, y1, 0.0, u0, v1],
            [x1, y1, 0.0, u1, v1],
            [x0, y0, 0.0, u0, v0],
            [x1, y0, 0.0, u1, v0],
        ];
        let mut vert_bytes = Vec::with_capacity(4 * 20);
        for v in &verts {
            for &f in v {
                vert_bytes.extend_from_slice(&f.to_le_bytes());
            }
        }
        let indices: [u16; 6] = [0, 1, 2, 2, 1, 3];
        let mut idx_bytes = Vec::with_capacity(12);
        for &i in &indices {
            idx_bytes.extend_from_slice(&i.to_le_bytes());
        }

        // uvTransform: (ppu, rx + pivot_x * rw, ppu, ry + pivot_y * rh)
        let uv_tx = rx + pivot_x * rw;
        let uv_ty = ry + pivot_y * rh;

        let channel = |stream: i32, offset: i32, format: i32, dimension: i32| {
            Value::Map(Map::from(vec![
                ("stream".to_string(), scalar(stream)),
                ("offset".to_string(), scalar(offset)),
                ("format".to_string(), scalar(format)),
                ("dimension".to_string(), scalar(dimension)),
            ]))
        };
        // Interleaved stream 0 (20 bytes/vertex):
        //   channel 0 (Position): stream 0, offset 0, Float32 (0), dim 3
        //   channel 4 (TexCoord0): stream 0, offset 12, Float32 (0), dim 2
        let mut channels = Vec::with_capacity(14);
        for ch in 0..14 {
            match ch {
                0 => channels.push(channel(0, 0, 0, 3)),
                4 => channels.push(channel(0, 12, 0, 2)),
                _ => channels.push(channel(0, 0, 0, 0)),
            }
        }

        let packing_atlases = atlas_index
            .and_then(|idx| tex_guid.map(|g| idx.atlases_for_sprite(g, sp.file_id)))
            .unwrap_or_default();
        let is_atlas_packed = !packing_atlases.is_empty();
        let rd_texture_ref = if is_atlas_packed {
            Value::Map(Map::from(vec![("fileID".to_string(), scalar(0))]))
        } else {
            Value::Map(Map::from(vec![("fileID".to_string(), scalar(2800000))]))
        };

        let rect_val = Value::Map(Map::from(vec![
            ("serializedVersion".to_string(), scalar(2)),
            ("x".to_string(), scalar(rx)),
            ("y".to_string(), scalar(ry)),
            ("width".to_string(), scalar(rw)),
            ("height".to_string(), scalar(rh)),
        ]));
        let rd_val = Value::Map(Map::from(vec![
            ("serializedVersion".to_string(), scalar(3)),
            ("texture".to_string(), rd_texture_ref),
            (
                "alphaTexture".to_string(),
                Value::Map(Map::from(vec![("fileID".to_string(), scalar(0))])),
            ),
            ("secondaryTextures".to_string(), Value::Seq(Vec::new())),
            (
                "m_SubMeshes".to_string(),
                Value::Seq(vec![Value::Map(Map::from(vec![
                    ("serializedVersion".to_string(), scalar(2)),
                    ("firstByte".to_string(), scalar(0)),
                    ("indexCount".to_string(), scalar(6)),
                    ("topology".to_string(), scalar(0)),
                    ("baseVertex".to_string(), scalar(0)),
                    ("firstVertex".to_string(), scalar(0)),
                    ("vertexCount".to_string(), scalar(4)),
                    (
                        "localAABB".to_string(),
                        Value::Map(Map::from(vec![
                            (
                                "m_Center".to_string(),
                                Value::Map(Map::from(vec![
                                    ("x".to_string(), scalar((x0 + x1) * 0.5)),
                                    ("y".to_string(), scalar((y0 + y1) * 0.5)),
                                    ("z".to_string(), scalar(0.0)),
                                ])),
                            ),
                            (
                                "m_Extent".to_string(),
                                Value::Map(Map::from(vec![
                                    ("x".to_string(), scalar((x1 - x0) * 0.5)),
                                    ("y".to_string(), scalar((y1 - y0) * 0.5)),
                                    ("z".to_string(), scalar(0.0)),
                                ])),
                            ),
                        ])),
                    ),
                ]))]),
            ),
            ("m_IndexBuffer".to_string(), scalar(hex_lower(&idx_bytes))),
            (
                "m_VertexData".to_string(),
                Value::Map(Map::from(vec![
                    ("serializedVersion".to_string(), scalar(3)),
                    ("m_VertexCount".to_string(), scalar(4)),
                    ("m_Channels".to_string(), Value::Seq(channels)),
                    ("m_DataSize".to_string(), scalar(vert_bytes.len())),
                    ("_typelessdata".to_string(), scalar(hex_lower(&vert_bytes))),
                ])),
            ),
            ("m_Bindpose".to_string(), Value::Seq(Vec::new())),
            ("textureRect".to_string(), rect_val.clone()),
            (
                "textureRectOffset".to_string(),
                Value::Map(Map::from(vec![
                    ("x".to_string(), scalar(0.0)),
                    ("y".to_string(), scalar(0.0)),
                ])),
            ),
            (
                "atlasRectOffset".to_string(),
                Value::Map(Map::from(vec![
                    ("x".to_string(), scalar(-1.0)),
                    ("y".to_string(), scalar(-1.0)),
                ])),
            ),
            ("settingsRaw".to_string(), scalar(64)), // FullRect unpacked
            (
                "uvTransform".to_string(),
                Value::Map(Map::from(vec![
                    ("x".to_string(), scalar(ppu)),
                    ("y".to_string(), scalar(uv_tx)),
                    ("z".to_string(), scalar(ppu)),
                    ("w".to_string(), scalar(uv_ty)),
                ])),
            ),
            ("downscaleMultiplier".to_string(), scalar(1.0)),
        ]));

        let mut sprite_fields = vec![
            ("serializedVersion".to_string(), scalar(2)),
            ("m_Name".to_string(), scalar(&sp.name)),
            ("m_Rect".to_string(), rect_val),
            (
                "m_Offset".to_string(),
                Value::Map(Map::from(vec![
                    ("x".to_string(), scalar(0.0)),
                    ("y".to_string(), scalar(0.0)),
                ])),
            ),
            (
                "m_Border".to_string(),
                Value::Map(Map::from(vec![
                    ("x".to_string(), scalar(sp.border[0])),
                    ("y".to_string(), scalar(sp.border[1])),
                    ("z".to_string(), scalar(sp.border[2])),
                    ("w".to_string(), scalar(sp.border[3])),
                ])),
            ),
            ("m_PixelsToUnits".to_string(), scalar(ppu)),
            (
                "m_Pivot".to_string(),
                Value::Map(Map::from(vec![
                    ("x".to_string(), scalar(pivot_x)),
                    ("y".to_string(), scalar(pivot_y)),
                ])),
            ),
            ("m_Extrude".to_string(), scalar(1)),
            ("m_IsPolygon".to_string(), scalar(0)),
            ("m_RD".to_string(), rd_val),
            ("m_PhysicsShape".to_string(), Value::Seq(Vec::new())),
            ("m_Bones".to_string(), Value::Seq(Vec::new())),
            ("m_ScriptableObjects".to_string(), Value::Seq(Vec::new())),
        ];
        if is_atlas_packed && let Some(t_guid) = tex_guid {
            sprite_fields.push((
                "m_RenderDataKey".to_string(),
                build_render_data_key(t_guid, sp.file_id),
            ));
            let mut tags = Vec::new();
            for atlas in &packing_atlases {
                if !atlas.tag.is_empty() && !tags.iter().any(|t| t == &atlas.tag) {
                    tags.push(atlas.tag.clone());
                }
            }
            sprite_fields.push((
                "m_AtlasTags".to_string(),
                Value::Seq(tags.into_iter().map(scalar).collect()),
            ));
            let sprite_atlas_ref =
                if let Some(direct) = packing_atlases.iter().find(|a| a.include_in_build) {
                    Value::Map(Map::from(vec![
                        ("fileID".to_string(), scalar(direct.file_id)),
                        (
                            "guid".to_string(),
                            scalar(format!("{:032x}", direct.guid.0)),
                        ),
                        ("type".to_string(), scalar(2)),
                    ]))
                } else {
                    Value::Map(Map::from(vec![("fileID".to_string(), scalar(0))]))
                };
            sprite_fields.push(("m_SpriteAtlas".to_string(), sprite_atlas_ref));
        }
        let sprite_body = Value::Map(Map::from(sprite_fields));

        docs.push(Document {
            class_id: 213,
            file_id: sp.file_id,
            stripped: false,
            type_name: "Sprite".to_string(),
            body: sprite_body,
        });
    }

    Ok((docs, payload))
}

fn patch_stream_offset(doc: &mut Document, offset: usize) {
    if let Value::Map(map) = &mut doc.body
        && let Some((_, Value::Map(stream))) = map.0.iter_mut().find(|(k, _)| k == "m_StreamData")
        && let Some((_, v)) = stream.0.iter_mut().find(|(k, _)| k == "offset")
    {
        *v = scalar(offset);
    }
}

fn audio_importer_for_target(
    s: &RuntimeState,
    target_platform: i32,
) -> unbound_assets::audio::AudioImporter {
    let mut importer = s.current_audio_importer();
    match target_platform {
        BUILD_TARGET_ANDROID => importer.build_target = "Android".to_string(),
        BUILD_TARGET_IOS => importer.build_target = "iPhone".to_string(),
        2 | 5 | 19 | 24 => importer.build_target = "Standalone".to_string(),
        _ => {}
    }
    importer
}

fn is_hidden_preview_clip(doc: &Document) -> bool {
    if doc.class_id != 74 {
        return false;
    }
    let Some(map) = doc.body.as_map() else {
        return false;
    };
    let hide_flags = map
        .get("m_ObjectHideFlags")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let name = map.get("m_Name").and_then(Value::as_str).unwrap_or("");
    (hide_flags & 1) != 0 && name.starts_with("__preview__")
}

/// Inspects a model asset's documents for SBP (`GetPlayerObjectIdentifiersInAsset` /
/// `GetPlayerAssetRepresentations` / `GetPlayerDependenciesForObject`).
///
/// Model importers emit Editor-only `__preview__<take>` `AnimationClip`s (`HideInHierarchy`).
/// Unity excludes unreferenced `__preview__*` clips from player object lists and AssetBundles,
/// while preserving any preview clip explicitly referenced by another sub-asset (for example an
/// additive reference pose clip) as a non-representation dependency.
fn inspect_model_documents(
    docs: &[Document],
    guid: &str,
    objects: &mut Vec<InspectedObject>,
    references: &mut Vec<InspectedRef>,
) {
    let preview_ids: HashSet<i64> = docs
        .iter()
        .filter(|doc| is_hidden_preview_clip(doc))
        .map(|doc| doc.file_id)
        .collect();

    let ref_start = references.len();
    for doc in docs {
        if !preview_ids.contains(&doc.file_id) {
            extract_doc_pptr_refs(doc.file_id, guid, &doc.body, references);
        }
    }
    let referenced_previews: HashSet<i64> = if preview_ids.is_empty() {
        HashSet::new()
    } else {
        references[ref_start..]
            .iter()
            .filter(|r| {
                r.target_guid.eq_ignore_ascii_case(guid) && preview_ids.contains(&r.target_local_id)
            })
            .map(|r| r.target_local_id)
            .collect()
    };

    let mut has_main = false;
    for doc in docs {
        let is_preview = preview_ids.contains(&doc.file_id);
        if is_preview && !referenced_previews.contains(&doc.file_id) {
            continue;
        }
        if is_preview {
            extract_doc_pptr_refs(doc.file_id, guid, &doc.body, references);
        }
        let is_main = !has_main && doc.class_id == 1;
        if is_main {
            has_main = true;
        }
        let is_rep = is_main || (matches!(doc.class_id, 43 | 74 | 21 | 90) && !is_preview);
        objects.push(InspectedObject {
            local_id: doc.file_id,
            class_id: doc.class_id,
            is_main,
            is_representation: is_rep,
            script_guid: None,
            script_local_id: None,
        });
    }
}

fn encode_bundle_audio_fsb5(imported: &unbound_assets::audio::ImportedAudio) -> (Vec<u8>, i32) {
    let channels = imported.channels as usize;
    let rate = imported.sample_rate;
    let req_format = imported.settings.sample.compression_format;
    if req_format == 0 || imported.samples.is_empty() {
        return (
            unbound_assets::fsb5::encode_pcm16(channels, rate, &imported.samples),
            0, // AudioCompressionFormat.PCM
        );
    }
    if req_format == 1
        && rate >= 32_000
        && (1..=8).contains(&channels)
        && let Ok(vorbis) = unbound_assets::fsb5::encode_vorbis(
            channels,
            rate,
            imported.settings.sample.quality,
            &imported.samples,
        )
    {
        return (vorbis, 1); // AudioCompressionFormat.Vorbis
    }
    (
        unbound_assets::fsb5::encode_ima_adpcm(channels, rate, &imported.samples),
        2, // AudioCompressionFormat.ADPCM
    )
}

fn synthesize_audio_doc(
    s: &RuntimeState,
    target_platform: i32,
    file: &Path,
    resource_name: &str,
    resource_buf: &mut Vec<u8>,
) -> Result<Document> {
    let meta = PathBuf::from(format!("{}.meta", file.display()));
    let importer = audio_importer_for_target(s, target_platform);
    let imported = s.imports.get_or_import(&importer, file, &meta)?;
    let (fsb5, compression_format) = encode_bundle_audio_fsb5(&imported);
    let offset = resource_buf.len();
    let size = fsb5.len();
    resource_buf.extend_from_slice(&fsb5);

    let load_type = match imported.settings.sample.load_type {
        unbound_assets::audio::LoadType::DecompressOnLoad => 0,
        unbound_assets::audio::LoadType::CompressedInMemory => 1,
        unbound_assets::audio::LoadType::Streaming => 2,
    };
    let body = Value::Map(Map::from(vec![
        ("m_Name".to_string(), scalar(&imported.name)),
        ("m_LoadType".to_string(), scalar(load_type)),
        ("m_Channels".to_string(), scalar(imported.channels)),
        ("m_Frequency".to_string(), scalar(imported.sample_rate)),
        ("m_BitsPerSample".to_string(), scalar(16)),
        ("m_Length".to_string(), scalar(imported.length())),
        (
            "m_PreloadAudioData".to_string(),
            scalar(u8::from(imported.settings.sample.preload_audio_data)),
        ),
        (
            "m_LoadInBackground".to_string(),
            scalar(u8::from(imported.settings.load_in_background)),
        ),
        (
            "m_Ambisonic".to_string(),
            scalar(u8::from(imported.settings.ambisonic)),
        ),
        ("m_SubsoundIndex".to_string(), scalar(0)),
        (
            "m_CompressionFormat".to_string(),
            scalar(compression_format),
        ),
        (
            "m_Resource".to_string(),
            Value::Map(Map::from(vec![
                (
                    "m_Source".to_string(),
                    scalar(format!("archive:/{resource_name}")),
                ),
                ("m_Offset".to_string(), scalar(offset)),
                ("m_Size".to_string(), scalar(size)),
            ])),
        ),
    ]));
    Ok(Document {
        class_id: 83,
        file_id: 8300000,
        stripped: false,
        type_name: "AudioClip".to_string(),
        body,
    })
}

const SHADERGRAPH_MAIN_FILE_ID: i64 = -6465566751694194690;

fn declared_shadergraph_name(file: &Path, text: &str) -> String {
    let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("Graph");
    let mut prefix = String::from("Shader Graphs");
    let mut de = serde_json::Deserializer::from_str(text).into_iter::<serde_json::Value>();
    if let Some(Ok(first)) = de.next()
        && let Some(p) = first.get("m_Path").and_then(|v| v.as_str())
    {
        let trimmed = p.trim().trim_matches('/');
        if !trimmed.is_empty() {
            prefix = trimmed.to_string();
        }
    }
    format!("{prefix}/{stem}")
}

fn build_shader_doc(file_id: i64, shader_name: &str) -> Document {
    Document {
        class_id: 48,
        file_id,
        stripped: false,
        type_name: "Shader".to_string(),
        body: Value::Map(Map::from(vec![
            ("m_Name".to_string(), scalar(shader_name)),
            (
                "m_ParsedForm".to_string(),
                Value::Map(Map::from(vec![("m_Name".to_string(), scalar(shader_name))])),
            ),
        ])),
    }
}

fn builtin_resource_path(unity_data: &Path, guid: &str) -> Option<PathBuf> {
    if guid.eq_ignore_ascii_case(BUILTIN_EXTRA_GUID) {
        Some(unity_data.join("Resources/unity_builtin_extra"))
    } else if guid.eq_ignore_ascii_case(BUILTIN_DEFAULT_GUID) {
        Some(unity_data.join("Resources/unity default resources"))
    } else {
        None
    }
}

fn builtin_external_guid(ext: &External) -> String {
    let lower = ext.path.to_ascii_lowercase();
    if lower.ends_with("unity_builtin_extra") {
        BUILTIN_EXTRA_GUID.to_string()
    } else if lower.ends_with("unity default resources") {
        BUILTIN_DEFAULT_GUID.to_string()
    } else {
        ext.guid_hex()
    }
}

fn cached_builtin_shader_name(
    path: &Path,
    file: &SerializedFile<'_>,
    path_id: i64,
) -> Option<String> {
    static NAMES: OnceLock<Mutex<HashMap<(PathBuf, i64), Option<String>>>> = OnceLock::new();
    let cache = NAMES.get_or_init(Default::default);
    let key = (path.to_path_buf(), path_id);
    if let Some(cached) = cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned()
    {
        return cached;
    }
    let resolved = file.read(path_id).ok().and_then(|shader| {
        shader
            .get("m_ParsedForm")
            .and_then(|p| p.get("m_Name"))
            .and_then(Value::as_str)
            .filter(|n| !n.is_empty())
            .or_else(|| {
                shader
                    .get("m_Name")
                    .and_then(Value::as_str)
                    .filter(|n| !n.is_empty())
            })
            .map(str::to_string)
    });
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, resolved.clone());
    resolved
}

fn inspect_builtin_resource(unity_data: &Path, guid: &str) -> InspectAssetResponse {
    let mut objects = Vec::new();
    let mut references = Vec::new();
    let Some(path) = builtin_resource_path(unity_data, guid) else {
        return InspectAssetResponse {
            guid: guid.to_string(),
            file_type: 0,
            objects,
            references,
            is_scripted: false,
        };
    };
    let Ok(file) = crate::editor_resources::builtin_file(&path) else {
        return InspectAssetResponse {
            guid: guid.to_string(),
            file_type: 0,
            objects,
            references,
            is_scripted: false,
        };
    };
    objects.reserve(file.objects.len());
    for o in &file.objects {
        objects.push(InspectedObject {
            local_id: o.path_id,
            class_id: o.class_id,
            is_main: false,
            is_representation: true,
            script_guid: None,
            script_local_id: None,
        });
    }
    // Decode only non-shader built-in objects (Materials, Sprites, Textures, etc.) to collect
    // their internal PPtr dependencies (e.g. `Sprites-Default` -> `Sprites/Default`, `UISprite`
    // -> its Texture2D) while skipping multi-megabyte compiled shader blobs.
    if let Ok(docs) = file.documents_with_object_filter(builtin_external_guid, |cid, _| cid != 48) {
        for doc in &docs {
            extract_doc_pptr_refs(doc.file_id, guid, &doc.body, &mut references);
        }
    }
    InspectAssetResponse {
        guid: guid.to_string(),
        file_type: 0,
        objects,
        references,
        is_scripted: false,
    }
}

fn load_builtin_docs(
    unity_data: &Path,
    guid: &str,
    needed_ids: &HashSet<i64>,
) -> HashMap<i64, Document> {
    let mut out = HashMap::new();
    if needed_ids.is_empty() {
        return out;
    }
    let Some(path) = builtin_resource_path(unity_data, guid) else {
        return out;
    };
    let Ok(file) = crate::editor_resources::builtin_file(&path) else {
        return out;
    };
    let mut has_non_shader = false;
    for object in file
        .objects
        .iter()
        .filter(|o| needed_ids.contains(&o.path_id))
    {
        if object.class_id != 48 {
            has_non_shader = true;
            continue;
        }
        if let Some(name) = cached_builtin_shader_name(&path, file, object.path_id) {
            out.insert(object.path_id, build_shader_doc(object.path_id, &name));
        }
    }
    if has_non_shader
        && let Ok(docs) = file.documents_with_object_filter(builtin_external_guid, |cid, pid| {
            cid != 48 && needed_ids.contains(&pid)
        })
    {
        for doc in docs {
            out.insert(doc.file_id, doc);
        }
    }
    out
}

fn synthesize_shader_doc(file: &Path, is_shadergraph: bool) -> Result<Document> {
    let bytes = fs::read(file).with_context(|| format!("reading shader {}", file.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    let stem = file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Shader");
    let shader_name = if is_shadergraph {
        declared_shadergraph_name(file, &text)
    } else {
        unbound_shaders::shader_tags::declared_shader_name(&text)
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .unwrap_or(stem)
            .to_string()
    };
    let file_id = if is_shadergraph {
        SHADERGRAPH_MAIN_FILE_ID
    } else {
        4_800_000
    };
    Ok(build_shader_doc(file_id, &shader_name))
}

fn synthesize_compute_shader_doc(file: &Path, unity_asset_path: Option<&str>) -> Result<Document> {
    let bytes =
        fs::read(file).with_context(|| format!("reading compute shader {}", file.display()))?;
    let stem = file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("ComputeShader");
    let script_text = String::from_utf8_lossy(&bytes);
    let mut fields = vec![
        ("m_Name".to_string(), scalar(stem)),
        ("m_Script".to_string(), scalar(script_text.as_ref())),
    ];
    if let Some(asset_path) = unity_asset_path.filter(|p| !p.is_empty()) {
        fields.push((
            "m_UnboundSourcePath".to_string(),
            scalar(asset_path.replace('\\', "/")),
        ));
    }
    Ok(Document {
        class_id: 72,
        file_id: 7_200_000,
        stripped: false,
        type_name: "ComputeShader".to_string(),
        body: Value::Map(Map::from(fields)),
    })
}

fn synthesize_text_doc(file: &Path, class_id: i32, type_name: &str) -> Result<Document> {
    let bytes = fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("Asset");
    let script_val = match std::str::from_utf8(&bytes) {
        Ok(text) => scalar(text),
        Err(_) => Value::Map(Map::from(vec![(
            "_bytes".to_string(),
            scalar(hex_lower(&bytes)),
        )])),
    };
    Ok(Document {
        class_id,
        file_id: i64::from(class_id) * 100_000,
        stripped: false,
        type_name: type_name.to_string(),
        body: Value::Map(Map::from(vec![
            ("m_Name".to_string(), scalar(stem)),
            ("m_Script".to_string(), script_val),
        ])),
    })
}

fn synthesize_font_doc(file: &Path) -> Result<Document> {
    let bytes = fs::read(file).with_context(|| format!("reading font {}", file.display()))?;
    let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("Font");
    Ok(Document {
        class_id: 128,
        file_id: 12800000,
        stripped: false,
        type_name: "Font".to_string(),
        body: Value::Map(Map::from(vec![
            ("m_Name".to_string(), scalar(stem)),
            ("m_FontData".to_string(), scalar(hex_lower(&bytes))),
        ])),
    })
}

fn validate_single_file_name(name: &str) -> Result<&str> {
    if name.is_empty() || name.contains('/') || name.contains('\\') {
        bail!("invalid serialized output fileName '{name}'");
    }
    let mut comps = Path::new(name).components();
    match (comps.next(), comps.next()) {
        (Some(std::path::Component::Normal(_)), None) => Ok(name),
        _ => bail!("invalid serialized output fileName '{name}'"),
    }
}

struct RemapContext<'a> {
    owner_guid: String,
    local_internal_name: &'a str,
    /// `(guid_lower, local_id) -> (internal_file_name, serialization_index)`
    ref_map: &'a HashMap<(String, i64), (String, i64)>,
    /// `internal_file_name_or_builtin_or_guid -> 1-based external m_FileID`
    external_index: HashMap<String, i32>,
    externals: Vec<External>,
    /// Auto-synthesized local MonoScripts (`script_guid -> local path_id`) when a referenced
    /// MonoScript is not mapped in `ref_map`.
    synth_scripts: HashMap<String, i64>,
    synth_script_docs: Vec<Document>,
    next_synth_id: i64,
    used_path_ids: HashSet<i64>,
    scripts_meta: &'a HashMap<String, ScriptMetaInput>,
}

fn lookup_script_meta<'a>(
    scripts: &'a HashMap<String, ScriptMetaInput>,
    guid: &str,
    local_id: i64,
) -> Option<&'a ScriptMetaInput> {
    let composite = format!("{guid}:{local_id}");
    if let Some(meta) = scripts.get(&composite) {
        return Some(meta);
    }
    if local_id == 11500000 {
        return scripts.get(guid);
    }
    None
}

impl<'a> RemapContext<'a> {
    fn get_or_add_external(&mut self, key: String, guid: [u8; 16], path: String) -> i32 {
        if let Some(&idx) = self.external_index.get(&key) {
            return idx;
        }
        self.externals.push(External { guid, path });
        let idx = self.externals.len() as i32;
        self.external_index.insert(key, idx);
        idx
    }

    fn alloc_synth_script(&mut self, script_guid: &str, local_id: i64) -> i64 {
        let key = format!("{script_guid}:{local_id}");
        if let Some(&id) = self.synth_scripts.get(&key) {
            return id;
        }
        while self.used_path_ids.contains(&self.next_synth_id) || self.next_synth_id == 0 {
            self.next_synth_id -= 1;
        }
        let id = self.next_synth_id;
        self.next_synth_id -= 1;
        self.used_path_ids.insert(id);
        self.synth_scripts.insert(key, id);
        if let Some(meta) = lookup_script_meta(self.scripts_meta, script_guid, local_id) {
            self.synth_script_docs.push(build_monoscript_doc(id, meta));
        }
        id
    }

    fn remap_value(&mut self, value: &mut Value) {
        self.remap_value_inner(value, None);
    }

    fn remap_scene_value(
        &mut self,
        value: &mut Value,
        shared: &mut RemapContext<'_>,
        shared_ext_path: &str,
    ) {
        self.remap_value_inner(value, Some((shared, shared_ext_path)));
    }

    fn remap_value_inner(
        &mut self,
        value: &mut Value,
        mut synth_sink: Option<(&mut RemapContext<'_>, &str)>,
    ) {
        match value {
            Value::Seq(items) => {
                for item in items {
                    let sink = synth_sink.as_mut().map(|(s, p)| (&mut **s, *p));
                    self.remap_value_inner(item, sink);
                }
            }
            Value::Map(map) => {
                if let Some(fid_val) = map.get("fileID")
                    && let Some(fid_str) = fid_val.as_str()
                    && let Ok(fid) = fid_str.parse::<i64>()
                    && (map.0.len() == 1 || (map.get("guid").is_some() && map.0.len() <= 3))
                {
                    if fid == 0 {
                        *value = make_pptr(0, 0);
                        return;
                    }
                    let target_guid = map
                        .get("guid")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_ascii_lowercase())
                        .unwrap_or_else(|| self.owner_guid.clone());

                    if let Some((file_name, ser_idx)) =
                        self.ref_map.get(&(target_guid.clone(), fid))
                    {
                        if file_name == self.local_internal_name {
                            *value = make_pptr(0, *ser_idx);
                        } else {
                            let ext_path = if file_name.starts_with("archive:/") {
                                file_name.clone()
                            } else {
                                format!("archive:/{file_name}/{file_name}")
                            };
                            let ext_id =
                                self.get_or_add_external(ext_path.clone(), [0u8; 16], ext_path);
                            *value = make_pptr(ext_id, *ser_idx);
                        }
                        return;
                    }

                    // Built-in resources.
                    if target_guid == BUILTIN_EXTRA_GUID {
                        let ext_id = self.get_or_add_external(
                            BUILTIN_EXTRA_PATH.to_string(),
                            [0u8; 16],
                            BUILTIN_EXTRA_PATH.to_string(),
                        );
                        *value = make_pptr(ext_id, fid);
                        return;
                    }
                    if target_guid == BUILTIN_DEFAULT_GUID {
                        let ext_id = self.get_or_add_external(
                            BUILTIN_DEFAULT_PATH.to_string(),
                            [0u8; 16],
                            BUILTIN_DEFAULT_PATH.to_string(),
                        );
                        *value = make_pptr(ext_id, fid);
                        return;
                    }

                    // Referenced MonoScript not in any MonoScript bundle: synthesize locally (or in
                    // the companion `.sharedAssets` file for a split streamed scene) so
                    // AssetBundles.BundleFiles.RegisterScripts always resolves m_Script.
                    if lookup_script_meta(self.scripts_meta, &target_guid, fid).is_some() {
                        if let Some((shared, shared_ext_path)) = synth_sink {
                            let synth_id = shared.alloc_synth_script(&target_guid, fid);
                            let ext_id = self.get_or_add_external(
                                shared_ext_path.to_string(),
                                [0u8; 16],
                                shared_ext_path.to_string(),
                            );
                            *value = make_pptr(ext_id, synth_id);
                        } else {
                            let synth_id = self.alloc_synth_script(&target_guid, fid);
                            *value = make_pptr(0, synth_id);
                        }
                        return;
                    }

                    // Unmapped external project asset: preserve GUID in externals.
                    if !target_guid.is_empty() && target_guid != self.owner_guid {
                        let ext_id = self.get_or_add_external(
                            format!("guid:{target_guid}"),
                            guid_to_external_bytes(&target_guid),
                            String::new(),
                        );
                        *value = make_pptr(ext_id, fid);
                        return;
                    }

                    *value = make_pptr(0, fid);
                    return;
                }
                for (_, v) in &mut map.0 {
                    let sink = synth_sink.as_mut().map(|(s, p)| (&mut **s, *p));
                    self.remap_value_inner(v, sink);
                }
            }
            _ => {}
        }
    }
}

fn set_map_field(body: &mut Value, key: &str, value: Value) {
    if let Value::Map(map) = body {
        if let Some((_, existing)) = map.0.iter_mut().find(|(k, _)| k == key) {
            *existing = value;
        } else {
            map.0.push((key.to_string(), value));
        }
    }
}

fn format_lighting_float(v: f32) -> Value {
    if v.is_finite() {
        scalar(v)
    } else if v.is_nan() {
        scalar("NaN")
    } else if v > 0.0 {
        scalar("Infinity")
    } else {
        scalar("-Infinity")
    }
}

fn yaml_local_pptr(file_id: i64) -> Value {
    Value::Map(Map::from(vec![("fileID".to_string(), scalar(file_id))]))
}

fn yaml_ext_pptr(guid: &str, file_id: i64) -> Value {
    Value::Map(Map::from(vec![
        ("fileID".to_string(), scalar(file_id)),
        ("guid".to_string(), scalar(guid.to_ascii_lowercase())),
        ("type".to_string(), scalar(2)),
    ]))
}

fn vec3_val(v: [f32; 3]) -> Value {
    Value::Map(Map::from(vec![
        ("x".to_string(), format_lighting_float(v[0])),
        ("y".to_string(), format_lighting_float(v[1])),
        ("z".to_string(), format_lighting_float(v[2])),
    ]))
}

fn vec4_val(v: [f32; 4]) -> Value {
    Value::Map(Map::from(vec![
        ("x".to_string(), format_lighting_float(v[0])),
        ("y".to_string(), format_lighting_float(v[1])),
        ("z".to_string(), format_lighting_float(v[2])),
        ("w".to_string(), format_lighting_float(v[3])),
    ]))
}

fn sh27_val(coeffs: &[f32]) -> Value {
    let mut entries = Vec::with_capacity(27);
    for (k, &v) in coeffs.iter().take(27).enumerate() {
        entries.push((format!("sh[{k:2}]"), format_lighting_float(v)));
    }
    Value::Map(Map::from(entries))
}

fn build_light_probes_body(name: &str, probes: &unbound_assets::lighting::LightProbeData) -> Value {
    let positions: Vec<Value> = probes.positions.iter().copied().map(vec3_val).collect();
    let hull_rays: Vec<Value> = probes.hull_rays.iter().copied().map(vec3_val).collect();
    let tetrahedra: Vec<Value> = probes
        .tetrahedra
        .iter()
        .map(|t| {
            let mut entries = Vec::with_capacity(9);
            for k in 0..4 {
                entries.push((format!("indices[{k}]"), scalar(t.indices[k])));
            }
            for k in 0..4 {
                entries.push((format!("neighbors[{k}]"), scalar(t.neighbors[k])));
            }
            let mut mat = Vec::with_capacity(12);
            for k in 0..12 {
                mat.push((
                    format!("e{}{}", k / 4, k % 4),
                    format_lighting_float(t.matrix[k]),
                ));
            }
            entries.push(("matrix".to_string(), Value::Map(Map::from(mat))));
            Value::Map(Map::from(entries))
        })
        .collect();
    let coefficients: Vec<Value> = probes.coefficients.iter().map(|sh| sh27_val(sh)).collect();
    let occlusion: Vec<Value> = probes
        .occlusion
        .iter()
        .map(|o| {
            Value::Map(Map::from(vec![
                (
                    "m_ProbeOcclusionLightIndex".to_string(),
                    Value::Seq(o.light_index.iter().map(scalar).collect()),
                ),
                (
                    "m_Occlusion".to_string(),
                    Value::Seq(
                        o.occlusion
                            .iter()
                            .copied()
                            .map(format_lighting_float)
                            .collect(),
                    ),
                ),
                (
                    "m_OcclusionMaskChannel".to_string(),
                    Value::Seq(o.mask_channel.iter().map(scalar).collect()),
                ),
            ]))
        })
        .collect();
    Value::Map(Map::from(vec![
        ("m_Name".to_string(), scalar(name)),
        (
            "m_Data".to_string(),
            Value::Map(Map::from(vec![
                ("m_Positions".to_string(), Value::Seq(positions)),
                (
                    "m_Tetrahedralization".to_string(),
                    Value::Map(Map::from(vec![
                        ("m_Tetrahedra".to_string(), Value::Seq(tetrahedra)),
                        ("m_HullRays".to_string(), Value::Seq(hull_rays)),
                    ])),
                ),
            ])),
        ),
        ("m_BakedCoefficients".to_string(), Value::Seq(coefficients)),
        ("m_BakedLightOcclusion".to_string(), Value::Seq(occlusion)),
    ]))
}

fn build_light_baking_output_val(light: &unbound_assets::lighting::LightOutput) -> Value {
    Value::Map(Map::from(vec![
        (
            "probeOcclusionLightIndex".to_string(),
            scalar(light.probe_occlusion_light_index),
        ),
        (
            "occlusionMaskChannel".to_string(),
            scalar(light.occlusion_mask_channel),
        ),
        (
            "lightmapBakeMode".to_string(),
            Value::Map(Map::from(vec![
                (
                    "lightmapBakeType".to_string(),
                    scalar(light.lightmap_bake_type),
                ),
                (
                    "mixedLightingMode".to_string(),
                    scalar(light.mixed_lighting_mode),
                ),
            ])),
        ),
        ("isBaked".to_string(), scalar(u8::from(light.is_baked))),
    ]))
}

fn scene_lighting_data_ref(docs: &[Document]) -> Option<(i64, String, i64)> {
    let lm = docs.iter().find(|d| d.class_id == 157)?;
    let r = lm.body.get("m_LightingDataAsset")?;
    let file_id = r
        .get("fileID")
        .and_then(Value::as_str)?
        .parse::<i64>()
        .ok()?;
    if file_id == 0 {
        return None;
    }
    let guid = r
        .get("guid")
        .and_then(Value::as_str)
        .filter(|g| !g.is_empty())?
        .to_ascii_lowercase();
    Some((lm.file_id, guid, file_id))
}

fn load_scene_lighting_data(
    s: &RuntimeState,
    ld_guid: &str,
    ld_file_id: i64,
) -> Result<
    Option<(
        Vec<u8>,
        unbound_assets::lighting::LightingData,
        Option<unbound_assets::lighting::LightProbeData>,
    )>,
> {
    let db = s.db();
    let Some(ld_file) = crate::lighting::try_serialized_file(&db, &s.unity_data, ld_guid)? else {
        return Ok(None);
    };
    let bytes = fs::read(&ld_file)
        .with_context(|| format!("reading lighting data {}", ld_file.display()))?;
    let Some(data) = unbound_assets::lighting::try_read_lighting_data_bytes(&bytes, ld_file_id)
        .with_context(|| format!("decoding lighting data {}", ld_file.display()))?
    else {
        return Ok(None);
    };
    let external_probes = unbound_assets::lighting::resolve_external_probes(&data, |ext_guid| {
        let Some(ext_file) = crate::lighting::try_serialized_file(&db, &s.unity_data, ext_guid)?
        else {
            return Ok(None);
        };
        fs::read(&ext_file)
            .map(Some)
            .with_context(|| format!("reading external LightProbes {}", ext_file.display()))
    })?;
    Ok(Some((bytes, data, external_probes)))
}

fn extract_embedded_lighting_doc(bytes: &[u8], path_id: i64) -> Result<Option<Document>> {
    let stripped = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if stripped.starts_with(b"%YAML") {
        let text =
            std::str::from_utf8(stripped).context("YAML lighting data is not valid UTF-8")?;
        let docs = unbound_yaml::parse_documents(text)?;
        return Ok(docs.into_iter().find(|d| d.file_id == path_id));
    }
    let docs = unbound_assets::serialized::documents_with_object_filter(
        bytes,
        builtin_external_guid,
        |_, pid| pid == path_id,
    )?;
    Ok(docs.into_iter().next())
}

fn build_scene_doc_lookup(docs: &[Document]) -> (HashMap<i64, usize>, HashMap<(i64, i64), usize>) {
    let mut by_file_id = HashMap::with_capacity(docs.len());
    let mut by_prefab_source = HashMap::new();
    for (idx, doc) in docs.iter().enumerate() {
        by_file_id.insert(doc.file_id, idx);
        let prefab_inst = doc
            .body
            .get("m_PrefabInstance")
            .and_then(|v| v.get("fileID"))
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        let source_obj = doc
            .body
            .get("m_CorrespondingSourceObject")
            .and_then(|v| v.get("fileID"))
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        if prefab_inst != 0 && source_obj != 0 {
            by_prefab_source.insert((prefab_inst, source_obj), idx);
        }
    }
    (by_file_id, by_prefab_source)
}

fn find_scene_doc_index(
    by_file_id: &HashMap<i64, usize>,
    by_prefab_source: &HashMap<(i64, i64), usize>,
    id: unbound_assets::lighting::SceneObjectId,
) -> Option<usize> {
    if id.prefab != 0 {
        if let Some(&idx) = by_prefab_source.get(&(id.prefab, id.object)) {
            return Some(idx);
        }
        let xor_id = (id.object ^ id.prefab) & i64::MAX;
        by_file_id.get(&xor_id).copied()
    } else {
        by_file_id.get(&id.object).copied()
    }
}

/// Reports runtime texture/cubemap dependencies of a scene's `m_LightingDataAsset` during
/// `inspect_asset` so SBP packs baked lightmaps and reflection cubemaps into player bundles
/// without packing the Editor-only `LightingDataAsset` itself.
fn collect_scene_lighting_data_refs(
    s: &RuntimeState,
    docs: &[Document],
    references: &mut Vec<InspectedRef>,
) {
    let Some((lm_file_id, ld_guid, ld_file_id)) = scene_lighting_data_ref(docs) else {
        return;
    };
    let ld = match load_scene_lighting_data(s, &ld_guid, ld_file_id) {
        Ok(Some((_, ld, _))) => ld,
        Ok(None) => return,
        Err(e) => {
            tracing::warn!(
                "inspect_asset: failed to read scene LightingDataAsset ({ld_guid}:{ld_file_id}): {e:#}"
            );
            return;
        }
    };
    let rs_file_id = docs
        .iter()
        .find(|d| d.class_id == 104)
        .map_or(lm_file_id, |d| d.file_id);
    let (by_file_id, by_prefab_source) = build_scene_doc_lookup(docs);
    let mut push_ptr = |source_local_id: i64, ptr: &Option<unbound_assets::lighting::ObjectPtr>| {
        if let Some(unbound_assets::lighting::ObjectPtr {
            guid: Some(target_guid),
            path_id,
        }) = ptr
        {
            references.push(InspectedRef {
                source_local_id,
                target_guid: target_guid.to_ascii_lowercase(),
                target_local_id: *path_id,
                ref_type: 2,
            });
        }
    };
    for trio in &ld.lightmaps {
        for tex in trio {
            push_ptr(lm_file_id, tex);
        }
    }
    push_ptr(rs_file_id, &ld.default_reflection);
    for (probe_id, cubemap) in &ld.reflection_probes {
        let source_id = find_scene_doc_index(&by_file_id, &by_prefab_source, *probe_id)
            .map_or(lm_file_id, |idx| docs[idx].file_id);
        push_ptr(source_id, cubemap);
    }
}

/// Bakes a scene's `LightmapSettings.m_LightingDataAsset` inline into built-scene documents
/// (matching Unity's `WriteSceneSerializedFile`): clears `m_LightingDataAsset`, embeds
/// `LightProbes` (class 258) and any sub-asset reflection cubemaps, populates
/// `RenderSettings.{m_AmbientProbe, m_GeneratedSkyboxReflection}`,
/// `LightmapSettings.{m_LightmapsMode, m_Lightmaps, m_LightProbes}`, per-renderer/terrain
/// lightmap bindings, per-light `m_BakingOutput`, and per-`ReflectionProbe` `m_BakedTexture`.
fn bake_scene_lighting_data(
    s: &RuntimeState,
    scene_docs: &mut Vec<Document>,
    ref_map: &HashMap<(String, i64), (String, i64)>,
    reserved_ids: &HashSet<i64>,
) -> Result<()> {
    let Some((_, ld_guid, ld_file_id)) = scene_lighting_data_ref(scene_docs) else {
        return Ok(());
    };
    // Built scenes never reference the Editor-only LightingDataAsset.
    if let Some(lm) = scene_docs.iter_mut().find(|d| d.class_id == 157) {
        set_map_field(&mut lm.body, "m_LightingDataAsset", yaml_local_pptr(0));
    }
    let Some((ld_bytes, ld, external_probes)) = load_scene_lighting_data(s, &ld_guid, ld_file_id)?
    else {
        return Ok(());
    };

    let mut used_ids: HashSet<i64> = scene_docs
        .iter()
        .map(|d| d.file_id)
        .chain(reserved_ids.iter().copied())
        .collect();
    let mut next_local_id = 258_000_000i64;
    let alloc_id = |used: &mut HashSet<i64>, next: &mut i64| -> i64 {
        while *next == 0 || !used.insert(*next) {
            *next += 1;
        }
        let id = *next;
        *next += 1;
        id
    };

    let mut extra_docs: Vec<Document> = Vec::new();
    let mut embedded_cache: HashMap<i64, i64> = HashMap::new();
    let resolve_ptr = |ptr: &Option<unbound_assets::lighting::ObjectPtr>,
                       used: &mut HashSet<i64>,
                       next: &mut i64,
                       cache: &mut HashMap<i64, i64>,
                       extra: &mut Vec<Document>|
     -> Result<Value> {
        let Some(p) = ptr else {
            return Ok(yaml_local_pptr(0));
        };
        if let Some(ref g) = p.guid {
            return Ok(yaml_ext_pptr(g, p.path_id));
        }
        if let Some(&local_id) = cache.get(&p.path_id) {
            return Ok(yaml_local_pptr(local_id));
        }
        let Some(mut doc) = extract_embedded_lighting_doc(&ld_bytes, p.path_id)? else {
            return Ok(yaml_local_pptr(0));
        };
        let local_id = alloc_id(used, next);
        doc.file_id = local_id;
        cache.insert(p.path_id, local_id);
        extra.push(doc);
        Ok(yaml_local_pptr(local_id))
    };

    // 1. RenderSettings (class 104): m_AmbientProbe + m_GeneratedSkyboxReflection.
    let sky_refl_val = resolve_ptr(
        &ld.default_reflection,
        &mut used_ids,
        &mut next_local_id,
        &mut embedded_cache,
        &mut extra_docs,
    )?;
    if let Some(rs) = scene_docs.iter_mut().find(|d| d.class_id == 104) {
        if ld.ambient_probe.len() >= 27 {
            set_map_field(&mut rs.body, "m_AmbientProbe", sh27_val(&ld.ambient_probe));
        }
        set_map_field(&mut rs.body, "m_GeneratedSkyboxReflection", sky_refl_val);
    }

    // 2. LightmapSettings (class 157): m_LightmapsMode + m_Lightmaps + m_LightProbes.
    let mut lightmaps_seq = Vec::with_capacity(ld.lightmaps.len());
    for [color, dir, mask] in &ld.lightmaps {
        lightmaps_seq.push(Value::Map(Map::from(vec![
            (
                "m_Lightmap".to_string(),
                resolve_ptr(
                    color,
                    &mut used_ids,
                    &mut next_local_id,
                    &mut embedded_cache,
                    &mut extra_docs,
                )?,
            ),
            (
                "m_DirLightmap".to_string(),
                resolve_ptr(
                    dir,
                    &mut used_ids,
                    &mut next_local_id,
                    &mut embedded_cache,
                    &mut extra_docs,
                )?,
            ),
            (
                "m_ShadowMask".to_string(),
                resolve_ptr(
                    mask,
                    &mut used_ids,
                    &mut next_local_id,
                    &mut embedded_cache,
                    &mut extra_docs,
                )?,
            ),
        ])));
    }
    let light_probes_pptr = if let Some(unbound_assets::lighting::ObjectPtr {
        guid: Some(ext_guid),
        path_id,
    }) = &ld.external_probes
        && ref_map.contains_key(&(ext_guid.to_ascii_lowercase(), *path_id))
    {
        yaml_ext_pptr(ext_guid, *path_id)
    } else if let Some(probe_data) = ld.probes.as_ref().or(external_probes.as_ref()) {
        let probe_id = alloc_id(&mut used_ids, &mut next_local_id);
        extra_docs.push(Document {
            class_id: unbound_assets::lighting::LIGHT_PROBES_CLASS_ID,
            file_id: probe_id,
            stripped: false,
            type_name: "LightProbes".to_string(),
            body: build_light_probes_body(&ld.name, probe_data),
        });
        yaml_local_pptr(probe_id)
    } else {
        yaml_local_pptr(0)
    };
    if let Some(lm) = scene_docs.iter_mut().find(|d| d.class_id == 157) {
        set_map_field(&mut lm.body, "m_LightmapsMode", scalar(ld.lightmaps_mode));
        set_map_field(&mut lm.body, "m_Lightmaps", Value::Seq(lightmaps_seq));
        set_map_field(&mut lm.body, "m_LightProbes", light_probes_pptr);
    }

    // 3. Per-scene objects: Renderers / Terrains, Lights, and ReflectionProbes.
    let (by_file_id, by_prefab_source) = build_scene_doc_lookup(scene_docs);
    for r in &ld.renderers {
        let Some(idx) = find_scene_doc_index(&by_file_id, &by_prefab_source, r.id) else {
            continue;
        };
        let doc = &mut scene_docs[idx];
        let (st_key, dyn_st_key) = if doc.class_id == 218 {
            ("m_LightmapScaleOffset", "m_LightmapScaleOffsetDynamic")
        } else {
            ("m_LightmapTilingOffset", "m_LightmapTilingOffsetDynamic")
        };
        set_map_field(&mut doc.body, "m_LightmapIndex", scalar(r.lightmap_index));
        set_map_field(&mut doc.body, st_key, vec4_val(r.lightmap_st));
        set_map_field(
            &mut doc.body,
            "m_LightmapIndexDynamic",
            scalar(r.lightmap_index_dynamic),
        );
        set_map_field(&mut doc.body, dyn_st_key, vec4_val(r.lightmap_st_dynamic));
    }
    for l in &ld.lights {
        let Some(idx) = find_scene_doc_index(&by_file_id, &by_prefab_source, l.id) else {
            continue;
        };
        if scene_docs[idx].class_id == 108 {
            set_map_field(
                &mut scene_docs[idx].body,
                "m_BakingOutput",
                build_light_baking_output_val(l),
            );
        }
    }
    for (probe_id, cubemap) in &ld.reflection_probes {
        let Some(idx) = find_scene_doc_index(&by_file_id, &by_prefab_source, *probe_id) else {
            continue;
        };
        if scene_docs[idx].class_id == 215 {
            let baked_tex = resolve_ptr(
                cubemap,
                &mut used_ids,
                &mut next_local_id,
                &mut embedded_cache,
                &mut extra_docs,
            )?;
            set_map_field(&mut scene_docs[idx].body, "m_BakedTexture", baked_tex);
        }
    }

    scene_docs.extend(extra_docs);
    Ok(())
}

fn build_asset_bundle_doc(
    info: &BundleInfoInput,
    default_scene_file: Option<&str>,
    path_id: i64,
) -> Document {
    let mut preload_table = Vec::new();
    let mut container = Vec::new();
    let mut scene_hashes = Vec::new();
    for asset in &info.assets {
        let preload_index = preload_table.len() as i32;
        for &idx in &asset.preload_indices {
            preload_table.push(make_pptr(0, idx));
        }
        let preload_size = (preload_table.len() as i32) - preload_index;
        if info.is_scene_bundle && !asset.address.is_empty() {
            let scene_file = if !asset.internal_name.is_empty() {
                normalize_scene_file_name(&asset.internal_name)
            } else {
                default_scene_file
                    .map(normalize_scene_file_name)
                    .unwrap_or("")
            };
            if !scene_file.is_empty() {
                scene_hashes.push(Value::Map(Map::from(vec![
                    ("first".to_string(), scalar(&asset.address)),
                    ("second".to_string(), scalar(scene_file)),
                ])));
            }
        }
        if asset.included_indices.is_empty() {
            container.push(Value::Map(Map::from(vec![
                ("first".to_string(), scalar(&asset.address)),
                (
                    "second".to_string(),
                    Value::Map(Map::from(vec![
                        ("preloadIndex".to_string(), scalar(preload_index)),
                        ("preloadSize".to_string(), scalar(preload_size)),
                        ("asset".to_string(), make_pptr(0, 0)),
                    ])),
                ),
            ])));
        } else {
            for &inc_idx in &asset.included_indices {
                container.push(Value::Map(Map::from(vec![
                    ("first".to_string(), scalar(&asset.address)),
                    (
                        "second".to_string(),
                        Value::Map(Map::from(vec![
                            ("preloadIndex".to_string(), scalar(preload_index)),
                            ("preloadSize".to_string(), scalar(preload_size)),
                            ("asset".to_string(), make_pptr(0, inc_idx)),
                        ])),
                    ),
                ])));
            }
        }
    }
    Document {
        class_id: 142,
        file_id: path_id,
        stripped: false,
        type_name: "AssetBundle".to_string(),
        body: Value::Map(Map::from(vec![
            ("m_Name".to_string(), scalar(&info.bundle_name)),
            ("m_PreloadTable".to_string(), Value::Seq(preload_table)),
            ("m_Container".to_string(), Value::Seq(container)),
            (
                "m_MainAsset".to_string(),
                Value::Map(Map::from(vec![
                    ("preloadIndex".to_string(), scalar(0)),
                    ("preloadSize".to_string(), scalar(0)),
                    ("asset".to_string(), make_pptr(0, 0)),
                ])),
            ),
            ("m_RuntimeCompatibility".to_string(), scalar(1)),
            ("m_AssetBundleName".to_string(), scalar(&info.bundle_name)),
            ("m_Dependencies".to_string(), Value::Seq(Vec::new())),
            (
                "m_IsStreamedSceneAssetBundle".to_string(),
                scalar(u8::from(info.is_scene_bundle)),
            ),
            ("m_ExplicitDataLayout".to_string(), scalar(1)),
            // SBP stores exact explicit addresses (preserving case) rather than legacy lowercase.
            ("m_PathFlags".to_string(), scalar(0)),
            ("m_SceneHashes".to_string(), Value::Seq(scene_hashes)),
        ])),
    }
}

pub fn write_serialized(s: &RuntimeState, request: &str) -> Result<String> {
    let req: WriteSerializedRequest = serde_json::from_str(request)?;
    validate_single_file_name(&req.file_name)?;
    let out_dir = PathBuf::from(&req.output_folder);
    fs::create_dir_all(&out_dir)
        .with_context(|| format!("creating serialized output folder {}", out_dir.display()))?;

    // Build combined reference lookup map: requested referenceMap + this file's serializeObjects.
    let mut ref_map: HashMap<(String, i64), (String, i64)> =
        HashMap::with_capacity(req.reference_map.len() + req.serialize_objects.len());
    for entry in &req.reference_map {
        ref_map.insert(
            (entry.guid.to_ascii_lowercase(), entry.local_id),
            (entry.internal_file_name.clone(), entry.serialization_index),
        );
    }
    let mut used_path_ids: HashSet<i64> = HashSet::with_capacity(req.serialize_objects.len() + 2);
    for obj in &req.serialize_objects {
        ref_map.insert(
            (obj.guid.to_ascii_lowercase(), obj.local_id),
            (req.internal_name.clone(), obj.serialization_index),
        );
        used_path_ids.insert(obj.serialization_index);
    }
    let ab_path_id = if req.bundle_info.is_some() {
        let preferred = if req.scene_path.as_deref().is_some_and(|p| !p.is_empty())
            && !used_path_ids.contains(&2)
        {
            2
        } else if !used_path_ids.contains(&1) {
            1
        } else {
            (1i64..).find(|id| !used_path_ids.contains(id)).unwrap_or(1)
        };
        used_path_ids.insert(preferred);
        preferred
    } else {
        1
    };

    let res_s_alias = format!("{}.resS", req.file_name);
    let res_s_internal = format!("{}/{}", req.file_name, res_s_alias);
    let resource_alias = format!("{}.resource", req.file_name);
    let resource_internal = format!("{}/{}", req.file_name, resource_alias);
    let mut res_s_buf: Vec<u8> = Vec::new();
    let mut resource_buf: Vec<u8> = Vec::new();

    // Load documents per unique asset GUID once in deterministic order so `.resS`/`.resource`
    // stream offsets and resulting bundle CRCs are reproducible across runs.
    let mut loaded_assets: HashMap<String, HashMap<i64, Document>> = HashMap::new();
    let mut requested_ids_by_guid: HashMap<String, HashSet<i64>> = HashMap::new();
    for obj in &req.serialize_objects {
        if !obj.guid.is_empty() {
            requested_ids_by_guid
                .entry(obj.guid.to_ascii_lowercase())
                .or_default()
                .insert(obj.local_id);
        }
    }
    let unique_guids: BTreeSet<String> = requested_ids_by_guid.keys().cloned().collect();
    let atlas_idx = get_or_build_atlas_index(s);

    // Prepare texture compression and sprite atlas packing jobs in parallel across CPU cores
    // while preserving exact deterministic GUID order when appending payloads into `res_s_buf`.
    let scripted_assets: HashMap<String, &str> = req
        .scripted_assets
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.as_str()))
        .collect();
    let validated_patches: HashMap<String, Vec<(i64, String)>> = req
        .validated_patches
        .iter()
        .map(|(k, v)| {
            (
                k.to_ascii_lowercase(),
                v.iter()
                    .map(|p| (p.file_id, p.fields_yaml.clone()))
                    .collect(),
            )
        })
        .collect();
    let mut texture_jobs: Vec<(String, PathBuf, bool)> = Vec::new();
    let mut atlas_jobs: Vec<(String, Guid, PathBuf, i64)> = Vec::new();
    let mut resolved_non_tex: Vec<(String, PathBuf, String)> = Vec::new();
    for guid in unique_guids {
        if let Some(meta) = req.scripts.get(&guid) {
            let mut by_id = HashMap::new();
            by_id.insert(11500000, build_monoscript_doc(11500000, meta));
            loaded_assets.insert(guid, by_id);
            continue;
        }
        if guid == BUILTIN_EXTRA_GUID || guid == BUILTIN_DEFAULT_GUID {
            let needed_ids = requested_ids_by_guid
                .get(&guid)
                .cloned()
                .unwrap_or_default();
            let by_id = load_builtin_docs(&s.unity_data, &guid, &needed_ids);
            if !by_id.is_empty() {
                loaded_assets.insert(guid, by_id);
            }
            continue;
        }
        if let Some(&yaml) = scripted_assets.get(&guid) {
            let by_id = parse_scripted_asset_docs(&guid, yaml, &res_s_internal, &mut res_s_buf)?;
            loaded_assets.insert(guid, by_id);
            continue;
        }
        let Some((_, file)) = resolve_asset_file(s, &guid, "", "") else {
            continue;
        };
        let ext = file
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if is_texture_ext(&ext) {
            let need_texture_obj = requested_ids_by_guid
                .get(&guid)
                .is_some_and(|ids| ids.contains(&2800000) || ids.contains(&8900000));
            texture_jobs.push((guid, file, need_texture_obj));
        } else if is_sprite_atlas_ext(&ext)
            && let Some(ref idx) = atlas_idx
            && let Some(parsed_guid) = Guid::parse(&guid)
            && let Some(entry) = idx.atlases.get(&parsed_guid)
        {
            atlas_jobs.push((guid, parsed_guid, file, entry.file_id));
        } else {
            resolved_non_tex.push((guid, file, ext));
        }
    }

    let tex_importer = (!texture_jobs.is_empty() || !atlas_jobs.is_empty())
        .then(|| texture_importer_for_target(s, req.target_platform));

    if !texture_jobs.is_empty() {
        use rayon::prelude::*;
        let tex_importer = tex_importer.as_ref().expect("tex_importer initialized");
        let mut sprite_meta_importer = tex_importer.clone();
        sprite_meta_importer.compress = false;
        sprite_meta_importer.mobile_compression_bypass =
            Some(unbound_assets::texture::MobileCompressionBypass::ALL);
        let atlas_idx_ref = atlas_idx.as_deref();
        let tex_results: Vec<Result<(String, Vec<Document>, Vec<u8>, bool)>> = texture_jobs
            .into_par_iter()
            .map(|(guid, file, need_texture_obj)| {
                let imp = if need_texture_obj {
                    tex_importer
                } else {
                    &sprite_meta_importer
                };
                let (docs, payload) = synthesize_texture_and_sprites_with_atlas(
                    &s.imports,
                    imp,
                    req.target_platform,
                    &file,
                    &res_s_internal,
                    Guid::parse(&guid),
                    need_texture_obj,
                    atlas_idx_ref,
                )
                .with_context(|| format!("synthesizing texture {}", file.display()))?;
                Ok((guid, docs, payload, need_texture_obj))
            })
            .collect();
        for res in tex_results {
            let (guid, mut docs, payload, need_texture_obj) = res?;
            if need_texture_obj {
                let offset = res_s_buf.len();
                res_s_buf.extend_from_slice(&payload);
                if let Some(tex_doc) = docs.first_mut() {
                    patch_stream_offset(tex_doc, offset);
                }
            }
            let mut by_id = HashMap::with_capacity(docs.len());
            for d in docs {
                by_id.insert(d.file_id, d);
            }
            loaded_assets.insert(guid, by_id);
        }
    }

    let mut extra_atlas_docs: Vec<Document> = Vec::new();
    if !atlas_jobs.is_empty() {
        let tex_importer = tex_importer.as_ref().expect("tex_importer initialized");
        let db = s.db();
        let atlas_paths: Vec<String> = atlas_jobs
            .iter()
            .filter_map(|(_, g, _, _)| db.by_guid(*g).map(|a| a.path.clone()))
            .collect();
        let (masters, variants) =
            crate::sprite_atlases::partition_masters_and_variants(&atlas_paths, &db);
        let mut packed_set = crate::sprite_atlases::AtlasSet::default();
        if !masters.is_empty() {
            packed_set.merge(&crate::sprite_atlases::pack_all(
                &masters,
                &db,
                tex_importer,
                &s.imports,
            ));
        }
        if !variants.is_empty() {
            packed_set.merge(&crate::sprite_atlases::pack_all(
                &variants,
                &db,
                tex_importer,
                &s.imports,
            ));
        }
        let packed_by_guid: FxHashMap<Guid, &crate::sprite_atlases::PackedAtlas> =
            packed_set.atlases.iter().map(|(g, a)| (*g, a)).collect();
        let mut next_atlas_page_id: i64 = -500_000;
        let mut alloc_page_id = |used: &mut HashSet<i64>| -> i64 {
            while used.contains(&next_atlas_page_id) {
                next_atlas_page_id -= 1;
            }
            let id = next_atlas_page_id;
            used.insert(id);
            next_atlas_page_id -= 1;
            id
        };
        for (guid, parsed_guid, file, entry_file_id) in atlas_jobs {
            if let Some(&packed) = packed_by_guid.get(&parsed_guid)
                && packed.oversize.is_none()
            {
                let mut page_path_ids: Vec<i64> = Vec::with_capacity(packed.pages.len());
                let mut sec_page_path_ids: Vec<Vec<(String, i64)>> =
                    Vec::with_capacity(packed.pages.len());
                let mut page_ok = true;
                let mut pending_page_docs: Vec<(Document, Vec<u8>)> = Vec::new();
                for page in &packed.pages {
                    let mut page_tex = match crate::sprite_atlases::load_page(
                        &s.imports, &page.blob,
                    ) {
                        Ok(t) => t,
                        Err(e) => {
                            tracing::warn!(
                                "content_build: failed to load packed atlas page '{}' for {}: {e:#}",
                                page.name,
                                file.display()
                            );
                            page_ok = false;
                            break;
                        }
                    };
                    page_tex.name = page.name.clone();
                    let (fmt, mips, payload) = match encode_bundle_texture_payload(
                        &s.imports,
                        &mut page_tex,
                        &file,
                        req.target_platform,
                    ) {
                        Ok(v) => v,
                        Err(e) => {
                            tracing::warn!(
                                "content_build: failed to encode packed atlas page '{}' for {}: {e:#}",
                                page.name,
                                file.display()
                            );
                            page_ok = false;
                            break;
                        }
                    };
                    let pid = alloc_page_id(&mut used_path_ids);
                    let doc = build_texture_document(
                        &page_tex,
                        28,
                        "Texture2D",
                        pid,
                        2,
                        fmt,
                        mips,
                        0,
                        payload.len(),
                        &res_s_internal,
                    );
                    page_path_ids.push(pid);
                    pending_page_docs.push((doc, payload));

                    let mut sec_ids = Vec::with_capacity(page.secondary.len());
                    for sec in &page.secondary {
                        let Ok(mut sec_tex) =
                            crate::sprite_atlases::load_page(&s.imports, &sec.blob)
                        else {
                            continue;
                        };
                        sec_tex.name = sec.name.clone();
                        let Ok((sfmt, smips, spayload)) = encode_bundle_texture_payload(
                            &s.imports,
                            &mut sec_tex,
                            &file,
                            req.target_platform,
                        ) else {
                            continue;
                        };
                        let spid = alloc_page_id(&mut used_path_ids);
                        let sdoc = build_texture_document(
                            &sec_tex,
                            28,
                            "Texture2D",
                            spid,
                            2,
                            sfmt,
                            smips,
                            0,
                            spayload.len(),
                            &res_s_internal,
                        );
                        sec_ids.push((sec.property.clone(), spid));
                        pending_page_docs.push((sdoc, spayload));
                    }
                    sec_page_path_ids.push(sec_ids);
                }
                if page_ok {
                    for (mut doc, payload) in pending_page_docs {
                        let offset = res_s_buf.len();
                        res_s_buf.extend_from_slice(&payload);
                        patch_stream_offset(&mut doc, offset);
                        extra_atlas_docs.push(doc);
                    }
                    let packed_sprites: Vec<Value> = packed
                        .sprites
                        .iter()
                        .map(|sp| {
                            Value::Map(Map::from(vec![
                                ("fileID".to_string(), scalar(sp.file_id)),
                                ("guid".to_string(), scalar(format!("{:032x}", sp.texture))),
                                ("type".to_string(), scalar(3)),
                            ]))
                        })
                        .collect();
                    let packed_names: Vec<Value> =
                        packed.sprites.iter().map(|sp| scalar(&sp.name)).collect();
                    let mut render_data_map = Vec::with_capacity(packed.sprites.len());
                    for sp in &packed.sprites {
                        let Some(&page_pid) = page_path_ids.get(sp.page as usize) else {
                            continue;
                        };
                        let packed_bit = 1i32;
                        let mode_bit = if packed.tight { 0 } else { 1 << 1 };
                        let rot_bits = ((sp.rotation as i32) & 0xF) << 2;
                        // Bit 6 is `SpriteMeshType`: 0 = FullRect, 1 = Tight.
                        let mesh_bit = if packed.tight { 1 << 6 } else { 0 };
                        let settings_raw = packed_bit | mode_bit | rot_bits | mesh_bit;
                        let mut sec_vals = Vec::new();
                        if let Some(sec_list) = sec_page_path_ids.get(sp.page as usize) {
                            for prop in &sp.secondary {
                                if let Some((_, spid)) = sec_list.iter().find(|(p, _)| p == prop) {
                                    sec_vals.push(Value::Map(Map::from(vec![
                                        ("name".to_string(), scalar(prop)),
                                        ("texture".to_string(), make_pptr(0, *spid)),
                                    ])));
                                }
                            }
                        }
                        render_data_map.push(Value::Map(Map::from(vec![
                            (
                                "first".to_string(),
                                build_render_data_key(Guid(sp.texture), sp.file_id),
                            ),
                            (
                                "second".to_string(),
                                Value::Map(Map::from(vec![
                                    ("texture".to_string(), make_pptr(0, page_pid)),
                                    ("alphaTexture".to_string(), make_pptr(0, 0)),
                                    (
                                        "textureRect".to_string(),
                                        Value::Map(Map::from(vec![
                                            ("serializedVersion".to_string(), scalar(2)),
                                            ("x".to_string(), scalar(sp.texture_rect[0])),
                                            ("y".to_string(), scalar(sp.texture_rect[1])),
                                            ("width".to_string(), scalar(sp.texture_rect[2])),
                                            ("height".to_string(), scalar(sp.texture_rect[3])),
                                        ])),
                                    ),
                                    (
                                        "textureRectOffset".to_string(),
                                        Value::Map(Map::from(vec![
                                            ("x".to_string(), scalar(sp.texture_rect_offset[0])),
                                            ("y".to_string(), scalar(sp.texture_rect_offset[1])),
                                        ])),
                                    ),
                                    (
                                        "uvTransform".to_string(),
                                        Value::Map(Map::from(vec![
                                            ("x".to_string(), scalar(sp.uv_transform[0])),
                                            ("y".to_string(), scalar(sp.uv_transform[1])),
                                            ("z".to_string(), scalar(sp.uv_transform[2])),
                                            ("w".to_string(), scalar(sp.uv_transform[3])),
                                        ])),
                                    ),
                                    ("downscaleMultiplier".to_string(), scalar(packed.scale)),
                                    ("settingsRaw".to_string(), scalar(settings_raw)),
                                    ("secondaryTextures".to_string(), Value::Seq(sec_vals)),
                                ])),
                            ),
                        ])));
                    }
                    let master_pptr = if let Some(m_u128) = packed.master {
                        let m_guid = Guid(m_u128);
                        let (m_fid, m_type) = atlas_idx
                            .as_deref()
                            .and_then(|idx| idx.atlases.get(&m_guid))
                            .map(|m| (m.file_id, if m.is_v2 { 3 } else { 2 }))
                            .unwrap_or((SPRITE_ATLAS_V2_FILE_ID, 3));
                        Value::Map(Map::from(vec![
                            ("fileID".to_string(), scalar(m_fid)),
                            ("guid".to_string(), scalar(format!("{:032x}", m_u128))),
                            ("type".to_string(), scalar(m_type)),
                        ]))
                    } else {
                        Value::Map(Map::from(vec![("fileID".to_string(), scalar(0))]))
                    };
                    let atlas_doc = Document {
                        class_id: SPRITE_ATLAS_CLASS_ID,
                        file_id: entry_file_id,
                        stripped: false,
                        type_name: "SpriteAtlas".to_string(),
                        body: Value::Map(Map::from(vec![
                            ("m_Name".to_string(), scalar(&packed.name)),
                            ("m_Tag".to_string(), scalar(&packed.tag)),
                            (
                                "m_IsVariant".to_string(),
                                scalar(u8::from(packed.master.is_some())),
                            ),
                            ("m_MasterAtlas".to_string(), master_pptr),
                            ("m_PackedSprites".to_string(), Value::Seq(packed_sprites)),
                            (
                                "m_PackedSpriteNamesToIndex".to_string(),
                                Value::Seq(packed_names),
                            ),
                            ("m_RenderDataMap".to_string(), Value::Seq(render_data_map)),
                        ])),
                    };
                    let mut by_id = HashMap::with_capacity(1);
                    by_id.insert(entry_file_id, atlas_doc);
                    loaded_assets.insert(guid, by_id);
                    continue;
                }
            }
            // Fallback to raw YAML if packing failed or produced an oversize error.
            let mut loaded = load_yaml_or_binary_docs(s, &file)
                .with_context(|| format!("loading serialized sprite atlas {}", file.display()))?;
            for d in &mut loaded {
                normalize_yaml_doc_for_bundle(d, &res_s_internal, &mut res_s_buf);
            }
            let mut by_id = HashMap::with_capacity(loaded.len());
            let has_entry_id = loaded.iter().any(|d| d.file_id == entry_file_id);
            let mut rekeyed_main = false;
            for mut d in loaded {
                if !has_entry_id && !rekeyed_main {
                    d.file_id = entry_file_id;
                    rekeyed_main = true;
                }
                by_id.insert(d.file_id, d);
            }
            loaded_assets.insert(guid, by_id);
        }
    }

    for (guid, file, ext) in resolved_non_tex {
        let docs: Vec<Document> = if is_serialized_asset_ext(&ext) || ext == "spriteatlasv2" {
            let mut loaded = load_yaml_or_binary_docs(s, &file)
                .with_context(|| format!("loading serialized asset {}", file.display()))?;
            if let Some(patches) = validated_patches.get(&guid) {
                unbound_yaml::apply_field_patches(&mut loaded, patches).with_context(|| {
                    format!("applying OnValidate patches to {}", file.display())
                })?;
            }
            for d in &mut loaded {
                normalize_yaml_doc_for_bundle(d, &res_s_internal, &mut res_s_buf);
            }
            loaded
        } else if is_audio_ext(&ext) {
            vec![
                synthesize_audio_doc(
                    s,
                    req.target_platform,
                    &file,
                    &resource_internal,
                    &mut resource_buf,
                )
                .with_context(|| format!("synthesizing audio {}", file.display()))?,
            ]
        } else if ext == "shader" {
            vec![
                synthesize_shader_doc(&file, false)
                    .with_context(|| format!("synthesizing shader {}", file.display()))?,
            ]
        } else if ext == "shadergraph" {
            vec![
                synthesize_shader_doc(&file, true)
                    .with_context(|| format!("synthesizing shadergraph {}", file.display()))?,
            ]
        } else if ext == "compute" {
            let unity_path = Guid::parse(&guid)
                .and_then(|g| s.db().by_guid(g).map(|asset| asset.path.clone()))
                .or_else(|| {
                    file.strip_prefix(&s.project_root)
                        .ok()
                        .and_then(|p| p.to_str())
                        .map(|p| p.replace('\\', "/"))
                });
            vec![
                synthesize_compute_shader_doc(&file, unity_path.as_deref())
                    .with_context(|| format!("synthesizing compute shader {}", file.display()))?,
            ]
        } else if ext == "ttf" || ext == "otf" {
            vec![synthesize_font_doc(&file)?]
        } else if is_text_ext(&ext) {
            vec![
                synthesize_text_doc(&file, 49, "TextAsset")
                    .with_context(|| format!("synthesizing text asset {}", file.display()))?,
            ]
        } else if is_model_ext(&ext) {
            let parsed_guid =
                Guid::parse(&guid).with_context(|| format!("invalid model asset GUID '{guid}'"))?;
            let needed_ids = requested_ids_by_guid.get(&guid);
            crate::state::model_documents_for_bundle(
                parsed_guid,
                &res_s_internal,
                &mut res_s_buf,
                needed_ids,
            )
            .with_context(|| format!("loading model documents for {}", file.display()))?
        } else {
            Vec::new()
        };
        let mut by_id = HashMap::with_capacity(docs.len());
        for d in docs {
            by_id.insert(d.file_id, d);
        }
        loaded_assets.insert(guid, by_id);
    }

    let mut remap = RemapContext {
        owner_guid: String::new(),
        local_internal_name: &req.internal_name,
        ref_map: &ref_map,
        external_index: HashMap::new(),
        externals: Vec::new(),
        synth_scripts: HashMap::new(),
        synth_script_docs: Vec::new(),
        next_synth_id: -1000,
        used_path_ids,
        scripts_meta: &req.scripts,
    };

    let split_scene_file = req
        .scene_path
        .as_deref()
        .filter(|p| !p.is_empty())
        .and_then(|_| strip_shared_assets_suffix(&req.file_name).map(str::to_string));

    let mut out_docs: Vec<Document> = Vec::with_capacity(req.serialize_objects.len() + 2);
    if let Some(ref bundle_info) = req.bundle_info {
        let default_scene = split_scene_file.as_deref().or_else(|| {
            req.scene_path
                .as_deref()
                .filter(|p| !p.is_empty())
                .map(|_| req.file_name.as_str())
        });
        out_docs.push(build_asset_bundle_doc(
            bundle_info,
            default_scene,
            ab_path_id,
        ));
    }

    // Optional scene documents (WriteSceneSerializedFile).
    // SBP scene bundles pair `CAB-<hash>.sharedAssets` (AssetBundle header + shared assets +
    // MonoScripts) with a separate `CAB-<hash>` file holding the scene's own documents.
    let mut split_scene_output: Option<(String, Vec<Document>, Vec<External>)> = None;
    if let Some(ref scene_path) = req.scene_path
        && !scene_path.is_empty()
    {
        let (scene_guid, scene_file) = resolve_asset_file(s, "", scene_path, "")
            .with_context(|| format!("resolving scene '{scene_path}'"))?;
        let mut scene_docs: Vec<Document> = load_yaml_or_binary_docs(s, &scene_file)
            .with_context(|| format!("loading scene {}", scene_file.display()))?
            .into_iter()
            .filter(|doc| doc.class_id != 1001 && doc.class_id != 1660057539)
            .collect();
        if !req.scene_validated_patches.is_empty() {
            let scene_patches: Vec<(i64, String)> = req
                .scene_validated_patches
                .iter()
                .map(|p| (p.file_id, p.fields_yaml.clone()))
                .collect();
            unbound_yaml::apply_field_patches(&mut scene_docs, &scene_patches)
                .with_context(|| format!("applying OnValidate patches to scene '{scene_path}'"))?;
        }
        let reserved_ids: HashSet<i64> = if split_scene_file.is_some() {
            HashSet::new()
        } else {
            remap.used_path_ids.clone()
        };
        bake_scene_lighting_data(s, &mut scene_docs, &ref_map, &reserved_ids)
            .with_context(|| format!("baking lighting data for scene '{scene_path}'"))?;
        if let Some(ref scene_file_name) = split_scene_file {
            let shared_ext_path = if req.internal_name.starts_with("archive:/") {
                req.internal_name.clone()
            } else {
                format!("archive:/{}/{}", req.file_name, req.file_name)
            };
            let mut scene_remap = RemapContext {
                owner_guid: scene_guid,
                local_internal_name: scene_file_name,
                ref_map: &ref_map,
                external_index: HashMap::new(),
                externals: Vec::new(),
                synth_scripts: HashMap::new(),
                synth_script_docs: Vec::new(),
                next_synth_id: -1000,
                used_path_ids: HashSet::new(),
                scripts_meta: &req.scripts,
            };
            let mut scene_out_docs = Vec::with_capacity(scene_docs.len());
            for mut doc in scene_docs {
                normalize_yaml_doc_for_bundle(&mut doc, &res_s_internal, &mut res_s_buf);
                scene_remap.used_path_ids.insert(doc.file_id);
                scene_remap.remap_scene_value(&mut doc.body, &mut remap, &shared_ext_path);
                scene_out_docs.push(doc);
            }
            split_scene_output = Some((
                scene_file_name.clone(),
                scene_out_docs,
                scene_remap.externals,
            ));
        } else {
            remap.owner_guid = scene_guid;
            for mut doc in scene_docs {
                if doc.file_id == ab_path_id && req.bundle_info.is_some() {
                    continue;
                }
                normalize_yaml_doc_for_bundle(&mut doc, &res_s_internal, &mut res_s_buf);
                remap.used_path_ids.insert(doc.file_id);
                remap.remap_value(&mut doc.body);
                out_docs.push(doc);
            }
        }
    }

    let mut obj_meta_by_path_id: HashMap<i64, &SerializeObjectEntry> =
        HashMap::with_capacity(req.serialize_objects.len());
    for obj in &req.serialize_objects {
        let g = obj.guid.to_ascii_lowercase();
        obj_meta_by_path_id.insert(obj.serialization_index, obj);
        if let Some(meta) = lookup_script_meta(&req.scripts, &g, obj.local_id) {
            out_docs.push(build_monoscript_doc(obj.serialization_index, meta));
        } else if let Some(mut doc) = loaded_assets
            .get(&g)
            .and_then(|m| m.get(&obj.local_id))
            .cloned()
        {
            doc.file_id = obj.serialization_index;
            strip_editor_prefab_links(&mut doc.body);
            remap.owner_guid = g;
            remap.remap_value(&mut doc.body);
            out_docs.push(doc);
        } else {
            // Preserve placeholder object entry so serializationIndex / preload references remain valid.
            out_docs.push(Document {
                class_id: 1,
                file_id: obj.serialization_index,
                stripped: false,
                type_name: "Object".to_string(),
                body: Value::Map(Map::from(vec![("m_Name".to_string(), scalar(""))])),
            });
        }
    }

    // Append synthetic SpriteAtlas page Texture2Ds and auto-synthesized local MonoScripts.
    out_docs.extend(extra_atlas_docs);
    out_docs.extend(remap.synth_script_docs);

    let unity_ver = if req.strip_unity_version {
        "0.0.0"
    } else {
        req.unity_version.as_str()
    };
    let written =
        write_serialized_file(unity_ver, req.target_platform, &out_docs, &remap.externals)?;

    let main_out_path = out_dir.join(&req.file_name);
    fs::write(&main_out_path, &written.bytes)
        .with_context(|| format!("writing serialized file {}", main_out_path.display()))?;

    let mut resource_files = vec![ResourceFileOutput {
        file_name: main_out_path.to_string_lossy().into_owned(),
        file_alias: req.file_name.clone(),
        serialized_file: true,
    }];
    let mut extra_externals: Vec<External> = Vec::new();
    let mut split_scene_first_obj: Option<(String, i64, u64, u64)> = None;
    if let Some((scene_file_name, scene_docs, scene_externals)) = split_scene_output {
        let scene_written = write_serialized_file(
            unity_ver,
            req.target_platform,
            &scene_docs,
            &scene_externals,
        )?;
        let scene_out_path = out_dir.join(&scene_file_name);
        fs::write(&scene_out_path, &scene_written.bytes).with_context(|| {
            format!("writing scene serialized file {}", scene_out_path.display())
        })?;
        let (path_id, offset, size) = scene_written.objects.first().copied().unwrap_or((1, 0, 0));
        split_scene_first_obj = Some((scene_file_name.clone(), path_id, offset, size));
        resource_files.push(ResourceFileOutput {
            file_name: scene_out_path.to_string_lossy().into_owned(),
            file_alias: scene_file_name,
            serialized_file: true,
        });
        extra_externals = scene_externals;
    }
    if !res_s_buf.is_empty() {
        let res_s_path = out_dir.join(&res_s_alias);
        fs::write(&res_s_path, &res_s_buf)
            .with_context(|| format!("writing stream file {}", res_s_path.display()))?;
        resource_files.push(ResourceFileOutput {
            file_name: res_s_path.to_string_lossy().into_owned(),
            file_alias: res_s_alias,
            serialized_file: false,
        });
    }
    if !resource_buf.is_empty() {
        let resource_path = out_dir.join(&resource_alias);
        fs::write(&resource_path, &resource_buf)
            .with_context(|| format!("writing audio resource file {}", resource_path.display()))?;
        resource_files.push(ResourceFileOutput {
            file_name: resource_path.to_string_lossy().into_owned(),
            file_alias: resource_alias,
            serialized_file: false,
        });
    }

    let mut serialized_objects = Vec::with_capacity(written.objects.len());
    let mut first_written: Option<(i64, u64, u64)> = None;
    for (path_id, offset, size) in written.objects {
        if first_written.is_none() {
            first_written = Some((path_id, offset, size));
        }
        if let Some(src) = obj_meta_by_path_id.get(&path_id) {
            serialized_objects.push(SerializedObjectOutput {
                guid: src.guid.clone(),
                local_id: src.local_id,
                file_type: src.file_type,
                file_path: src.file_path.clone(),
                file_name: req.file_name.clone(),
                offset,
                size,
            });
        }
    }
    ensure_sbp_serialized_file_coverage(
        &mut serialized_objects,
        &resource_files,
        &req.file_name,
        first_written,
        split_scene_first_obj,
    );

    let mut seen_externals: HashSet<(String, String)> = HashSet::new();
    let mut external_file_references = Vec::new();
    for ext in remap.externals.iter().chain(extra_externals.iter()) {
        let guid = ext.guid_hex();
        if seen_externals.insert((ext.path.clone(), guid.clone())) {
            external_file_references.push(ExternalFileRefOutput {
                file_path: ext.path.clone(),
                ref_type: 0,
                guid,
            });
        }
    }

    Ok(serde_json::to_string(&WriteSerializedResponse {
        resource_files,
        serialized_objects,
        external_file_references,
    })?)
}

// --------------------------------------------------------------------------- archive-bundle

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArchiveResourceFile {
    file_name: String,
    file_alias: String,
    #[serde(default)]
    serialized_file: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArchiveBundleRequest {
    output_path: String,
    unity_version: String,
    compression_type: u32,
    #[serde(default)]
    strip_unity_version: bool,
    files: Vec<ArchiveResourceFile>,
}

#[derive(Serialize)]
struct ArchiveBundleResponse {
    crc: u32,
}

pub fn archive_bundle(request: &str) -> Result<String> {
    let req: ArchiveBundleRequest = serde_json::from_str(request)?;
    let mut bundle_files = Vec::with_capacity(req.files.len());
    for f in &req.files {
        let data = fs::read(&f.file_name)
            .with_context(|| format!("reading resource file {}", f.file_name))?;
        let flags = if f.serialized_file {
            NODE_SERIALIZED
        } else {
            0
        };
        bundle_files.push(BundleFile {
            path: f.file_alias.clone(),
            flags,
            data,
        });
    }
    let bundle = Bundle {
        unity_version: req.unity_version,
        files: bundle_files,
    };
    let (bytes, crc) =
        bundle.write_with_compression(req.compression_type, req.strip_unity_version)?;
    let out_path = PathBuf::from(&req.output_path);
    if let Some(parent) = out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating bundle output folder {}", parent.display()))?;
    }
    fs::write(&out_path, &bytes)
        .with_context(|| format!("writing AssetBundle {}", out_path.display()))?;
    if bytes.is_empty() {
        bail!("failed to serialize UnityFS bundle {}", out_path.display());
    }
    Ok(serde_json::to_string(&ArchiveBundleResponse { crc })?)
}

fn ensure_sbp_serialized_file_coverage(
    serialized_objects: &mut Vec<SerializedObjectOutput>,
    resource_files: &[ResourceFileOutput],
    main_file_name: &str,
    first_written: Option<(i64, u64, u64)>,
    split_scene_first_obj: Option<(String, i64, u64, u64)>,
) {
    if let Some((path_id, offset, size)) = first_written
        && !serialized_objects
            .iter()
            .any(|o| o.file_name == main_file_name)
    {
        // Ensure at least one SerializedLocation exists for header-only or scene CAB files
        // (SBP WriteSerializedFiles.CalculateFileMetadata inspects serializedObjects.First).
        serialized_objects.push(SerializedObjectOutput {
            guid: "00000000000000000000000000000000".to_string(),
            local_id: path_id,
            file_type: 0,
            file_path: String::new(),
            file_name: main_file_name.to_string(),
            offset,
            size,
        });
    }
    if let Some((scene_file_name, path_id, offset, size)) = split_scene_first_obj
        && !serialized_objects
            .iter()
            .any(|o| o.file_name == scene_file_name)
    {
        serialized_objects.push(SerializedObjectOutput {
            guid: "00000000000000000000000000000000".to_string(),
            local_id: path_id,
            file_type: 0,
            file_path: String::new(),
            file_name: scene_file_name,
            offset,
            size,
        });
    }
    // SBP WriteSerializedFiles.CalculateFileMetadata requires at least one matching
    // ObjectSerializedInfo for every `serializedFile: true` ResourceFile whenever
    // `serializedObjects` is non-empty (e.g. a split-scene `.sharedAssets` file with zero
    // objects alongside a non-empty scene CAB file).
    if !serialized_objects.is_empty() {
        for rf in resource_files {
            if rf.serialized_file
                && !serialized_objects
                    .iter()
                    .any(|o| o.file_name == rf.file_alias)
            {
                serialized_objects.push(SerializedObjectOutput {
                    guid: "00000000000000000000000000000000".to_string(),
                    local_id: 1,
                    file_type: 0,
                    file_path: String::new(),
                    file_name: rf.file_alias.clone(),
                    offset: 0,
                    size: 0,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_test_tga(path: &Path, width: u32, height: u32, with_alpha: bool) {
        let mut out = Vec::with_capacity(18 + (width * height * 4) as usize);
        out.extend_from_slice(&[
            0, 0, 2, // uncompressed true-color
            0, 0, 0, 0, 0, // no color map
            0, 0, 0, 0, // origin (0, 0)
        ]);
        out.extend_from_slice(&(width as u16).to_le_bytes());
        out.extend_from_slice(&(height as u16).to_le_bytes());
        out.push(32); // 32 bpp BGRA
        out.push(0x28); // top-left origin (bit 5) + 8 alpha bits
        for y in 0..height {
            for x in 0..width {
                let top = y < height / 2;
                let left = x < width / 2;
                let [r, g, b, a] = match (top, left) {
                    (true, true) => [220, 40, 40, 255],
                    (true, false) => [40, 220, 40, if with_alpha { 180 } else { 255 }],
                    (false, true) => [40, 40, 220, if with_alpha { 100 } else { 255 }],
                    (false, false) => [220, 220, 40, 255],
                };
                out.extend_from_slice(&[b, g, r, a]);
            }
        }
        fs::write(path, out).unwrap();
    }

    fn write_texture_meta(
        path: &Path,
        guid: &str,
        compression: i32,
        platform_override: Option<(&str, i32, i32)>,
    ) {
        let mut platforms = format!(
            "  - serializedVersion: 4\n    buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    resizeAlgorithm: 0\n    textureFormat: -1\n    textureCompression: {compression}\n    compressionQuality: 50\n    crunchedCompression: 0\n    allowsAlphaSplitting: 0\n    overridden: 0\n"
        );
        if let Some((target, max_size, fmt)) = platform_override {
            platforms.push_str(&format!(
                "  - serializedVersion: 4\n    buildTarget: {target}\n    maxTextureSize: {max_size}\n    resizeAlgorithm: 0\n    textureFormat: {fmt}\n    textureCompression: {compression}\n    compressionQuality: 50\n    crunchedCompression: 0\n    allowsAlphaSplitting: 0\n    overridden: 1\n"
            ));
        }
        let meta = format!(
            "fileFormatVersion: 2\nguid: {guid}\nTextureImporter:\n  serializedVersion: 13\n  mipmaps:\n    enableMipMap: 0\n  textureType: 8\n  textureShape: 1\n  npotScale: 0\n  isReadable: 0\n  sRGBTexture: 1\n  alphaSource: 1\n  alphaIsTransparency: 1\n  platformSettings:\n{platforms}"
        );
        fs::write(PathBuf::from(format!("{}.meta", path.display())), meta).unwrap();
    }

    fn round_trip_bundle_texture(
        tex_doc: Document,
        payload: Vec<u8>,
        res_s_alias: &str,
        target_platform: i32,
    ) -> Document {
        let written =
            write_serialized_file("6000.0.71f1", target_platform, &[tex_doc], &[]).unwrap();
        let bundle = Bundle {
            unity_version: "6000.0.71f1".to_string(),
            files: vec![
                BundleFile {
                    path: "CAB-test".to_string(),
                    flags: NODE_SERIALIZED,
                    data: written.bytes,
                },
                BundleFile {
                    path: res_s_alias.to_string(),
                    flags: 0,
                    data: payload,
                },
            ],
        };
        let (archive_bytes, _crc) = bundle.write_with_compression(3, false).unwrap();
        let reopened = Bundle::parse(&archive_bytes).unwrap();
        let ser = reopened.serialized_files().next().unwrap();
        let docs = reopened.documents(&ser.path).unwrap();
        docs.into_iter()
            .find(|d| d.class_id == 28)
            .expect("Texture2D document in reopened bundle")
    }

    fn decode_hex_rgba(doc: &Document) -> Vec<u8> {
        match doc.body.get("image data").expect("image data") {
            Value::Bytes(b) => b.clone(),
            Value::Scalar(hex) => {
                let mut out = Vec::with_capacity(hex.len() / 2);
                let bytes = hex.as_bytes();
                for pair in bytes.chunks_exact(2) {
                    let s = std::str::from_utf8(pair).unwrap();
                    out.push(u8::from_str_radix(s, 16).unwrap());
                }
                out
            }
            other => panic!("unexpected image data value: {other:?}"),
        }
    }

    fn sample_rgba(pixels: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
        let i = (y * width + x) * 4;
        [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
    }

    fn test_importer(build_target: &str) -> unbound_assets::texture::TextureImporter {
        let mut imp = unbound_assets::texture::TextureImporter {
            build_target: build_target.to_string(),
            compress: false,
            gamma: true,
            normal_maps_xyz: matches!(build_target, "Android" | "iPhone"),
            mobile_compression_bypass: Some(unbound_assets::texture::MobileCompressionBypass::NONE),
            ..Default::default()
        };
        imp.project.encoders = unbound_compat::TextureCompressionRules::for_version(
            unbound_compat::UnityVersion::new(6000, 0, 71),
        );
        imp
    }

    #[test]
    fn sbp_texture_android_compresses_etc2_astc_and_round_trips_bundle() {
        let dir =
            std::env::temp_dir().join(format!("unbound_sbp_tex_android_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cache = unbound_assets::AssetCache::new(dir.join("cache"));
        let imp = test_importer("Android");

        // 1. Alpha 64x64 sprite -> ETC2_RGBA8 (47), 4x smaller than RGBA32.
        let alpha_png = dir.join("alpha64.tga");
        write_test_tga(&alpha_png, 64, 64, true);
        write_texture_meta(&alpha_png, "11111111111111111111111111111111", 1, None);
        let (docs, payload) = synthesize_texture_and_sprites(
            &cache,
            &imp,
            BUILD_TARGET_ANDROID,
            &alpha_png,
            "CAB-test/CAB-test.resS",
        )
        .unwrap();
        let tex_doc = docs.into_iter().find(|d| d.class_id == 28).unwrap();
        assert_eq!(
            tex_doc.body.get("m_TextureFormat").and_then(Value::as_str),
            Some("47")
        );
        assert_eq!(payload.len(), 64 * 64); // 1 byte/px vs 4 bytes/px RGBA32
        let reopened =
            round_trip_bundle_texture(tex_doc, payload, "CAB-test.resS", BUILD_TARGET_ANDROID);
        assert_eq!(
            reopened.body.get("m_TextureFormat").and_then(Value::as_str),
            Some("4")
        );
        assert_eq!(
            reopened
                .body
                .get("m_SourceTextureFormat")
                .and_then(Value::as_str),
            Some("47")
        );
        let rgba = decode_hex_rgba(&reopened);
        assert_eq!(rgba.len(), 64 * 64 * 4);
        // Unity Texture2D rows are bottom-up: y=48 is image top (red left, green right w/ alpha ~180),
        // y=16 is image bottom (blue left w/ alpha ~100, yellow right).
        let top_left = sample_rgba(&rgba, 64, 16, 48);
        let top_right = sample_rgba(&rgba, 64, 48, 48);
        let bot_left = sample_rgba(&rgba, 64, 16, 16);
        let bot_right = sample_rgba(&rgba, 64, 48, 16);
        assert!(
            top_left[0] > 200 && top_left[1] < 60 && top_left[3] > 240,
            "top_left={top_left:?}"
        );
        assert!(
            top_right[1] > 200 && top_right[0] < 60 && (160..=200).contains(&top_right[3]),
            "top_right={top_right:?}"
        );
        assert!(
            bot_left[2] > 200 && bot_left[0] < 60 && (80..=120).contains(&bot_left[3]),
            "bot_left={bot_left:?}"
        );
        assert!(
            bot_right[0] > 200 && bot_right[1] > 200 && bot_right[2] < 60,
            "bot_right={bot_right:?}"
        );

        // 2. Opaque NPOT multiple-of-4 60x40 mipless sprite -> ETC2_RGB (45), 8x smaller than RGBA32.
        let npot_png = dir.join("opaque_npot.tga");
        write_test_tga(&npot_png, 60, 40, false);
        write_texture_meta(&npot_png, "22222222222222222222222222222222", 1, None);
        let (docs, payload) = synthesize_texture_and_sprites(
            &cache,
            &imp,
            BUILD_TARGET_ANDROID,
            &npot_png,
            "CAB-test/CAB-test.resS",
        )
        .unwrap();
        let tex_doc = docs.into_iter().find(|d| d.class_id == 28).unwrap();
        assert_eq!(
            tex_doc.body.get("m_TextureFormat").and_then(Value::as_str),
            Some("45")
        );
        assert_eq!(payload.len(), (60 / 4) * (40 / 4) * 8);
        let reopened =
            round_trip_bundle_texture(tex_doc, payload, "CAB-test.resS", BUILD_TARGET_ANDROID);
        assert_eq!(
            reopened
                .body
                .get("m_SourceTextureFormat")
                .and_then(Value::as_str),
            Some("45")
        );
        assert_eq!(decode_hex_rgba(&reopened).len(), 60 * 40 * 4);

        // 3. Explicit Android ASTC_6x6 override with maxTextureSize=32 clamp.
        let astc_png = dir.join("astc64.tga");
        write_test_tga(&astc_png, 64, 64, true);
        write_texture_meta(
            &astc_png,
            "33333333333333333333333333333333",
            1,
            Some(("Android", 32, 50)),
        );
        let (docs, payload) = synthesize_texture_and_sprites(
            &cache,
            &imp,
            BUILD_TARGET_ANDROID,
            &astc_png,
            "CAB-test/CAB-test.resS",
        )
        .unwrap();
        let tex_doc = docs.into_iter().find(|d| d.class_id == 28).unwrap();
        assert_eq!(
            tex_doc.body.get("m_Width").and_then(Value::as_str),
            Some("32")
        );
        assert_eq!(
            tex_doc.body.get("m_Height").and_then(Value::as_str),
            Some("32")
        );
        assert_eq!(
            tex_doc.body.get("m_TextureFormat").and_then(Value::as_str),
            Some("50")
        );
        assert_eq!(
            payload.len(),
            32usize.div_ceil(6) * 32usize.div_ceil(6) * 16
        );
        let reopened =
            round_trip_bundle_texture(tex_doc, payload, "CAB-test.resS", BUILD_TARGET_ANDROID);
        assert_eq!(
            reopened
                .body
                .get("m_SourceTextureFormat")
                .and_then(Value::as_str),
            Some("50")
        );
        assert_eq!(decode_hex_rgba(&reopened).len(), 32 * 32 * 4);

        // 4. Non-multiple-of-4 mipless compressed Android sprite -> ASTC_6x6 (50) fallback.
        let non_mult4_png = dir.join("android_non_mult4.tga");
        write_test_tga(&non_mult4_png, 35, 27, true);
        write_texture_meta(&non_mult4_png, "3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a3a", 1, None);
        let (docs, payload) = synthesize_texture_and_sprites(
            &cache,
            &imp,
            BUILD_TARGET_ANDROID,
            &non_mult4_png,
            "CAB-test/CAB-test.resS",
        )
        .unwrap();
        let tex_doc = docs.into_iter().find(|d| d.class_id == 28).unwrap();
        assert_eq!(
            tex_doc.body.get("m_TextureFormat").and_then(Value::as_str),
            Some("50")
        );
        assert_eq!(
            payload.len(),
            35usize.div_ceil(6) * 27usize.div_ceil(6) * 16
        );
        let reopened =
            round_trip_bundle_texture(tex_doc, payload, "CAB-test.resS", BUILD_TARGET_ANDROID);
        assert_eq!(
            reopened
                .body
                .get("m_SourceTextureFormat")
                .and_then(Value::as_str),
            Some("50")
        );
        assert_eq!(decode_hex_rgba(&reopened).len(), 35 * 27 * 4);

        // 5. Control: uncompressed texture stays uncompressed (RGBA32 when alpha).
        let uncomp_png = dir.join("uncomp.tga");
        write_test_tga(&uncomp_png, 32, 32, true);
        write_texture_meta(&uncomp_png, "44444444444444444444444444444444", 0, None);
        let (docs, payload) = synthesize_texture_and_sprites(
            &cache,
            &imp,
            BUILD_TARGET_ANDROID,
            &uncomp_png,
            "CAB-test/CAB-test.resS",
        )
        .unwrap();
        let tex_doc = docs.into_iter().find(|d| d.class_id == 28).unwrap();
        assert_eq!(
            tex_doc.body.get("m_TextureFormat").and_then(Value::as_str),
            Some("4")
        );
        assert_eq!(payload.len(), 32 * 32 * 4);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sbp_texture_ios_compresses_astc_and_round_trips_bundle() {
        let dir = std::env::temp_dir().join(format!("unbound_sbp_tex_ios_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cache = unbound_assets::AssetCache::new(dir.join("cache"));
        let imp = test_importer("iPhone");

        // 1. Default compressed 64x64 alpha sprite -> ASTC_6x6 (50), ~9x smaller than RGBA32.
        let alpha_png = dir.join("ios_alpha64.tga");
        write_test_tga(&alpha_png, 64, 64, true);
        write_texture_meta(&alpha_png, "55555555555555555555555555555555", 1, None);
        let (docs, payload) = synthesize_texture_and_sprites(
            &cache,
            &imp,
            BUILD_TARGET_IOS,
            &alpha_png,
            "CAB-test/CAB-test.resS",
        )
        .unwrap();
        let tex_doc = docs.into_iter().find(|d| d.class_id == 28).unwrap();
        assert_eq!(
            tex_doc.body.get("m_TextureFormat").and_then(Value::as_str),
            Some("50")
        );
        assert_eq!(
            payload.len(),
            64usize.div_ceil(6) * 64usize.div_ceil(6) * 16
        );
        let reopened =
            round_trip_bundle_texture(tex_doc, payload, "CAB-test.resS", BUILD_TARGET_IOS);
        assert_eq!(
            reopened.body.get("m_TextureFormat").and_then(Value::as_str),
            Some("4")
        );
        assert_eq!(
            reopened
                .body
                .get("m_SourceTextureFormat")
                .and_then(Value::as_str),
            Some("50")
        );
        let rgba = decode_hex_rgba(&reopened);
        assert_eq!(rgba.len(), 64 * 64 * 4);
        let top_left = sample_rgba(&rgba, 64, 16, 48);
        let top_right = sample_rgba(&rgba, 64, 48, 48);
        let bot_left = sample_rgba(&rgba, 64, 16, 16);
        let bot_right = sample_rgba(&rgba, 64, 48, 16);
        assert!(
            top_left[0] > 190 && top_left[1] < 70 && top_left[3] > 235,
            "top_left={top_left:?}"
        );
        assert!(
            top_right[1] > 190 && top_right[0] < 70 && (155..=205).contains(&top_right[3]),
            "top_right={top_right:?}"
        );
        assert!(
            bot_left[2] > 190 && bot_left[0] < 70 && (75..=125).contains(&bot_left[3]),
            "bot_left={bot_left:?}"
        );
        assert!(
            bot_right[0] > 190 && bot_right[1] > 190 && bot_right[2] < 70,
            "bot_right={bot_right:?}"
        );

        // 2. Explicit iOS ASTC_5x5 on non-multiple-of-4 35x27 sprite.
        let odd_png = dir.join("ios_odd.tga");
        write_test_tga(&odd_png, 35, 27, true);
        write_texture_meta(
            &odd_png,
            "66666666666666666666666666666666",
            1,
            Some(("iPhone", 2048, 49)),
        );
        let (docs, payload) = synthesize_texture_and_sprites(
            &cache,
            &imp,
            BUILD_TARGET_IOS,
            &odd_png,
            "CAB-test/CAB-test.resS",
        )
        .unwrap();
        let tex_doc = docs.into_iter().find(|d| d.class_id == 28).unwrap();
        assert_eq!(
            tex_doc.body.get("m_TextureFormat").and_then(Value::as_str),
            Some("49")
        );
        assert_eq!(
            payload.len(),
            35usize.div_ceil(5) * 27usize.div_ceil(5) * 16
        );
        let reopened =
            round_trip_bundle_texture(tex_doc, payload, "CAB-test.resS", BUILD_TARGET_IOS);
        assert_eq!(
            reopened
                .body
                .get("m_SourceTextureFormat")
                .and_then(Value::as_str),
            Some("49")
        );
        assert_eq!(decode_hex_rgba(&reopened).len(), 35 * 27 * 4);

        // 3. Control: uncompressed opaque texture emits RGB24 (3), 25% smaller than RGBA32.
        let uncomp_opaque = dir.join("ios_uncomp_opaque.tga");
        write_test_tga(&uncomp_opaque, 32, 32, false);
        write_texture_meta(&uncomp_opaque, "77777777777777777777777777777777", 0, None);
        let (docs, payload) = synthesize_texture_and_sprites(
            &cache,
            &imp,
            BUILD_TARGET_IOS,
            &uncomp_opaque,
            "CAB-test/CAB-test.resS",
        )
        .unwrap();
        let tex_doc = docs.into_iter().find(|d| d.class_id == 28).unwrap();
        assert_eq!(
            tex_doc.body.get("m_TextureFormat").and_then(Value::as_str),
            Some("3")
        );
        assert_eq!(payload.len(), 32 * 32 * 3);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sbp_texture_mobile_keeps_cursor_and_single_channel_alpha_uncompressed() {
        let dir =
            std::env::temp_dir().join(format!("unbound_sbp_tex_controls_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cache = unbound_assets::AssetCache::new(dir.join("cache"));

        // 1. Opaque Cursor (textureType: 7) must remain RGBA32 (4) on both Android and iOS
        //    even with default textureCompression: 1 and no alpha pixels.
        let cursor_path = dir.join("cursor32.tga");
        write_test_tga(&cursor_path, 32, 32, false);
        let cursor_meta = "fileFormatVersion: 2\nguid: 88888888888888888888888888888888\nTextureImporter:\n  serializedVersion: 13\n  mipmaps:\n    enableMipMap: 0\n  textureType: 7\n  textureShape: 1\n  npotScale: 0\n  isReadable: 1\n  sRGBTexture: 1\n  alphaSource: 1\n  alphaIsTransparency: 1\n  platformSettings:\n  - serializedVersion: 4\n    buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    resizeAlgorithm: 0\n    textureFormat: -1\n    textureCompression: 1\n    compressionQuality: 50\n    crunchedCompression: 0\n    allowsAlphaSplitting: 0\n    overridden: 0\n";
        fs::write(
            PathBuf::from(format!("{}.meta", cursor_path.display())),
            cursor_meta,
        )
        .unwrap();

        for (target_name, target_id) in [
            ("Android", BUILD_TARGET_ANDROID),
            ("iPhone", BUILD_TARGET_IOS),
        ] {
            let imp = test_importer(target_name);
            let (docs, payload) = synthesize_texture_and_sprites(
                &cache,
                &imp,
                target_id,
                &cursor_path,
                "CAB-test/CAB-test.resS",
            )
            .unwrap();
            let tex_doc = docs.into_iter().find(|d| d.class_id == 28).unwrap();
            assert_eq!(
                tex_doc.body.get("m_TextureFormat").and_then(Value::as_str),
                Some("4"),
                "Cursor must stay RGBA32 on {target_name}"
            );
            assert_eq!(payload.len(), 32 * 32 * 4);
        }

        // 2. SingleChannel Alpha8 (textureType: 10, singleChannelComponent: 0) with alpha
        //    must not be forced into ETC2/ASTC on Android or iOS.
        let alpha8_path = dir.join("alpha8_32.tga");
        write_test_tga(&alpha8_path, 32, 32, true);
        let alpha8_meta = "fileFormatVersion: 2\nguid: 99999999999999999999999999999999\nTextureImporter:\n  serializedVersion: 13\n  mipmaps:\n    enableMipMap: 0\n  textureType: 10\n  singleChannelComponent: 0\n  textureShape: 1\n  npotScale: 0\n  isReadable: 0\n  sRGBTexture: 0\n  alphaSource: 1\n  alphaIsTransparency: 1\n  platformSettings:\n  - serializedVersion: 4\n    buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    resizeAlgorithm: 0\n    textureFormat: -1\n    textureCompression: 1\n    compressionQuality: 50\n    crunchedCompression: 0\n    allowsAlphaSplitting: 0\n    overridden: 0\n";
        fs::write(
            PathBuf::from(format!("{}.meta", alpha8_path.display())),
            alpha8_meta,
        )
        .unwrap();

        for (target_name, target_id) in [
            ("Android", BUILD_TARGET_ANDROID),
            ("iPhone", BUILD_TARGET_IOS),
        ] {
            let imp = test_importer(target_name);
            let (docs, payload) = synthesize_texture_and_sprites(
                &cache,
                &imp,
                target_id,
                &alpha8_path,
                "CAB-test/CAB-test.resS",
            )
            .unwrap();
            let tex_doc = docs.into_iter().find(|d| d.class_id == 28).unwrap();
            assert_eq!(
                tex_doc.body.get("m_TextureFormat").and_then(Value::as_str),
                Some("4"),
                "SingleChannel Alpha8 must stay uncompressed RGBA32 on {target_name}"
            );
            assert_eq!(payload.len(), 32 * 32 * 4);
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn synthesize_shader_doc_preserves_declared_name_through_bundle_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_sbp_shader_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();

        // 1. Standard ShaderLab file whose filename stem differs from its declared Shader name.
        let tmp_shader = dir.join("TMP_SDF-Mobile.shader");
        fs::write(
            &tmp_shader,
            "// comment before declaration\nShader \"TextMeshPro/Mobile/Distance Field\" {\n    Properties {}\n    SubShader { Pass {} }\n}\n",
        )
        .unwrap();
        let shader_doc = synthesize_shader_doc(&tmp_shader, false).unwrap();
        assert_eq!(shader_doc.class_id, 48);
        assert_eq!(shader_doc.file_id, 4_800_000);
        assert_eq!(
            shader_doc.body.get("m_Name").and_then(Value::as_str),
            Some("TextMeshPro/Mobile/Distance Field")
        );
        assert_eq!(
            shader_doc
                .body
                .get("m_ParsedForm")
                .and_then(|v| v.get("m_Name"))
                .and_then(Value::as_str),
            Some("TextMeshPro/Mobile/Distance Field")
        );

        // 2. ShaderGraph file with default path and custom m_Path.
        let sg_default = dir.join("SampleSurface.shadergraph");
        fs::write(
            &sg_default,
            "{\"m_Type\":\"UnityEditor.ShaderGraph.GraphData\"}",
        )
        .unwrap();
        let sg_doc = synthesize_shader_doc(&sg_default, true).unwrap();
        assert_eq!(sg_doc.class_id, 48);
        assert_eq!(sg_doc.file_id, SHADERGRAPH_MAIN_FILE_ID);
        assert_eq!(
            sg_doc
                .body
                .get("m_ParsedForm")
                .and_then(|v| v.get("m_Name"))
                .and_then(Value::as_str),
            Some("Shader Graphs/SampleSurface")
        );

        let sg_custom = dir.join("SampleAccent.shadergraph");
        fs::write(&sg_custom, "{\"m_Path\":\"Custom/Materials\"}").unwrap();
        let sg_custom_doc = synthesize_shader_doc(&sg_custom, true).unwrap();
        assert_eq!(
            sg_custom_doc
                .body
                .get("m_ParsedForm")
                .and_then(|v| v.get("m_Name"))
                .and_then(Value::as_str),
            Some("Custom/Materials/SampleAccent")
        );

        // 3. Binary UnityFS bundle round-trip must preserve the declared Shader name after slim_shader.
        let written = write_serialized_file(
            "6000.0.71f1",
            BUILD_TARGET_ANDROID,
            &[shader_doc, sg_doc, sg_custom_doc],
            &[],
        )
        .unwrap();
        let bundle = Bundle {
            unity_version: "6000.0.71f1".to_string(),
            files: vec![BundleFile {
                path: "CAB-shaders".to_string(),
                flags: NODE_SERIALIZED,
                data: written.bytes,
            }],
        };
        let (packed, crc) = bundle.write_with_compression(2, false).unwrap();
        let archive = unbound_assets::bundle::Archive::open_slice(&packed, crc).unwrap();
        let decoded = archive.documents("CAB-shaders").unwrap();
        let names: Vec<Option<&str>> = decoded
            .iter()
            .map(|d| d.body.get("m_Name").and_then(Value::as_str))
            .collect();
        assert_eq!(
            names,
            vec![
                Some("TextMeshPro/Mobile/Distance Field"),
                Some("Shader Graphs/SampleSurface"),
                Some("Custom/Materials/SampleAccent"),
            ]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_asset_bundle_doc_populates_scene_hashes_for_streamed_scenes() {
        let info = BundleInfoInput {
            bundle_name: "sample_scenes.bundle".to_string(),
            is_scene_bundle: true,
            assets: vec![
                BundleAssetEntry {
                    address: "Assets/Scenes/StageA.unity".to_string(),
                    internal_name: "archive:/CAB-aaa/CAB-aaa.sharedAssets".to_string(),
                    included_indices: Vec::new(),
                    preload_indices: Vec::new(),
                },
                BundleAssetEntry {
                    address: "Assets/Scenes/StageB.unity".to_string(),
                    internal_name: String::new(),
                    included_indices: Vec::new(),
                    preload_indices: Vec::new(),
                },
            ],
        };
        let doc = build_asset_bundle_doc(&info, Some("CAB-fallback.sharedAssets"), 2);
        assert_eq!(doc.class_id, 142);
        assert_eq!(doc.file_id, 2);
        let hashes = doc
            .body
            .get("m_SceneHashes")
            .and_then(Value::as_seq)
            .expect("m_SceneHashes seq");
        assert_eq!(hashes.len(), 2);
        assert_eq!(
            hashes[0].get("first").and_then(Value::as_str),
            Some("Assets/Scenes/StageA.unity")
        );
        assert_eq!(
            hashes[0].get("second").and_then(Value::as_str),
            Some("CAB-aaa")
        );
        assert_eq!(
            hashes[1].get("first").and_then(Value::as_str),
            Some("Assets/Scenes/StageB.unity")
        );
        assert_eq!(
            hashes[1].get("second").and_then(Value::as_str),
            Some("CAB-fallback")
        );
    }

    #[test]
    fn normalize_yaml_texture_and_bundle_mesh_round_trip_in_unityfs() {
        let mut res_s_buf = Vec::new();
        let res_s_internal = "CAB-mixed/CAB-mixed.resS";

        // 1. Embedded YAML Alpha8 Texture2D (image data holds decimal length, _typelessdata holds hex).
        let alpha_pixels = "00112233445566778899aabbccddeeff";
        let mut tex_doc = Document {
            class_id: 28,
            file_id: 10,
            stripped: false,
            type_name: "Texture2D".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".to_string(), scalar("FontAtlas")),
                ("m_Width".to_string(), scalar(4)),
                ("m_Height".to_string(), scalar(4)),
                ("m_CompleteImageSize".to_string(), scalar(16)),
                ("m_TextureFormat".to_string(), scalar(1)), // Alpha8
                ("m_MipCount".to_string(), scalar(1)),
                ("image data".to_string(), scalar(16)),
                ("_typelessdata".to_string(), scalar(alpha_pixels)),
                (
                    "m_StreamData".to_string(),
                    Value::Map(Map::from(vec![
                        ("offset".to_string(), scalar(0)),
                        ("size".to_string(), scalar(0)),
                        ("path".to_string(), scalar("")),
                    ])),
                ),
            ])),
        };
        normalize_yaml_doc_for_bundle(&mut tex_doc, res_s_internal, &mut res_s_buf);
        assert!(tex_doc.body.get("_typelessdata").is_none());
        assert_eq!(
            tex_doc.body.get("image data").and_then(Value::as_str),
            Some(alpha_pixels)
        );

        // 2. Embedded YAML Mesh with inline _typelessdata moved into .resS stream.
        let mut vert_bytes = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for f in p {
                vert_bytes.extend_from_slice(&f.to_le_bytes());
            }
        }
        let vert_hex = hex_lower(&vert_bytes);
        let mut mesh_doc = Document {
            class_id: 43,
            file_id: 11,
            stripped: false,
            type_name: "Mesh".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".to_string(), scalar("InlineTri")),
                ("m_IndexFormat".to_string(), scalar(0)),
                ("m_IndexBuffer".to_string(), scalar("000001000200")),
                (
                    "m_VertexData".to_string(),
                    Value::Map(Map::from(vec![
                        ("m_VertexCount".to_string(), scalar(3)),
                        ("m_DataSize".to_string(), scalar(vert_bytes.len())),
                        ("_typelessdata".to_string(), scalar(&vert_hex)),
                    ])),
                ),
            ])),
        };
        normalize_yaml_doc_for_bundle(&mut mesh_doc, res_s_internal, &mut res_s_buf);
        assert_eq!(res_s_buf, vert_bytes);

        let written = write_serialized_file(
            "6000.0.71f1",
            BUILD_TARGET_ANDROID,
            &[tex_doc, mesh_doc],
            &[],
        )
        .unwrap();
        let bundle = Bundle {
            unity_version: "6000.0.71f1".to_string(),
            files: vec![
                BundleFile {
                    path: "CAB-mixed".to_string(),
                    flags: NODE_SERIALIZED,
                    data: written.bytes,
                },
                BundleFile {
                    path: "CAB-mixed.resS".to_string(),
                    flags: 0,
                    data: res_s_buf,
                },
            ],
        };
        let (packed, crc) = bundle.write_with_compression(2, false).unwrap();
        let archive = unbound_assets::bundle::Archive::open_slice(&packed, crc).unwrap();
        let decoded = archive.documents("CAB-mixed").unwrap();
        assert_eq!(decoded.len(), 2);
        assert_eq!(
            decoded[0].body.get("image data").and_then(Value::as_bytes),
            Some(decode_hex_bytes(alpha_pixels).as_slice())
        );
        assert_eq!(
            decoded[1]
                .body
                .get("m_IndexBuffer")
                .and_then(Value::as_bytes),
            Some(&[0x00, 0x00, 0x01, 0x00, 0x02, 0x00][..])
        );
        assert_eq!(
            decoded[1]
                .body
                .get("m_VertexData")
                .and_then(|v| v.get("_typelessdata"))
                .and_then(Value::as_bytes),
            Some(decode_hex_bytes(&vert_hex).as_slice())
        );
    }

    #[test]
    fn write_serialized_file_serializes_scripted_mesh_asset_into_bundle_stream() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_content_build_scripted_mesh_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let assets = dir.join("Assets");
        let settings = dir.join("ProjectSettings");
        let out_dir = dir.join("out");
        fs::create_dir_all(&assets).unwrap();
        fs::create_dir_all(&settings).unwrap();
        fs::create_dir_all(&out_dir).unwrap();
        fs::write(
            settings.join("ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();

        let mesh_guid = "1e01d80fdc2155d4692276500db33fc9";
        let mesh_fid: i64 = -8670151273213183110;
        let scripted_file = assets.join("surface.custommesh");
        fs::write(&scripted_file, b"").unwrap();
        fs::write(
            assets.join("surface.custommesh.meta"),
            format!(
                "fileFormatVersion: 2\nguid: {mesh_guid}\nScriptedImporter:\n  script: {{fileID: 11500000, guid: 5b8903faabaa4d64bbf306b8787d2d67, type: 3}}\n"
            ),
        )
        .unwrap();

        // Overridden built-in extension (e.g. `.json` with `ScriptedImporter`) is also scripted.
        let json_guid = "3e01d80fdc2155d4692276500db33fc9";
        fs::write(assets.join("table.json"), b"{}").unwrap();
        fs::write(
            assets.join("table.json.meta"),
            format!(
                "fileFormatVersion: 2\nguid: {json_guid}\nScriptedImporter:\n  script: {{fileID: 11500000, guid: 5b8903faabaa4d64bbf306b8787d2d67, type: 3}}\n"
            ),
        )
        .unwrap();

        // Control: non-scripted unknown file stays isScripted=false.
        let plain_guid = "2e01d80fdc2155d4692276500db33fc9";
        fs::write(assets.join("opaque.unknownbin"), b"raw").unwrap();
        fs::write(
            assets.join("opaque.unknownbin.meta"),
            format!("fileFormatVersion: 2\nguid: {plain_guid}\nDefaultImporter:\n"),
        )
        .unwrap();

        let db = unbound_project::AssetDb::scan(&[unbound_project::assetdb::Root {
            dir: &assets,
            virtual_path: "Assets".to_string(),
        }]);
        assert!(is_scripted_asset_in_db(&db, mesh_guid));
        assert!(is_scripted_asset_in_db(&db, json_guid));
        assert!(!is_scripted_asset_in_db(&db, plain_guid));

        let mut vert_bytes = Vec::new();
        for p in [[0.0f32, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 0.0, 10.0]] {
            for f in p {
                vert_bytes.extend_from_slice(&f.to_le_bytes());
            }
        }
        let vert_hex = hex_lower(&vert_bytes);
        let scripted_yaml = format!(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!43 &{mesh_fid}\nMesh:\n  m_ObjectHideFlags: 0\n  m_Name: proceduralSurface\n  m_IndexFormat: 0\n  m_IndexBuffer: 000001000200\n  m_VertexData:\n    serializedVersion: 3\n    m_VertexCount: 3\n    m_DataSize: {}\n    _typelessdata: {vert_hex}\n  m_StreamData:\n    offset: 0\n    size: 0\n    path: \n",
            vert_bytes.len()
        );

        let mut res_s_buf = Vec::new();
        let by_id = parse_scripted_asset_docs(
            mesh_guid,
            &scripted_yaml,
            "CAB-scriptedmesh/CAB-scriptedmesh.resS",
            &mut res_s_buf,
        )
        .unwrap();
        assert_eq!(res_s_buf, vert_bytes);
        let mut mesh_doc = by_id.get(&mesh_fid).cloned().expect("scripted Mesh doc");
        mesh_doc.file_id = 100;

        let written =
            write_serialized_file("6000.0.71f1", BUILD_TARGET_IOS, &[mesh_doc], &[]).unwrap();
        let bundle = Bundle {
            unity_version: "6000.0.71f1".to_string(),
            files: vec![
                BundleFile {
                    path: "CAB-scriptedmesh".to_string(),
                    flags: NODE_SERIALIZED,
                    data: written.bytes,
                },
                BundleFile {
                    path: "CAB-scriptedmesh.resS".to_string(),
                    flags: 0,
                    data: res_s_buf,
                },
            ],
        };
        let (packed, crc) = bundle.write_with_compression(2, false).unwrap();
        let archive = unbound_assets::bundle::Archive::open_slice(&packed, crc).unwrap();
        let decoded = archive.documents("CAB-scriptedmesh").unwrap();
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].class_id, 43);
        assert_eq!(decoded[0].file_id, 100);
        assert_eq!(
            decoded[0].body.get("m_Name").and_then(Value::as_str),
            Some("proceduralSurface")
        );
        assert_eq!(
            decoded[0]
                .body
                .get("m_VertexData")
                .and_then(|v| v.get("_typelessdata"))
                .and_then(Value::as_bytes),
            Some(decode_hex_bytes(&vert_hex).as_slice())
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_builtin_docs_reads_shaders_materials_textures_and_sprites_from_unity_builtin_extra() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_content_build_builtin_docs_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let resources_dir = dir.join("Resources");
        fs::create_dir_all(&resources_dir).unwrap();

        let std_doc = build_shader_doc(46, "Standard");
        let sprites_shader_doc = build_shader_doc(10753, "Sprites/Default");
        let unrequested_shader = build_shader_doc(103, "Skybox/Cubemap");
        let sprites_mat_doc = Document {
            class_id: 21,
            file_id: 10754,
            stripped: false,
            type_name: "Material".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".to_string(), scalar("Sprites-Default")),
                ("m_Shader".to_string(), make_pptr(0, 10753)),
                ("m_CustomRenderQueue".to_string(), scalar(-1)),
            ])),
        };
        let tex_doc = Document {
            class_id: 28,
            file_id: 10904,
            stripped: false,
            type_name: "Texture2D".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".to_string(), scalar("UISprite")),
                ("m_Width".to_string(), scalar(2)),
                ("m_Height".to_string(), scalar(2)),
                ("m_TextureFormat".to_string(), scalar(4)),
                (
                    "image data".to_string(),
                    scalar("ffffffff000000ff00ff00ffff0000ff"),
                ),
            ])),
        };
        let sprite_doc = Document {
            class_id: 213,
            file_id: 10905,
            stripped: false,
            type_name: "Sprite".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".to_string(), scalar("UISprite")),
                (
                    "m_RD".to_string(),
                    Value::Map(Map::from(vec![
                        ("texture".to_string(), make_pptr(0, 10904)),
                        (
                            "m_VertexData".to_string(),
                            Value::Map(Map::from(vec![(
                                "m_DataSize".to_string(),
                                scalar("01020304"),
                            )])),
                        ),
                    ])),
                ),
            ])),
        };
        let written = write_serialized_file(
            "6000.0.71f1",
            BUILD_TARGET_ANDROID,
            &[
                std_doc,
                sprites_shader_doc,
                unrequested_shader,
                sprites_mat_doc,
                tex_doc,
                sprite_doc,
            ],
            &[],
        )
        .unwrap();
        fs::write(resources_dir.join("unity_builtin_extra"), &written.bytes).unwrap();

        // Inspect discovers internal built-in dependencies (`Sprites-Default` -> `Sprites/Default`,
        // `UISprite` -> Texture2D `10904`) so SBP packs both into the built-in bundle.
        let inspected = inspect_builtin_resource(&dir, BUILTIN_EXTRA_GUID);
        assert!(inspected.references.iter().any(|r| {
            r.source_local_id == 10754
                && r.target_guid == BUILTIN_EXTRA_GUID
                && r.target_local_id == 10753
        }));
        assert!(inspected.references.iter().any(|r| {
            r.source_local_id == 10905
                && r.target_guid == BUILTIN_EXTRA_GUID
                && r.target_local_id == 10904
        }));

        let needed: HashSet<i64> = [46, 10753, 10754, 10904, 10905, 99999]
            .into_iter()
            .collect();
        let loaded = load_builtin_docs(&dir, BUILTIN_EXTRA_GUID, &needed);
        assert_eq!(loaded.len(), 5);
        assert_eq!(loaded[&46].class_id, 48);
        assert_eq!(loaded[&10753].class_id, 48);
        assert_eq!(loaded[&10754].class_id, 21);
        assert_eq!(loaded[&10904].class_id, 28);
        assert_eq!(loaded[&10905].class_id, 213);
        assert!(!loaded.contains_key(&103));

        // Remap internal built-in references and round-trip through a UnityFS bundle.
        let mut ref_map: HashMap<(String, i64), (String, i64)> = HashMap::new();
        ref_map.insert(
            (BUILTIN_EXTRA_GUID.to_string(), 10753),
            ("CAB-builtin".into(), 10),
        );
        ref_map.insert(
            (BUILTIN_EXTRA_GUID.to_string(), 10754),
            ("CAB-builtin".into(), 11),
        );
        ref_map.insert(
            (BUILTIN_EXTRA_GUID.to_string(), 10904),
            ("CAB-builtin".into(), 12),
        );
        ref_map.insert(
            (BUILTIN_EXTRA_GUID.to_string(), 10905),
            ("CAB-builtin".into(), 13),
        );
        let empty_scripts = HashMap::new();
        let mut remap = RemapContext {
            owner_guid: BUILTIN_EXTRA_GUID.to_string(),
            local_internal_name: "CAB-builtin",
            ref_map: &ref_map,
            external_index: HashMap::new(),
            externals: Vec::new(),
            synth_scripts: HashMap::new(),
            synth_script_docs: Vec::new(),
            next_synth_id: -1000,
            used_path_ids: HashSet::new(),
            scripts_meta: &empty_scripts,
        };
        let mut docs_out = Vec::new();
        for (orig_id, ser_idx) in [(10753, 10), (10754, 11), (10904, 12), (10905, 13)] {
            let mut d = loaded[&orig_id].clone();
            d.file_id = ser_idx;
            remap.remap_value(&mut d.body);
            docs_out.push(d);
        }
        let bundled_sf = write_serialized_file(
            "6000.0.71f1",
            BUILD_TARGET_ANDROID,
            &docs_out,
            &remap.externals,
        )
        .unwrap();
        let bundle = Bundle {
            unity_version: "6000.0.71f1".to_string(),
            files: vec![BundleFile {
                path: "CAB-builtin".to_string(),
                flags: NODE_SERIALIZED,
                data: bundled_sf.bytes,
            }],
        };
        let (packed, crc) = bundle.write_with_compression(2, false).unwrap();
        let archive = unbound_assets::bundle::Archive::open_slice(&packed, crc).unwrap();
        let decoded = archive.documents("CAB-builtin").unwrap();
        let by_id: HashMap<i64, &Document> = decoded.iter().map(|d| (d.file_id, d)).collect();
        assert_eq!(by_id[&10].class_id, 48);
        assert_eq!(
            by_id[&10].body.get("m_Name").and_then(Value::as_str),
            Some("Sprites/Default")
        );
        assert_eq!(by_id[&11].class_id, 21);
        assert_eq!(
            by_id[&11].body.get("m_Name").and_then(Value::as_str),
            Some("Sprites-Default")
        );
        assert_eq!(
            by_id[&11]
                .body
                .get("m_Shader")
                .and_then(|v| v.get("fileID"))
                .and_then(Value::as_str),
            Some("10")
        );
        assert_eq!(by_id[&12].class_id, 28);
        assert_eq!(
            by_id[&12].body.get("image data").and_then(Value::as_bytes),
            Some(decode_hex_bytes("ffffffff000000ff00ff00ffff0000ff").as_slice())
        );
        assert_eq!(by_id[&13].class_id, 213);
        assert_eq!(
            by_id[&13]
                .body
                .get("m_RD")
                .and_then(|v| v.get("texture"))
                .and_then(|v| v.get("fileID"))
                .and_then(Value::as_str),
            Some("12")
        );
        assert_eq!(
            by_id[&13]
                .body
                .get("m_RD")
                .and_then(|v| v.get("m_VertexData"))
                .and_then(|v| v.get("_typelessdata"))
                .and_then(Value::as_bytes),
            Some(&[0x01, 0x02, 0x03, 0x04][..])
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clamp_bundle_sprite_rect_keeps_edge_overshoot_and_nan_within_bounds() {
        let check = |x: f32, y: f32, w: f32, h: f32, tw: f32, th: f32| {
            let rect = unbound_assets::sprite::Rect {
                x,
                y,
                width: w,
                height: h,
            };
            let (rx, ry, rw, rh) = clamp_bundle_sprite_rect(&rect, tw, th);
            assert!(rx.is_finite() && ry.is_finite() && rw.is_finite() && rh.is_finite());
            assert!(rx >= 0.0 && ry >= 0.0 && rw >= 0.0 && rh >= 0.0);
            assert!(rx + rw <= tw, "rx={rx} rw={rw} tw={tw}");
            assert!(ry + rh <= th, "ry={ry} rh={rh} th={th}");
            (rx, ry, rw, rh)
        };
        // 1-ULP overshoot above 512
        let (rx, ry, rw, rh) = check(0.0, 0.0, 512.00003, 512.00003, 512.0, 512.0);
        assert_eq!((rx, ry, rw, rh), (0.0, 0.0, 512.0, 512.0));
        // Edge slice (511.5 + 0.5) must not be pushed past 512.0 when applying min size
        check(511.5, 511.5, 0.5, 0.5, 512.0, 512.0);
        // Right/top edge (rx == tex_w)
        check(512.0, 512.0, 0.0, 0.0, 512.0, 512.0);
        // Non-finite inputs sanitize to finite in-bounds rects
        check(
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NAN,
            512.0,
            256.0,
        );
    }

    #[test]
    fn ensure_sbp_serialized_file_coverage_covers_empty_shared_assets_in_split_scene() {
        let resource_files = vec![
            ResourceFileOutput {
                file_name: "/tmp/CAB-scene.sharedAssets".to_string(),
                file_alias: "CAB-scene.sharedAssets".to_string(),
                serialized_file: true,
            },
            ResourceFileOutput {
                file_name: "/tmp/CAB-scene".to_string(),
                file_alias: "CAB-scene".to_string(),
                serialized_file: true,
            },
            ResourceFileOutput {
                file_name: "/tmp/CAB-scene.resS".to_string(),
                file_alias: "CAB-scene.resS".to_string(),
                serialized_file: false,
            },
        ];
        // Split-scene bundle where `.sharedAssets` has zero written objects (`first_written = None`)
        // while the scene file has objects: both serialized ResourceFiles must be represented.
        let mut objs = Vec::new();
        ensure_sbp_serialized_file_coverage(
            &mut objs,
            &resource_files,
            "CAB-scene.sharedAssets",
            None,
            Some(("CAB-scene".to_string(), 100, 128, 64)),
        );
        assert!(objs.iter().any(|o| o.file_name == "CAB-scene"));
        assert!(
            objs.iter()
                .any(|o| o.file_name == "CAB-scene.sharedAssets" && o.offset == 0)
        );
        assert!(!objs.iter().any(|o| o.file_name == "CAB-scene.resS"));

        // Control: when both main and split-scene have no objects, serialized_objects stays empty.
        let mut empty_objs = Vec::new();
        ensure_sbp_serialized_file_coverage(
            &mut empty_objs,
            &resource_files,
            "CAB-scene.sharedAssets",
            None,
            None,
        );
        assert!(empty_objs.is_empty());
    }

    #[test]
    fn hdr_exr_cubemap_serializes_double_ldr_on_android_and_rgbafloat_on_standalone() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let src_exr =
            repo_root.join("tests/projects/baked/Assets/Scenes/Baked/ReflectionProbe-0.exr");
        let src_meta =
            repo_root.join("tests/projects/baked/Assets/Scenes/Baked/ReflectionProbe-0.exr.meta");
        assert!(src_exr.is_file(), "fixture missing: {}", src_exr.display());
        assert!(
            src_meta.is_file(),
            "fixture meta missing: {}",
            src_meta.display()
        );

        let dir = std::env::temp_dir().join(format!(
            "unbound_content_build_hdr_cubemap_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let assets = dir.join("Assets");
        fs::create_dir_all(&assets).unwrap();
        let dst_exr = assets.join("ReflectionProbe-0.exr");
        let dst_meta = assets.join("ReflectionProbe-0.exr.meta");
        fs::copy(&src_exr, &dst_exr).unwrap();
        fs::copy(&src_meta, &dst_meta).unwrap();

        let state = crate::state::test_runtime_state(&dir, false);
        let cube_guid = unbound_project::assetdb::read_meta_guid(&dst_meta)
            .unwrap()
            .to_string();

        let round_trip = |target_platform: i32, tag: &str| -> Document {
            let out_dir = dir.join(format!("out_{tag}"));
            let req = serde_json::json!({
                "fileName": format!("CAB-cube-{tag}"),
                "internalName": format!("archive:/CAB-cube-{tag}/CAB-cube-{tag}"),
                "outputFolder": out_dir.to_string_lossy(),
                "unityVersion": "6000.0.71f1",
                "targetPlatform": target_platform,
                "serializeObjects": [{
                    "guid": cube_guid,
                    "localId": 8900000,
                    "serializationIndex": 100
                }],
                "referenceMap": [],
                "scripts": {}
            });
            let resp_str = write_serialized(&state, &req.to_string()).unwrap();
            let resp: serde_json::Value = serde_json::from_str(&resp_str).unwrap();
            let res_files = resp["resourceFiles"].as_array().unwrap();
            let mut bundle_files = Vec::new();
            for rf in res_files {
                let path = PathBuf::from(rf["fileName"].as_str().unwrap());
                let alias = rf["fileAlias"].as_str().unwrap().to_string();
                let is_ser = rf["serializedFile"].as_bool().unwrap();
                bundle_files.push(BundleFile {
                    path: alias,
                    flags: if is_ser { NODE_SERIALIZED } else { 0 },
                    data: fs::read(&path).unwrap(),
                });
            }
            let bundle = Bundle {
                unity_version: "6000.0.71f1".to_string(),
                files: bundle_files,
            };
            let (packed, _) = bundle.write_with_compression(3, false).unwrap();
            let reopened = Bundle::parse(&packed).unwrap();
            let ser = reopened.serialized_files().next().unwrap();
            let docs = reopened.documents(&ser.path).unwrap();
            docs.into_iter()
                .find(|d| d.class_id == 89)
                .expect("Cubemap (class 89) in reopened bundle")
        };

        // Android: HDR cubemap encodes as DoubleLDR (usage_mode = 7) in RGBA32 (format = 4) sRGB (1).
        let android_cube = round_trip(BUILD_TARGET_ANDROID, "android");
        assert_eq!(
            android_cube
                .body
                .get("m_TextureFormat")
                .and_then(Value::as_str),
            Some("4"),
            "Android HDR cubemap must serialize as RGBA32 (DoubleLDR), not RGBAFloat"
        );
        assert_eq!(
            android_cube
                .body
                .get("m_LightmapFormat")
                .and_then(Value::as_str),
            Some("7"),
            "Android HDR cubemap must write m_LightmapFormat = 7 (DoubleLDR)"
        );
        assert_eq!(
            android_cube
                .body
                .get("m_ColorSpace")
                .and_then(Value::as_str),
            Some("1"),
            "Android DoubleLDR HDR cubemap must preserve sRGB color space"
        );
        assert_eq!(
            android_cube
                .body
                .get("m_ImageCount")
                .and_then(Value::as_str),
            Some("6")
        );
        let android_bytes = android_cube
            .body
            .get("image data")
            .and_then(Value::as_bytes)
            .unwrap_or(&[]);
        assert!(!android_bytes.is_empty());
        assert!(
            android_bytes.iter().any(|&b| b != 0),
            "Android cubemap pixel data must be non-black"
        );

        // Standalone control: HDR cubemap stays Native RGBAFloat (20), m_LightmapFormat = 0, linear (0).
        let desktop_cube = round_trip(24, "standalone");
        assert_eq!(
            desktop_cube
                .body
                .get("m_TextureFormat")
                .and_then(Value::as_str),
            Some("20"),
            "Standalone HDR cubemap control must stay RGBAFloat (20)"
        );
        assert_eq!(
            desktop_cube
                .body
                .get("m_LightmapFormat")
                .and_then(Value::as_str),
            Some("0"),
            "Standalone Native HDR cubemap must write m_LightmapFormat = 0"
        );
        assert_eq!(
            desktop_cube
                .body
                .get("m_ColorSpace")
                .and_then(Value::as_str),
            Some("0"),
            "Standalone Native HDR cubemap must be linear (m_ColorSpace = 0)"
        );
        let desktop_bytes = desktop_cube
            .body
            .get("image data")
            .and_then(Value::as_bytes)
            .unwrap_or(&[]);
        assert!(!desktop_bytes.is_empty());
        assert!(
            desktop_bytes.iter().any(|&b| b != 0),
            "Standalone cubemap pixel data must be non-black"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scene_bundle_bakes_binary_lighting_data_inline_and_inspects_runtime_refs() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let src_baked = repo_root.join("tests/projects/baked/Assets/Scenes");
        assert!(src_baked.join("Baked.unity").is_file());

        let dir = std::env::temp_dir().join(format!(
            "unbound_content_build_scene_lighting_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let scenes_dir = dir.join("Assets/Scenes");
        let baked_dir = scenes_dir.join("Baked");
        fs::create_dir_all(&baked_dir).unwrap();
        for name in ["Baked.unity", "Baked.unity.meta"] {
            fs::copy(src_baked.join(name), scenes_dir.join(name)).unwrap();
        }
        for name in [
            "LightingData.asset",
            "LightingData.asset.meta",
            "Lightmap-0_comp_light.exr",
            "Lightmap-0_comp_light.exr.meta",
            "ReflectionProbe-0.exr",
            "ReflectionProbe-0.exr.meta",
            "ReflectionProbe-1.exr",
            "ReflectionProbe-1.exr.meta",
        ] {
            fs::copy(src_baked.join("Baked").join(name), baked_dir.join(name)).unwrap();
        }

        let state = crate::state::test_runtime_state(&dir, false);
        let ld_guid =
            unbound_project::assetdb::read_meta_guid(&baked_dir.join("LightingData.asset.meta"))
                .unwrap()
                .to_string();
        let lm_guid = unbound_project::assetdb::read_meta_guid(
            &baked_dir.join("Lightmap-0_comp_light.exr.meta"),
        )
        .unwrap()
        .to_string();
        let rp0_guid =
            unbound_project::assetdb::read_meta_guid(&baked_dir.join("ReflectionProbe-0.exr.meta"))
                .unwrap()
                .to_string();
        let rp1_guid =
            unbound_project::assetdb::read_meta_guid(&baked_dir.join("ReflectionProbe-1.exr.meta"))
                .unwrap()
                .to_string();

        // 1. inspect_asset must omit Editor-only LightingData.asset and report lightmap + reflection cubemaps.
        let inspect_req = serde_json::json!({
            "scenePath": "Assets/Scenes/Baked.unity"
        });
        let inspect_resp: InspectAssetResponse =
            serde_json::from_str(&inspect_asset(&state, &inspect_req.to_string()).unwrap())
                .unwrap();
        assert!(
            !inspect_resp
                .references
                .iter()
                .any(|r| r.target_guid.eq_ignore_ascii_case(&ld_guid)),
            "inspect_asset must not emit Editor-only LightingDataAsset as a runtime bundle dependency"
        );
        for (label, expected_guid) in [
            ("lightmap", &lm_guid),
            ("reflection probe 0", &rp0_guid),
            ("default reflection cubemap", &rp1_guid),
        ] {
            assert!(
                inspect_resp
                    .references
                    .iter()
                    .any(|r| r.target_guid.eq_ignore_ascii_case(expected_guid)),
                "inspect_asset must emit runtime {label} dependency ({expected_guid})"
            );
        }

        // 2. write_serialized (split streamed scene bundle) must bake LightingData inline.
        let out_dir = dir.join("out_split");
        let write_req = serde_json::json!({
            "fileName": "CAB-bakedscene.sharedAssets",
            "internalName": "archive:/CAB-bakedscene.sharedAssets/CAB-bakedscene.sharedAssets",
            "outputFolder": out_dir.to_string_lossy(),
            "unityVersion": "6000.0.71f1",
            "targetPlatform": BUILD_TARGET_ANDROID,
            "scenePath": "Assets/Scenes/Baked.unity",
            "serializeObjects": [
                { "guid": lm_guid, "localId": 2800000, "serializationIndex": 1001 },
                { "guid": rp0_guid, "localId": 8900000, "serializationIndex": 1002 },
                { "guid": rp1_guid, "localId": 8900000, "serializationIndex": 1003 }
            ],
            "referenceMap": [
                { "guid": lm_guid, "localId": 2800000, "internalFileName": "archive:/CAB-bakedscene.sharedAssets/CAB-bakedscene.sharedAssets", "serializationIndex": 1001 },
                { "guid": rp0_guid, "localId": 8900000, "internalFileName": "archive:/CAB-bakedscene.sharedAssets/CAB-bakedscene.sharedAssets", "serializationIndex": 1002 },
                { "guid": rp1_guid, "localId": 8900000, "internalFileName": "archive:/CAB-bakedscene.sharedAssets/CAB-bakedscene.sharedAssets", "serializationIndex": 1003 }
            ],
            "scripts": {},
            "bundleInfo": {
                "bundleName": "baked_scene.bundle",
                "isSceneBundle": true,
                "assets": [{
                    "address": "Assets/Scenes/Baked.unity",
                    "internalName": "CAB-bakedscene",
                    "preloadIndices": [1001, 1002, 1003],
                    "includedIndices": []
                }]
            }
        });
        let resp_val: serde_json::Value =
            serde_json::from_str(&write_serialized(&state, &write_req.to_string()).unwrap())
                .unwrap();
        let mut bundle_files = Vec::new();
        for rf in resp_val["resourceFiles"].as_array().unwrap() {
            let path = PathBuf::from(rf["fileName"].as_str().unwrap());
            let alias = rf["fileAlias"].as_str().unwrap().to_string();
            let is_ser = rf["serializedFile"].as_bool().unwrap();
            bundle_files.push(BundleFile {
                path: alias,
                flags: if is_ser { NODE_SERIALIZED } else { 0 },
                data: fs::read(&path).unwrap(),
            });
        }
        let bundle = Bundle {
            unity_version: "6000.0.71f1".to_string(),
            files: bundle_files,
        };
        let (packed, _) = bundle.write_with_compression(3, false).unwrap();
        let reopened = Bundle::parse(&packed).unwrap();
        let scene_docs = reopened.documents("CAB-bakedscene").unwrap();

        // LightmapSettings: m_LightingDataAsset cleared, m_Lightmaps populated, m_LightProbes points to embedded class 258.
        let lm_doc = scene_docs
            .iter()
            .find(|d| d.class_id == 157)
            .expect("LightmapSettings (157)");
        assert_eq!(
            lm_doc
                .body
                .get("m_LightingDataAsset")
                .and_then(|v| v.get("fileID"))
                .and_then(Value::as_str),
            Some("0"),
            "built scene must clear m_LightingDataAsset"
        );
        let lightmaps = lm_doc
            .body
            .get("m_Lightmaps")
            .and_then(Value::as_seq)
            .expect("m_Lightmaps sequence");
        assert_eq!(lightmaps.len(), 1);
        assert_eq!(
            lightmaps[0]
                .get("m_Lightmap")
                .and_then(|v| v.get("fileID"))
                .and_then(Value::as_str),
            Some("1001")
        );
        let probes_id: i64 = lm_doc
            .body
            .get("m_LightProbes")
            .and_then(|v| v.get("fileID"))
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok())
            .expect("m_LightProbes fileID");
        assert_ne!(
            probes_id, 0,
            "m_LightProbes must reference embedded LightProbes"
        );

        let probes_doc = scene_docs
            .iter()
            .find(|d| d.class_id == 258 && d.file_id == probes_id)
            .expect("embedded LightProbes (class 258)");
        let positions = probes_doc
            .body
            .get("m_Data")
            .and_then(|v| v.get("m_Positions"))
            .and_then(Value::as_seq)
            .expect("LightProbes m_Positions");
        assert_eq!(positions.len(), 18, "Baked.unity has 18 baked light probes");
        let coeffs = probes_doc
            .body
            .get("m_BakedCoefficients")
            .and_then(Value::as_seq)
            .expect("LightProbes m_BakedCoefficients");
        assert_eq!(coeffs.len(), 18);

        // RenderSettings: m_AmbientProbe has all 27 SH terms and m_GeneratedSkyboxReflection is bound.
        let rs_doc = scene_docs
            .iter()
            .find(|d| d.class_id == 104)
            .expect("RenderSettings (104)");
        let ambient_probe = rs_doc
            .body
            .get("m_AmbientProbe")
            .expect("RenderSettings.m_AmbientProbe");
        let sh0: f32 = ambient_probe
            .get("sh[ 0]")
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok())
            .expect("sh[ 0]");
        assert!(
            sh0 > 0.01,
            "m_AmbientProbe DC term should be positive, got {sh0}"
        );
        assert_eq!(
            rs_doc
                .body
                .get("m_GeneratedSkyboxReflection")
                .and_then(|v| v.get("fileID"))
                .and_then(Value::as_str),
            Some("1003"),
            "RenderSettings.m_GeneratedSkyboxReflection must reference default reflection cubemap"
        );

        // ReflectionProbe: m_BakedTexture bound to ReflectionProbe-0.exr (serializationIndex 1002).
        let rp_doc = scene_docs
            .iter()
            .find(|d| d.class_id == 215)
            .expect("ReflectionProbe (215)");
        assert_eq!(
            rp_doc
                .body
                .get("m_BakedTexture")
                .and_then(|v| v.get("fileID"))
                .and_then(Value::as_str),
            Some("1002")
        );

        // At least one MeshRenderer has baked lightmapIndex == 0 and one Light has isBaked == 1.
        assert!(
            scene_docs.iter().any(|d| d.class_id == 23
                && d.body.get("m_LightmapIndex").and_then(Value::as_str) == Some("0")),
            "at least one lightmapped MeshRenderer must have m_LightmapIndex == 0"
        );
        assert!(
            scene_docs.iter().any(|d| d.class_id == 108
                && d.body
                    .get("m_BakingOutput")
                    .and_then(|v| v.get("isBaked"))
                    .and_then(Value::as_str)
                    == Some("1")),
            "at least one baked Light must have m_BakingOutput.isBaked == 1"
        );

        // Shared assets file must have serialized the Android reflection cubemaps as DoubleLDR RGBA32.
        let shared_docs = reopened.documents("CAB-bakedscene.sharedAssets").unwrap();
        let rp0_doc = shared_docs
            .iter()
            .find(|d| d.class_id == 89 && d.file_id == 1002)
            .expect("ReflectionProbe-0 cubemap in sharedAssets");
        assert_eq!(
            rp0_doc.body.get("m_TextureFormat").and_then(Value::as_str),
            Some("4")
        );
        assert_eq!(
            rp0_doc.body.get("m_LightmapFormat").and_then(Value::as_str),
            Some("7")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bundle_audio_prefers_fsb5_vorbis_and_falls_back_below_32khz() {
        use unbound_assets::audio::{AudioSettings, ImportedAudio};

        let make_clip = |rate: u32, compression_format: i32, quality: f32| {
            let frames = rate as usize / 2;
            let samples: Vec<f32> = (0..frames)
                .map(|i| {
                    let t = i as f32 / rate as f32;
                    0.4 * (2.0 * std::f32::consts::PI * 440.0 * t).sin()
                })
                .collect();
            let mut settings = AudioSettings::read(&Value::Scalar(String::new()), "Android");
            settings.sample.compression_format = compression_format;
            settings.sample.quality = quality;
            ImportedAudio {
                name: "sfx".into(),
                channels: 1,
                sample_rate: rate,
                samples,
                is_tracker: false,
                settings,
            }
        };

        // 44.1 kHz Vorbis -> FSB5 Vorbis (compression_format=1) and significantly smaller than ADPCM.
        let clip_vorbis = make_clip(44_100, 1, 0.15);
        let (vorbis_fsb5, vorbis_fmt) = encode_bundle_audio_fsb5(&clip_vorbis);
        assert_eq!(vorbis_fmt, 1);
        assert_eq!(
            unbound_assets::fsb5::parse(&vorbis_fsb5, 0).unwrap().codec,
            unbound_assets::fsb5::Codec::Vorbis
        );
        let dec = unbound_assets::fsb5::decode(&vorbis_fsb5, 0).unwrap();
        assert_eq!(dec.samples.len(), clip_vorbis.samples.len());

        // Control: explicit ADPCM (compression_format=2) stays IMA ADPCM and is larger than Vorbis.
        let clip_adpcm = make_clip(44_100, 2, 0.15);
        let (adpcm_fsb5, adpcm_fmt) = encode_bundle_audio_fsb5(&clip_adpcm);
        assert_eq!(adpcm_fmt, 2);
        assert_eq!(
            unbound_assets::fsb5::parse(&adpcm_fsb5, 0).unwrap().codec,
            unbound_assets::fsb5::Codec::ImaAdpcm
        );
        assert!(vorbis_fsb5.len() * 2 < adpcm_fsb5.len());

        // Control: <32 kHz Vorbis falls back to IMA ADPCM cleanly (fsb5::decode rejects <32 kHz Vorbis).
        let clip_low_rate = make_clip(22_050, 1, 0.5);
        let (fallback_fsb5, fallback_fmt) = encode_bundle_audio_fsb5(&clip_low_rate);
        assert_eq!(fallback_fmt, 2);
        assert_eq!(
            unbound_assets::fsb5::parse(&fallback_fsb5, 0)
                .unwrap()
                .codec,
            unbound_assets::fsb5::Codec::ImaAdpcm
        );

        // Control: PCM (compression_format=0) stays PCM16.
        let clip_pcm = make_clip(44_100, 0, 1.0);
        let (pcm_fsb5, pcm_fmt) = encode_bundle_audio_fsb5(&clip_pcm);
        assert_eq!(pcm_fmt, 0);
        assert_eq!(
            unbound_assets::fsb5::parse(&pcm_fsb5, 0).unwrap().codec,
            unbound_assets::fsb5::Codec::Pcm16
        );
    }

    #[test]
    fn hidden_preview_clip_excluded_from_bundle_representations() {
        let preview = Document {
            class_id: 74,
            file_id: -1,
            stripped: false,
            type_name: "AnimationClip".into(),
            body: Value::Map(Map::from(vec![
                ("m_ObjectHideFlags".into(), scalar(1)),
                ("m_Name".into(), scalar("__preview__Take 001")),
            ])),
        };
        let real_clip = Document {
            class_id: 74,
            file_id: 2,
            stripped: false,
            type_name: "AnimationClip".into(),
            body: Value::Map(Map::from(vec![
                ("m_ObjectHideFlags".into(), scalar(0)),
                ("m_Name".into(), scalar("Idle")),
            ])),
        };
        let visible_preview_name = Document {
            class_id: 74,
            file_id: 3,
            stripped: false,
            type_name: "AnimationClip".into(),
            body: Value::Map(Map::from(vec![
                ("m_ObjectHideFlags".into(), scalar(0)),
                ("m_Name".into(), scalar("__preview__UserClip")),
            ])),
        };
        assert!(is_hidden_preview_clip(&preview));
        assert!(!is_hidden_preview_clip(&real_clip));
        assert!(!is_hidden_preview_clip(&visible_preview_name));
    }

    #[test]
    fn custom_reflection_probe_exr_cubemap_inspected_and_rewritten_in_scene_and_prefab_bundles() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let src_exr =
            repo_root.join("tests/projects/baked/Assets/Scenes/Baked/ReflectionProbe-0.exr");
        let src_meta =
            repo_root.join("tests/projects/baked/Assets/Scenes/Baked/ReflectionProbe-0.exr.meta");
        assert!(
            src_exr.is_file(),
            "fixture cubemap missing: {}",
            src_exr.display()
        );
        assert!(
            src_meta.is_file(),
            "fixture meta missing: {}",
            src_meta.display()
        );

        let dir = std::env::temp_dir().join(format!(
            "unbound_custom_rp_cubemap_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let assets = dir.join("Assets");
        fs::create_dir_all(&assets).unwrap();
        fs::create_dir_all(dir.join("ProjectSettings")).unwrap();

        let exr_guid = "4a5b6c7d8e9f0123456789abcdef0123";
        let png_guid = "5a5b6c7d8e9f0123456789abcdef0123";
        let scene_guid = "6a5b6c7d8e9f0123456789abcdef0123";
        let prefab_guid = "7a5b6c7d8e9f0123456789abcdef0123";

        // Copy real HDR cubemap .exr (generateCubemap: 6, textureShape: 2) with fresh GUID.
        fs::copy(&src_exr, assets.join("CustomProbe.exr")).unwrap();
        let orig_meta = fs::read_to_string(&src_meta).unwrap();
        let exr_meta = orig_meta
            .lines()
            .map(|l| {
                if l.starts_with("guid:") {
                    format!("guid: {exr_guid}")
                } else {
                    l.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        assert!(exr_meta.contains("generateCubemap: 6"));
        assert!(exr_meta.contains("textureShape: 2"));
        fs::write(assets.join("CustomProbe.exr.meta"), exr_meta).unwrap();

        // Control: ordinary 2D texture (textureShape: 1).
        fs::write(assets.join("Plain2D.png"), [0u8; 8]).unwrap();
        fs::write(
            assets.join("Plain2D.png.meta"),
            format!(
                "fileFormatVersion: 2\nguid: {png_guid}\nTextureImporter:\n  textureType: 0\n  textureShape: 1\n"
            ),
        )
        .unwrap();

        let rp_yaml = format!(
            concat!(
                "%YAML 1.1\n",
                "%TAG !u! tag:unity3d.com,2011:\n",
                "--- !u!1 &100\n",
                "GameObject:\n",
                "  m_Component:\n",
                "  - component: {{fileID: 101}}\n",
                "  - component: {{fileID: 102}}\n",
                "  m_Name: CustomProbeGO\n",
                "  m_IsActive: 1\n",
                "--- !u!4 &101\n",
                "Transform:\n",
                "  m_GameObject: {{fileID: 100}}\n",
                "  m_Children: []\n",
                "  m_Father: {{fileID: 0}}\n",
                "--- !u!215 &102\n",
                "ReflectionProbe:\n",
                "  m_GameObject: {{fileID: 100}}\n",
                "  m_Enabled: 1\n",
                "  m_Type: 0\n",
                "  m_Mode: 2\n",
                "  m_IntensityMultiplier: 1.5\n",
                "  m_BoxSize: {{x: 10, y: 10, z: 10}}\n",
                "  m_CustomBakedTexture: {{fileID: 8900000, guid: {exr_guid}, type: 3}}\n",
                "  m_BakedTexture: {{fileID: 0}}\n",
            ),
            exr_guid = exr_guid,
        );
        fs::write(assets.join("CustomProbeScene.unity"), &rp_yaml).unwrap();
        fs::write(
            assets.join("CustomProbeScene.unity.meta"),
            format!("fileFormatVersion: 2\nguid: {scene_guid}\nDefaultImporter:\n"),
        )
        .unwrap();
        fs::write(assets.join("CustomProbePrefab.prefab"), &rp_yaml).unwrap();
        fs::write(
            assets.join("CustomProbePrefab.prefab.meta"),
            format!("fileFormatVersion: 2\nguid: {prefab_guid}\nPrefabImporter:\n"),
        )
        .unwrap();

        let state = crate::state::test_runtime_state(&dir, false);

        // 1. inspect_asset must report Cubemap (localId 8900000, classId 89) for textureShape: 2
        //    and Texture2D (localId 2800000, classId 28) for the 2D control.
        let exr_inspected: serde_json::Value = serde_json::from_str(
            &inspect_asset(&state, &serde_json::json!({ "guid": exr_guid }).to_string()).unwrap(),
        )
        .unwrap();
        let exr_objs = exr_inspected["objects"].as_array().unwrap();
        assert_eq!(exr_objs.len(), 1);
        let inspected_local_id = exr_objs[0]["localId"].as_i64().unwrap();
        let inspected_class_id = exr_objs[0]["classId"].as_i64().unwrap();
        assert_eq!(
            inspected_local_id, 8900000,
            "cubemap .exr must be inspected with Cubemap localId 8900000, got {inspected_local_id}"
        );
        assert_eq!(inspected_class_id, 89);

        let png_inspected: serde_json::Value = serde_json::from_str(
            &inspect_asset(&state, &serde_json::json!({ "guid": png_guid }).to_string()).unwrap(),
        )
        .unwrap();
        assert_eq!(
            png_inspected["objects"][0]["localId"].as_i64(),
            Some(2800000)
        );
        assert_eq!(png_inspected["objects"][0]["classId"].as_i64(), Some(28));

        // Both scene and prefab inspect_asset must report the m_CustomBakedTexture reference.
        for (label, g) in [("scene", scene_guid), ("prefab", prefab_guid)] {
            let insp: serde_json::Value = serde_json::from_str(
                &inspect_asset(&state, &serde_json::json!({ "guid": g }).to_string()).unwrap(),
            )
            .unwrap();
            let refs = insp["references"].as_array().unwrap();
            assert!(
                refs.iter().any(|r| {
                    r["targetGuid"].as_str() == Some(exr_guid)
                        && r["targetLocalId"].as_i64() == Some(8900000)
                }),
                "{label} inspect_asset must report m_CustomBakedTexture (8900000) dependency"
            );
        }

        // 2. Feed inspect_asset's returned localId into write_serialized (just like SBP does) for
        //    both a split scene bundle AND a prefab bundle, and verify m_CustomBakedTexture is
        //    rewritten to the serialized Cubemap (not an unresolved external or placeholder Object).
        let stage = dir.join("stage");
        fs::create_dir_all(&stage).unwrap();

        let scene_req = serde_json::json!({
            "outputFolder": stage.to_string_lossy(),
            "fileName": "CAB-customrp.sharedAssets",
            "internalName": "archive:/CAB-customrp.sharedAssets/CAB-customrp.sharedAssets",
            "scenePath": "Assets/CustomProbeScene.unity",
            "unityVersion": "6000.0.71f1",
            "targetPlatform": 13,
            "serializeObjects": [
                { "guid": exr_guid, "localId": inspected_local_id, "serializationIndex": 1001 }
            ],
            "referenceMap": [
                {
                    "guid": exr_guid,
                    "localId": inspected_local_id,
                    "internalFileName": "archive:/CAB-customrp.sharedAssets/CAB-customrp.sharedAssets",
                    "serializationIndex": 1001
                }
            ],
            "bundleInfo": {
                "bundleName": "customrp_scene.bundle",
                "isSceneBundle": true,
                "assets": [
                    {
                        "address": "Assets/CustomProbeScene.unity",
                        "internalName": "CAB-customrp",
                        "preloadIndices": [1001]
                    }
                ]
            }
        });
        let scene_resp: serde_json::Value =
            serde_json::from_str(&write_serialized(&state, &scene_req.to_string()).unwrap())
                .unwrap();
        let scene_bundle = dir.join("customrp_scene.bundle");
        archive_bundle(
            &serde_json::json!({
                "outputPath": scene_bundle.to_string_lossy(),
                "compressionType": 2,
                "unityVersion": "6000.0.71f1",
                "files": scene_resp["resourceFiles"],
            })
            .to_string(),
        )
        .unwrap();

        let reopened_scene = Bundle::parse(&fs::read(&scene_bundle).unwrap()).unwrap();
        let scene_docs = reopened_scene.documents("CAB-customrp").unwrap();
        let scene_rp = scene_docs
            .iter()
            .find(|d| d.class_id == 215)
            .expect("scene ReflectionProbe (215)");
        assert_eq!(
            scene_rp.body.get("m_Mode").and_then(Value::as_str),
            Some("2")
        );
        let custom_pptr = scene_rp
            .body
            .get("m_CustomBakedTexture")
            .expect("m_CustomBakedTexture");
        assert_eq!(
            custom_pptr.get("fileID").and_then(Value::as_str),
            Some("1001"),
            "scene ReflectionProbe.m_CustomBakedTexture must point to serialized Cubemap 1001"
        );
        assert_ne!(
            custom_pptr.get("guid").and_then(Value::as_str),
            Some(exr_guid),
            "scene ReflectionProbe.m_CustomBakedTexture must reference the bundle external, not the raw source asset GUID"
        );
        let shared_docs = reopened_scene
            .documents("CAB-customrp.sharedAssets")
            .unwrap();
        let cube_doc = shared_docs
            .iter()
            .find(|d| d.class_id == 89 && d.file_id == 1001)
            .expect("CustomProbe Cubemap (89) in sharedAssets");
        assert_eq!(
            cube_doc.body.get("m_TextureFormat").and_then(Value::as_str),
            Some("4")
        );
        assert_eq!(
            cube_doc
                .body
                .get("m_LightmapFormat")
                .and_then(Value::as_str),
            Some("7")
        );

        // Prefab bundle (same bundle file holds both prefab docs and Cubemap).
        let prefab_req = serde_json::json!({
            "outputFolder": stage.to_string_lossy(),
            "fileName": "CAB-customrp-prefab",
            "internalName": "archive:/CAB-customrp-prefab/CAB-customrp-prefab",
            "unityVersion": "6000.0.71f1",
            "targetPlatform": 24,
            "serializeObjects": [
                { "guid": prefab_guid, "localId": 100, "serializationIndex": 2001 },
                { "guid": prefab_guid, "localId": 101, "serializationIndex": 2002 },
                { "guid": prefab_guid, "localId": 102, "serializationIndex": 2003 },
                { "guid": exr_guid, "localId": inspected_local_id, "serializationIndex": 2004 }
            ],
            "referenceMap": [
                { "guid": prefab_guid, "localId": 100, "internalFileName": "archive:/CAB-customrp-prefab/CAB-customrp-prefab", "serializationIndex": 2001 },
                { "guid": prefab_guid, "localId": 101, "internalFileName": "archive:/CAB-customrp-prefab/CAB-customrp-prefab", "serializationIndex": 2002 },
                { "guid": prefab_guid, "localId": 102, "internalFileName": "archive:/CAB-customrp-prefab/CAB-customrp-prefab", "serializationIndex": 2003 },
                { "guid": exr_guid, "localId": inspected_local_id, "internalFileName": "archive:/CAB-customrp-prefab/CAB-customrp-prefab", "serializationIndex": 2004 }
            ]
        });
        let prefab_resp: serde_json::Value =
            serde_json::from_str(&write_serialized(&state, &prefab_req.to_string()).unwrap())
                .unwrap();
        let prefab_bundle = dir.join("customrp_prefab.bundle");
        archive_bundle(
            &serde_json::json!({
                "outputPath": prefab_bundle.to_string_lossy(),
                "compressionType": 2,
                "unityVersion": "6000.0.71f1",
                "files": prefab_resp["resourceFiles"],
            })
            .to_string(),
        )
        .unwrap();

        let reopened_prefab = Bundle::parse(&fs::read(&prefab_bundle).unwrap()).unwrap();
        let prefab_docs = reopened_prefab.documents("CAB-customrp-prefab").unwrap();
        let prefab_rp = prefab_docs
            .iter()
            .find(|d| d.class_id == 215 && d.file_id == 2003)
            .expect("prefab ReflectionProbe (215)");
        assert_eq!(
            prefab_rp
                .body
                .get("m_CustomBakedTexture")
                .and_then(|v| v.get("fileID"))
                .and_then(Value::as_str),
            Some("2004"),
            "prefab ReflectionProbe.m_CustomBakedTexture must point to serialized Cubemap 2004"
        );
        let prefab_cube = prefab_docs
            .iter()
            .find(|d| d.class_id == 89 && d.file_id == 2004)
            .expect("prefab CustomProbe Cubemap (89)");
        assert_eq!(
            prefab_cube
                .body
                .get("m_TextureFormat")
                .and_then(Value::as_str),
            Some("20")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bundle_cubemap_serializes_faces_top_down_for_android_and_standalone() {
        // Matches Unity 6000.0.71f1 AssetBundle Cubemap (class 89) serialization: each face mip
        // is stored top-down (row 0 = upper hemisphere, last row = lower hemisphere), matching
        // `Cubemap.ReadSerialized` and GPU `textureSample(texture_cube<f32>, ...)`.
        let dir = std::env::temp_dir().join(format!(
            "unbound_cb_cube_orient_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();

        // Build a 64x32 2:1 LatLong TGA with vertically asymmetric hemispheres:
        // y=0..8 yellow (+Y pole), y=8..16 red (upper mid), y=16..24 blue (lower mid),
        // y=24..32 cyan (-Y pole).
        let tga_path = dir.join("AsymCube.tga");
        {
            let mut out = Vec::with_capacity(18 + 64 * 32 * 4);
            out.extend_from_slice(&[
                0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 0, 32, 0, 32, 0x28, // top-left BGRA
            ]);
            for y in 0..32u32 {
                let [r, g, b, a] = if y < 8 {
                    [240, 240, 20, 255]
                } else if y < 16 {
                    [240, 20, 20, 255]
                } else if y < 24 {
                    [20, 20, 240, 255]
                } else {
                    [20, 240, 240, 255]
                };
                for _ in 0..64 {
                    out.extend_from_slice(&[b, g, r, a]);
                }
            }
            fs::write(&tga_path, out).unwrap();
        }
        let cube_meta = "fileFormatVersion: 2\nguid: 11112222333344445555666677778888\nTextureImporter:\n  serializedVersion: 13\n  mipmaps:\n    enableMipMap: 1\n  textureType: 0\n  textureShape: 2\n  generateCubemap: 6\n  npotScale: 0\n  isReadable: 1\n  sRGBTexture: 1\n  alphaSource: 1\n  platformSettings:\n  - serializedVersion: 4\n    buildTarget: DefaultTexturePlatform\n    maxTextureSize: 32\n    resizeAlgorithm: 0\n    textureFormat: -1\n    textureCompression: 0\n    compressionQuality: 50\n    crunchedCompression: 0\n    allowsAlphaSplitting: 0\n    overridden: 0\n";
        fs::write(dir.join("AsymCube.tga.meta"), cube_meta).unwrap();

        // 2D control (same image, textureShape: 1) must keep Unity's bottom-up Texture2D row order.
        let flat_path = dir.join("AsymFlat.tga");
        fs::copy(&tga_path, &flat_path).unwrap();
        let flat_meta = cube_meta
            .replace(
                "11112222333344445555666677778888",
                "88887777666655554444333322221111",
            )
            .replace("textureShape: 2", "textureShape: 1")
            .replace("enableMipMap: 1", "enableMipMap: 0");
        fs::write(dir.join("AsymFlat.tga.meta"), flat_meta).unwrap();

        // Also build an asymmetric 64x32 LatLong HDR EXR so Standalone RGBAFloat (format 20) is covered.
        let exr_path = dir.join("AsymCubeHdr.exr");
        write_asymmetric_latlong_exr(&exr_path, 64, 32);
        let exr_meta = "fileFormatVersion: 2\nguid: aaaabbbbccccddddeeeeffff00001111\nTextureImporter:\n  serializedVersion: 13\n  mipmaps:\n    enableMipMap: 1\n  textureType: 0\n  textureShape: 2\n  generateCubemap: 6\n  npotScale: 0\n  isReadable: 1\n  sRGBTexture: 0\n  alphaSource: 0\n  platformSettings:\n  - serializedVersion: 4\n    buildTarget: DefaultTexturePlatform\n    maxTextureSize: 32\n    resizeAlgorithm: 0\n    textureFormat: -1\n    textureCompression: 0\n    compressionQuality: 50\n    crunchedCompression: 0\n    allowsAlphaSplitting: 0\n    overridden: 0\n";
        fs::write(dir.join("AsymCubeHdr.exr.meta"), exr_meta).unwrap();

        let imports = unbound_assets::AssetCache::new(&dir.join("cache"));

        // 1) Android RGBA32 cubemap (targetPlatform = 13).
        let android_imp = test_importer("Android");
        let (docs, payload) = synthesize_texture_and_sprites(
            &imports,
            &android_imp,
            13,
            &tga_path,
            "CAB-cube-android.resS",
        )
        .unwrap();
        let cube_doc = docs
            .into_iter()
            .find(|d| d.class_id == 89)
            .expect("Cubemap doc");
        let w: usize = cube_doc
            .body
            .get("m_Width")
            .and_then(Value::as_str)
            .unwrap()
            .parse()
            .unwrap();
        let mips: usize = cube_doc
            .body
            .get("m_MipCount")
            .and_then(Value::as_str)
            .unwrap()
            .parse()
            .unwrap();
        assert!(mips >= 2, "expected cubemap mip chain, got {mips}");
        let face_stride: usize = (0..mips)
            .map(|m| {
                let s = (w >> m).max(1);
                s * s * 4
            })
            .sum();
        assert_eq!(payload.len(), face_stride * 6);
        // Check all 4 side faces (+X=0, -X=1, +Z=4, -Z=5) at mip 0 AND mip 1:
        // top row (row 0) must be red (upper hemisphere), bottom row (last row) must be blue (lower hemisphere).
        for face in [0usize, 1, 4, 5] {
            let mip0 = &payload[face * face_stride..face * face_stride + w * w * 4];
            let top_px = sample_rgba(mip0, w, w / 2, 0);
            let bot_px = sample_rgba(mip0, w, w / 2, w - 1);
            assert!(
                top_px[0] > 180 && top_px[2] < 80,
                "Android cubemap face {face} mip 0 row 0 must be red (top-down), got {top_px:?}"
            );
            assert!(
                bot_px[2] > 180 && bot_px[0] < 80,
                "Android cubemap face {face} mip 0 last row must be blue (top-down), got {bot_px:?}"
            );
            let w1 = (w / 2).max(1);
            let mip1_off = face * face_stride + w * w * 4;
            let mip1 = &payload[mip1_off..mip1_off + w1 * w1 * 4];
            let top1 = sample_rgba(mip1, w1, w1 / 2, 0);
            let bot1 = sample_rgba(mip1, w1, w1 / 2, w1 - 1);
            assert!(
                top1[0] > 180 && top1[2] < 80,
                "Android cubemap face {face} mip 1 row 0 must be red (top-down), got {top1:?}"
            );
            assert!(
                bot1[2] > 180 && bot1[0] < 80,
                "Android cubemap face {face} mip 1 last row must be blue (top-down), got {bot1:?}"
            );
        }

        // 2) Standalone HDR RGBAFloat cubemap (targetPlatform = 24, m_TextureFormat = 20).
        let standalone_imp = test_importer("StandaloneLinux64");
        let (hdr_docs, hdr_payload) = synthesize_texture_and_sprites(
            &imports,
            &standalone_imp,
            24,
            &exr_path,
            "CAB-cube-hdr.resS",
        )
        .unwrap();
        let hdr_doc = hdr_docs
            .into_iter()
            .find(|d| d.class_id == 89)
            .expect("HDR Cubemap doc");
        assert_eq!(
            hdr_doc.body.get("m_TextureFormat").and_then(Value::as_str),
            Some("20")
        );
        let hw: usize = hdr_doc
            .body
            .get("m_Width")
            .and_then(Value::as_str)
            .unwrap()
            .parse()
            .unwrap();
        let hmips: usize = hdr_doc
            .body
            .get("m_MipCount")
            .and_then(Value::as_str)
            .unwrap()
            .parse()
            .unwrap();
        let hdr_face_stride: usize = (0..hmips)
            .map(|m| {
                let s = (hw >> m).max(1);
                s * s * 16
            })
            .sum();
        assert_eq!(hdr_payload.len(), hdr_face_stride * 6);
        let pz_mip0 = &hdr_payload[4 * hdr_face_stride..4 * hdr_face_stride + hw * hw * 16];
        let read_f32_rgba = |buf: &[u8], x: usize, y: usize| -> [f32; 4] {
            let o = (y * hw + x) * 16;
            [
                f32::from_le_bytes(buf[o..o + 4].try_into().unwrap()),
                f32::from_le_bytes(buf[o + 4..o + 8].try_into().unwrap()),
                f32::from_le_bytes(buf[o + 8..o + 12].try_into().unwrap()),
                f32::from_le_bytes(buf[o + 12..o + 16].try_into().unwrap()),
            ]
        };
        let hdr_top = read_f32_rgba(pz_mip0, hw / 2, 0);
        let hdr_bot = read_f32_rgba(pz_mip0, hw / 2, hw - 1);
        assert!(
            hdr_top[0] > 1.4 && hdr_top[2] < 0.5 && hdr_top[0] > hdr_top[2] * 3.0,
            "Standalone HDR cubemap +Z row 0 must be red (top-down), got {hdr_top:?}"
        );
        assert!(
            hdr_bot[2] > 1.4 && hdr_bot[0] < 0.5 && hdr_bot[2] > hdr_bot[0] * 3.0,
            "Standalone HDR cubemap +Z last row must be blue (top-down), got {hdr_bot:?}"
        );

        // 3) Control: 2D Texture2D must remain bottom-up (row 0 = cyan bottom, last row = yellow top).
        let (flat_docs, flat_payload) =
            synthesize_texture_and_sprites(&imports, &android_imp, 13, &flat_path, "CAB-flat.resS")
                .unwrap();
        let flat_doc = flat_docs
            .into_iter()
            .find(|d| d.class_id == 28)
            .expect("Texture2D doc");
        let fw: usize = flat_doc
            .body
            .get("m_Width")
            .and_then(Value::as_str)
            .unwrap()
            .parse()
            .unwrap();
        let fh: usize = flat_doc
            .body
            .get("m_Height")
            .and_then(Value::as_str)
            .unwrap()
            .parse()
            .unwrap();
        let fmt: i32 = flat_doc
            .body
            .get("m_TextureFormat")
            .and_then(Value::as_str)
            .unwrap()
            .parse()
            .unwrap();
        let bpp = if fmt == 3 { 3 } else { 4 };
        let row0 = &flat_payload[0..bpp];
        let last_row = &flat_payload[(fh - 1) * fw * bpp..(fh - 1) * fw * bpp + bpp];
        assert!(
            row0[1] > 180 && row0[2] > 180 && row0[0] < 80,
            "2D Texture2D control row 0 must stay bottom-up (cyan), got {row0:?}"
        );
        assert!(
            last_row[0] > 180 && last_row[1] > 180 && last_row[2] < 80,
            "2D Texture2D control last row must stay bottom-up (yellow), got {last_row:?}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    fn write_asymmetric_latlong_exr(path: &Path, width: u32, height: u32) {
        // Minimal uncompressed scanline OpenEXR (FLOAT R/G/B channels) with bright red (>2.0) upper
        // hemisphere and bright blue (>2.0) lower hemisphere.
        let mut out = Vec::new();
        out.extend_from_slice(&[0x76, 0x2f, 0x31, 0x01]); // EXR magic
        out.extend_from_slice(&2u32.to_le_bytes()); // version 2, scanline
        let mut attr = |name: &[u8], ty: &[u8], val: &[u8]| {
            out.extend_from_slice(name);
            out.push(0);
            out.extend_from_slice(ty);
            out.push(0);
            out.extend_from_slice(&(val.len() as u32).to_le_bytes());
            out.extend_from_slice(val);
        };
        let mut chlist = Vec::new();
        for ch in ["B", "G", "R"] {
            chlist.extend_from_slice(ch.as_bytes());
            chlist.push(0);
            chlist.extend_from_slice(&2i32.to_le_bytes()); // FLOAT
            chlist.extend_from_slice(&[0, 0, 0, 0]);
            chlist.extend_from_slice(&1i32.to_le_bytes());
            chlist.extend_from_slice(&1i32.to_le_bytes());
        }
        chlist.push(0);
        attr(b"channels", b"chlist", &chlist);
        attr(b"compression", b"compression", &[0]); // NO_COMPRESSION
        let mut box2i = Vec::new();
        box2i.extend_from_slice(&0i32.to_le_bytes());
        box2i.extend_from_slice(&0i32.to_le_bytes());
        box2i.extend_from_slice(&(width as i32 - 1).to_le_bytes());
        box2i.extend_from_slice(&(height as i32 - 1).to_le_bytes());
        attr(b"dataWindow", b"box2i", &box2i);
        attr(b"displayWindow", b"box2i", &box2i);
        attr(b"lineOrder", b"lineOrder", &[0]); // INCREASING_Y
        attr(b"pixelAspectRatio", b"float", &1.0f32.to_le_bytes());
        attr(b"screenWindowCenter", b"v2f", &[0u8; 8]);
        attr(b"screenWindowWidth", b"float", &1.0f32.to_le_bytes());
        out.push(0); // end of header

        let line_payload = (width as usize) * 3 * 4;
        let line_chunk = 8 + line_payload;
        let table_start = out.len();
        let data_start = table_start + (height as usize) * 8;
        for y in 0..height as usize {
            let offset = (data_start + y * line_chunk) as u64;
            out.extend_from_slice(&offset.to_le_bytes());
        }
        for y in 0..height {
            let (r, g, b): (f32, f32, f32) = if y < height / 2 {
                (2.5, 0.1, 0.1)
            } else {
                (0.1, 0.1, 2.5)
            };
            out.extend_from_slice(&(y as i32).to_le_bytes());
            out.extend_from_slice(&(line_payload as i32).to_le_bytes());
            for ch in [b, g, r] {
                for _ in 0..width {
                    out.extend_from_slice(&ch.to_le_bytes());
                }
            }
        }
        fs::write(path, out).unwrap();
    }

    #[test]
    fn sbp_prefab_strips_editor_prefab_links_and_preserves_runtime_refs() {
        let dir =
            std::env::temp_dir().join(format!("unbound_sbp_prefab_links_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let assets = dir.join("Assets");
        fs::create_dir_all(&assets).unwrap();

        let source_guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let runtime_guid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let user_source_prefab_guid = "dddddddddddddddddddddddddddddddd";
        let nested_prefab_asset_guid = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
        let container_guid = "cccccccccccccccccccccccccccccccc";

        let simple_prefab = |name: &str| {
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &100000\nGameObject:\n  m_ObjectHideFlags: 0\n  m_CorrespondingSourceObject: {{fileID: 0}}\n  m_PrefabInstance: {{fileID: 0}}\n  m_PrefabAsset: {{fileID: 0}}\n  m_Component:\n  - component: {{fileID: 400000}}\n  m_Layer: 0\n  m_Name: {name}\n  m_IsActive: 1\n--- !u!4 &400000\nTransform:\n  m_ObjectHideFlags: 0\n  m_CorrespondingSourceObject: {{fileID: 0}}\n  m_PrefabInstance: {{fileID: 0}}\n  m_PrefabAsset: {{fileID: 0}}\n  m_GameObject: {{fileID: 100000}}\n  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}\n  m_LocalPosition: {{x: 0, y: 0, z: 0}}\n  m_LocalScale: {{x: 1, y: 1, z: 1}}\n  m_Children: []\n  m_Father: {{fileID: 0}}\n"
            )
        };
        for (name, guid) in [
            ("NestedSource", source_guid),
            ("RuntimeTarget", runtime_guid),
            ("UserSourcePrefabTarget", user_source_prefab_guid),
            ("NestedStructTarget", nested_prefab_asset_guid),
        ] {
            fs::write(assets.join(format!("{name}.prefab")), simple_prefab(name)).unwrap();
            fs::write(
                assets.join(format!("{name}.prefab.meta")),
                format!("fileFormatVersion: 2\nguid: {guid}\n"),
            )
            .unwrap();
        }

        // Container prefab has:
        // 1) An editor-only PrefabInstance referencing NestedSource (which flattens inline,
        //    leaving m_CorrespondingSourceObject / m_PrefabInstance / m_PrefabAsset provenance),
        // 2) A MonoBehaviour with real serialized runtime references: a regular field, a user
        //    field named `m_SourcePrefab`, and a nested struct field named `m_PrefabAsset`.
        let container_yaml = format!(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n\
--- !u!1 &100001\nGameObject:\n  m_ObjectHideFlags: 0\n  m_CorrespondingSourceObject: {{fileID: 100000, guid: {source_guid}, type: 3}}\n  m_PrefabInstance: {{fileID: 900001}}\n  m_PrefabAsset: {{fileID: 100100000, guid: {source_guid}, type: 3}}\n  m_UnboundAddedComponentLayers:\n  - guid: {source_guid}\n    fileID: 100000\n  m_Component:\n  - component: {{fileID: 400001}}\n  - component: {{fileID: 11400001}}\n  m_Layer: 0\n  m_Name: Container\n  m_IsActive: 1\n\
--- !u!4 &400001\nTransform:\n  m_ObjectHideFlags: 0\n  m_CorrespondingSourceObject: {{fileID: 400000, guid: {source_guid}, type: 3}}\n  m_PrefabInstance: {{fileID: 900001}}\n  m_PrefabAsset: {{fileID: 100100000, guid: {source_guid}, type: 3}}\n  m_GameObject: {{fileID: 100001}}\n  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}\n  m_LocalPosition: {{x: 0, y: 0, z: 0}}\n  m_LocalScale: {{x: 1, y: 1, z: 1}}\n  m_Children: []\n  m_Father: {{fileID: 0}}\n\
--- !u!114 &11400001\nMonoBehaviour:\n  m_ObjectHideFlags: 0\n  m_CorrespondingSourceObject: {{fileID: 0}}\n  m_PrefabInstance: {{fileID: 0}}\n  m_PrefabAsset: {{fileID: 0}}\n  m_GameObject: {{fileID: 100001}}\n  m_Enabled: 1\n  m_EditorHideFlags: 0\n  m_Script: {{fileID: 0}}\n  m_Name: \n  m_EditorClassIdentifier: \n  runtimeTarget: {{fileID: 100000, guid: {runtime_guid}, type: 3}}\n  m_SourcePrefab: {{fileID: 100000, guid: {user_source_prefab_guid}, type: 3}}\n  nested:\n    m_PrefabAsset: {{fileID: 100000, guid: {nested_prefab_asset_guid}, type: 3}}\n\
--- !u!1001 &900001\nPrefabInstance:\n  m_ObjectHideFlags: 0\n  m_SourcePrefab: {{fileID: 100100000, guid: {source_guid}, type: 3}}\n  m_Modification:\n    m_TransformParent: {{fileID: 400001}}\n    m_Modifications: []\n"
        );
        fs::write(assets.join("Container.prefab"), container_yaml).unwrap();
        fs::write(
            assets.join("Container.prefab.meta"),
            format!("fileFormatVersion: 2\nguid: {container_guid}\n"),
        )
        .unwrap();

        let state = crate::state::test_runtime_state(&dir, false);
        let inspect_req = serde_json::json!({ "guid": container_guid });
        let inspect_resp: InspectAssetResponse =
            serde_json::from_str(&inspect_asset(&state, &inspect_req.to_string()).unwrap())
                .unwrap();

        assert!(
            !inspect_resp
                .references
                .iter()
                .any(|r| r.target_guid.eq_ignore_ascii_case(source_guid)),
            "editor-only prefab provenance links must not create a bundle dependency on {source_guid}: {:?}",
            inspect_resp.references
        );
        for (label, expected_guid) in [
            ("runtimeTarget", runtime_guid),
            ("MonoBehaviour.m_SourcePrefab", user_source_prefab_guid),
            ("nested.m_PrefabAsset", nested_prefab_asset_guid),
        ] {
            assert!(
                inspect_resp
                    .references
                    .iter()
                    .any(|r| r.target_guid.eq_ignore_ascii_case(expected_guid)),
                "explicit serialized runtime reference {label} ({expected_guid}) must be preserved: {:?}",
                inspect_resp.references
            );
        }

        let out_dir = dir.join("out_bundle");
        let write_req = serde_json::json!({
            "fileName": "CAB-container",
            "internalName": "archive:/CAB-container/CAB-container",
            "outputFolder": out_dir.to_string_lossy(),
            "unityVersion": "6000.0.71f1",
            "targetPlatform": BUILD_TARGET_ANDROID,
            "serializeObjects": [
                { "guid": container_guid, "localId": 100001, "serializationIndex": 1 },
                { "guid": container_guid, "localId": 400001, "serializationIndex": 2 },
                { "guid": container_guid, "localId": 11400001, "serializationIndex": 3 }
            ],
            "referenceMap": [
                { "guid": container_guid, "localId": 100001, "internalFileName": "archive:/CAB-container/CAB-container", "serializationIndex": 1 },
                { "guid": container_guid, "localId": 400001, "internalFileName": "archive:/CAB-container/CAB-container", "serializationIndex": 2 },
                { "guid": container_guid, "localId": 11400001, "internalFileName": "archive:/CAB-container/CAB-container", "serializationIndex": 3 },
                { "guid": runtime_guid, "localId": 100000, "internalFileName": "archive:/CAB-runtime/CAB-runtime", "serializationIndex": 10 },
                { "guid": user_source_prefab_guid, "localId": 100000, "internalFileName": "archive:/CAB-usersrc/CAB-usersrc", "serializationIndex": 11 },
                { "guid": nested_prefab_asset_guid, "localId": 100000, "internalFileName": "archive:/CAB-nested/CAB-nested", "serializationIndex": 12 },
                { "guid": source_guid, "localId": 100000, "internalFileName": "archive:/CAB-remote/CAB-remote", "serializationIndex": 20 }
            ],
            "scripts": {},
            "bundleInfo": {
                "bundleName": "container.bundle",
                "isSceneBundle": false,
                "assets": [{
                    "address": "Assets/Container.prefab",
                    "mainAssetIndex": 1,
                    "preloadIndices": [1, 2, 3],
                    "includedIndices": [1, 2, 3]
                }]
            }
        });
        let resp_val: serde_json::Value =
            serde_json::from_str(&write_serialized(&state, &write_req.to_string()).unwrap())
                .unwrap();
        let ser_path = PathBuf::from(resp_val["resourceFiles"][0]["fileName"].as_str().unwrap());
        let ser_bytes = fs::read(&ser_path).unwrap();
        let bundle = Bundle {
            unity_version: "6000.0.71f1".to_string(),
            files: vec![BundleFile {
                path: "CAB-container".to_string(),
                flags: NODE_SERIALIZED,
                data: ser_bytes,
            }],
        };
        let (packed, _) = bundle.write_with_compression(3, false).unwrap();
        let reopened = Bundle::parse(&packed).unwrap();
        let ser_file = reopened.serialized_files().next().unwrap();
        let externals = unbound_assets::serialized_writer::raw_externals(&ser_file.data).unwrap();
        assert!(
            !externals.iter().any(|e| e.path.contains("CAB-remote")),
            "serialized bundle must not reference remote source prefab external: {:?}",
            externals
        );
        for expected_ext in ["CAB-runtime", "CAB-usersrc", "CAB-nested"] {
            assert!(
                externals.iter().any(|e| e.path.contains(expected_ext)),
                "serialized bundle must keep runtime external reference {expected_ext}: {:?}",
                externals
            );
        }
        let docs = reopened.documents("CAB-container").unwrap();
        let go_doc = docs.iter().find(|d| d.class_id == 1).unwrap();
        assert!(go_doc.body.get("m_CorrespondingSourceObject").is_none());
        assert!(go_doc.body.get("m_PrefabInstance").is_none());
        assert!(go_doc.body.get("m_PrefabAsset").is_none());
        assert!(go_doc.body.get("m_UnboundAddedComponentLayers").is_none());
        let mb_doc = docs.iter().find(|d| d.class_id == 114).unwrap();
        assert!(mb_doc.body.get("m_SourcePrefab").is_some());
        assert!(
            mb_doc
                .body
                .get("nested")
                .and_then(|n| n.get("m_PrefabAsset"))
                .is_some()
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sbp_compute_shader_round_trips_class_72_with_source_and_path() {
        let dir =
            std::env::temp_dir().join(format!("unbound_sbp_compute_shader_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let compute_src = "#pragma kernel CSMain\nRWTexture2D<float4> Result;\n[numthreads(8,8,1)]\nvoid CSMain(uint3 id : SV_DispatchThreadID) { Result[id.xy] = float4(1, 0, 0, 1); }\n";
        let compute_path = dir.join("FillRed.compute");
        fs::write(&compute_path, compute_src).unwrap();

        let doc =
            synthesize_compute_shader_doc(&compute_path, Some("Assets/Shaders/FillRed.compute"))
                .unwrap();
        assert_eq!(doc.class_id, 72);
        assert_eq!(doc.file_id, 7_200_000);
        assert_eq!(
            doc.body.get("m_Name").and_then(Value::as_str),
            Some("FillRed")
        );
        assert_eq!(
            doc.body.get("m_Script").and_then(Value::as_str),
            Some(compute_src)
        );
        assert_eq!(
            doc.body.get("m_UnboundSourcePath").and_then(Value::as_str),
            Some("Assets/Shaders/FillRed.compute")
        );

        let written =
            write_serialized_file("6000.0.71f1", BUILD_TARGET_ANDROID, &[doc], &[]).unwrap();
        let bundle = Bundle {
            unity_version: "6000.0.71f1".to_string(),
            files: vec![BundleFile {
                path: "CAB-compute".to_string(),
                flags: NODE_SERIALIZED,
                data: written.bytes,
            }],
        };
        let (packed, _) = bundle.write_with_compression(3, false).unwrap();
        let reopened = Bundle::parse(&packed).unwrap();
        let docs = reopened.documents("CAB-compute").unwrap();
        let restored = docs
            .iter()
            .find(|d| d.class_id == 72)
            .expect("ComputeShader (class 72) doc in reopened bundle");
        assert_eq!(
            restored.body.get("m_Name").and_then(Value::as_str),
            Some("FillRed")
        );
        assert_eq!(
            restored.body.get("m_Script").and_then(Value::as_str),
            Some(compute_src)
        );
        assert_eq!(
            restored
                .body
                .get("m_UnboundSourcePath")
                .and_then(Value::as_str),
            Some("Assets/Shaders/FillRed.compute")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn encode_bundle_texture_payload_preserves_crunch_and_round_trips() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-content-build-crunch-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Assets")).unwrap();

        let tga = dir.join("Assets/Atlas.tga");
        let w = 64u32;
        let h = 64u32;
        write_test_tga(&tga, w, h, true);
        let meta = PathBuf::from(format!("{}.meta", tga.display()));
        fs::write(
            &meta,
            concat!(
                "fileFormatVersion: 2\n",
                "guid: 11112222333344445555666677778888\n",
                "TextureImporter:\n",
                "  serializedVersion: 13\n",
                "  textureType: 0\n",
                "  textureShape: 1\n",
                "  mipmaps:\n",
                "    enableMipMap: 0\n",
                "    sRGBTexture: 1\n",
                "  nPOTScale: 0\n",
                "  isReadable: 0\n",
                "  platformSettings:\n",
                "  - buildTarget: DefaultTexturePlatform\n",
                "    maxTextureSize: 2048\n",
                "    textureFormat: -1\n",
                "    textureCompression: 1\n",
                "    compressionQuality: 50\n",
                "    crunchedCompression: 1\n",
                "    overridden: 0\n",
                "  - buildTarget: Android\n",
                "    maxTextureSize: 2048\n",
                "    textureFormat: 65\n",
                "    textureCompression: 1\n",
                "    compressionQuality: 50\n",
                "    crunchedCompression: 1\n",
                "    overridden: 1\n",
            ),
        )
        .unwrap();

        let imports = unbound_assets::AssetCache::new(dir.join("Cache"));
        let importer = test_importer("Android");
        let (docs, payload) = synthesize_texture_and_sprites(
            &imports,
            &importer,
            BUILD_TARGET_ANDROID,
            &tga,
            "CAB-crunch/CAB-crunch.resS",
        )
        .unwrap();
        let tex_doc = docs.into_iter().find(|d| d.class_id == 28).unwrap();
        assert_eq!(
            tex_doc.body.get("m_TextureFormat").and_then(Value::as_str),
            Some("65"),
            "bundle Texture2D must preserve ETC2_RGBA8Crunched (65)"
        );
        assert!(
            payload.len() < (w * h) as usize,
            "crunched payload ({}) must be strictly smaller than un-crunched 8bpp ETC2 ({})",
            payload.len(),
            w * h
        );

        let reopened =
            round_trip_bundle_texture(tex_doc, payload, "CAB-crunch.resS", BUILD_TARGET_ANDROID);
        assert_eq!(
            reopened.body.get("m_TextureFormat").and_then(Value::as_str),
            Some("4")
        );
        assert_eq!(
            reopened
                .body
                .get("m_SourceTextureFormat")
                .and_then(Value::as_str),
            Some("65")
        );
        let rgba = decode_hex_rgba(&reopened);
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        let top_left = sample_rgba(&rgba, w as usize, 16, 48);
        assert!(
            top_left[0] > 180 && top_left[1] < 80 && top_left[3] > 220,
            "crunched round-trip top_left={top_left:?}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn select_fallback_mobile_block_format_handles_android_explicit_npot_and_uncompressed() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-content-build-android-npot-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cache = unbound_assets::AssetCache::new(dir.join("cache"));
        let imp = test_importer("Android");

        // 1. Explicit ETC2_RGBA8 (47) on non-multiple-of-4 NPOT mipless texture -> LDR ASTC fallback.
        let t1 = dir.join("npot_etc47.tga");
        write_test_tga(&t1, 101, 73, true);
        write_texture_meta(
            &t1,
            "22222222222222222222222222222221",
            1,
            Some(("Android", 2048, 47)),
        );
        let (docs1, payload1) = synthesize_texture_and_sprites(
            &cache,
            &imp,
            BUILD_TARGET_ANDROID,
            &t1,
            "CAB-t/CAB-t.resS",
        )
        .unwrap();
        let tex1 = docs1.into_iter().find(|d| d.class_id == 28).unwrap();
        assert_eq!(
            tex1.body.get("m_TextureFormat").and_then(Value::as_str),
            Some("50"),
            "explicit ETC2_RGBA8 on non-4x4 NPOT mipless texture must fall back to ASTC_6x6 (50)"
        );
        assert!(payload1.len() < 101 * 73 * 4);

        // 2. Explicit ASTC_5x5 (49) on NPOT mipless texture -> honors explicit ASTC_5x5 (49).
        let t2 = dir.join("npot_astc49.tga");
        write_test_tga(&t2, 101, 73, true);
        write_texture_meta(
            &t2,
            "22222222222222222222222222222222",
            1,
            Some(("Android", 2048, 49)),
        );
        let (docs2, _) = synthesize_texture_and_sprites(
            &cache,
            &imp,
            BUILD_TARGET_ANDROID,
            &t2,
            "CAB-t/CAB-t.resS",
        )
        .unwrap();
        let tex2 = docs2.into_iter().find(|d| d.class_id == 28).unwrap();
        assert_eq!(
            tex2.body.get("m_TextureFormat").and_then(Value::as_str),
            Some("49")
        );

        // 3. Explicit RGBA32 (4) must remain uncompressed RGBA32 (4).
        let t3 = dir.join("npot_rgba4.tga");
        write_test_tga(&t3, 101, 73, true);
        write_texture_meta(
            &t3,
            "22222222222222222222222222222223",
            0,
            Some(("Android", 2048, 4)),
        );
        let (docs3, payload3) = synthesize_texture_and_sprites(
            &cache,
            &imp,
            BUILD_TARGET_ANDROID,
            &t3,
            "CAB-t/CAB-t.resS",
        )
        .unwrap();
        let tex3 = docs3.into_iter().find(|d| d.class_id == 28).unwrap();
        assert_eq!(
            tex3.body.get("m_TextureFormat").and_then(Value::as_str),
            Some("4")
        );
        assert_eq!(payload3.len(), 101 * 73 * 4);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sprite_atlas_v2_bundle_packing_strips_source_texture_and_emits_compressed_page() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-content-build-atlas-v2-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Assets/UI/Late")).unwrap();
        fs::create_dir_all(dir.join("Assets/UI/Direct")).unwrap();
        fs::create_dir_all(dir.join("Assets/UI/Atlases")).unwrap();
        fs::create_dir_all(dir.join("ProjectSettings")).unwrap();

        let write_sprite_tga = |rel: &str, guid: &str| {
            let p = dir.join(rel);
            write_test_tga(&p, 32, 32, true);
            fs::write(
                format!("{}.meta", p.display()),
                format!(
                    concat!(
                        "fileFormatVersion: 2\n",
                        "guid: {guid}\n",
                        "TextureImporter:\n",
                        "  serializedVersion: 13\n",
                        "  textureType: 8\n",
                        "  textureShape: 1\n",
                        "  spriteMode: 1\n",
                        "  spritePixelsToUnits: 100\n",
                        "  mipmaps:\n",
                        "    enableMipMap: 0\n",
                        "    sRGBTexture: 1\n",
                        "  nPOTScale: 0\n",
                        "  isReadable: 0\n",
                    ),
                    guid = guid
                ),
            )
            .unwrap();
        };

        let g_late_tex = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let g_direct_tex = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let g_late_atlas = "cccccccccccccccccccccccccccccccc";
        let g_direct_atlas = "dddddddddddddddddddddddddddddddd";
        write_sprite_tga("Assets/UI/Late/IconLate.tga", g_late_tex);
        write_sprite_tga("Assets/UI/Direct/IconDirect.tga", g_direct_tex);

        let write_v2_atlas = |rel: &str, guid: &str, tex_guid: &str, bind_as_default: u8| {
            let p = dir.join(rel);
            fs::write(
                &p,
                format!(
                    concat!(
                        "%YAML 1.1\n",
                        "%TAG !u! tag:unity3d.com,2011:\n",
                        "--- !u!612988286 &1\n",
                        "SpriteAtlasAsset:\n",
                        "  m_Name: \n",
                        "  serializedVersion: 2\n",
                        "  m_ImporterData:\n",
                        "    packables:\n",
                        "    - {{fileID: 2800000, guid: {tex_guid}, type: 3}}\n",
                        "  m_IsVariant: 0\n",
                    ),
                    tex_guid = tex_guid
                ),
            )
            .unwrap();
            fs::write(
                format!("{}.meta", p.display()),
                format!(
                    concat!(
                        "fileFormatVersion: 2\n",
                        "guid: {guid}\n",
                        "SpriteAtlasImporter:\n",
                        "  textureSettings:\n",
                        "    serializedVersion: 2\n",
                        "    maxTextureSize: 512\n",
                        "    textureCompression: 1\n",
                        "    filterMode: 1\n",
                        "    generateMipMaps: 0\n",
                        "    readable: 0\n",
                        "    sRGB: 1\n",
                        "  platformSettings:\n",
                        "  - buildTarget: Android\n",
                        "    maxTextureSize: 512\n",
                        "    textureFormat: 50\n",
                        "    textureCompression: 1\n",
                        "    overridden: 1\n",
                        "  packingSettings:\n",
                        "    serializedVersion: 2\n",
                        "    padding: 4\n",
                        "    blockOffset: 1\n",
                        "    enableRotation: 0\n",
                        "    enableTightPacking: 0\n",
                        "  bindAsDefault: {bind_as_default}\n",
                    ),
                    guid = guid,
                    bind_as_default = bind_as_default
                ),
            )
            .unwrap();
        };

        write_v2_atlas(
            "Assets/UI/Atlases/LateAtlas.spriteatlasv2",
            g_late_atlas,
            g_late_tex,
            0,
        );
        write_v2_atlas(
            "Assets/UI/Atlases/DirectAtlas.spriteatlasv2",
            g_direct_atlas,
            g_direct_tex,
            1,
        );

        let mut state = crate::state::test_runtime_state(&dir, false);
        state.set_test_texture_importer(test_importer("Android"));
        state.build_mode_atlases = Some(unbound_project::PlayModeAtlases {
            mode: "Sprite Atlas V2 - Enabled",
            paths: vec![
                "Assets/UI/Atlases/DirectAtlas.spriteatlasv2".to_string(),
                "Assets/UI/Atlases/LateAtlas.spriteatlasv2".to_string(),
            ],
        });

        // 1. inspect_asset on late-bound sprite texture omits Texture2D (2800000) and atlas ref.
        let late_tex_insp: InspectAssetResponse = serde_json::from_str(
            &inspect_asset(
                &state,
                &serde_json::json!({ "guid": g_late_tex }).to_string(),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(
            !late_tex_insp.objects.iter().any(|o| o.local_id == 2800000),
            "fully atlas-packed Sprite asset must omit raw source Texture2D (2800000) from objects"
        );
        assert!(
            late_tex_insp
                .objects
                .iter()
                .any(|o| o.local_id == 21300000 && o.is_main),
            "packed Sprite must be promoted to main representation"
        );
        assert!(
            !late_tex_insp
                .references
                .iter()
                .any(|r| r.source_local_id == 21300000 && r.target_local_id == 2800000),
            "late-bound packed Sprite must not reference uncompressed source Texture2D (2800000)"
        );
        assert!(
            !late_tex_insp
                .references
                .iter()
                .any(|r| r.source_local_id == 21300000 && r.target_guid == g_late_atlas),
            "late-bound Sprite (bindAsDefault: 0) must not pull atlas as hard dependency"
        );

        // 2. inspect_asset on direct-bound sprite texture omits 2800000 and references DirectAtlas.
        let direct_tex_insp: InspectAssetResponse = serde_json::from_str(
            &inspect_asset(
                &state,
                &serde_json::json!({ "guid": g_direct_tex }).to_string(),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(
            !direct_tex_insp
                .references
                .iter()
                .any(|r| r.source_local_id == 21300000 && r.target_local_id == 2800000),
            "direct-bound packed Sprite must not reference source Texture2D (2800000)"
        );
        assert!(
            direct_tex_insp
                .references
                .iter()
                .any(|r| r.source_local_id == 21300000 && r.target_guid == g_direct_atlas),
            "direct-bound Sprite (bindAsDefault: 1) must reference its SpriteAtlas"
        );

        // 3. inspect_asset on V2 SpriteAtlas reports MetaAssetType (file_type=3), local_id=100100200,
        //    runtime class 687078895, and packed Sprite ref (not 2800000).
        let atlas_insp: InspectAssetResponse = serde_json::from_str(
            &inspect_asset(
                &state,
                &serde_json::json!({ "guid": g_late_atlas }).to_string(),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            atlas_insp.file_type, 3,
            "SpriteAtlas V2 must report FileType.MetaAssetType (3) so prefab PPtrs {{fileID: 100100200, type: 3}} match"
        );
        assert_eq!(atlas_insp.objects.len(), 1);
        assert_eq!(atlas_insp.objects[0].local_id, SPRITE_ATLAS_V2_FILE_ID);
        assert_eq!(atlas_insp.objects[0].class_id, SPRITE_ATLAS_CLASS_ID);
        assert!(
            atlas_insp
                .references
                .iter()
                .any(|r| r.target_guid == g_late_tex && r.target_local_id == 21300000),
            "SpriteAtlas inspect_asset must reference packed Sprite (21300000)"
        );

        // 3b. A prefab referencing a V2 SpriteAtlas via {fileID: 100100200, type: 3} resolves to the
        //     runtime SpriteAtlas serializationIndex in write_serialized (not fileID 0).
        let out_dir = dir.join("Out");
        let g_holder_prefab = "77777777777777777777777777777777";
        fs::write(
            dir.join("Assets/UI/AtlasHolder.prefab"),
            format!(
                concat!(
                    "%YAML 1.1\n",
                    "%TAG !u! tag:unity3d.com,2011:\n",
                    "--- !u!1 &100\n",
                    "GameObject:\n",
                    "  m_ObjectHideFlags: 0\n",
                    "  m_Component:\n",
                    "  - component: {{fileID: 200}}\n",
                    "  m_Name: AtlasHolder\n",
                    "--- !u!114 &200\n",
                    "MonoBehaviour:\n",
                    "  m_ObjectHideFlags: 0\n",
                    "  m_GameObject: {{fileID: 100}}\n",
                    "  m_Enabled: 1\n",
                    "  _atlas: {{fileID: 100100200, guid: {atlas_guid}, type: 3}}\n",
                ),
                atlas_guid = g_late_atlas
            ),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/UI/AtlasHolder.prefab.meta"),
            format!(
                "fileFormatVersion: 2\nguid: {g_holder_prefab}\nPrefabImporter:\n  externalObjects: {{}}\n"
            ),
        )
        .unwrap();
        state.refresh_assets();
        let holder_req = serde_json::json!({
            "fileName": "CAB-atlas-holder",
            "internalName": "archive:/CAB-atlas-holder/CAB-atlas-holder",
            "outputFolder": out_dir.to_string_lossy(),
            "unityVersion": "6000.0.71f1",
            "targetPlatform": BUILD_TARGET_ANDROID,
            "serializeObjects": [
                { "guid": g_holder_prefab, "localId": 100, "serializationIndex": 100 },
                { "guid": g_holder_prefab, "localId": 200, "serializationIndex": 200 }
            ],
            "referenceMap": [
                {
                    "guid": g_late_atlas,
                    "localId": SPRITE_ATLAS_V2_FILE_ID,
                    "fileType": 3,
                    "internalFileName": "archive:/CAB-late-atlas/CAB-late-atlas",
                    "serializationIndex": 20
                }
            ]
        });
        write_serialized(&state, &holder_req.to_string()).unwrap();
        let holder_bytes = fs::read(out_dir.join("CAB-atlas-holder")).unwrap();
        let holder_docs =
            unbound_assets::serialized::documents_with(&holder_bytes, |ext| ext.path.clone())
                .unwrap();
        let mb_doc = holder_docs
            .iter()
            .find(|d| d.class_id == 114)
            .expect("MonoBehaviour doc");
        assert_eq!(
            mb_doc
                .body
                .get("_atlas")
                .and_then(|v| v.get("fileID"))
                .and_then(Value::as_i64),
            Some(20),
            "Prefab PPtr {{fileID: 100100200, type: 3}} to .spriteatlasv2 must resolve to serializationIndex 20, not 0"
        );
        assert!(
            !atlas_insp
                .references
                .iter()
                .any(|r| r.target_local_id == 2800000),
            "SpriteAtlas inspect_asset must not pull raw source Texture2D (2800000)"
        );

        // 4. write_serialized for a Sprite-only bundle emits 0 .resS bytes and sets m_RD.texture=0 + m_AtlasTags.
        let sprite_req = serde_json::json!({
            "fileName": "CAB-late-sprite",
            "internalName": "archive:/CAB-late-sprite/CAB-late-sprite",
            "outputFolder": out_dir.to_string_lossy(),
            "unityVersion": "6000.0.71f1",
            "targetPlatform": BUILD_TARGET_ANDROID,
            "serializeObjects": [
                { "guid": g_late_tex, "localId": 21300000, "serializationIndex": 10 }
            ]
        });
        write_serialized(&state, &sprite_req.to_string()).unwrap();
        assert!(
            !out_dir.join("CAB-late-sprite.resS").exists(),
            "packed Sprite-only bundle must not write source Texture2D bytes to .resS"
        );
        let sprite_bytes = fs::read(out_dir.join("CAB-late-sprite")).unwrap();
        let sprite_docs =
            unbound_assets::serialized::documents_with(&sprite_bytes, |ext| ext.path.clone())
                .unwrap();
        let sp_doc = sprite_docs.iter().find(|d| d.class_id == 213).unwrap();
        assert_eq!(
            sp_doc
                .body
                .get("m_RD")
                .and_then(|rd| rd.get("texture"))
                .and_then(|t| t.get("fileID"))
                .and_then(Value::as_i64),
            Some(0),
            "packed Sprite m_RD.texture must be null"
        );
        assert_eq!(
            sp_doc
                .body
                .get("m_AtlasTags")
                .and_then(Value::as_seq)
                .and_then(|s| s.first())
                .and_then(Value::as_str),
            Some("LateAtlas"),
            "packed Sprite must carry atlas tag for late binding"
        );
        assert!(
            sp_doc.body.get("m_RenderDataKey").is_some(),
            "packed Sprite must carry m_RenderDataKey"
        );

        // 5. write_serialized for the LateAtlas bundle emits runtime SpriteAtlas (687078895) + ASTC 6x6 page Texture2D.
        let atlas_req = serde_json::json!({
            "fileName": "CAB-late-atlas",
            "internalName": "archive:/CAB-late-atlas/CAB-late-atlas",
            "outputFolder": out_dir.to_string_lossy(),
            "unityVersion": "6000.0.71f1",
            "targetPlatform": BUILD_TARGET_ANDROID,
            "serializeObjects": [
                { "guid": g_late_atlas, "localId": SPRITE_ATLAS_V2_FILE_ID, "serializationIndex": 20 },
                { "guid": g_late_tex, "localId": 21300000, "serializationIndex": 21 }
            ]
        });
        write_serialized(&state, &atlas_req.to_string()).unwrap();
        let atlas_bytes = fs::read(out_dir.join("CAB-late-atlas")).unwrap();
        let atlas_docs =
            unbound_assets::serialized::documents_with(&atlas_bytes, |ext| ext.path.clone())
                .unwrap();
        let sa_doc = atlas_docs
            .iter()
            .find(|d| d.class_id == SPRITE_ATLAS_CLASS_ID)
            .expect("runtime SpriteAtlas (687078895) doc");
        let page_tex = atlas_docs
            .iter()
            .find(|d| d.class_id == 28)
            .expect("packed atlas page Texture2D doc");
        assert_eq!(
            page_tex.body.get("m_TextureFormat").and_then(Value::as_i64),
            Some(50),
            "Android SpriteAtlas page must use ASTC_6x6 (50)"
        );
        let rdm = sa_doc
            .body
            .get("m_RenderDataMap")
            .and_then(Value::as_seq)
            .expect("m_RenderDataMap seq");
        assert_eq!(rdm.len(), 1);
        assert_eq!(
            rdm[0]
                .get("second")
                .and_then(|s| s.get("texture"))
                .and_then(|t| t.get("fileID"))
                .and_then(Value::as_i64),
            Some(page_tex.file_id),
            "m_RenderDataMap entry must point to the packed atlas page Texture2D"
        );
        // Rect-packed atlas (`enableTightPacking: 0`) must set mode bit (1<<1) and leave mesh bit 6 = 0 (FullRect).
        let rect_settings = rdm[0]
            .get("second")
            .and_then(|s| s.get("settingsRaw"))
            .and_then(Value::as_i64)
            .expect("settingsRaw");
        assert_eq!(rect_settings & 1, 1, "packed bit 0 must be set");
        assert_eq!(
            rect_settings & (1 << 1),
            1 << 1,
            "rect-packed atlas must set SpritePackingMode.Rectangle bit 1"
        );
        assert_eq!(
            rect_settings & (1 << 6),
            0,
            "rect-packed atlas must clear SpriteMeshType.Tight bit 6"
        );

        // 6. Tight-packed trimmed sprite preserves non-zero `textureRectOffset` and sets bit 6 (Tight).
        //    (Unity traces Tight sprite meshes only for rects >= 32x32 pixels.)
        let g_trimmed_tex = "55555555555555555555555555555555";
        let g_tight_atlas = "66666666666666666666666666666666";
        fs::create_dir_all(dir.join("Assets/UI/Sprites")).unwrap();
        let mut tga = Vec::with_capacity(18 + 64 * 64 * 4);
        tga.extend_from_slice(&[0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64, 0, 64, 0, 32, 0x28]);
        for py in 0..64u32 {
            for px in 0..64u32 {
                if (20..44).contains(&px) && (20..44).contains(&py) {
                    tga.extend_from_slice(&[100, 200, 255, 255]); // BGRA opaque
                } else {
                    tga.extend_from_slice(&[0, 0, 0, 0]);
                }
            }
        }
        fs::write(dir.join("Assets/UI/Sprites/Trimmed.tga"), &tga).unwrap();
        fs::write(
            dir.join("Assets/UI/Sprites/Trimmed.tga.meta"),
            format!(
                concat!(
                    "fileFormatVersion: 2\n",
                    "guid: {guid}\n",
                    "TextureImporter:\n",
                    "  serializedVersion: 13\n",
                    "  textureType: 8\n",
                    "  textureShape: 1\n",
                    "  spriteMode: 1\n",
                    "  spriteMeshType: 1\n",
                    "  spritePixelsToUnits: 100\n",
                    "  mipmaps:\n",
                    "    enableMipMap: 0\n",
                    "    sRGBTexture: 1\n",
                    "  nPOTScale: 0\n",
                    "  isReadable: 0\n",
                ),
                guid = g_trimmed_tex
            ),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/UI/Atlases/TightAtlas.spriteatlasv2"),
            format!(
                concat!(
                    "%YAML 1.1\n",
                    "%TAG !u! tag:unity3d.com,2011:\n",
                    "--- !u!612988286 &1\n",
                    "SpriteAtlasAsset:\n",
                    "  m_Name: \n",
                    "  serializedVersion: 2\n",
                    "  m_ImporterData:\n",
                    "    packables:\n",
                    "    - {{fileID: 2800000, guid: {tex_guid}, type: 3}}\n",
                    "  m_IsVariant: 0\n",
                ),
                tex_guid = g_trimmed_tex
            ),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/UI/Atlases/TightAtlas.spriteatlasv2.meta"),
            format!(
                concat!(
                    "fileFormatVersion: 2\n",
                    "guid: {guid}\n",
                    "SpriteAtlasImporter:\n",
                    "  textureSettings:\n",
                    "    serializedVersion: 2\n",
                    "    maxTextureSize: 512\n",
                    "    textureCompression: 1\n",
                    "    filterMode: 1\n",
                    "    generateMipMaps: 0\n",
                    "    readable: 0\n",
                    "    sRGB: 1\n",
                    "  packingSettings:\n",
                    "    padding: 4\n",
                    "    enableRotation: 0\n",
                    "    enableTightPacking: 1\n",
                    "  bindAsDefault: 1\n",
                ),
                guid = g_tight_atlas
            ),
        )
        .unwrap();
        state.refresh_assets();
        // Verify refresh_assets invalidated `build_atlas_index` and dynamically discovers the new atlas.
        let tight_idx = get_or_build_atlas_index(&state).expect("rebuilt atlas index");
        assert!(
            tight_idx
                .atlases
                .contains_key(&Guid::parse(g_tight_atlas).unwrap()),
            "refresh_assets must clear build_atlas_index so newly added atlases are indexed"
        );
        let tight_req = serde_json::json!({
            "fileName": "CAB-tight-atlas",
            "internalName": "archive:/CAB-tight-atlas/CAB-tight-atlas",
            "outputFolder": out_dir.to_string_lossy(),
            "unityVersion": "6000.0.71f1",
            "targetPlatform": BUILD_TARGET_ANDROID,
            "serializeObjects": [
                { "guid": g_tight_atlas, "localId": SPRITE_ATLAS_V2_FILE_ID, "serializationIndex": 30 },
                { "guid": g_trimmed_tex, "localId": 21300000, "serializationIndex": 31 }
            ]
        });
        write_serialized(&state, &tight_req.to_string()).unwrap();
        let tight_bytes = fs::read(out_dir.join("CAB-tight-atlas")).unwrap();
        let tight_docs =
            unbound_assets::serialized::documents_with(&tight_bytes, |ext| ext.path.clone())
                .unwrap();
        let tight_sa = tight_docs
            .iter()
            .find(|d| d.class_id == SPRITE_ATLAS_CLASS_ID)
            .expect("tight SpriteAtlas");
        let tight_rdm = tight_sa
            .body
            .get("m_RenderDataMap")
            .and_then(Value::as_seq)
            .expect("tight m_RenderDataMap");
        let tight_sec = tight_rdm[0].get("second").expect("tight render data");
        let tight_settings = tight_sec
            .get("settingsRaw")
            .and_then(Value::as_i64)
            .expect("tight settingsRaw");
        assert_eq!(
            tight_settings & (1 << 1),
            0,
            "tight-packed atlas must clear SpritePackingMode.Rectangle bit 1"
        );
        assert_eq!(
            tight_settings & (1 << 6),
            1 << 6,
            "tight-packed atlas must set SpriteMeshType.Tight bit 6"
        );
        let tro = tight_sec
            .get("textureRectOffset")
            .expect("textureRectOffset");
        let tro_x = tro.get("x").and_then(Value::as_f64).unwrap_or(0.0);
        let tro_y = tro.get("y").and_then(Value::as_f64).unwrap_or(0.0);
        assert!(
            tro_x > 0.0 && tro_y > 0.0,
            "trimmed tight-packed sprite must preserve non-zero textureRectOffset, got ({tro_x}, {tro_y})"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn get_or_build_atlas_index_follows_sprite_packer_mode_when_startup_atlases_absent() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-content-build-atlas-mode-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Assets/Atlases")).unwrap();
        fs::create_dir_all(dir.join("ProjectSettings")).unwrap();

        let g_v2 = "aaaa1111222233334444555566667701";
        let g_v1 = "aaaa1111222233334444555566667702";
        fs::write(
            dir.join("Assets/Atlases/DynamicV2.spriteatlasv2"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!612988286 &1\nSpriteAtlasAsset:\n  m_Name: \n  serializedVersion: 2\n  m_ImporterData:\n    packables: []\n  m_IsVariant: 0\n",
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Atlases/DynamicV2.spriteatlasv2.meta"),
            format!(
                "fileFormatVersion: 2\nguid: {g_v2}\nSpriteAtlasImporter:\n  bindAsDefault: 1\n"
            ),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Atlases/DynamicV1.spriteatlas"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!687078895 &687078895\nSpriteAtlas:\n  m_Name: DynamicV1\n  m_EditorData:\n    packables: []\n    bindAsDefault: 1\n  m_IsVariant: 0\n",
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Atlases/DynamicV1.spriteatlas.meta"),
            format!("fileFormatVersion: 2\nguid: {g_v1}\nNativeFormatImporter:\n"),
        )
        .unwrap();

        let mut state = crate::state::test_runtime_state(&dir, false);
        state.build_mode_atlases = None;

        // Disabled (0): no atlas index built, and .spriteatlasv2 still falls back to YAML rather than DefaultAsset.
        state.sprite_packer_mode = 0;
        assert!(get_or_build_atlas_index(&state).is_none());
        let disabled_insp: InspectAssetResponse = serde_json::from_str(
            &inspect_asset(&state, &serde_json::json!({ "guid": g_v2 }).to_string()).unwrap(),
        )
        .unwrap();
        assert_eq!(disabled_insp.file_type, 3);
        assert_eq!(
            disabled_insp.objects[0].class_id, 612988286,
            "Disabled packer mode must not degrade .spriteatlasv2 to DefaultAsset"
        );

        // V1 (3): indexes V1 .spriteatlas only, excludes .spriteatlasv2.
        state.sprite_packer_mode = 3;
        *state.build_atlas_index.write().unwrap() = None;
        let v1_idx =
            get_or_build_atlas_index(&state).expect("V1 index built without startup atlases");
        assert!(v1_idx.atlases.contains_key(&Guid::parse(g_v1).unwrap()));
        assert!(!v1_idx.atlases.contains_key(&Guid::parse(g_v2).unwrap()));

        // V2 (5 and 6): indexes both .spriteatlasv2 and .spriteatlas even when build_mode_atlases is None.
        for mode in [5, 6] {
            state.sprite_packer_mode = mode;
            *state.build_atlas_index.write().unwrap() = None;
            let v2_idx = get_or_build_atlas_index(&state)
                .unwrap_or_else(|| panic!("V2 index built for sprite_packer_mode={mode}"));
            let entry = v2_idx
                .atlases
                .get(&Guid::parse(g_v2).unwrap())
                .expect("V2 atlas indexed");
            assert_eq!(entry.file_id, SPRITE_ATLAS_V2_FILE_ID);
            assert!(v2_idx.atlases.contains_key(&Guid::parse(g_v1).unwrap()));
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_serialized_applies_validated_field_patches_to_prefab_and_preserves_control() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-content-build-onvalidate-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let out_dir = dir.join("Out");
        fs::create_dir_all(&out_dir).unwrap();
        fs::create_dir_all(dir.join("Assets/Prefabs")).unwrap();
        fs::create_dir_all(dir.join("Assets/Scripts")).unwrap();
        fs::create_dir_all(dir.join("ProjectSettings")).unwrap();

        let g_script_val = "bbbb1111222233334444555566667701";
        let g_script_ctrl = "bbbb1111222233334444555566667702";
        let g_prefab = "cccc1111222233334444555566667701";

        fs::write(dir.join("Assets/Scripts/ValComp.cs"), "").unwrap();
        fs::write(
            dir.join("Assets/Scripts/ValComp.cs.meta"),
            format!("fileFormatVersion: 2\nguid: {g_script_val}\nMonoImporter:\n  serializedVersion: 2\n"),
        )
        .unwrap();
        fs::write(dir.join("Assets/Scripts/CtrlComp.cs"), "").unwrap();
        fs::write(
            dir.join("Assets/Scripts/CtrlComp.cs.meta"),
            format!("fileFormatVersion: 2\nguid: {g_script_ctrl}\nMonoImporter:\n  serializedVersion: 2\n"),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Prefabs/FxVariant.prefab"),
            format!(
                concat!(
                    "%YAML 1.1\n",
                    "%TAG !u! tag:unity3d.com,2011:\n",
                    "--- !u!1 &1000\n",
                    "GameObject:\n",
                    "  m_ObjectHideFlags: 0\n",
                    "  m_Component:\n",
                    "  - component: {{fileID: 1001}}\n",
                    "  - component: {{fileID: 1002}}\n",
                    "  - component: {{fileID: 1003}}\n",
                    "  - component: {{fileID: 1004}}\n",
                    "  m_Layer: 0\n",
                    "  m_Name: FxVariant\n",
                    "  m_IsActive: 1\n",
                    "--- !u!4 &1001\n",
                    "Transform:\n",
                    "  m_ObjectHideFlags: 0\n",
                    "  m_GameObject: {{fileID: 1000}}\n",
                    "  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}\n",
                    "  m_LocalPosition: {{x: 0, y: 0, z: 0}}\n",
                    "  m_LocalScale: {{x: 1, y: 1, z: 1}}\n",
                    "  m_Children: []\n",
                    "  m_Father: {{fileID: 0}}\n",
                    "--- !u!198 &1002\n",
                    "ParticleSystem:\n",
                    "  m_ObjectHideFlags: 0\n",
                    "  m_GameObject: {{fileID: 1000}}\n",
                    "--- !u!114 &1003\n",
                    "MonoBehaviour:\n",
                    "  m_ObjectHideFlags: 0\n",
                    "  m_GameObject: {{fileID: 1000}}\n",
                    "  m_Enabled: 1\n",
                    "  m_Script: {{fileID: 11500000, guid: {g_script_val}, type: 3}}\n",
                    "  _particleSystems:\n",
                    "  - {{fileID: 0}}\n",
                    "  - {{fileID: 1002}}\n",
                    "  - {{fileID: 999999}}\n",
                    "  _keepMe: 42\n",
                    "--- !u!114 &1004\n",
                    "MonoBehaviour:\n",
                    "  m_ObjectHideFlags: 0\n",
                    "  m_GameObject: {{fileID: 1000}}\n",
                    "  m_Enabled: 1\n",
                    "  m_Script: {{fileID: 11500000, guid: {g_script_ctrl}, type: 3}}\n",
                    "  _rawValue: 77\n",
                ),
                g_script_val = g_script_val,
                g_script_ctrl = g_script_ctrl,
            ),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Prefabs/FxVariant.prefab.meta"),
            format!(
                "fileFormatVersion: 2\nguid: {g_prefab}\nPrefabImporter:\n  serializedVersion: 2\n"
            ),
        )
        .unwrap();

        let state = crate::state::test_runtime_state(&dir, false);
        let req = serde_json::json!({
            "fileName": "CAB-onvalidate-test",
            "internalName": "archive:/CAB-onvalidate-test/CAB-onvalidate-test",
            "outputFolder": out_dir.to_string_lossy(),
            "unityVersion": "6000.0.71f1",
            "targetPlatform": BUILD_TARGET_ANDROID,
            "serializeObjects": [
                { "guid": g_prefab, "localId": 1000, "serializationIndex": 1 },
                { "guid": g_prefab, "localId": 1001, "serializationIndex": 2 },
                { "guid": g_prefab, "localId": 1002, "serializationIndex": 3 },
                { "guid": g_prefab, "localId": 1003, "serializationIndex": 4 },
                { "guid": g_prefab, "localId": 1004, "serializationIndex": 5 }
            ],
            "scripts": {
                g_script_val: { "name": "ValComp", "className": "ValComp", "namespace": "", "assemblyName": "Assembly-CSharp.dll" },
                g_script_ctrl: { "name": "CtrlComp", "className": "CtrlComp", "namespace": "", "assemblyName": "Assembly-CSharp.dll" }
            },
            "validatedPatches": {
                g_prefab: [
                    { "fileId": 1003, "fieldsYaml": "_particleSystems:\n- {fileID: 1002}\n" }
                ]
            }
        });
        write_serialized(&state, &req.to_string()).unwrap();

        let bytes = fs::read(out_dir.join("CAB-onvalidate-test")).unwrap();
        let docs =
            unbound_assets::serialized::documents_with(&bytes, |ext| ext.path.clone()).unwrap();
        let val_doc = docs
            .iter()
            .find(|d| d.file_id == 4)
            .expect("validated MonoBehaviour");
        let ps_seq = val_doc
            .body
            .get("_particleSystems")
            .and_then(Value::as_seq)
            .expect("_particleSystems array");
        assert_eq!(
            ps_seq.len(),
            1,
            "OnValidate patch must replace stale 3-entry array with 1 valid ParticleSystem"
        );
        assert_eq!(
            ps_seq[0].get("fileID").and_then(Value::as_i64),
            Some(3),
            "Patched local ParticleSystem ref must remap to serialized index 3"
        );
        assert_eq!(
            val_doc.body.get("_keepMe").and_then(Value::as_i64),
            Some(42),
            "Untouched serialized fields must be preserved"
        );

        let ctrl_doc = docs
            .iter()
            .find(|d| d.file_id == 5)
            .expect("control MonoBehaviour");
        assert_eq!(
            ctrl_doc.body.get("_rawValue").and_then(Value::as_i64),
            Some(77),
            "Control MonoBehaviour without patches must remain intact"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_serialized_applies_scene_validated_field_patches_and_preserves_control() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-content-build-scene-onvalidate-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let out_dir = dir.join("Out");
        fs::create_dir_all(dir.join("Assets/Scenes")).unwrap();
        fs::create_dir_all(dir.join("Assets/Scripts")).unwrap();
        fs::create_dir_all(dir.join("ProjectSettings")).unwrap();
        fs::create_dir_all(&out_dir).unwrap();
        fs::write(
            dir.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();

        let g_scene = "dddddddddddddddddddddddddddd0001";
        let g_script_val = "dddddddddddddddddddddddddddd0002";
        let g_script_ctrl = "dddddddddddddddddddddddddddd0003";
        fs::write(
            dir.join("Assets/Scripts/ValComp.cs"),
            "public class ValComp : UnityEngine.MonoBehaviour {}\n",
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Scripts/ValComp.cs.meta"),
            format!(
                "fileFormatVersion: 2\nguid: {g_script_val}\nMonoImporter:\n  serializedVersion: 2\n"
            ),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Scripts/CtrlComp.cs"),
            "public class CtrlComp : UnityEngine.MonoBehaviour {}\n",
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Scripts/CtrlComp.cs.meta"),
            format!(
                "fileFormatVersion: 2\nguid: {g_script_ctrl}\nMonoImporter:\n  serializedVersion: 2\n"
            ),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Scenes/ValidatedScene.unity"),
            format!(
                concat!(
                    "%YAML 1.1\n",
                    "%TAG !u! tag:unity3d.com,2011:\n",
                    "--- !u!1 &1000\n",
                    "GameObject:\n",
                    "  m_ObjectHideFlags: 0\n",
                    "  m_Component:\n",
                    "  - component: {{fileID: 1001}}\n",
                    "  - component: {{fileID: 1002}}\n",
                    "  - component: {{fileID: 1003}}\n",
                    "  - component: {{fileID: 1004}}\n",
                    "  m_Layer: 0\n",
                    "  m_Name: SceneRoot\n",
                    "  m_IsActive: 1\n",
                    "--- !u!4 &1001\n",
                    "Transform:\n",
                    "  m_ObjectHideFlags: 0\n",
                    "  m_GameObject: {{fileID: 1000}}\n",
                    "  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}\n",
                    "  m_LocalPosition: {{x: 0, y: 0, z: 0}}\n",
                    "  m_LocalScale: {{x: 1, y: 1, z: 1}}\n",
                    "  m_Children: []\n",
                    "  m_Father: {{fileID: 0}}\n",
                    "--- !u!198 &1002\n",
                    "ParticleSystem:\n",
                    "  m_ObjectHideFlags: 0\n",
                    "  m_GameObject: {{fileID: 1000}}\n",
                    "--- !u!114 &1003\n",
                    "MonoBehaviour:\n",
                    "  m_ObjectHideFlags: 0\n",
                    "  m_GameObject: {{fileID: 1000}}\n",
                    "  m_Enabled: 1\n",
                    "  m_Script: {{fileID: 11500000, guid: {g_script_val}, type: 3}}\n",
                    "  _particleSystems:\n",
                    "  - {{fileID: 0}}\n",
                    "  - {{fileID: 1002}}\n",
                    "  - {{fileID: 999999}}\n",
                    "  _keepMe: 42\n",
                    "--- !u!114 &1004\n",
                    "MonoBehaviour:\n",
                    "  m_ObjectHideFlags: 0\n",
                    "  m_GameObject: {{fileID: 1000}}\n",
                    "  m_Enabled: 1\n",
                    "  m_Script: {{fileID: 11500000, guid: {g_script_ctrl}, type: 3}}\n",
                    "  _rawValue: 77\n",
                ),
                g_script_val = g_script_val,
                g_script_ctrl = g_script_ctrl,
            ),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Scenes/ValidatedScene.unity.meta"),
            format!("fileFormatVersion: 2\nguid: {g_scene}\nDefaultImporter:\n"),
        )
        .unwrap();

        let state = crate::state::test_runtime_state(&dir, false);
        let req = serde_json::json!({
            "fileName": "CAB-scene-onvalidate-test",
            "internalName": "archive:/CAB-scene-onvalidate-test/CAB-scene-onvalidate-test",
            "outputFolder": out_dir.to_string_lossy(),
            "unityVersion": "6000.0.71f1",
            "targetPlatform": BUILD_TARGET_ANDROID,
            "scenePath": "Assets/Scenes/ValidatedScene.unity",
            "serializeObjects": [],
            "scripts": {
                g_script_val: { "name": "ValComp", "className": "ValComp", "namespace": "", "assemblyName": "Assembly-CSharp.dll" },
                g_script_ctrl: { "name": "CtrlComp", "className": "CtrlComp", "namespace": "", "assemblyName": "Assembly-CSharp.dll" }
            },
            "sceneValidatedPatches": [
                { "fileId": 1003, "fieldsYaml": "_particleSystems:\n- {fileID: 1002}\n" }
            ]
        });
        write_serialized(&state, &req.to_string()).unwrap();

        let bytes = fs::read(out_dir.join("CAB-scene-onvalidate-test")).unwrap();
        let docs =
            unbound_assets::serialized::documents_with(&bytes, |ext| ext.path.clone()).unwrap();
        let val_doc = docs
            .iter()
            .find(|d| d.file_id == 1003)
            .expect("validated scene MonoBehaviour");
        let ps_seq = val_doc
            .body
            .get("_particleSystems")
            .and_then(Value::as_seq)
            .expect("_particleSystems array");
        assert_eq!(
            ps_seq.len(),
            1,
            "Scene OnValidate patch must replace stale 3-entry array with 1 valid ParticleSystem"
        );
        assert_eq!(
            ps_seq[0].get("fileID").and_then(Value::as_i64),
            Some(1002),
            "Patched scene ParticleSystem ref must preserve scene fileID 1002"
        );
        assert_eq!(
            val_doc.body.get("_keepMe").and_then(Value::as_i64),
            Some(42),
            "Untouched scene fields must be preserved"
        );

        let ctrl_doc = docs
            .iter()
            .find(|d| d.file_id == 1004)
            .expect("control scene MonoBehaviour");
        assert_eq!(
            ctrl_doc.body.get("_rawValue").and_then(Value::as_i64),
            Some(77),
            "Control scene MonoBehaviour without patches must remain intact"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn inspect_model_documents_excludes_unreferenced_hidden_preview_clips() {
        let model_guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let docs = vec![
            Document {
                class_id: 1,
                file_id: 100000,
                stripped: false,
                type_name: "GameObject".to_string(),
                body: Value::Map(Map::from(vec![("m_Name".into(), scalar("Rig"))])),
            },
            // Hidden Editor-only preview clip (not referenced by anything) -> MUST be excluded.
            Document {
                class_id: 74,
                file_id: 7400000,
                stripped: false,
                type_name: "AnimationClip".to_string(),
                body: Value::Map(Map::from(vec![
                    ("m_Name".into(), scalar("__preview__Idle")),
                    ("m_ObjectHideFlags".into(), scalar(9)),
                ])),
            },
            // Hidden preview clip explicitly referenced as additive pose -> kept as non-representation.
            Document {
                class_id: 74,
                file_id: 7400002,
                stripped: false,
                type_name: "AnimationClip".to_string(),
                body: Value::Map(Map::from(vec![
                    ("m_Name".into(), scalar("__preview__AdditiveBase")),
                    ("m_ObjectHideFlags".into(), scalar(9)),
                ])),
            },
            // Real clip whose name contains "preview" without `__preview__` prefix (control).
            Document {
                class_id: 74,
                file_id: 7400004,
                stripped: false,
                type_name: "AnimationClip".to_string(),
                body: Value::Map(Map::from(vec![
                    ("m_Name".into(), scalar("idlePreview")),
                    ("m_ObjectHideFlags".into(), scalar(8)),
                    (
                        "m_AnimationClipSettings".into(),
                        Value::Map(Map::from(vec![(
                            "m_AdditiveReferencePoseClip".into(),
                            Value::Map(Map::from(vec![("fileID".into(), scalar(7400002))])),
                        )])),
                    ),
                ])),
            },
            // Control: visible user clip starting with `__preview__` (hideFlags == 0) MUST stay.
            Document {
                class_id: 74,
                file_id: 7400006,
                stripped: false,
                type_name: "AnimationClip".to_string(),
                body: Value::Map(Map::from(vec![
                    ("m_Name".into(), scalar("__preview__UserClip")),
                    ("m_ObjectHideFlags".into(), scalar(0)),
                ])),
            },
        ];

        let mut objects = Vec::new();
        let mut references = Vec::new();
        inspect_model_documents(&docs, model_guid, &mut objects, &mut references);

        assert!(
            objects.iter().all(|o| o.local_id != 7400000),
            "unreferenced hidden __preview__* clip must be excluded from bundle inspection"
        );
        let additive_preview = objects
            .iter()
            .find(|o| o.local_id == 7400002)
            .expect("referenced additive preview clip must be preserved");
        assert!(!additive_preview.is_representation);

        let real_preview_named = objects
            .iter()
            .find(|o| o.local_id == 7400004)
            .expect("real clip `idlePreview` must be preserved (control)");
        assert!(real_preview_named.is_representation);

        let visible_preview = objects
            .iter()
            .find(|o| o.local_id == 7400006)
            .expect("visible clip with hideFlags=0 must be preserved (control)");
        assert!(visible_preview.is_representation);
    }

    #[test]
    fn normalize_yaml_doc_strips_editor_curves_and_compacts_unweighted_keyframes() {
        let make_kf = |t: &str, v: &str, weighted: i32| {
            Value::Map(Map::from(vec![
                ("serializedVersion".into(), scalar(3)),
                ("time".into(), scalar(t)),
                ("value".into(), scalar(v)),
                ("inSlope".into(), scalar(0)),
                ("outSlope".into(), scalar(0)),
                ("tangentMode".into(), scalar(136)),
                ("weightedMode".into(), scalar(weighted)),
                ("inWeight".into(), scalar(0.33333334f32)),
                ("outWeight".into(), scalar(0.5f32)),
            ]))
        };
        let make_curve_entry = |path: &str, frames: Vec<Value>| {
            Value::Map(Map::from(vec![
                ("path".into(), scalar(path)),
                ("attribute".into(), scalar("m_Alpha")),
                ("classID".into(), scalar(225)),
                (
                    "curve".into(),
                    Value::Map(Map::from(vec![
                        ("serializedVersion".into(), scalar(2)),
                        ("m_Curve".into(), Value::Seq(frames)),
                    ])),
                ),
            ]))
        };

        let mut clip_doc = Document {
            class_id: 74,
            file_id: 7400000,
            stripped: false,
            type_name: "AnimationClip".to_string(),
            body: Value::Map(Map::from(vec![
                ("m_Name".into(), scalar("UiFade")),
                (
                    "m_FloatCurves".into(),
                    Value::Seq(vec![
                        make_curve_entry("Panel", vec![make_kf("0", "0", 0), make_kf("1", "1", 0)]),
                        // Control: weightedMode=3 (Both) must preserve weights.
                        make_curve_entry("WeightedPanel", vec![make_kf("0", "0", 3)]),
                    ]),
                ),
                (
                    "m_EditorCurves".into(),
                    Value::Seq(vec![make_curve_entry("Panel", vec![make_kf("0", "0", 0)])]),
                ),
                (
                    "m_EulerEditorCurves".into(),
                    Value::Seq(vec![make_curve_entry("Panel", vec![make_kf("0", "0", 0)])]),
                ),
            ])),
        };

        let mut res_s = Vec::new();
        normalize_yaml_doc_for_bundle(&mut clip_doc, "CAB-anim.resS", &mut res_s);

        assert_eq!(
            clip_doc
                .body
                .get("m_EditorCurves")
                .and_then(Value::as_seq)
                .map(<[Value]>::len),
            Some(0),
            "m_EditorCurves must be stripped in player bundles"
        );
        assert_eq!(
            clip_doc
                .body
                .get("m_EulerEditorCurves")
                .and_then(Value::as_seq)
                .map(<[Value]>::len),
            Some(0),
            "m_EulerEditorCurves must be stripped in player bundles"
        );

        let float_curves = clip_doc
            .body
            .get("m_FloatCurves")
            .and_then(Value::as_seq)
            .unwrap();
        assert_eq!(float_curves.len(), 2);

        let unweighted_kf = &float_curves[0]
            .get("curve")
            .and_then(|c| c.get("m_Curve"))
            .and_then(Value::as_seq)
            .unwrap()[0];
        assert!(unweighted_kf.get("serializedVersion").is_none());
        assert!(unweighted_kf.get("tangentMode").is_none());
        assert!(unweighted_kf.get("weightedMode").is_none());
        assert!(unweighted_kf.get("inWeight").is_none());
        assert!(unweighted_kf.get("outWeight").is_none());
        assert_eq!(unweighted_kf.get("time").and_then(Value::as_str), Some("0"));

        let weighted_kf = &float_curves[1]
            .get("curve")
            .and_then(|c| c.get("m_Curve"))
            .and_then(Value::as_seq)
            .unwrap()[0];
        assert!(weighted_kf.get("serializedVersion").is_none());
        assert!(weighted_kf.get("tangentMode").is_none());
        assert_eq!(
            weighted_kf.get("weightedMode").and_then(Value::as_str),
            Some("3"),
            "weighted keyframes must preserve weightedMode (control)"
        );
        assert!(weighted_kf.get("inWeight").is_some());
        assert!(weighted_kf.get("outWeight").is_some());

        // Binary SerializedFile round-trip: mixed unweighted + weighted keyframes share a merged
        // TypeTree while keeping weightedMode=0 on unweighted keys and preserving weights on
        // weighted keys.
        let written =
            write_serialized_file("6000.0.71f1", BUILD_TARGET_ANDROID, &[clip_doc], &[]).unwrap();
        let decoded = unbound_bundle::serialized::documents(&written.bytes).unwrap();
        let rt_curves = decoded[0]
            .body
            .get("m_FloatCurves")
            .and_then(Value::as_seq)
            .unwrap();
        let rt_unweighted = &rt_curves[0]
            .get("curve")
            .and_then(|c| c.get("m_Curve"))
            .and_then(Value::as_seq)
            .unwrap()[0];
        assert_eq!(
            rt_unweighted.get("weightedMode").and_then(Value::as_i64),
            Some(0),
            "merged unweighted keyframe must decode with weightedMode=0"
        );
        let rt_weighted = &rt_curves[1]
            .get("curve")
            .and_then(|c| c.get("m_Curve"))
            .and_then(Value::as_seq)
            .unwrap()[0];
        assert_eq!(
            rt_weighted.get("weightedMode").and_then(Value::as_i64),
            Some(3),
            "merged weighted keyframe must preserve weightedMode=3"
        );
        let rt_out_weight: f32 = rt_weighted
            .get("outWeight")
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok())
            .unwrap();
        assert!((rt_out_weight - 0.5).abs() <= 1e-5);
    }
}
