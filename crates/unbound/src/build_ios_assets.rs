//! Host-side iOS asset, ASTC texture, mesh, material, and precompiled shader packing for
//! `unbound build ios`.
//!
//! Produces compact binary assets under `Data/unbound/assets/` and precompiled shaders under
//! `Data/unbound/shaders/` so `libunbound_ios.a` has zero ShaderLab/HLSL compiler or image
//! decoder bloat on device.
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use unbound_project::Project;
use walkdir::WalkDir;

use crate::build_ios::IosSdk;

/// Binary `.utex` format codes shared with `crates/unbound-ios/src/gfx.rs`.
pub const UTEX_MAGIC: &[u8; 4] = b"UTEX";
pub const UTEX_VERSION: u32 = 1;
pub const UTEX_FMT_RGBA8_SRGB: u32 = 0;
pub const UTEX_FMT_RGBA8_UNORM: u32 = 1;
pub const UTEX_FMT_ASTC_4X4_SRGB: u32 = 2;
pub const UTEX_FMT_ASTC_4X4_UNORM: u32 = 3;
pub const UTEX_FMT_ASTC_6X6_SRGB: u32 = 4;
pub const UTEX_FMT_ASTC_6X6_UNORM: u32 = 5;
pub const UTEX_FMT_ASTC_8X8_SRGB: u32 = 6;
pub const UTEX_FMT_ASTC_8X8_UNORM: u32 = 7;

/// Binary `.umesh` format constants shared with `crates/unbound-ios/src/gfx.rs`.
pub const UMESH_MAGIC: &[u8; 4] = b"UMSH";
pub const UMESH_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PackedIosAssetIndex {
    pub textures: BTreeMap<String, PackedIosTextureMeta>,
    pub meshes: BTreeMap<String, PackedIosMeshMeta>,
    pub mesh_by_guid: BTreeMap<String, String>,
    pub materials: BTreeMap<String, PackedIosMaterialMeta>,
    pub sprites: BTreeMap<String, PackedIosSpriteMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackedIosTextureMeta {
    pub name: String,
    pub pack_path: String,
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub srgb: bool,
    pub wrap_mode: u32,
    pub filter_mode: u32,
    pub raw_bytes: u64,
    pub packed_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackedIosMeshMeta {
    pub name: String,
    pub pack_path: String,
    pub vertex_count: u32,
    pub index_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackedIosMaterialMeta {
    pub name: String,
    pub shader_name: String,
    /// `"lit"`, `"unlit"`, or `"sprite"`.
    pub shader_kind: String,
    pub color: [f32; 4],
    pub emission: [f32; 3],
    pub metallic: f32,
    pub smoothness: f32,
    pub main_tex_guid: String,
    pub main_tex_st: [f32; 4],
    pub alpha_blend: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackedIosSpriteMeta {
    pub name: String,
    pub texture_guid: String,
    pub rect: [f32; 4],
    pub pivot: [f32; 2],
    pub pixels_per_unit: f32,
    #[serde(default)]
    pub border: [f32; 4],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackedIosShaderEntry {
    pub name: String,
    pub wgsl_path: String,
    pub msl_path: Option<String>,
    pub hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackedIosShaderPack {
    pub version: u32,
    pub sdk: String,
    pub metallib_path: Option<String>,
    pub shaders: Vec<PackedIosShaderEntry>,
}

#[derive(Debug, Clone, Default)]
pub struct IosAssetPackSummary {
    pub texture_count: usize,
    pub astc_texture_count: usize,
    pub mesh_count: usize,
    pub material_count: usize,
    pub sprite_count: usize,
    pub shader_count: usize,
    pub resource_count: usize,
    pub packed_doc_count: usize,
    pub has_metallib: bool,
    pub texture_raw_bytes: u64,
    pub texture_packed_bytes: u64,
    /// All 32-hex GUIDs referenced transitively by enabled build scenes, `Resources/`, and
    /// `ProjectSettings/` (used to preserve referenced scripts under NativeAOT trimming).
    pub reachable_guids: BTreeSet<String>,
}

/// One entry in `Data/unbound/resources.json`'s `Resources.Load*` lookup table.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackedIosResourceEntry {
    /// Path relative to the innermost `Resources/` directory, without file extension.
    pub resource_path: String,
    pub guid: String,
    pub asset_path: String,
    pub kind: String,
}

/// Metadata for any packed asset loadable offline by GUID on iOS (`AssetDatabaseRuntime`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackedIosAssetEntry {
    pub guid: String,
    pub path: String,
    pub kind: String,
    pub main_file_id: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub doc_path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub raw_path: String,
}

/// Packed scene entry in `Data/unbound/resources.json` for `SceneManager.LoadScene*` on iOS.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackedIosSceneEntry {
    pub name: String,
    pub path: String,
    pub guid: String,
    pub build_index: i32,
    pub doc_path: String,
}

/// Packed `PlayerSettings.m_PreloadedAssets` entry in `Data/unbound/resources.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackedIosPreloadedAsset {
    pub guid: String,
    pub file_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackedIosSortingLayer {
    pub name: String,
    pub id: i32,
    pub locked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackedIosProjectSettings {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sorting_layers: Vec<PackedIosSortingLayer>,
    pub fixed_delta_time: f32,
    pub maximum_delta_time: f32,
    pub time_scale: f32,
    pub color_space: i32,
    pub transparency_sort_mode: i32,
    pub transparency_sort_axis: [f32; 3],
}

impl Default for PackedIosProjectSettings {
    fn default() -> Self {
        Self {
            tags: Vec::new(),
            layers: Vec::new(),
            sorting_layers: Vec::new(),
            fixed_delta_time: 0.02,
            maximum_delta_time: 0.333_333_34,
            time_scale: 1.0,
            color_space: 0,
            transparency_sort_mode: 0,
            transparency_sort_axis: [0.0, 0.0, 1.0],
        }
    }
}

/// Offline `Resources.Load*` and GUID asset index written to `Data/unbound/resources.json`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PackedIosResourcesIndex {
    pub resources: Vec<PackedIosResourceEntry>,
    pub assets: BTreeMap<String, PackedIosAssetEntry>,
    pub scenes: Vec<PackedIosSceneEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preloaded_assets: Vec<PackedIosPreloadedAsset>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shader_names: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub shader_guids: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub shader_headers: BTreeMap<String, String>,
    #[serde(default)]
    pub project_settings: PackedIosProjectSettings,
}

struct ReachableAssetWalk {
    guid_to_path: BTreeMap<String, PathBuf>,
    path_to_unity_rel: BTreeMap<PathBuf, String>,
    reachable: Option<BTreeSet<PathBuf>>,
    reachable_guids: BTreeSet<String>,
}

fn extract_resources_subpath(unity_rel_path: &str) -> Option<String> {
    let norm = unity_rel_path.replace('\\', "/");
    let segs: Vec<&str> = norm.split('/').collect();
    let res_idx = segs
        .iter()
        .rposition(|s| s.eq_ignore_ascii_case("Resources"))?;
    if res_idx + 1 >= segs.len() {
        return None;
    }
    let tail = segs[res_idx + 1..].join("/");
    let p = Path::new(&tail);
    let stem = match p.extension() {
        Some(_) => p.with_extension(""),
        None => p.to_path_buf(),
    };
    let s = stem.to_string_lossy().replace('\\', "/");
    let trimmed = s.trim_matches('/').to_string();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn is_yaml_doc_asset_ext(ext: &str) -> bool {
    matches!(
        ext,
        "prefab"
            | "asset"
            | "mat"
            | "controller"
            | "overridecontroller"
            | "anim"
            | "playable"
            | "spriteatlas"
            | "spriteatlasv2"
            | "fontsettings"
            | "rendertexture"
            | "mixer"
            | "mask"
            | "cubemap"
            | "guiskin"
            | "flare"
            | "lighting"
            | "terrainlayer"
            | "physicmaterial"
            | "physicsmaterial2d"
    )
}

fn is_text_asset_ext(ext: &str) -> bool {
    const EXTS: &[&str] = &[
        "txt", "json", "bytes", "xml", "csv", "yaml", "yml", "html", "htm", "fnt", "md", "crt",
        "key", "pem", "cer", "der", "csr", "ini", "cfg", "conf", "plist", "tsv", "svg", "uss",
        "uxml", "cginc", "hlsl", "glsl", "lua",
    ];
    EXTS.iter().any(|e| ext.eq_ignore_ascii_case(e))
}

fn is_font_asset_ext(ext: &str) -> bool {
    matches!(ext, "ttf" | "otf")
}

fn is_audio_asset_ext(ext: &str) -> bool {
    matches!(ext, "wav" | "mp3" | "ogg" | "aif" | "aiff")
}

fn scan_guid_references(bytes: &[u8], out: &mut Vec<String>) {
    let needle = b"guid:";
    let mut i = 0;
    while i + needle.len() < bytes.len() {
        if &bytes[i..i + needle.len()] == needle {
            let mut j = i + needle.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let start = j;
            while j < bytes.len() && bytes[j].is_ascii_hexdigit() {
                j += 1;
            }
            if j - start == 32
                && let Ok(s) = std::str::from_utf8(&bytes[start..j])
            {
                out.push(s.to_ascii_lowercase());
            }
            i = j;
        } else {
            i += 1;
        }
    }
}

/// Computes the GUID index across `Assets/` and resolved packages, plus the set of asset files
/// reachable from enabled build scenes in `EditorBuildSettings.asset`, `Resources/` folders
/// (outside `Editor/`/`Tests/`), and `ProjectSettings/`.
fn collect_reachable_assets(project: &Project) -> ReachableAssetWalk {
    let mut guid_to_path: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut path_to_unity_rel: BTreeMap<PathBuf, String> = BTreeMap::new();
    let mut seeds: Vec<PathBuf> = project
        .settings
        .build_scenes
        .iter()
        .filter(|s| s.enabled)
        .map(|s| project.root.join(&s.path))
        .filter(|p| p.is_file())
        .collect();
    let has_enabled_scenes = !seeds.is_empty();

    let mut index_tree = |root: &Path, unity_prefix: &str, include_resources_as_seeds: bool| {
        if !root.is_dir() {
            return;
        }
        for entry in WalkDir::new(root)
            .into_iter()
            .filter_entry(|e| {
                if e.depth() == 0 {
                    return true;
                }
                let name = e.file_name().to_string_lossy();
                if e.file_type().is_dir()
                    && (name.starts_with('.')
                        || name.ends_with('~')
                        || name.eq_ignore_ascii_case("Editor")
                        || name.eq_ignore_ascii_case("Tests")
                        || name.eq_ignore_ascii_case("Test"))
                {
                    return false;
                }
                true
            })
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            let rel_tail = rel.to_string_lossy().replace('\\', "/");
            let unity_rel = format!("{unity_prefix}/{rel_tail}");
            if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("meta"))
            {
                if let Ok(text) = fs::read_to_string(path)
                    && let Some(guid) = extract_meta_guid(&text)
                {
                    let asset_path = path.with_extension("");
                    if asset_path.is_file() {
                        let asset_rel = unity_rel
                            .strip_suffix(".meta")
                            .unwrap_or(&unity_rel)
                            .to_string();
                        guid_to_path.insert(guid, asset_path.clone());
                        path_to_unity_rel.insert(asset_path, asset_rel);
                    }
                }
            } else {
                path_to_unity_rel
                    .entry(path.to_path_buf())
                    .or_insert_with(|| unity_rel.clone());
                if include_resources_as_seeds
                    && unity_rel
                        .split('/')
                        .any(|seg| seg.eq_ignore_ascii_case("Resources"))
                {
                    seeds.push(path.to_path_buf());
                }
            }
        }
    };

    index_tree(&project.root.join("Assets"), "Assets", true);
    let mut seen_pkg_roots: BTreeSet<PathBuf> = BTreeSet::new();
    for pkg in &project.packages {
        if seen_pkg_roots.insert(pkg.root.clone()) {
            let prefix = format!("Packages/{}", pkg.name);
            index_tree(&pkg.root, &prefix, true);
        }
    }

    let ps_dir = project.root.join("ProjectSettings");
    if ps_dir.is_dir() {
        for entry in fs::read_dir(&ps_dir).into_iter().flatten().flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("asset"))
            {
                seeds.push(p);
            }
        }
    }

    let mut visited: BTreeSet<PathBuf> = BTreeSet::new();
    let mut reachable_guids: BTreeSet<String> = BTreeSet::new();
    let mut queue: Vec<PathBuf> = seeds;
    for (guid, _) in &project.settings.preloaded_assets {
        let g = guid.to_string().to_ascii_lowercase();
        reachable_guids.insert(g.clone());
        if let Some(target) = guid_to_path.get(&g) {
            queue.push(target.clone());
        }
    }
    let mut found_guids: Vec<String> = Vec::new();
    while let Some(path) = queue.pop() {
        if !visited.insert(path.clone()) {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if ext != "unity" && !is_yaml_doc_asset_ext(&ext) {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        found_guids.clear();
        scan_guid_references(&bytes, &mut found_guids);
        for guid in &found_guids {
            reachable_guids.insert(guid.clone());
            if let Some(target) = guid_to_path.get(guid)
                && !visited.contains(target)
            {
                queue.push(target.clone());
            }
        }
    }

    // Only enforce reachability filter if enabled scenes exist and at least one packable asset
    // is reachable; otherwise fall back to packing all Assets/ files for synthetic test projects.
    let reachable = if !has_enabled_scenes {
        None
    } else {
        let has_packable = visited.iter().any(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .is_some_and(|ext| {
                    unbound_assets::texture::EXTENSIONS.contains(&ext.as_str())
                        || ext == "obj"
                        || ext == "fbx"
                        || ext == "mat"
                        || ext == "prefab"
                        || ext == "asset"
                })
        });
        has_packable.then_some(visited)
    };

    ReachableAssetWalk {
        guid_to_path,
        path_to_unity_rel,
        reachable,
        reachable_guids,
    }
}

fn extract_meta_guid(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("guid:") {
            let g = rest.trim();
            if g.len() == 32 && g.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Some(g.to_ascii_lowercase());
            }
        }
    }
    None
}

