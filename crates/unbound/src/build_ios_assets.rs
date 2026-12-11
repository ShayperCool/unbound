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
pub const UMESH_VERSION: u32 = 2;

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
    #[serde(default)]
    pub is_cubemap: bool,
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
    #[serde(default = "default_one_u32")]
    pub submesh_count: u32,
    #[serde(default)]
    pub has_bones: bool,
    #[serde(default)]
    pub bounds_min: [f32; 3],
    #[serde(default)]
    pub bounds_max: [f32; 3],
}

fn default_one_u32() -> u32 {
    1
}

fn default_one_f32() -> f32 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackedIosMaterialMeta {
    pub name: String,
    pub shader_name: String,
    /// `"lit"`, `"unlit"`, or `"sprite"`.
    pub shader_kind: String,
    pub color: [f32; 4],
    pub emission: [f32; 3],
    #[serde(default)]
    pub emission_enabled: bool,
    pub metallic: f32,
    pub smoothness: f32,
    pub main_tex_guid: String,
    pub main_tex_st: [f32; 4],
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bump_tex_guid: String,
    #[serde(default = "default_one_f32")]
    pub bump_scale: f32,
    #[serde(default)]
    pub cutoff: f32,
    #[serde(default)]
    pub alpha_test: bool,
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
        found_guids.clear();
        // Scan companion `.meta` files for external references (e.g. `ModelImporter.externalObjects`
        // remapped `.mat` assets on `.fbx`/`.obj` models, or `ScriptedImporter` dependencies).
        let meta_path = PathBuf::from(format!("{}.meta", path.display()));
        if let Ok(meta_bytes) = fs::read(&meta_path) {
            scan_guid_references(&meta_bytes, &mut found_guids);
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if (ext == "unity" || is_yaml_doc_asset_ext(&ext))
            && let Ok(bytes) = fs::read(&path)
        {
            scan_guid_references(&bytes, &mut found_guids);
        }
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
                        || matches!(
                            ext.as_str(),
                            "obj"
                                | "fbx"
                                | "dae"
                                | "3ds"
                                | "blend"
                                | "glb"
                                | "gltf"
                                | "mat"
                                | "prefab"
                                | "asset"
                        )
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
    let models_out = assets_out.join("models");
    let docs_out = unbound_data_dir.join("docs");
    let raw_out = unbound_data_dir.join("raw");
    let fonts_out = unbound_data_dir.join("fonts");
    let audio_out = unbound_data_dir.join("audio");
    let scenes_out = unbound_data_dir.join("scenes");
    let shaders_out = unbound_data_dir.join("shaders");
    fs::create_dir_all(&tex_out)?;
    fs::create_dir_all(&mesh_out)?;
    fs::create_dir_all(&models_out)?;
    fs::create_dir_all(&docs_out)?;
    fs::create_dir_all(&raw_out)?;
    fs::create_dir_all(&fonts_out)?;
    fs::create_dir_all(&audio_out)?;
    fs::create_dir_all(&scenes_out)?;
    fs::create_dir_all(&shaders_out)?;

    let asset_db = project.asset_db();

    let mut index = PackedIosAssetIndex::default();
    let mut res_index = PackedIosResourcesIndex::default();
    let mut summary = IosAssetPackSummary::default();
    let walk = collect_reachable_assets(project);
    summary.reachable_guids = walk.reachable_guids;

    let guid_map = walk.guid_to_path;
    let models_dir_for_synth = models_out.clone();
    let doc_loader = unbound_scene::DocumentLoader::new(|g: unbound_yaml::Guid| {
        guid_map.get(&g.to_string()).cloned()
    })
    .with_synthesizer(Box::new(move |guid, file| {
        let ext = file
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())?;
        if matches!(
            ext.as_str(),
            "obj" | "fbx" | "dae" | "3ds" | "blend" | "glb" | "gltf"
        ) {
            let umdl_path = models_dir_for_synth
                .join(format!("{}.umdl", guid.to_string().to_ascii_lowercase()));
            if umdl_path.is_file() {
                return Some(
                    unbound_bundle::umesh::read_docs_blob_from_file(&umdl_path)
                        .and_then(|blob| unbound_scene::decode_documents(&blob)),
                );
            }
            return None;
        }
        if ext == "asset" {
            let data = std::fs::read(file).ok()?;
            return unbound_assets::serialized::is_binary(&data)
                .then(|| unbound_assets::serialized::documents(&data));
        }
        None
    }));

    // Collect candidate files in deterministic order: all reachable files (across Assets/ and
    // Packages/) or all non-Editor files under Assets/ when no build scenes are configured.
    // Models are packed before prefabs/scenes so `.umdl` containers exist when `doc_loader`
    // flattens `PrefabInstance` references to `.fbx`/`.obj` assets.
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
    files.sort_by(|a, b| {
        let is_model = |p: &Path| {
            p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                matches!(
                    e.to_ascii_lowercase().as_str(),
                    "obj" | "fbx" | "dae" | "3ds" | "blend" | "glb" | "gltf"
                )
            })
        };
        is_model(b).cmp(&is_model(a)).then_with(|| a.cmp(b))
    });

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
        let mut main_file_id = meta_val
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
        } else if matches!(
            ext.as_str(),
            "obj" | "fbx" | "dae" | "3ds" | "blend" | "glb" | "gltf"
        ) {
            match pack_single_model(
                path,
                &guid,
                &rel_str,
                &meta_val,
                &project.version,
                &asset_db,
                &mesh_out,
                &models_out,
                &mut index,
                &mut summary,
            ) {
                Err(err) => {
                    tracing::warn!("skipping iOS model {}: {err:#}", rel_str);
                }
                Ok((model_main_fid, model_doc_rel)) => {
                    if model_main_fid != 0 {
                        main_file_id = model_main_fid;
                    }
                    doc_rel = model_doc_rel;
                    packed_kind = Some("model");
                }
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
            let ext_lower = entry
                .path()
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if ext_lower == "shadergraph" {
                let stem = entry
                    .path()
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Graph");
                let name = format!("Shader Graphs/{stem}");
                shader_names.insert(name.clone());
                if let Ok(text) = fs::read_to_string(entry.path()) {
                    let synth = synthesize_shadergraph_header(&name, &text);
                    shader_headers.entry(name.clone()).or_insert(synth);
                }
                let meta_path = PathBuf::from(format!("{}.meta", entry.path().display()));
                if let Ok(meta_text) = fs::read_to_string(&meta_path)
                    && let Some(guid) = extract_meta_guid(&meta_text)
                {
                    shader_guids.insert(guid, name);
                }
                continue;
            }
            if ext_lower != "shader" {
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
    let mut has_surface = false;
    let mut out = String::with_capacity(512);
    let mut in_program = false;
    let mut in_block_comment = false;
    for line in source.lines() {
        // Strip `/* ... */` and `// ...` comments while tracking multiline block comments so
        // commented-out `#pragma surface` or `CGPROGRAM` lines never trigger false positives.
        let mut active = String::with_capacity(line.len());
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if in_block_comment {
                if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    in_block_comment = false;
                    i += 2;
                } else {
                    i += 1;
                }
            } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
                break;
            } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                in_block_comment = true;
                i += 2;
            } else {
                let ch = line[i..].chars().next().unwrap();
                active.push(ch);
                i += ch.len_utf8();
            }
        }
        let trimmed = active.trim();
        if trimmed.is_empty() {
            continue;
        }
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
            out.push_str(trimmed);
            out.push('\n');
        } else {
            if trimmed.to_ascii_lowercase().contains("#pragma surface") {
                has_surface = true;
            }
            if upper.starts_with("ENDCG")
                || upper.starts_with("ENDHLSL")
                || upper.starts_with("ENDGLSL")
            {
                in_program = false;
            }
        }
    }
    if has_packed_uv {
        out.push_str("// UnpackToVec2\n");
    }
    if has_surface {
        // Emit inside a minimal non-comment program block so `ShaderLab.ParsePassState`
        // preserves `#pragma surface` after stripping comments while still stripping the block
        // before tokenizing ShaderLab commands.
        out.push_str("CGPROGRAM\n#pragma surface surf Standard\nENDCG\n");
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
        && let Ok(val) = unbound_yaml::parse_meta_value(&text)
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
    let mut settings = unbound_assets::texture::TextureSettings::read(meta_val, "iPhone");
    // iOS Metal mobile_lit3d.wgsl unpacks tangent-space XYZ directly (R=X, G=Y, B=Z),
    // matching Unity iOS UNITY_NO_DXT5nm and flat_normal_texture = [128, 128, 255, 255].
    settings.normal_maps_xyz = true;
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

    let is_cubemap = meta_val
        .get("TextureImporter")
        .and_then(|imp| imp.get("textureShape"))
        .and_then(|v| v.as_i64())
        == Some(2);
    index.textures.insert(
        guid.to_string(),
        PackedIosTextureMeta {
            name: name.clone(),
            pack_path: format!("assets/textures/{file_name}"),
            width,
            height,
            format: fmt_label.to_string(),
            srgb,
            is_cubemap,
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

#[allow(clippy::too_many_arguments)]
fn pack_single_model(
    path: &Path,
    guid: &str,
    unity_rel_path: &str,
    meta_val: &unbound_yaml::Value,
    unity_version: &unbound_compat::UnityVersion,
    asset_db: &unbound_project::AssetDb,
    mesh_out: &Path,
    models_out: &Path,
    index: &mut PackedIosAssetIndex,
    summary: &mut IosAssetPackSummary,
) -> Result<(i64, String)> {
    let bytes = fs::read(path)?;
    let mtl = unbound_compat::MtlRules::of(unity_version);
    let imported = unbound_assets::model::import_model(path, &bytes, meta_val, mtl)?;
    for (mesh_idx, mesh) in imported.meshes.iter().enumerate() {
        let total_indices: usize = mesh.submeshes.iter().map(Vec::len).sum();
        if mesh.positions.is_empty() || total_indices == 0 {
            continue;
        }
        let uv0 = mesh.uvs.first();
        let mut verts = Vec::with_capacity(mesh.positions.len());
        let mut bounds_min = [f32::INFINITY; 3];
        let mut bounds_max = [f32::NEG_INFINITY; 3];
        for i in 0..mesh.positions.len() {
            let pos = mesh.positions[i];
            for c in 0..3 {
                if pos[c].is_finite() {
                    if pos[c] < bounds_min[c] {
                        bounds_min[c] = pos[c];
                    }
                    if pos[c] > bounds_max[c] {
                        bounds_max[c] = pos[c];
                    }
                }
            }
            let norm = mesh.normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0]);
            let uv = uv0.and_then(|u| u.get(i).copied()).unwrap_or([0.0, 0.0]);
            let col = mesh.colors.get(i).copied().unwrap_or([1.0, 1.0, 1.0, 1.0]);
            verts.push((pos, norm, uv, col));
        }
        if !bounds_min[0].is_finite() || !bounds_max[0].is_finite() {
            bounds_min = [0.0; 3];
            bounds_max = [0.0; 3];
        }

        let bone_weights: Vec<([f32; 4], [i32; 4])> = mesh
            .bone_weights
            .iter()
            .map(|bw| {
                (
                    bw.weights,
                    [
                        i32::from(bw.bones[0]),
                        i32::from(bw.bones[1]),
                        i32::from(bw.bones[2]),
                        i32::from(bw.bones[3]),
                    ],
                )
            })
            .collect();
        let umesh = encode_umesh_v2(&verts, &mesh.submeshes, &bone_weights, &mesh.bind_poses);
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
                index_count: total_indices as u32,
                submesh_count: mesh.submeshes.len().max(1) as u32,
                has_bones: !bone_weights.is_empty() && !mesh.bind_poses.is_empty(),
                bounds_min,
                bounds_max,
            },
        );
        index.mesh_by_guid.entry(guid.to_string()).or_insert(key);
        summary.mesh_count += 1;
    }

    // Also emit the full `unbound_bundle::umesh` (`.umdl`) container with FBX/OBJ prefab
    // hierarchy, submeshes, skinning bone weights/bindposes, AnimationClips, and Avatars so
    // `Unbound.IosHost` instantiates animated 3D models identically to Android and desktop.
    let mut main_file_id = 0i64;
    let mut doc_rel = String::new();
    if let Some(parsed_guid) = unbound_yaml::Guid::parse(guid) {
        let docs =
            unbound_runtime::models::documents(parsed_guid, unity_rel_path, &imported, asset_db);
        if !docs.is_empty() {
            main_file_id = docs
                .iter()
                .find(|d| d.class_id == 1)
                .or_else(|| docs.first())
                .map(|d| d.file_id)
                .unwrap_or(919132149155446097);
            let docs_blob = unbound_scene::encode_documents(&docs);
            let mut mesh_jsons = Vec::with_capacity(imported.meshes.len());
            for mesh in &imported.meshes {
                let mut j = unbound_runtime::models::mesh_json(mesh);
                j["readable"] = serde_json::Value::Bool(imported.settings.is_readable);
                mesh_jsons.push(serde_json::to_vec(&j)?);
            }
            let encoded = unbound_bundle::umesh::encode(main_file_id, &docs_blob, &mesh_jsons)?;
            let umdl_name = format!("{guid}.umdl");
            fs::write(models_out.join(&umdl_name), encoded)?;
            doc_rel = format!("assets/models/{umdl_name}");
            summary.packed_doc_count += 1;
        }
    }

    Ok((main_file_id, doc_rel))
}