/// Descriptor for a reachable project asset whose `.meta` selects a `ScriptedImporter`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptedIosAssetRequest {
    pub guid: String,
    pub path: String,
    pub file: String,
    pub importer_guid: String,
    pub importer_file_id: i64,
}

/// Callback invoked by `pack_ios_assets_and_shaders` to evaluate `ScriptedImporter` assets in the
/// Editor managed runtime and return `guid -> (main_file_id, unity_yaml)`.
pub type ScriptedImporterFn<'a> =
    &'a mut dyn FnMut(&[ScriptedIosAssetRequest]) -> Result<BTreeMap<String, (i64, String)>>;

/// Scans the Unity project (`Assets/` and resolved `Packages/`) and packs textures
/// (ASTC-compressed for iOS Metal), meshes (`.obj`/`.fbx`), materials (`.mat`), sprites,
/// reachable `Resources/**` prefabs/ScriptableObjects/TextAssets/Fonts/AudioClips, binary scene
/// `.udoc` descriptors, and precompiled WGSL/MSL shaders into `Data/unbound/`.
pub fn pack_ios_assets_and_shaders(
    project: &Project,
    unbound_data_dir: &Path,
    sdk: IosSdk,
) -> Result<IosAssetPackSummary> {
    pack_ios_assets_and_shaders_with_scripted(project, unbound_data_dir, sdk, None)
}