/// Encodes interleaved vertices (`pos3, normal3, uv2, color4` = 48 bytes/vertex), submesh index
/// lists, `boneWeights` (`weights4 + bones4` = 32 bytes/vertex), and column-major `bindposes`
/// (64 bytes/bone) into the binary `.umesh` v2 container.
pub fn encode_umesh_v2(
    verts: &[([f32; 3], [f32; 3], [f32; 2], [f32; 4])],
    submeshes: &[Vec<u32>],
    bone_weights: &[([f32; 4], [i32; 4])],
    bindposes: &[[f32; 16]],
) -> Vec<u8> {
    let sub_bytes: usize = submeshes.iter().map(|s| 4 + s.len() * 4).sum();
    let mut out = Vec::with_capacity(
        24 + verts.len() * 48 + sub_bytes + bone_weights.len() * 32 + bindposes.len() * 64,
    );
    out.extend_from_slice(UMESH_MAGIC);
    out.extend_from_slice(&UMESH_VERSION.to_le_bytes());
    out.extend_from_slice(&(verts.len() as u32).to_le_bytes());
    out.extend_from_slice(&(submeshes.len() as u32).to_le_bytes());
    out.extend_from_slice(&(bone_weights.len() as u32).to_le_bytes());
    out.extend_from_slice(&(bindposes.len() as u32).to_le_bytes());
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
    for sub in submeshes {
        out.extend_from_slice(&(sub.len() as u32).to_le_bytes());
        for idx in sub {
            out.extend_from_slice(&idx.to_le_bytes());
        }
    }
    for (ws, bs) in bone_weights {
        for w in ws {
            out.extend_from_slice(&w.to_le_bytes());
        }
        for b in bs {
            out.extend_from_slice(&b.to_le_bytes());
        }
    }
    for mat in bindposes {
        for f in mat {
            out.extend_from_slice(&f.to_le_bytes());
        }
    }
    out
}

/// Encodes interleaved vertices and flat `u32` indices into `.umesh` v2 (single submesh, no bones).
#[cfg_attr(not(test), allow(dead_code))]
pub fn encode_umesh(
    verts: &[([f32; 3], [f32; 3], [f32; 2], [f32; 4])],
    indices: &[u32],
) -> Vec<u8> {
    encode_umesh_v2(verts, &[indices.to_vec()], &[], &[])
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
        let render_queue = doc
            .body
            .get("m_CustomRenderQueue")
            .and_then(|v| v.as_i64())
            .unwrap_or(-1);

        let mut color = [1.0f32, 1.0, 1.0, 1.0];
        let mut emission = [0.0f32, 0.0, 0.0];
        let emission_enabled = material_has_keyword(&doc.body, "_EMISSION");
        let mut metallic = 0.0f32;
        let mut smoothness = 0.5f32;
        let mut main_tex_guid = String::new();
        let mut main_tex_st = [1.0f32, 1.0, 0.0, 0.0];
        let mut bump_tex_guid = String::new();
        let mut bump_scale = 1.0f32;
        let mut cutoff = 0.0f32;
        let mut alpha_test = (2400..2600).contains(&render_queue)
            || material_has_keyword(&doc.body, "_ALPHATEST_ON");
        let mut alpha_blend = render_queue >= 3000
            || material_has_keyword(&doc.body, "_ALPHABLEND_ON")
            || material_has_keyword(&doc.body, "_ALPHAPREMULTIPLY_ON")
            || material_has_keyword(&doc.body, "_SURFACE_TYPE_TRANSPARENT");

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
                                    "_BumpScale" => bump_scale = fv as f32,
                                    "_Cutoff" => cutoff = fv as f32,
                                    "_Mode" if (0.5..1.5).contains(&fv) => alpha_test = true,
                                    "_Mode" if fv >= 2.0 => alpha_blend = true,
                                    "_AlphaClip" if fv >= 0.5 => alpha_test = true,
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
                            } else if k == "_BumpMap"
                                && let Some(r) = v.get("m_Texture").and_then(|t| t.as_ref())
                                && !r.guid.is_zero()
                            {
                                bump_tex_guid = r.guid.to_string().to_ascii_lowercase();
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
            emission_enabled,
            metallic,
            smoothness,
            main_tex_guid,
            main_tex_st,
            bump_tex_guid,
            bump_scale,
            cutoff,
            alpha_test,
            alpha_blend,
        });
    }

    Ok(PackedIosMaterialMeta {
        name: fallback_name,
        shader_name: "Standard".to_string(),
        shader_kind: "lit".to_string(),
        color: [1.0, 1.0, 1.0, 1.0],
        emission: [0.0, 0.0, 0.0],
        emission_enabled: false,
        metallic: 0.0,
        smoothness: 0.5,
        main_tex_guid: String::new(),
        main_tex_st: [1.0, 1.0, 0.0, 0.0],
        bump_tex_guid: String::new(),
        bump_scale: 1.0,
        cutoff: 0.0,
        alpha_test: false,
        alpha_blend: false,
    })
}