pub fn pack_ios_assets_and_shaders_with_scripted(
    project: &Project,
    unbound_data_dir: &Path,
    sdk: IosSdk,
    scripted_importer: Option<ScriptedImporterFn<'_>>,
) -> Result<IosAssetPackSummary> {
    let assets_out = unbound_data_dir.join("assets");
    let tex_out = assets_out.join("textures");
    let mesh_out = assets_out.join("meshes");
    let docs_out = unbound_data_dir.join("docs");
    let raw_out = unbound_data_dir.join("raw");
    let fonts_out = unbound_data_dir.join("fonts");
    let audio_out = unbound_data_dir.join("audio");
    let scenes_out = unbound_data_dir.join("scenes");
    let shaders_out = unbound_data_dir.join("shaders");
    fs::create_dir_all(&tex_out)?;
    fs::create_dir_all(&mesh_out)?;
    fs::create_dir_all(&docs_out)?;
    fs::create_dir_all(&raw_out)?;
    fs::create_dir_all(&fonts_out)?;
    fs::create_dir_all(&audio_out)?;
    fs::create_dir_all(&scenes_out)?;
    fs::create_dir_all(&shaders_out)?;

    let mut index = PackedIosAssetIndex::default();
    let mut res_index = PackedIosResourcesIndex::default();
    let mut summary = IosAssetPackSummary::default();
    let walk = collect_reachable_assets(project);
    summary.reachable_guids = walk.reachable_guids;

    let guid_map = walk.guid_to_path;
    let doc_loader = unbound_scene::DocumentLoader::new(|g: unbound_yaml::Guid| {
        guid_map.get(&g.to_string()).cloned()
    });

    // Collect candidate files in deterministic order: all reachable files (across Assets/ and
    // Packages/) or all non-Editor files under Assets/ when no build scenes are configured.
    let mut files: Vec<PathBuf> = if let Some(ref allow) = walk.reachable {
        allow
            .iter()
            .filter(|p| p.is_file() && !p.starts_with(project.root.join("ProjectSettings")))
            .cloned()
            .collect()
    } else {
        let assets_root = project.root.join("Assets");
        if assets_root.is_dir() {
            WalkDir::new(&assets_root)
                .into_iter()
                .filter_map(|e| e.ok())
                .filter(|e| e.file_type().is_file())
                .map(|e| e.into_path())
                .collect()
        } else {
            Vec::new()
        }
    };
    files.sort();
    files.dedup();

    struct PendingScriptedEntry {
        req: ScriptedIosAssetRequest,
        resource_path: Option<String>,
        ext: String,
        src_path: PathBuf,
    }
    let mut pending_scripted: Vec<PendingScriptedEntry> = Vec::new();

    for path in &files {
        let rel_str = walk
            .path_to_unity_rel
            .get(path)
            .cloned()
            .or_else(|| {
                path.strip_prefix(&project.root)
                    .ok()
                    .map(|r| r.to_string_lossy().replace('\\', "/"))
            })
            .unwrap_or_default();
        if rel_str.is_empty()
            || rel_str
                .split('/')
                .any(|seg| seg.eq_ignore_ascii_case("Editor") || seg.eq_ignore_ascii_case("Tests"))
        {
            continue;
        }
        let Some(ext) = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
        else {
            continue;
        };
        if ext == "meta" || ext == "cs" || ext == "unity" || ext == "dll" {
            continue;
        }

        let (guid, meta_val) = read_asset_guid_and_meta(path, &rel_str);
        let main_file_id = meta_val
            .get("mainObjectFileID")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let resource_path = extract_resources_subpath(&rel_str);
        let mut packed_kind: Option<&'static str> = None;
        let mut doc_rel = String::new();
        let mut raw_rel = String::new();

        // Check if this asset uses a custom `ScriptedImporter` in its `.meta` (for example custom
        // certificate/key or data importers producing ScriptableObjects).
        if !unbound_assets::texture::EXTENSIONS.contains(&ext.as_str())
            && ext != "obj"
            && ext != "fbx"
            && ext != "mat"
            && ext != "prefab"
            && !is_yaml_doc_asset_ext(&ext)
            && !is_font_asset_ext(&ext)
            && !is_audio_asset_ext(&ext)
            && let Some(si) = meta_val.get("ScriptedImporter")
            && let Some(script_ref) = si.get("script").and_then(|v| v.as_ref())
            && !script_ref.guid.is_zero()
        {
            pending_scripted.push(PendingScriptedEntry {
                req: ScriptedIosAssetRequest {
                    guid,
                    path: rel_str,
                    file: path.to_string_lossy().into_owned(),
                    importer_guid: script_ref.guid.to_string().to_ascii_lowercase(),
                    importer_file_id: script_ref.file_id,
                },
                resource_path,
                ext,
                src_path: path.clone(),
            });
            continue;
        }

        if unbound_assets::texture::EXTENSIONS.contains(&ext.as_str()) {
            if let Err(err) =
                pack_single_texture(path, &guid, &meta_val, &tex_out, &mut index, &mut summary)
            {
                tracing::warn!("skipping iOS texture {}: {err:#}", rel_str);
            } else {
                packed_kind = Some("texture");
            }
        } else if ext == "obj" || ext == "fbx" {
            if let Err(err) = pack_single_model(
                path,
                &guid,
                &meta_val,
                &project.version,
                &mesh_out,
                &mut index,
                &mut summary,
            ) {
                tracing::warn!("skipping iOS model {}: {err:#}", rel_str);
            } else {
                packed_kind = Some("model");
            }
        } else if ext == "mat" {
            if let Ok(mat) = parse_unity_material(path) {
                index.materials.insert(guid.clone(), mat);
                summary.material_count += 1;
            }
            if let Ok(docs) = load_or_parse_yaml_docs(&doc_loader, path)
                && !docs.is_empty()
            {
                let bin = unbound_scene::encode_documents(&docs);
                let out_file = docs_out.join(format!("{guid}.udoc"));
                fs::write(&out_file, bin)?;
                doc_rel = format!("docs/{guid}.udoc");
                summary.packed_doc_count += 1;
                packed_kind = Some("yaml");
            }
        } else if ext == "prefab" {
            if let Ok(docs) = load_or_parse_yaml_docs(&doc_loader, path)
                && !docs.is_empty()
            {
                let bin = unbound_scene::encode_documents(&docs);
                let out_file = docs_out.join(format!("{guid}.udoc"));
                fs::write(&out_file, bin)?;
                doc_rel = format!("docs/{guid}.udoc");
                summary.packed_doc_count += 1;
                packed_kind = Some("prefab");
            }
        } else if is_yaml_doc_asset_ext(&ext) {
            if let Ok(docs) = load_or_parse_yaml_docs(&doc_loader, path)
                && !docs.is_empty()
            {
                let bin = unbound_scene::encode_documents(&docs);
                let out_file = docs_out.join(format!("{guid}.udoc"));
                fs::write(&out_file, bin)?;
                doc_rel = format!("docs/{guid}.udoc");
                summary.packed_doc_count += 1;
                packed_kind = Some("yaml");
            }
        } else if is_text_asset_ext(&ext) {
            if let Ok(bytes) = fs::read(path) {
                let out_file = raw_out.join(format!("{guid}.bin"));
                fs::write(&out_file, bytes)?;
                raw_rel = format!("raw/{guid}.bin");
                packed_kind = Some("text");
            }
        } else if is_font_asset_ext(&ext) {
            if let Ok(bytes) = fs::read(path) {
                let out_file = fonts_out.join(format!("{guid}.{ext}"));
                fs::write(&out_file, bytes)?;
                raw_rel = format!("fonts/{guid}.{ext}");
                packed_kind = Some("font");
            }
        } else if is_audio_asset_ext(&ext) {
            if let Ok(meta) = fs::metadata(path) {
                if (resource_path.is_some() || meta.len() <= 512 * 1024)
                    && let Ok(bytes) = fs::read(path)
                {
                    let out_file = audio_out.join(format!("{guid}.{ext}"));
                    fs::write(&out_file, bytes)?;
                    raw_rel = format!("audio/{guid}.{ext}");
                }
                packed_kind = Some("audio");
            }
        }

        if let Some(kind) = packed_kind {
            res_index.assets.insert(
                guid.clone(),
                PackedIosAssetEntry {
                    guid: guid.clone(),
                    path: rel_str.clone(),
                    kind: kind.to_string(),
                    main_file_id,
                    doc_path: doc_rel,
                    raw_path: raw_rel,
                },
            );
            if let Some(res_path) = resource_path {
                res_index.resources.push(PackedIosResourceEntry {
                    resource_path: res_path,
                    guid,
                    asset_path: rel_str,
                    kind: kind.to_string(),
                });
                summary.resource_count += 1;
            }
        }
    }

    if !pending_scripted.is_empty() {
        let imported_map = if let Some(import_fn) = scripted_importer {
            let reqs: Vec<ScriptedIosAssetRequest> =
                pending_scripted.iter().map(|p| p.req.clone()).collect();
            import_fn(&reqs).unwrap_or_default()
        } else {
            BTreeMap::new()
        };
        let mut extra_guids: Vec<String> = Vec::new();
        for item in pending_scripted {
            let guid = item.req.guid;
            let rel_str = item.req.path;
            let mut packed_kind: Option<&'static str> = None;
            let mut doc_rel = String::new();
            let mut raw_rel = String::new();
            let mut main_file_id = 0i64;

            if let Some((fid, yaml)) = imported_map.get(&guid)
                && let Ok(docs) = unbound_yaml::parse_documents(yaml)
                && !docs.is_empty()
            {
                extra_guids.clear();
                scan_guid_references(yaml.as_bytes(), &mut extra_guids);
                for eg in &extra_guids {
                    summary.reachable_guids.insert(eg.clone());
                }
                let bin = unbound_scene::encode_documents(&docs);
                fs::write(docs_out.join(format!("{guid}.udoc")), bin)?;
                doc_rel = format!("docs/{guid}.udoc");
                main_file_id = *fid;
                summary.packed_doc_count += 1;
                packed_kind = Some("yaml");
            } else if is_text_asset_ext(&item.ext)
                && let Ok(bytes) = fs::read(&item.src_path)
            {
                fs::write(raw_out.join(format!("{guid}.bin")), bytes)?;
                raw_rel = format!("raw/{guid}.bin");
                packed_kind = Some("text");
            }

            if let Some(kind) = packed_kind {
                res_index.assets.insert(
                    guid.clone(),
                    PackedIosAssetEntry {
                        guid: guid.clone(),
                        path: rel_str.clone(),
                        kind: kind.to_string(),
                        main_file_id,
                        doc_path: doc_rel,
                        raw_path: raw_rel,
                    },
                );
                if let Some(res_path) = item.resource_path {
                    res_index.resources.push(PackedIosResourceEntry {
                        resource_path: res_path,
                        guid,
                        asset_path: rel_str,
                        kind: kind.to_string(),
                    });
                    summary.resource_count += 1;
                }
            }
        }
    }

    // Pack enabled build scenes into compact `YBinary` `.udoc` files so `Unbound.IosHost` and
    // `SceneManager.LoadScene*` instantiate scenes with full prefab/UI/serialized-field fidelity.
    for (idx, scene) in project
        .settings
        .build_scenes
        .iter()
        .filter(|s| s.enabled)
        .enumerate()
    {
        let src = project.root.join(&scene.path);
        if !src.is_file() {
            continue;
        }
        if let Ok(docs) = load_or_parse_yaml_docs(&doc_loader, &src)
            && !docs.is_empty()
        {
            let bin = unbound_scene::encode_documents(&docs);
            let rel_doc = format!("scenes/{idx}.udoc");
            fs::write(unbound_data_dir.join(&rel_doc), bin)?;
            let name = src
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Scene")
                .to_string();
            let (guid, _) = read_asset_guid_and_meta(&src, &scene.path);
            res_index.scenes.push(PackedIosSceneEntry {
                name,
                path: scene.path.replace('\\', "/"),
                guid,
                build_index: idx as i32,
                doc_path: rel_doc,
            });
            summary.packed_doc_count += 1;
        }
    }

    for (guid, file_id) in &project.settings.preloaded_assets {
        let g = guid.to_string().to_ascii_lowercase();
        if !g.is_empty() && *file_id != 0 {
            res_index.preloaded_assets.push(PackedIosPreloadedAsset {
                guid: g,
                file_id: *file_id,
            });
        }
    }

    res_index.resources.sort_by(|a, b| {
        a.resource_path
            .cmp(&b.resource_path)
            .then(a.asset_path.cmp(&b.asset_path))
    });

    // Write asset index JSON and offline Resources/AssetDatabase index JSON.
    fs::write(
        assets_out.join("index.json"),
        serde_json::to_string_pretty(&index)?,
    )?;
    // Record declared `Shader "<name>"` names, `.shader.meta` GUIDs, and stripped ShaderLab pass
    // headers from project and package `.shader` files so `Shader.Find`, serialized material
    // `m_Shader` GUID refs, and `ShaderLab.ParsePassState` resolve offline on iOS.
    let mut shader_names: BTreeSet<String> = BTreeSet::new();
    let mut shader_guids: BTreeMap<String, String> = BTreeMap::new();
    let mut shader_headers: BTreeMap<String, String> = BTreeMap::new();
    let mut shader_roots: Vec<PathBuf> = vec![project.root.join("Assets")];
    for pkg in &project.packages {
        if pkg.root.is_dir() {
            shader_roots.push(pkg.root.clone());
        }
    }
    for root in shader_roots {
        if !root.is_dir() {
            continue;
        }
        for entry in WalkDir::new(&root)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
        {
            if !entry
                .path()
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("shader"))
            {
                continue;
            }
            if let Ok(text) = fs::read_to_string(entry.path()) {
                for line in text.lines().take(32) {
                    let trimmed = line.trim().trim_start_matches('\u{feff}');
                    if let Some(rest) = trimmed.strip_prefix("Shader")
                        && rest.starts_with(|c: char| c.is_whitespace() || c == '"')
                        && let Some(start) = rest.find('"')
                        && let Some(end) = rest[start + 1..].find('"')
                    {
                        let name = rest[start + 1..start + 1 + end].trim();
                        if !name.is_empty() {
                            shader_names.insert(name.to_string());
                            shader_headers
                                .entry(name.to_string())
                                .or_insert_with(|| compact_shaderlab_header(&text));
                            let meta_path =
                                PathBuf::from(format!("{}.meta", entry.path().display()));
                            if let Ok(meta_text) = fs::read_to_string(&meta_path)
                                && let Some(guid) = extract_meta_guid(&meta_text)
                            {
                                shader_guids.insert(guid, name.to_string());
                            }
                        }
                        break;
                    }
                }
            }
        }
    }
    res_index.shader_names = shader_names.into_iter().collect();
    res_index.shader_guids = shader_guids;
    res_index.shader_headers = shader_headers;
    res_index.project_settings = stage_ios_project_settings(project, unbound_data_dir)?;

    fs::write(
        unbound_data_dir.join("resources.json"),
        serde_json::to_string_pretty(&res_index)?,
    )?;

    // Pack precompiled WGSL/MSL shaders on the host.
    let shader_pack = pack_ios_shaders(&shaders_out, sdk)?;
    summary.shader_count = shader_pack.shaders.len();
    summary.has_metallib = shader_pack.metallib_path.is_some();

    Ok(summary)
}

/// Strips CG/HLSL/GLSL program bodies from a `.shader` file while preserving ShaderLab
/// SubShader/Pass commands and `#pragma surface` / `UnpackToVec2` hints for offline
/// `ShaderLab.ParsePassState` + `ShaderLab.Queue` parsing on iOS.
fn compact_shaderlab_header(source: &str) -> String {
    let has_packed_uv = source.contains("UnpackToVec2");
    let has_surface = source.to_ascii_lowercase().contains("#pragma surface");
    let mut out = String::with_capacity(512);
    let mut in_program = false;
    for line in source.lines() {
        let trimmed = line.trim();
        let upper = trimmed.to_ascii_uppercase();
        if !in_program {
            if upper.starts_with("CGPROGRAM")
                || upper.starts_with("HLSLPROGRAM")
                || upper.starts_with("GLSLPROGRAM")
                || upper.starts_with("CGINCLUDE")
                || upper.starts_with("HLSLINCLUDE")
                || upper.starts_with("GLSLINCLUDE")
            {
                in_program = true;
                continue;
            }
            if !trimmed.is_empty() && !trimmed.starts_with("//") {
                out.push_str(trimmed);
                out.push('\n');
            }
        } else if upper.starts_with("ENDCG")
            || upper.starts_with("ENDHLSL")
            || upper.starts_with("ENDGLSL")
        {
            in_program = false;
        }
    }
    if has_packed_uv {
        out.push_str("// UnpackToVec2\n");
    }
    if has_surface {
        out.push_str("// #pragma surface\n");
    }
    out
}

/// Stages essential `ProjectSettings/*.asset` YAML files into `Data/unbound/ProjectSettings/`
/// and extracts runtime settings (tags, layers, sorting layers, time, color space, transparency
/// sort mode/axis) for `Unbound.IosHost`.
fn stage_ios_project_settings(
    project: &Project,
    unbound_data_dir: &Path,
) -> Result<PackedIosProjectSettings> {
    const FILES: &[&str] = &[
        "TagManager.asset",
        "Physics2DSettings.asset",
        "DynamicsManager.asset",
        "AudioManager.asset",
        "TimeManager.asset",
        "GraphicsSettings.asset",
        "QualitySettings.asset",
        "InputManager.asset",
        "ProjectSettings.asset",
    ];
    let src_dir = project.root.join("ProjectSettings");
    let dst_dir = unbound_data_dir.join("ProjectSettings");
    if src_dir.is_dir() {
        fs::create_dir_all(&dst_dir)?;
        for name in FILES {
            let src = src_dir.join(name);
            if src.is_file() {
                let _ = fs::copy(&src, dst_dir.join(name));
            }
        }
    }

    let mut out = PackedIosProjectSettings {
        tags: project.settings.tags.clone(),
        layers: project.settings.layers.clone(),
        ..Default::default()
    };

    if let Ok(docs) = unbound_yaml::reads::read_documents(&src_dir.join("TagManager.asset"))
        && let Some(body) = docs.first().map(|d| &d.body)
        && let Some(seq) = body
            .get("m_SortingLayers")
            .and_then(unbound_yaml::Value::as_seq)
    {
        for item in seq {
            let name = item
                .get("name")
                .and_then(unbound_yaml::Value::as_str)
                .unwrap_or("")
                .to_string();
            let id = item
                .get("uniqueID")
                .and_then(unbound_yaml::Value::as_i64)
                .unwrap_or(0) as i32;
            let locked = item
                .get("locked")
                .and_then(unbound_yaml::Value::as_i64)
                .unwrap_or(0)
                != 0;
            out.sorting_layers
                .push(PackedIosSortingLayer { name, id, locked });
        }
    }
    if let Ok(docs) = unbound_yaml::reads::read_documents(&src_dir.join("TimeManager.asset"))
        && let Some(body) = docs.first().map(|d| &d.body)
    {
        if let Some(v) = body
            .get("Fixed Timestep")
            .and_then(unbound_yaml::Value::as_f64)
            && v > 0.0
        {
            out.fixed_delta_time = v as f32;
        }
        if let Some(v) = body
            .get("Maximum Allowed Timestep")
            .and_then(unbound_yaml::Value::as_f64)
            && v > 0.0
        {
            out.maximum_delta_time = v as f32;
        }
        if let Some(v) = body
            .get("m_TimeScale")
            .and_then(unbound_yaml::Value::as_f64)
            && v >= 0.0
        {
            out.time_scale = v as f32;
        }
    }
    if let Ok(docs) = unbound_yaml::reads::read_documents(&src_dir.join("ProjectSettings.asset"))
        && let Some(body) = docs.first().map(|d| &d.body)
        && let Some(cs) = body
            .get("m_ActiveColorSpace")
            .and_then(unbound_yaml::Value::as_i64)
    {
        out.color_space = cs as i32;
    }
    if let Ok(docs) = unbound_yaml::reads::read_documents(&src_dir.join("GraphicsSettings.asset"))
        && let Some(body) = docs.first().map(|d| &d.body)
    {
        if let Some(mode) = body
            .get("m_TransparencySortMode")
            .and_then(unbound_yaml::Value::as_i64)
        {
            out.transparency_sort_mode = mode as i32;
        }
        if let Some(axis) = body.get("m_TransparencySortAxis") {
            let x = axis
                .get("x")
                .and_then(unbound_yaml::Value::as_f64)
                .unwrap_or(0.0) as f32;
            let y = axis
                .get("y")
                .and_then(unbound_yaml::Value::as_f64)
                .unwrap_or(0.0) as f32;
            let z = axis
                .get("z")
                .and_then(unbound_yaml::Value::as_f64)
                .unwrap_or(1.0) as f32;
            out.transparency_sort_axis = [x, y, z];
        }
    }
    Ok(out)
}

fn load_or_parse_yaml_docs<F>(
    loader: &unbound_scene::DocumentLoader<F>,
    path: &Path,
) -> Result<Vec<unbound_yaml::Document>>
where
    F: Fn(unbound_yaml::Guid) -> Option<PathBuf> + Send + Sync,
{
    if let Ok(docs) = loader.load(path)
        && !docs.is_empty()
    {
        return Ok(docs);
    }
    let text = fs::read_to_string(path)?;
    Ok(unbound_yaml::parse_documents(&text)?)
}

fn read_asset_guid_and_meta(path: &Path, rel_str: &str) -> (String, unbound_yaml::Value) {
    let meta_path = PathBuf::from(format!("{}.meta", path.display()));
    if let Ok(text) = fs::read_to_string(&meta_path)
        && let Ok(val) = unbound_yaml::parse_value(&text)
        && let Some(guid) = val
            .get("guid")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return (guid.to_ascii_lowercase(), val);
    }
    let hash = blake3::hash(rel_str.as_bytes());
    let mut fallback_guid = String::with_capacity(32);
    for b in &hash.as_bytes()[..16] {
        fallback_guid.push_str(&format!("{b:02x}"));
    }
    (fallback_guid, unbound_yaml::Value::Null)
}