/// Checks Unity 6000.0 `m_ValidKeywords` (YAML sequence) and legacy `m_ShaderKeywords`
/// (space-delimited string) for an exact shader keyword match.
fn material_has_keyword(body: &unbound_yaml::Value, keyword: &str) -> bool {
    if let Some(seq) = body.get("m_ValidKeywords").and_then(|v| v.as_seq())
        && seq.iter().any(|item| item.as_str() == Some(keyword))
    {
        return true;
    }
    if let Some(legacy) = body.get("m_ShaderKeywords").and_then(|v| v.as_str())
        && legacy.split_whitespace().any(|tok| tok == keyword)
    {
        return true;
    }
    false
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

/// Core mobile 3D lit + unlit + 2D sprite/Spine/TMP/UI/VFX WGSL shaders packed on host and loaded
/// directly by `crates/unbound-ios/src/renderer.rs`.
pub const IOS_MOBILE_UBER_WGSL: &str =
    include_str!("../../unbound-mobile-runtime/src/mobile_uber.wgsl");
pub const IOS_MOBILE_LIT3D_WGSL: &str =
    include_str!("../../unbound-mobile-runtime/src/mobile_lit3d.wgsl");
pub const IOS_MOBILE_SHADOW_WGSL: &str =
    include_str!("../../unbound-mobile-runtime/src/mobile_shadow.wgsl");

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
    fs::write(shaders_out.join("mobile_lit3d.wgsl"), IOS_MOBILE_LIT3D_WGSL)?;
    fs::write(
        shaders_out.join("mobile_shadow.wgsl"),
        IOS_MOBILE_SHADOW_WGSL,
    )?;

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
    let lit_hash = blake3::hash(IOS_MOBILE_LIT3D_WGSL.as_bytes())
        .to_hex()
        .to_string();
    let shadow_hash = blake3::hash(IOS_MOBILE_SHADOW_WGSL.as_bytes())
        .to_hex()
        .to_string();
    let pack = PackedIosShaderPack {
        version: 2,
        sdk: sdk.xcode_sdk_name().to_string(),
        metallib_path,
        shaders: vec![
            PackedIosShaderEntry {
                name: "mobile_uber".to_string(),
                wgsl_path: "shaders/mobile_uber.wgsl".to_string(),
                msl_path: Some("shaders/mobile_uber.metal".to_string()),
                hash,
            },
            PackedIosShaderEntry {
                name: "mobile_lit3d".to_string(),
                wgsl_path: "shaders/mobile_lit3d.wgsl".to_string(),
                msl_path: None,
                hash: lit_hash,
            },
            PackedIosShaderEntry {
                name: "mobile_shadow".to_string(),
                wgsl_path: "shaders/mobile_shadow.wgsl".to_string(),
                msl_path: None,
                hash: shadow_hash,
            },
        ],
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

/// Reads an integer JSON field value regardless of whitespace around `:` (handles both
/// pretty-printed and minified `.shadergraph` JSON payloads).
fn json_int_field(text: &str, key: &str) -> Option<i32> {
    let mut search = text;
    while let Some(pos) = search.find(key) {
        let after_key = &search[pos + key.len()..];
        let trimmed = after_key.trim_start();
        if let Some(after_colon) = trimmed.strip_prefix(':') {
            let val = after_colon.trim_start();
            let end = val
                .find(|c: char| !c.is_ascii_digit() && c != '-')
                .unwrap_or(val.len());
            if end > 0
                && let Ok(parsed) = val[..end].parse::<i32>()
            {
                return Some(parsed);
            }
        }
        search = after_key;
    }
    None
}

fn synthesize_shadergraph_header(name: &str, text: &str) -> String {
    let is_unlit =
        text.contains("UniversalUnlitSubTarget") && !text.contains("UniversalLitSubTarget");
    let is_transparent = json_int_field(text, "\"m_SurfaceType\"") == Some(1);
    let queue = if is_transparent {
        "Tags { \"Queue\" = \"Transparent\" \"RenderType\" = \"Transparent\" } "
    } else {
        ""
    };
    let blend = if !is_transparent {
        ""
    } else {
        match json_int_field(text, "\"m_BlendMode\"") {
            Some(1) => "Blend One OneMinusSrcAlpha ZWrite Off ",
            Some(2) => "Blend SrcAlpha One ZWrite Off ",
            Some(3) => "Blend DstColor Zero ZWrite Off ",
            _ => "Blend SrcAlpha OneMinusSrcAlpha ZWrite Off ",
        }
    };
    if is_unlit {
        format!("Shader \"{name}\" {{ SubShader {{ {queue}Lighting Off Pass {{ {blend}}} }} }}")
    } else {
        format!(
            "Shader \"{name}\" {{ SubShader {{ {queue}Pass {{ Tags {{ \"LightMode\" = \"UniversalForward\" }} {blend}}} }} }}"
        )
    }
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

    #[test]
    fn umesh_v2_preserves_normals_submeshes_bone_weights_and_bindposes() {
        let verts = vec![
            (
                [0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0],
                [1.0, 1.0, 1.0, 1.0],
            ),
            (
                [1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0],
                [1.0, 0.0],
                [1.0, 1.0, 1.0, 1.0],
            ),
            (
                [0.0, 1.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0],
                [1.0, 1.0, 1.0, 1.0],
            ),
        ];
        let submeshes = vec![vec![0, 1, 2], vec![2, 1, 0]];
        let weights = vec![
            ([1.0, 0.0, 0.0, 0.0], [0, 0, 0, 0]),
            ([0.6, 0.4, 0.0, 0.0], [0, 1, 0, 0]),
            ([0.0, 1.0, 0.0, 0.0], [1, 0, 0, 0]),
        ];
        let bindposes = vec![
            [
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ],
            [
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 1.0,
            ],
        ];
        let bytes = encode_umesh_v2(&verts, &submeshes, &weights, &bindposes);
        assert_eq!(&bytes[0..4], UMESH_MAGIC);
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
            UMESH_VERSION
        );
        assert_eq!(u32::from_le_bytes(bytes[8..12].try_into().unwrap()), 3);
        assert_eq!(u32::from_le_bytes(bytes[12..16].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(bytes[16..20].try_into().unwrap()), 3);
        assert_eq!(u32::from_le_bytes(bytes[20..24].try_into().unwrap()), 2);
    }

    #[test]
    fn compact_shaderlab_header_preserves_uncommented_pragma_surface_only() {
        let surface_shader = r#"
Shader "Custom/SurfacePbr" {
    SubShader {
        Tags { "RenderType"="Opaque" }
        CGPROGRAM
        #pragma surface surf Standard fullforwardshadows
        void surf(Input IN, inout SurfaceOutputStandard o) {}
        ENDCG
    }
}
"#;
        let compacted = compact_shaderlab_header(surface_shader);
        assert!(
            compacted.contains("CGPROGRAM\n#pragma surface surf Standard\nENDCG\n"),
            "compacted header must emit non-comment #pragma surface block: {compacted}"
        );
        assert!(!compacted.contains("// #pragma surface"));

        // Control: commented-out #pragma surface must NOT emit surface marker.
        let commented = r#"
Shader "Custom/UnlitCommented" {
    SubShader {
        Pass {
            CGPROGRAM
            // #pragma surface surf Standard
            /* #pragma surface surf Lambert */
            ENDCG
        }
    }
}
"#;
        let compacted_unlit = compact_shaderlab_header(commented);
        assert!(
            !compacted_unlit.contains("#pragma surface"),
            "commented #pragma surface must be ignored: {compacted_unlit}"
        );
    }

    #[test]
    fn parse_unity_material_reads_unity6_valid_keywords_and_cutout_state() {
        let dir = std::env::temp_dir().join("unbound-ios-mat-valid-kw-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let mat_path = dir.join("CutoutEmissive.mat");
        fs::write(
            &mat_path,
            r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!21 &2100000
Material:
  m_Name: CutoutEmissive
  m_Shader: {fileID: 46, guid: 0000000000000000f000000000000000, type: 0}
  m_ValidKeywords:
  - _EMISSION
  - _ALPHATEST_ON
  m_CustomRenderQueue: 2450
  m_SavedProperties:
    m_Floats:
    - _Cutoff: 0.42
    - _Mode: 1
    m_Colors:
    - _EmissionColor: {r: 0.2, g: 0.8, b: 1.0, a: 1.0}
"#,
        )
        .unwrap();
        let meta = parse_unity_material(&mat_path).unwrap();
        assert!(meta.emission_enabled);
        assert!(meta.alpha_test);
        assert!(!meta.alpha_blend);
        assert!((meta.cutoff - 0.42).abs() < 1e-4);

        // Control: opaque Standard material with serialized default _Cutoff: 0.5 must NOT be alpha_test.
        let opaque_path = dir.join("OpaqueStandard.mat");
        fs::write(
            &opaque_path,
            r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!21 &2100000
Material:
  m_Name: OpaqueStandard
  m_Shader: {fileID: 46, guid: 0000000000000000f000000000000000, type: 0}
  m_ValidKeywords: []
  m_CustomRenderQueue: -1
  m_SavedProperties:
    m_Floats:
    - _Cutoff: 0.5
    - _Mode: 0
"#,
        )
        .unwrap();
        let opaque = parse_unity_material(&opaque_path).unwrap();
        assert!(!opaque.emission_enabled);
        assert!(!opaque.alpha_test);
        assert!(!opaque.alpha_blend);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_single_texture_normal_map_packs_xyz_not_dxt5nm() {
        let dir = std::env::temp_dir().join("unbound-ios-normal-xyz-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // Build a 4x4 uncompressed 32-bit TGA normal map with distinctive RGBA=(64, 192, 240, 255)
        // so XYZ vs DXT5nm ([255, 192, 192, 64]) is unmistakable.
        let tga_path = dir.join("test_normal.tga");
        let mut tga = vec![0u8; 18 + 4 * 4 * 4];
        tga[2] = 2; // uncompressed true-color
        tga[12] = 4; // width = 4
        tga[14] = 4; // height = 4
        tga[16] = 32; // 32 bpp (BGRA)
        tga[17] = 8; // 8 alpha bits
        for px in tga[18..].chunks_exact_mut(4) {
            px.copy_from_slice(&[240, 192, 64, 255]); // B, G, R, A
        }
        fs::write(&tga_path, &tga).unwrap();

        let meta_yaml = r#"fileFormatVersion: 2
guid: 11223344556677889900aabbccddeeff
TextureImporter:
  textureType: 1
  mipmapEnabled: 0
  textureCompression: 0
"#;
        let meta_val = unbound_yaml::parse_value(meta_yaml).unwrap();
        let mut index = PackedIosAssetIndex::default();
        let mut summary = IosAssetPackSummary::default();
        pack_single_texture(
            &tga_path,
            "11223344556677889900aabbccddeeff",
            &meta_val,
            &dir,
            &mut index,
            &mut summary,
        )
        .unwrap();

        let utex_bytes = fs::read(dir.join("11223344556677889900aabbccddeeff.utex")).unwrap();
        // Header is 32 bytes, followed by mip 0 (mw:4, mh:4, len:4 = 12 bytes), then RGBA pixels.
        let px_offset = 32 + 12;
        assert!(utex_bytes.len() >= px_offset + 4);
        let r = utex_bytes[px_offset];
        let g = utex_bytes[px_offset + 1];
        let b = utex_bytes[px_offset + 2];
        assert!(
            r < 120,
            "expected XYZ tangent normal R (~64), not DXT5nm R=255 (got rgba=[{r},{g},{b},{}])",
            utex_bytes[px_offset + 3]
        );
        assert!(g > 150, "expected XYZ tangent normal G (~192), got {g}");
        assert!(b > 180, "expected XYZ tangent normal B (~240), got {b}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn meta_reachability_scans_model_external_materials_and_transitive_textures() {
        let model_meta = "\
fileFormatVersion: 2
guid: b44f3940c4940544a8c2c6aee5fa086f
ModelImporter:
  externalObjects:
  - first:
      type: UnityEngine:Material
      name: CharacterMat
    second: {fileID: 2100000, guid: a0f36fc0d25b946499ac2f95f2b6ab9b, type: 2}
";
        let mat_yaml = "\
Material:
  m_SavedProperties:
    m_TexEnvs:
    - Texture2D_D7D2919C:
        m_Texture: {fileID: 2800000, guid: e20889403221e4d4a939367b675af181, type: 3}
";
        let mut model_refs = Vec::new();
        scan_guid_references(model_meta.as_bytes(), &mut model_refs);
        assert!(
            model_refs
                .iter()
                .any(|g| g == "a0f36fc0d25b946499ac2f95f2b6ab9b"),
            "ModelImporter.externalObjects material GUID must be discovered from .fbx.meta"
        );
        let mut mat_refs = Vec::new();
        scan_guid_references(mat_yaml.as_bytes(), &mut mat_refs);
        assert!(
            mat_refs
                .iter()
                .any(|g| g == "e20889403221e4d4a939367b675af181"),
            "ShaderGraph texture GUID must be discovered from remapped .mat"
        );
    }

    #[test]
    fn shadergraph_synthesis_handles_compact_json_and_multiply_blend() {
        let compact_mult = r#"{"m_Type":"UnityEditor.Rendering.Universal.ShaderGraph.UniversalUnlitSubTarget","m_SurfaceType":1,"m_BlendMode":3}"#;
        let synth = synthesize_shadergraph_header("Shader Graphs/ShadowTint", compact_mult);
        assert!(synth.contains("\"Queue\" = \"Transparent\""));
        assert!(synth.contains("Lighting Off"));
        assert!(synth.contains("Blend DstColor Zero ZWrite Off"));

        let pretty_add = "{\n  \"m_Type\": \"UniversalLitSubTarget\",\n  \"m_SurfaceType\" :  1,\n  \"m_BlendMode\":\n  2\n}";
        let synth_add = synthesize_shadergraph_header("Shader Graphs/Glow", pretty_add);
        assert!(synth_add.contains("UniversalForward"));
        assert!(synth_add.contains("Blend SrcAlpha One ZWrite Off"));

        let opaque = r#"{"m_Type":"UniversalLitSubTarget","m_SurfaceType":0}"#;
        let synth_op = synthesize_shadergraph_header("Shader Graphs/Wall", opaque);
        assert!(!synth_op.contains("Transparent"));
        assert!(!synth_op.contains("ZWrite Off"));
    }
}