fn pack_single_texture(
    path: &Path,
    guid: &str,
    meta_val: &unbound_yaml::Value,
    tex_out: &Path,
    index: &mut PackedIosAssetIndex,
    summary: &mut IosAssetPackSummary,
) -> Result<()> {
    let bytes = fs::read(path)?;
    let settings = unbound_assets::texture::TextureSettings::read(meta_val, "iPhone");
    let imported = unbound_assets::texture::import_texture(path, &bytes, meta_val, settings)?;
    let Some(top_mip) = imported.mips.first() else {
        return Ok(());
    };
    let width = imported.width.max(1);
    let height = imported.height.max(1);
    let srgb = imported.srgb;

    let wrap_mode = match imported.settings.wrap_u {
        unbound_assets::texture::WrapMode::Clamp => 1u32,
        _ => 0u32,
    };
    let filter_mode = match imported.settings.filter {
        unbound_assets::texture::FilterMode::Point => 0u32,
        unbound_assets::texture::FilterMode::Bilinear => 1u32,
        unbound_assets::texture::FilterMode::Trilinear => 2u32,
    };

    // Compress 2D RGBA8 textures >= 8x8 to ASTC for iOS Metal unless marked uncompressed.
    let use_astc = imported.format == unbound_assets::texture::TextureFormat::Rgba8
        && !imported.settings.uncompressed
        && width >= 8
        && height >= 8;
    let astc_block_side = if width >= 512 || height >= 512 {
        6u32
    } else {
        4u32
    };

    let dilate_mips = imported.format == unbound_assets::texture::TextureFormat::Rgba8
        && imported.settings.alpha_is_transparency
        && imported.settings.format_alpha != Some(false);

    let (utex_fmt, fmt_label, mip_payloads): (u32, &'static str, Vec<(u32, u32, Vec<u8>)>) =
        if use_astc {
            let quality = imported.settings.compression_quality.clamp(0, 100);
            let mut mips = Vec::with_capacity(imported.mips.len().max(1));
            for (mip_idx, mip) in imported.mips.iter().enumerate() {
                let mw = mip.width.max(1);
                let mh = mip.height.max(1);
                let dilated;
                let rgba_slice = if dilate_mips && mip_idx > 0 {
                    dilated = {
                        let mut buf = mip.data.clone();
                        unbound_assets::texture::dilate_rgba8(
                            &mut buf,
                            mw as usize,
                            mh as usize,
                            false,
                        );
                        buf
                    };
                    &dilated
                } else {
                    &mip.data
                };
                let blocks = unbound_assets::texture::compress_astc_rgba(
                    rgba_slice,
                    mw,
                    mh,
                    astc_block_side,
                    quality,
                )
                .context("ASTC compression failed")?;
                mips.push((mw, mh, blocks));
            }
            let (code, label) = match (astc_block_side, srgb) {
                (4, true) => (UTEX_FMT_ASTC_4X4_SRGB, "ASTC_4x4_sRGB"),
                (4, false) => (UTEX_FMT_ASTC_4X4_UNORM, "ASTC_4x4"),
                (6, true) => (UTEX_FMT_ASTC_6X6_SRGB, "ASTC_6x6_sRGB"),
                (6, false) => (UTEX_FMT_ASTC_6X6_UNORM, "ASTC_6x6"),
                (_, true) => (UTEX_FMT_ASTC_8X8_SRGB, "ASTC_8x8_sRGB"),
                (_, false) => (UTEX_FMT_ASTC_8X8_UNORM, "ASTC_8x8"),
            };
            summary.astc_texture_count += 1;
            (code, label, mips)
        } else {
            let mut mips = Vec::with_capacity(imported.mips.len().max(1));
            for (mip_idx, mip) in imported.mips.iter().enumerate() {
                let mw = mip.width.max(1);
                let mh = mip.height.max(1);
                let mut rgba = if imported.format == unbound_assets::texture::TextureFormat::Rgba8 {
                    mip.data.clone()
                } else {
                    // Tonemap Rgba32F to RGBA8 for lightweight mobile rendering.
                    let mut out = Vec::with_capacity((mw * mh * 4) as usize);
                    for chunk in mip.data.chunks_exact(4) {
                        let f = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                        out.push((f.clamp(0.0, 1.0) * 255.0).round() as u8);
                    }
                    out
                };
                if dilate_mips && mip_idx > 0 {
                    unbound_assets::texture::dilate_rgba8(
                        &mut rgba,
                        mw as usize,
                        mh as usize,
                        false,
                    );
                }
                mips.push((mw, mh, rgba));
            }
            let (code, label) = if srgb {
                (UTEX_FMT_RGBA8_SRGB, "RGBA8_sRGB")
            } else {
                (UTEX_FMT_RGBA8_UNORM, "RGBA8")
            };
            (code, label, mips)
        };

    let utex_bytes = encode_utex(
        width,
        height,
        utex_fmt,
        wrap_mode,
        filter_mode,
        &mip_payloads,
    );
    let file_name = format!("{guid}.utex");
    fs::write(tex_out.join(&file_name), &utex_bytes)?;

    let raw_bytes = (top_mip.data.len() as u64).max((width as u64) * (height as u64) * 4);
    let packed_bytes = utex_bytes.len() as u64;
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(guid)
        .to_string();

    index.textures.insert(
        guid.to_string(),
        PackedIosTextureMeta {
            name: name.clone(),
            pack_path: format!("assets/textures/{file_name}"),
            width,
            height,
            format: fmt_label.to_string(),
            srgb,
            wrap_mode,
            filter_mode,
            raw_bytes,
            packed_bytes,
        },
    );

    // Register default single-sprite entry (fileID 21300000) and any sub-sprites from `.meta`.
    if imported.settings.texture_type == unbound_assets::texture::TextureType::Sprite
        || !imported.sprites.is_empty()
    {
        let scale_x = width as f32 / imported.original_width.max(1) as f32;
        let scale_y = height as f32 / imported.original_height.max(1) as f32;
        let scale_border = |b: [f32; 4]| -> [f32; 4] {
            [
                b[0] * scale_x,
                b[1] * scale_y,
                b[2] * scale_x,
                b[3] * scale_y,
            ]
        };
        if imported.sprites.is_empty() {
            let ppu = imported.settings.sprite.pixels_per_unit.max(1.0);
            let pivot = single_sprite_alignment_pivot(
                imported.settings.sprite.alignment,
                imported.settings.sprite.pivot,
            );
            index.sprites.insert(
                format!("{guid}:21300000"),
                PackedIosSpriteMeta {
                    name,
                    texture_guid: guid.to_string(),
                    rect: [0.0, 0.0, width as f32, height as f32],
                    pivot,
                    pixels_per_unit: ppu,
                    border: scale_border(imported.settings.sprite.border),
                },
            );
            summary.sprite_count += 1;
        } else {
            for sp in &imported.sprites {
                let key = format!("{guid}:{}", sp.file_id);
                let tr = if sp.texture_rect.width > 0.0 && sp.texture_rect.height > 0.0 {
                    sp.texture_rect
                } else {
                    unbound_assets::sprite::Rect {
                        x: sp.rect.x * scale_x,
                        y: sp.rect.y * scale_y,
                        width: sp.rect.width * scale_x,
                        height: sp.rect.height * scale_y,
                    }
                };
                let rx = tr.x.clamp(0.0, width as f32);
                let ry = tr.y.clamp(0.0, height as f32);
                let rw = tr.width.clamp(0.0, (width as f32 - rx).max(0.0));
                let rh = tr.height.clamp(0.0, (height as f32 - ry).max(0.0));
                index.sprites.insert(
                    key,
                    PackedIosSpriteMeta {
                        name: sp.name.clone(),
                        texture_guid: guid.to_string(),
                        rect: [rx, ry, rw, rh],
                        pivot: sp.pivot,
                        pixels_per_unit: imported.settings.sprite.pixels_per_unit.max(1.0),
                        border: scale_border(sp.border),
                    },
                );
                summary.sprite_count += 1;
            }
        }
    }

    summary.texture_count += 1;
    summary.texture_raw_bytes += raw_bytes;
    summary.texture_packed_bytes += packed_bytes;
    Ok(())
}

fn single_sprite_alignment_pivot(alignment: i32, custom: [f32; 2]) -> [f32; 2] {
    match alignment {
        1 => [0.0, 1.0],
        2 => [0.5, 1.0],
        3 => [1.0, 1.0],
        4 => [0.0, 0.5],
        5 => [1.0, 0.5],
        6 => [0.0, 0.0],
        7 => [0.5, 0.0],
        8 => [1.0, 0.0],
        9 => custom,
        _ => [0.5, 0.5],
    }
}

/// Encodes mip payloads into the compact binary `.utex` container.
pub fn encode_utex(
    width: u32,
    height: u32,
    format: u32,
    wrap_mode: u32,
    filter_mode: u32,
    mips: &[(u32, u32, Vec<u8>)],
) -> Vec<u8> {
    let payload_total: usize = mips.iter().map(|(_, _, b)| 12 + b.len()).sum();
    let mut out = Vec::with_capacity(32 + payload_total);
    out.extend_from_slice(UTEX_MAGIC);
    out.extend_from_slice(&UTEX_VERSION.to_le_bytes());
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&format.to_le_bytes());
    out.extend_from_slice(&wrap_mode.to_le_bytes());
    out.extend_from_slice(&filter_mode.to_le_bytes());
    out.extend_from_slice(&(mips.len() as u32).to_le_bytes());
    for (mw, mh, data) in mips {
        out.extend_from_slice(&mw.to_le_bytes());
        out.extend_from_slice(&mh.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
    }
    out
}

fn pack_single_model(
    path: &Path,
    guid: &str,
    meta_val: &unbound_yaml::Value,
    unity_version: &unbound_compat::UnityVersion,
    mesh_out: &Path,
    index: &mut PackedIosAssetIndex,
    summary: &mut IosAssetPackSummary,
) -> Result<()> {
    let bytes = fs::read(path)?;
    let mtl = unbound_compat::MtlRules::of(unity_version);
    let imported = unbound_assets::model::import_model(path, &bytes, meta_val, mtl)?;
    for (mesh_idx, mesh) in imported.meshes.iter().enumerate() {
        let mut indices = Vec::new();
        for sub in &mesh.submeshes {
            indices.extend_from_slice(sub);
        }
        if mesh.positions.is_empty() || indices.is_empty() {
            continue;
        }
        let uv0 = mesh.uvs.first();
        let mut verts = Vec::with_capacity(mesh.positions.len());
        for i in 0..mesh.positions.len() {
            let pos = mesh.positions[i];
            let norm = mesh.normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0]);
            let uv = uv0.and_then(|u| u.get(i).copied()).unwrap_or([0.0, 0.0]);
            let col = mesh.colors.get(i).copied().unwrap_or([1.0, 1.0, 1.0, 1.0]);
            verts.push((pos, norm, uv, col));
        }

        let umesh = encode_umesh(&verts, &indices);
        let file_id = mesh.file_id.id;
        let key = format!("{guid}:{file_id}");
        let file_name = format!("{guid}_{mesh_idx}.umesh");
        fs::write(mesh_out.join(&file_name), &umesh)?;

        index.meshes.insert(
            key.clone(),
            PackedIosMeshMeta {
                name: mesh.name.clone(),
                pack_path: format!("assets/meshes/{file_name}"),
                vertex_count: verts.len() as u32,
                index_count: indices.len() as u32,
            },
        );
        index.mesh_by_guid.entry(guid.to_string()).or_insert(key);
        summary.mesh_count += 1;
    }
    Ok(())
}

/// Encodes interleaved vertices (`pos3, normal3, uv2, color4` = 48 bytes/vertex) and `u32` indices
/// into the compact binary `.umesh` container.
pub fn encode_umesh(
    verts: &[([f32; 3], [f32; 3], [f32; 2], [f32; 4])],
    indices: &[u32],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + verts.len() * 48 + indices.len() * 4);
    out.extend_from_slice(UMESH_MAGIC);
    out.extend_from_slice(&UMESH_VERSION.to_le_bytes());
    out.extend_from_slice(&(verts.len() as u32).to_le_bytes());
    out.extend_from_slice(&(indices.len() as u32).to_le_bytes());
    for (p, n, uv, c) in verts {
        for v in p {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in n {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in uv {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in c {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    for idx in indices {
        out.extend_from_slice(&idx.to_le_bytes());
    }
    out
}

/// Parses a Unity `.mat` YAML file (ClassID 21) into a compact mobile material descriptor.
pub fn parse_unity_material(path: &Path) -> Result<PackedIosMaterialMeta> {
    let text = fs::read_to_string(path)?;
    let docs = unbound_yaml::parse_documents(&text)?;
    let fallback_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Material")
        .to_string();

    for doc in &docs {
        if doc.class_id != 21 {
            continue;
        }
        let name = doc
            .body
            .get("m_Name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&fallback_name)
            .to_string();

        let shader_file_id = doc
            .body
            .get("m_Shader")
            .and_then(|v| v.as_ref())
            .map(|r| r.file_id)
            .unwrap_or(46);
        let keywords = doc
            .body
            .get("m_ShaderKeywords")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let render_queue = doc
            .body
            .get("m_CustomRenderQueue")
            .and_then(|v| v.as_i64())
            .unwrap_or(-1);

        let mut color = [1.0f32, 1.0, 1.0, 1.0];
        let mut emission = [0.0f32, 0.0, 0.0];
        let mut metallic = 0.0f32;
        let mut smoothness = 0.5f32;
        let mut main_tex_guid = String::new();
        let mut main_tex_st = [1.0f32, 1.0, 0.0, 0.0];
        let mut alpha_blend = render_queue >= 3000
            || keywords.contains("_ALPHABLEND_ON")
            || keywords.contains("_SURFACE_TYPE_TRANSPARENT");

        if let Some(props) = doc.body.get("m_SavedProperties") {
            if let Some(colors) = props.get("m_Colors").and_then(|v| v.as_seq()) {
                for entry in colors {
                    if let Some(map) = entry.as_map() {
                        for (k, v) in map.iter() {
                            if k == "_Color" || k == "_BaseColor" {
                                color = read_mat_color(v, color);
                            } else if k == "_EmissionColor" {
                                let e = read_mat_color(v, [0.0; 4]);
                                emission = [e[0], e[1], e[2]];
                            }
                        }
                    }
                }
            }
            if let Some(floats) = props.get("m_Floats").and_then(|v| v.as_seq()) {
                for entry in floats {
                    if let Some(map) = entry.as_map() {
                        for (k, v) in map.iter() {
                            if let Some(fv) = v.as_f64() {
                                match k {
                                    "_Metallic" => metallic = fv as f32,
                                    "_Glossiness" | "_Smoothness" => smoothness = fv as f32,
                                    "_Mode" if fv >= 2.0 => alpha_blend = true,
                                    "_Surface" if fv >= 1.0 => alpha_blend = true,
                                    _ => {}
                                }
                            }
                        }
                    }
                }
            }
            if let Some(texs) = props.get("m_TexEnvs").and_then(|v| v.as_seq()) {
                for entry in texs {
                    if let Some(map) = entry.as_map() {
                        for (k, v) in map.iter() {
                            if k == "_MainTex" || k == "_BaseMap" {
                                if let Some(r) = v.get("m_Texture").and_then(|t| t.as_ref())
                                    && !r.guid.is_zero()
                                {
                                    main_tex_guid = r.guid.to_string().to_ascii_lowercase();
                                }
                                if let Some(scale) = v.get("m_Scale") {
                                    main_tex_st[0] =
                                        scale.get("x").and_then(|c| c.as_f64()).unwrap_or(1.0)
                                            as f32;
                                    main_tex_st[1] =
                                        scale.get("y").and_then(|c| c.as_f64()).unwrap_or(1.0)
                                            as f32;
                                }
                                if let Some(offset) = v.get("m_Offset") {
                                    main_tex_st[2] =
                                        offset.get("x").and_then(|c| c.as_f64()).unwrap_or(0.0)
                                            as f32;
                                    main_tex_st[3] =
                                        offset.get("y").and_then(|c| c.as_f64()).unwrap_or(0.0)
                                            as f32;
                                }
                            }
                        }
                    }
                }
            }
        }

        let (shader_name, shader_kind) = match shader_file_id {
            10753 | 10770 => ("Sprites/Default".to_string(), "sprite".to_string()),
            10750..=10752 => ("Unlit/Texture".to_string(), "unlit".to_string()),
            _ => {
                if name.to_ascii_lowercase().contains("unlit") {
                    ("Unlit/Texture".to_string(), "unlit".to_string())
                } else if name.to_ascii_lowercase().contains("sprite") {
                    ("Sprites/Default".to_string(), "sprite".to_string())
                } else {
                    ("Standard".to_string(), "lit".to_string())
                }
            }
        };

        return Ok(PackedIosMaterialMeta {
            name,
            shader_name,
            shader_kind,
            color,
            emission,
            metallic,
            smoothness,
            main_tex_guid,
            main_tex_st,
            alpha_blend,
        });
    }

    Ok(PackedIosMaterialMeta {
        name: fallback_name,
        shader_name: "Standard".to_string(),
        shader_kind: "lit".to_string(),
        color: [1.0, 1.0, 1.0, 1.0],
        emission: [0.0, 0.0, 0.0],
        metallic: 0.0,
        smoothness: 0.5,
        main_tex_guid: String::new(),
        main_tex_st: [1.0, 1.0, 0.0, 0.0],
        alpha_blend: false,
    })
}

fn read_mat_color(v: &unbound_yaml::Value, fallback: [f32; 4]) -> [f32; 4] {
    [
        v.get("r")
            .and_then(|c| c.as_f64())
            .unwrap_or(fallback[0] as f64) as f32,
        v.get("g")
            .and_then(|c| c.as_f64())
            .unwrap_or(fallback[1] as f64) as f32,
        v.get("b")
            .and_then(|c| c.as_f64())
            .unwrap_or(fallback[2] as f64) as f32,
        v.get("a")
            .and_then(|c| c.as_f64())
            .unwrap_or(fallback[3] as f64) as f32,
    ]
}

// =============================================================================
// Host-Side Precompiled WGSL / MSL Shader Pack
// =============================================================================

/// Core mobile 3D lit + unlit + 2D sprite/Spine/TMP/UI/VFX WGSL shader packed on host and loaded
/// directly by `crates/unbound-ios/src/renderer.rs`.
pub const IOS_MOBILE_UBER_WGSL: &str = r#"
struct LightData {
    pos_type: vec4<f32>,
    dir_range: vec4<f32>,
    color_intensity: vec4<f32>,
};
struct FrameUniforms {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    ambient_color: vec4<f32>,
    screen_params: vec4<f32>,
    lights: array<LightData, 8>,
};
struct DrawUniforms {
    model: mat4x4<f32>,
    base_color: vec4<f32>,
    outline_or_emission: vec4<f32>,
    uv_st: vec4<f32>,
    params: vec4<f32>,
    clip_rect: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u_frame: FrameUniforms;
@group(1) @binding(0) var<uniform> u_draw: DrawUniforms;
@group(2) @binding(0) var t_albedo: texture_2d<f32>;
@group(2) @binding(1) var s_albedo: sampler;
struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
};
struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
};

fn unpack_vec2_4096(val: f32) -> vec2<f32> {
    let step = 4096.0;
    let prec = 4095.0;
    let q = floor(val / step);
    let x = (val - q * step) / prec;
    let q2 = floor(q / step);
    let y = (q - q2 * step) / prec;
    return vec2<f32>(x, y);
}

@vertex
fn vs_main(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    let world4 = u_draw.model * vec4<f32>(in.position, 1.0);
    out.clip_pos = u_frame.view_proj * world4;
    out.world_pos = world4.xyz;
    let mode = i32(u_draw.params.x + 0.5);
    if (mode == 5) {
        out.uv = unpack_vec2_4096(in.uv.x) * u_draw.uv_st.xy + u_draw.uv_st.zw;
        let extra = unpack_vec2_4096(in.uv.y);
        out.world_normal = vec3<f32>(extra.x, extra.y, 1.0);
    } else {
        let n3 = mat3x3<f32>(u_draw.model[0].xyz, u_draw.model[1].xyz, u_draw.model[2].xyz) * in.normal;
        let nlen = length(n3);
        out.world_normal = select(vec3<f32>(0.0, 1.0, 0.0), n3 / nlen, nlen > 1e-5);
        out.uv = in.uv * u_draw.uv_st.xy + u_draw.uv_st.zw;
    }
    out.color = in.color;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let px = in.clip_pos.x;
    let py = u_frame.screen_params.y - in.clip_pos.y;
    if (px < u_draw.clip_rect.x || px > u_draw.clip_rect.z || py < u_draw.clip_rect.y || py > u_draw.clip_rect.w) {
        discard;
    }

    let texel = textureSample(t_albedo, s_albedo, in.uv);
    let tint = u_draw.base_color * in.color;
    let mode = i32(u_draw.params.x + 0.5);

    if (mode == 2) {
        let dist = texel.a;
        let edge = clamp(0.5 - u_draw.params.y * 0.5, 0.05, 0.95);
        let fw = max(fwidth(dist), 0.002);
        let soft = max(fw, u_draw.params.w * 0.5);
        let outline_w = max(u_draw.params.z, 0.0) * 0.5;
        let face_alpha = smoothstep(edge - soft, edge + soft, dist);
        if (outline_w > 0.001) {
            let out_edge = edge - outline_w;
            let total_alpha = smoothstep(out_edge - soft, out_edge + soft, dist);
            let rgb = mix(u_draw.outline_or_emission.rgb, tint.rgb, face_alpha);
            let a = total_alpha * tint.a;
            if (a < 0.003) { discard; }
            return vec4<f32>(rgb, a);
        }
        let a = face_alpha * tint.a;
        if (a < 0.003) { discard; }
        return vec4<f32>(tint.rgb, a);
    }

    if (mode == 3) {
        let a = texel.a * tint.a;
        if (a < 0.003) { discard; }
        return vec4<f32>(tint.rgb, a);
    }

    if (mode == 4) {
        var out_col: vec4<f32>;
        if (u_draw.params.y > 0.5) {
            let c = texel * tint;
            out_col = vec4<f32>(c.rgb * c.a, c.a);
        } else {
            let c = texel * tint;
            out_col = vec4<f32>(c.rgb * u_draw.base_color.a, c.a);
        }
        let energy = max(out_col.a, max(out_col.r, max(out_col.g, out_col.b)));
        if (energy < 0.002) { discard; }
        return out_col;
    }

    if (mode == 5) {
        var out_col = texel * tint;
        if (out_col.a < 0.002) { discard; }
        let width = max(u_draw.params.z, 0.001);
        let brightness = u_draw.params.w;
        if (brightness > 0.001) {
            let loc = u_draw.params.y;
            let normalized_pos = in.world_normal.x;
            let band = 1.0 - saturate(abs(normalized_pos - loc) / width);
            let shine = smoothstep(0.0, 1.0, band) * brightness * 0.35;
            out_col = vec4<f32>(out_col.rgb + vec3<f32>(shine), out_col.a);
        }
        return out_col;
    }

    let albedo = texel * tint;
    if (u_draw.params.z > 0.0 && albedo.a < u_draw.params.z) { discard; }

    if (mode == 1) {
        if (u_draw.params.w < 0.5 && albedo.a < 0.002) { discard; }
        return vec4<f32>(albedo.rgb + u_draw.outline_or_emission.rgb, albedo.a);
    }

    let N = normalize(in.world_normal);
    let V = normalize(u_frame.camera_pos.xyz - in.world_pos);
    let metallic = clamp(u_draw.outline_or_emission.w, 0.0, 1.0);
    let smoothness = clamp(u_draw.params.y, 0.05, 0.99);
    let spec_power = mix(8.0, 128.0, smoothness * smoothness);
    let spec_color = mix(vec3<f32>(0.04, 0.04, 0.04), albedo.rgb, metallic);
    let diff_albedo = albedo.rgb * (1.0 - metallic * 0.85);
    let hemi = N.y * 0.5 + 0.5;
    var lit = diff_albedo * mix(u_frame.ambient_color.rgb * 0.45, u_frame.ambient_color.rgb * 1.15, hemi);
    let light_count = min(u32(u_frame.screen_params.z + 0.5), 8u);
    for (var i: u32 = 0u; i < light_count; i = i + 1u) {
        let light = u_frame.lights[i];
        var L: vec3<f32>;
        var atten: f32 = 1.0;
        if (light.pos_type.w < 0.5) {
            L = normalize(light.pos_type.xyz);
        } else {
            let to_light = light.pos_type.xyz - in.world_pos;
            let dist = length(to_light);
            L = to_light / max(dist, 1e-4);
            let ratio = clamp(dist / max(light.dir_range.w, 0.01), 0.0, 1.0);
            let sf = 1.0 - ratio * ratio;
            atten = (sf * sf) / (1.0 + dist * dist * 0.08);
            if (light.pos_type.w > 1.5) {
                let spot_cos = dot(-L, normalize(light.dir_range.xyz));
                let outer = light.color_intensity.w;
                let inner = min(outer + 0.12, 1.0);
                atten = atten * clamp((spot_cos - outer) / max(inner - outer, 1e-3), 0.0, 1.0);
            }
        }
        let ndl = max(dot(N, L), 0.0);
        if (ndl > 0.0) {
            let H = normalize(L + V);
            let spec = pow(max(dot(N, H), 0.0), spec_power) * mix(0.25, 1.2, smoothness);
            lit = lit + (diff_albedo * ndl + spec_color * spec) * light.color_intensity.rgb * atten;
        }
    }
    return vec4<f32>(lit + u_draw.outline_or_emission.rgb, albedo.a);
}
"#;

/// Matching host-precompiled Metal Shading Language (MSL) shader compiled into `shaders.metallib`
/// during `unbound build ios` to validate Metal syntax against the selected iOS SDK.
const IOS_MOBILE_UBER_MSL: &str = r#"#include <metal_stdlib>
using namespace metal;

struct LightData {
    float4 pos_type;
    float4 dir_range;
    float4 color_intensity;
};

struct FrameUniforms {
    float4x4 view_proj;
    float4 camera_pos;
    float4 ambient_color;
    float4 screen_params;
    LightData lights[8];
};

struct DrawUniforms {
    float4x4 model;
    float4 base_color;
    float4 emission_metallic;
    float4 uv_st;
    float4 params;
};

struct VertexIn {
    float3 position [[attribute(0)]];
    float3 normal [[attribute(1)]];
    float2 uv [[attribute(2)]];
    float4 color [[attribute(3)]];
};

struct VertexOut {
    float4 clip_pos [[position]];
    float3 world_pos;
    float3 world_normal;
    float2 uv;
    float4 color;
};

vertex VertexOut vs_main(
    VertexIn in [[stage_in]],
    constant FrameUniforms& u_frame [[buffer(0)]],
    constant DrawUniforms& u_draw [[buffer(1)]])
{
    VertexOut out;
    float4 world4 = u_draw.model * float4(in.position, 1.0);
    if (u_draw.params.y > 2.5) {
        float nx = (world4.x / max(u_frame.screen_params.x, 1.0)) * 2.0 - world4.w;
        float ny = (world4.y / max(u_frame.screen_params.y, 1.0)) * 2.0 - world4.w;
        out.clip_pos = float4(nx, ny, 0.0, world4.w);
    } else {
        out.clip_pos = u_frame.view_proj * world4;
    }
    out.world_pos = world4.xyz;
    float3x3 nmat = float3x3(u_draw.model[0].xyz, u_draw.model[1].xyz, u_draw.model[2].xyz);
    float3 n3 = nmat * in.normal;
    float nlen = length(n3);
    out.world_normal = (nlen > 1e-5) ? (n3 / nlen) : float3(0.0, 1.0, 0.0);
    out.uv = in.uv * u_draw.uv_st.xy + u_draw.uv_st.zw;
    out.color = in.color;
    return out;
}

fragment float4 fs_main(
    VertexOut in [[stage_in]],
    constant FrameUniforms& u_frame [[buffer(0)]],
    constant DrawUniforms& u_draw [[buffer(1)]],
    texture2d<float> t_albedo [[texture(0)]],
    sampler s_albedo [[sampler(0)]])
{
    float4 texel = t_albedo.sample(s_albedo, in.uv);
    if (u_draw.params.w > 0.5) {
        float sd = texel.a;
        float threshold = clamp(u_draw.params.x, 0.05, 0.95);
        float width = max(fwidth(sd), 0.025) + max(u_draw.params.z, 0.0);
        float mask = smoothstep(threshold - width, threshold + width, sd);
        float4 sdf_color = u_draw.base_color * in.color;
        float final_a = sdf_color.a * mask;
        if (final_a < 0.004) {
            discard_fragment();
        }
        return float4(sdf_color.rgb + u_draw.emission_metallic.rgb, final_a);
    }
    float4 albedo = texel * u_draw.base_color * in.color;
    if (u_draw.params.z > 0.0 && albedo.a < u_draw.params.z) {
        discard_fragment();
    }
    if (u_draw.params.y > 0.5) {
        return float4(albedo.rgb + u_draw.emission_metallic.rgb, albedo.a);
    }
    float3 N = normalize(in.world_normal);
    float3 V = normalize(u_frame.camera_pos.xyz - in.world_pos);
    float metallic = clamp(u_draw.emission_metallic.w, 0.0, 1.0);
    float smoothness = clamp(u_draw.params.x, 0.05, 0.99);
    float spec_power = mix(8.0, 128.0, smoothness * smoothness);
    float3 spec_color = mix(float3(0.04), albedo.rgb, metallic);
    float3 diff_albedo = albedo.rgb * (1.0 - metallic * 0.85);
    float hemi = N.y * 0.5 + 0.5;
    float3 lit = diff_albedo * mix(u_frame.ambient_color.rgb * 0.45, u_frame.ambient_color.rgb * 1.15, hemi);
    uint light_count = min((uint)(u_frame.screen_params.z + 0.5), 8u);
    for (uint i = 0; i < light_count; ++i) {
        LightData light = u_frame.lights[i];
        float3 L;
        float atten = 1.0;
        if (light.pos_type.w < 0.5) {
            L = normalize(light.pos_type.xyz);
        } else {
            float3 to_light = light.pos_type.xyz - in.world_pos;
            float dist = length(to_light);
            L = to_light / max(dist, 1e-4);
            float ratio = clamp(dist / max(light.dir_range.w, 0.01), 0.0, 1.0);
            float sf = 1.0 - ratio * ratio;
            atten = (sf * sf) / (1.0 + dist * dist * 0.08);
        }
        float ndl = max(dot(N, L), 0.0);
        if (ndl > 0.0) {
            float3 H = normalize(L + V);
            float spec = pow(max(dot(N, H), 0.0), spec_power) * mix(0.25, 1.2, smoothness);
            lit += (diff_albedo * ndl + spec_color * spec) * light.color_intensity.rgb * atten;
        }
    }
    return float4(lit + u_draw.emission_metallic.rgb, albedo.a);
}
"#;

/// Writes the precompiled WGSL/MSL shader pack and compiles `shaders.metallib` on the macOS host
/// using `xcrun -sdk <sdk> metal` + `metallib`.
pub fn pack_ios_shaders(shaders_out: &Path, sdk: IosSdk) -> Result<PackedIosShaderPack> {
    fs::create_dir_all(shaders_out)?;
    let wgsl_file = shaders_out.join("mobile_uber.wgsl");
    fs::write(&wgsl_file, IOS_MOBILE_UBER_WGSL)?;

    let msl_file = shaders_out.join("mobile_uber.metal");
    fs::write(&msl_file, IOS_MOBILE_UBER_MSL)?;

    let air_file = shaders_out.join("mobile_uber.air");
    let metallib_file = shaders_out.join("shaders.metallib");
    let mut metallib_path = None;

    // Precompile MSL -> Metal IR -> `.metallib` on the host using Apple's Metal toolchain.
    let metal_ok = Command::new("xcrun")
        .args([
            "-sdk",
            sdk.xcode_sdk_name(),
            "metal",
            "-c",
            msl_file.to_str().unwrap_or(""),
            "-o",
            air_file.to_str().unwrap_or(""),
        ])
        .output()
        .is_ok_and(|o| o.status.success());

    if metal_ok {
        let lib_ok = Command::new("xcrun")
            .args([
                "-sdk",
                sdk.xcode_sdk_name(),
                "metallib",
                air_file.to_str().unwrap_or(""),
                "-o",
                metallib_file.to_str().unwrap_or(""),
            ])
            .output()
            .is_ok_and(|o| o.status.success());
        let _ = fs::remove_file(&air_file);
        if lib_ok && metallib_file.is_file() {
            metallib_path = Some("shaders/shaders.metallib".to_string());
        }
    }

    let hash = blake3::hash(IOS_MOBILE_UBER_WGSL.as_bytes())
        .to_hex()
        .to_string();
    let pack = PackedIosShaderPack {
        version: 1,
        sdk: sdk.xcode_sdk_name().to_string(),
        metallib_path,
        shaders: vec![PackedIosShaderEntry {
            name: "mobile_uber".to_string(),
            wgsl_path: "shaders/mobile_uber.wgsl".to_string(),
            msl_path: Some("shaders/mobile_uber.metal".to_string()),
            hash,
        }],
    };
    fs::write(
        shaders_out.join("shader_pack.json"),
        serde_json::to_string_pretty(&pack)?,
    )?;
    Ok(pack)
}

/// Checks if every pod in `edm` is a local `:path` pod (allowing offline `pod install`).
pub fn all_pods_are_local(pods: &BTreeMap<String, crate::build_ios::IosPodSpec>) -> bool {
    !pods.is_empty() && pods.values().all(|p| p.path.is_some())
}

/// Locates the `pod` (CocoaPods) executable on PATH or standard macOS/Ruby gem locations.
pub fn find_pod_executable() -> Option<PathBuf> {
    // Prefer modern Homebrew/system CocoaPods installs over legacy `~/.gem/ruby/2.6.0/bin/pod`
    // shims that may appear earlier on PATH on macOS.
    for fixed in [
        "/opt/homebrew/bin/pod",
        "/usr/local/bin/pod",
        "/opt/homebrew/opt/cocoapods/bin/pod",
    ] {
        let p = PathBuf::from(fixed);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let cand = dir.join("pod");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let gem_ruby = PathBuf::from(home).join(".gem/ruby");
        if let Ok(entries) = fs::read_dir(&gem_ruby) {
            let mut versions: BTreeSet<PathBuf> = BTreeSet::new();
            for entry in entries.filter_map(|e| e.ok()) {
                let cand = entry.path().join("bin/pod");
                if cand.is_file() {
                    versions.insert(cand);
                }
            }
            if let Some(newest) = versions.into_iter().next_back() {
                return Some(newest);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_asset_extensions_include_certificates_and_keys() {
        for ext in [
            "txt", "json", "xml", "bytes", "crt", "CRT", "key", "pem", "cer", "csv",
        ] {
            assert!(
                is_text_asset_ext(ext),
                "expected .{ext} to be treated as a TextAsset extension"
            );
        }
        for ext in ["png", "cs", "shader", "fbx", "mat", "prefab"] {
            assert!(
                !is_text_asset_ext(ext),
                "expected .{ext} NOT to be treated as a TextAsset extension"
            );
        }
    }

    #[test]
    fn packed_ios_resources_and_sprite_border_roundtrip() {
        let mut idx = PackedIosResourcesIndex::default();
        idx.preloaded_assets.push(PackedIosPreloadedAsset {
            guid: "0123456789abcdef0123456789abcdef".to_string(),
            file_id: 11400000,
        });
        idx.shader_names.push("UI/Additive".to_string());
        idx.shader_guids.insert(
            "fedcba9876543210fedcba9876543210".to_string(),
            "UI/Additive".to_string(),
        );
        let json = serde_json::to_string(&idx).unwrap();
        let decoded: PackedIosResourcesIndex = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.preloaded_assets.len(), 1);
        assert_eq!(decoded.preloaded_assets[0].file_id, 11400000);
        assert_eq!(decoded.shader_names, vec!["UI/Additive"]);
        assert_eq!(
            decoded
                .shader_guids
                .get("fedcba9876543210fedcba9876543210")
                .map(String::as_str),
            Some("UI/Additive")
        );

        let sp = PackedIosSpriteMeta {
            name: "Button9Slice".to_string(),
            texture_guid: "0123456789abcdef0123456789abcdef".to_string(),
            rect: [0.0, 0.0, 128.0, 64.0],
            pivot: [64.0, 32.0],
            pixels_per_unit: 100.0,
            border: [12.0, 10.0, 12.0, 10.0],
        };
        let sp_json = serde_json::to_string(&sp).unwrap();
        let sp_dec: PackedIosSpriteMeta = serde_json::from_str(&sp_json).unwrap();
        assert_eq!(sp_dec.border, [12.0, 10.0, 12.0, 10.0]);
    }
}
