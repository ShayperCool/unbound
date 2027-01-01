//! Host-side iOS asset, ASTC texture (`.utex`), model (`.umesh`), and material packing for
//! `unbound build ios`.
//!
//! Produces canonical `unbound_bundle::utex` / `unbound_bundle::umesh` containers and `YBinary`
//! `.udoc` descriptors under `Data/unbound/` with content-addressed host disk caching.
use crate::ios_incremental::{
    blake3_file_hex, blake3_hex, copy_file_if_changed, ios_cache_root, prune_directory_to_expected,
    sync_file_from_cache_if_changed, write_bytes_if_changed, write_file_atomic,
    write_str_if_changed,
};
use crate::pack::docs::{
    compact_lighting_data_file_cached, extract_prefab_root_info, is_lighting_or_probes_doc,
    looks_like_lighting_or_probes_asset,
};
use crate::pack::mesh_strip::{MeshChannelStripPlan, ModelStripDecision};
use crate::pack::models::{
    ModelPackOptions, collect_scoped_model_db_entries, encode_imported_model_umesh_with_options,
};
use crate::pack::shaders::{
    compact_shaderlab_header, merge_precompiled_shader_headers, synthesize_shadergraph_header,
};
use crate::pack::textures::{
    flatten_imported_subresources, hdr_encoding_tag, orient_subresource_for_block_compression,
};
use crate::pack::{ESSENTIAL_PROJECT_SETTINGS_FILES, parse_meta_guid};
use anyhow::{Context, Result};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use unbound_bundle::utex::{UTEX_FORMAT_VERSION, UtexDimension, UtexFormat};
use unbound_project::Project;
use walkdir::WalkDir;

const IOS_UTEX_CACHE_VERSION: u32 = 9;
const IOS_UMESH_CACHE_VERSION: u32 = 8;
const IOS_UDOC_CACHE_VERSION: u32 = 9;

fn asset_importers_source_identity() -> &'static str {
    static IDENTITY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    IDENTITY.get_or_init(|| {
        let mut h = blake3::Hasher::new();
        h.update(b"unbound-ios-importer-identity-v2\0");
        h.update(&unbound_assets::IMPORTER_FORMAT_VERSION.to_le_bytes());
        h.update(unbound_assets::IMPORTER_SOURCE_IDENTITY.as_bytes());
        h.finalize().to_hex().to_string()
    })
}

fn has_hidden_unity_segment(unity_rel: &str) -> bool {
    unity_rel
        .split('/')
        .any(|seg| !seg.is_empty() && unbound_project::assetdb::is_hidden(seg))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IosTexturePackContext {
    lighting: unbound_compat::LightingEncodings,
    gamma: bool,
    measured_import_encoders: bool,
}

impl Default for IosTexturePackContext {
    fn default() -> Self {
        Self {
            lighting: unbound_compat::LightingEncodings::default(),
            gamma: false,
            measured_import_encoders: true,
        }
    }
}

impl IosTexturePackContext {
    fn for_project(project: &Project) -> Self {
        Self {
            lighting: project.settings.lighting_encodings("iOS"),
            gamma: !crate::shader_precompile::project_uses_linear_color_space(project),
            measured_import_encoders: unbound_compat::TextureCompressionRules::for_version(
                project.version,
            )
            .measured_import_encoders,
        }
    }
}

fn is_model_asset_ext(ext: &str) -> bool {
    matches!(
        ext,
        "obj" | "fbx" | "dae" | "3ds" | "blend" | "glb" | "gltf"
    )
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PackedIosAssetIndex {
    pub textures: BTreeMap<String, PackedIosTextureMeta>,
    pub materials: BTreeMap<String, PackedIosMaterialMeta>,
    pub sprites: BTreeMap<String, PackedIosSpriteMeta>,
}

fn default_dim_2d() -> i32 {
    2
}

fn default_one_u32() -> u32 {
    1
}

fn default_one_i32() -> i32 {
    1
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
    #[serde(default)]
    pub readable: bool,
    pub wrap_mode: u32,
    #[serde(default)]
    pub wrap_u: i32,
    #[serde(default)]
    pub wrap_v: i32,
    #[serde(default)]
    pub wrap_w: i32,
    #[serde(default = "default_one_i32")]
    pub aniso_level: i32,
    #[serde(default = "default_dim_2d")]
    pub dimension: i32,
    #[serde(default = "default_one_u32")]
    pub layers: u32,
    #[serde(default)]
    pub usage_mode: i32,
    #[serde(default)]
    pub ignore_mipmap_limit: bool,
    pub filter_mode: u32,
    pub raw_bytes: u64,
    pub packed_bytes: u64,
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackedIosSecondaryTexture {
    pub name: String,
    pub guid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackedIosSpriteMeta {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sprite_id: String,
    pub texture_guid: String,
    pub rect: [f32; 4],
    pub pivot: [f32; 2],
    pub pixels_per_unit: f32,
    #[serde(default)]
    pub border: [f32; 4],
    #[serde(default)]
    pub mesh_type: i32,
    #[serde(default)]
    pub polygon: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secondary_textures: Vec<PackedIosSecondaryTexture>,
}

#[derive(Debug, Clone, Default)]
pub struct IosAssetPackSummary {
    pub texture_count: usize,
    pub astc_texture_count: usize,
    pub texture_cache_hits: usize,
    pub model_count: usize,
    pub model_cache_hits: usize,
    pub material_count: usize,
    pub sprite_count: usize,
    pub resource_count: usize,
    pub packed_doc_count: usize,
    pub doc_cache_hits: usize,
    pub pruned_files: usize,
    pub texture_raw_bytes: u64,
    pub texture_packed_bytes: u64,
    /// All 32-hex GUIDs referenced transitively by enabled build scenes, `Resources/`, and
    /// `ProjectSettings/` (used to preserve referenced scripts under NativeAOT trimming).
    pub reachable_guids: BTreeSet<String>,
    /// All `(assembly_name, full_type_name)` entries referenced via Unity `[SerializeReference]`
    /// `references` (`RefIds` / legacy hex tables) in packed scenes, prefabs, and `.asset` files,
    /// so NativeAOT preserves polymorphic managed reference types and registers their assemblies.
    pub serialize_reference_types: BTreeSet<(String, String)>,
    /// True when the packed iOS assets include any UI Toolkit asset (`.tss`, `.uss`, `.uxml`, or
    /// `PanelSettings`), so `build_ios` stages the baked `Resources/ui_default_theme.bin` subset.
    pub has_ui_toolkit_assets: bool,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_name: Option<String>,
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PackedIosInputAxis {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub negative: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub positive: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub alt_negative: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub alt_positive: String,
    pub gravity: f32,
    pub dead: f32,
    pub sensitivity: f32,
    pub snap: bool,
    pub invert: bool,
    pub kind: i32,
    pub axis: i32,
    pub joy_num: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackedIosProjectSettings {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sorting_layers: Vec<PackedIosSortingLayer>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub input_axes: Vec<PackedIosInputAxis>,
    pub fixed_delta_time: f32,
    pub maximum_delta_time: f32,
    pub time_scale: f32,
    pub color_space: i32,
    pub transparency_sort_mode: i32,
    pub transparency_sort_axis: [f32; 3],
    #[serde(default)]
    pub tier_use_hdr: [bool; 3],
}

impl Default for PackedIosProjectSettings {
    fn default() -> Self {
        Self {
            tags: Vec::new(),
            layers: Vec::new(),
            sorting_layers: Vec::new(),
            input_axes: Vec::new(),
            fixed_delta_time: 0.02,
            maximum_delta_time: 0.333_333_34,
            time_scale: 1.0,
            color_space: 0,
            transparency_sort_mode: 0,
            transparency_sort_axis: [0.0, 0.0, 1.0],
            tier_use_hdr: [false; 3],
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
            | "physicsmaterial"
            | "physicsmaterial2d"
            | "signal"
            | "brush"
            | "shadervariants"
            | "giparams"
    )
}

fn is_text_asset_ext(ext: &str) -> bool {
    const EXTS: &[&str] = &[
        "txt", "json", "bytes", "xml", "csv", "yaml", "yml", "html", "htm", "fnt", "md", "crt",
        "key", "pem", "cer", "der", "csr", "ini", "cfg", "conf", "plist", "tsv", "svg", "uss",
        "tss", "uxml", "cginc", "hlsl", "glsl", "lua",
    ];
    EXTS.iter().any(|e| ext.eq_ignore_ascii_case(e))
}

fn text_asset_kind(ext: &str) -> &'static str {
    if ext.eq_ignore_ascii_case("uxml") {
        "uxml"
    } else if ext.eq_ignore_ascii_case("uss") {
        "uss"
    } else if ext.eq_ignore_ascii_case("tss") {
        "tss"
    } else {
        "text"
    }
}

fn is_font_asset_ext(ext: &str) -> bool {
    matches!(ext, "ttf" | "otf")
}

fn is_audio_asset_ext(ext: &str) -> bool {
    matches!(ext, "wav" | "mp3" | "ogg" | "aif" | "aiff")
}

fn is_shader_asset_ext(ext: &str) -> bool {
    matches!(ext, "shader" | "shadergraph")
}

fn is_shadergraph_ext(ext: &str) -> bool {
    matches!(ext, "shadergraph" | "shadersubgraph")
}

fn is_compute_asset_ext(ext: &str) -> bool {
    ext.eq_ignore_ascii_case("compute")
}

fn is_packable_ios_asset_ext(ext: &str) -> bool {
    unbound_assets::texture::EXTENSIONS.contains(&ext)
        || is_model_asset_ext(ext)
        || is_yaml_doc_asset_ext(ext)
        || is_text_asset_ext(ext)
        || is_font_asset_ext(ext)
        || is_audio_asset_ext(ext)
        || is_shader_asset_ext(ext)
        || is_shadergraph_ext(ext)
        || is_compute_asset_ext(ext)
}

/// Packs audio bytes for any asset in a reachability-pruned build or under `Resources/`, and
/// caps unpruned fallback scans at 512 KiB so stray unused audio files do not bloat bundles.
fn should_pack_audio_bytes(has_reachability: bool, is_resource: bool, byte_len: u64) -> bool {
    has_reachability || is_resource || byte_len <= 512 * 1024
}

/// Computes the GUID index across `Assets/` and resolved packages using `Project::asset_db()`,
/// plus the set of asset files reachable from enabled build scenes in `EditorBuildSettings.asset`,
/// `Resources/` folders (outside `Editor/`/`Tests/`), and `ProjectSettings/`.
fn collect_reachable_assets(
    project: &Project,
    asset_db: &unbound_project::AssetDb,
    override_scenes: &[String],
) -> (ReachableAssetWalk, Vec<(String, PathBuf)>, Vec<PathBuf>) {
    let resolved_override_scenes =
        crate::asset_discovery::resolve_override_scenes(project, override_scenes);
    let discovered = crate::asset_discovery::discover_mobile_assets_with_scenes(
        project,
        asset_db,
        crate::asset_discovery::AssetDiscoveryOptions {
            exclude_builtin_packages: false,
            exclude_samples: false,
            seed_shaders: false,
            seed_streaming_assets: false,
            seed_project_settings: true,
        },
        (!resolved_override_scenes.is_empty()).then_some(resolved_override_scenes.as_slice()),
    );

    let guid_to_path: BTreeMap<String, PathBuf> = discovered
        .guid_to_path
        .into_iter()
        .map(|(g, p)| (g.to_string().to_ascii_lowercase(), p))
        .collect();

    // Only enforce reachability filter if enabled scenes exist and at least one packable asset
    // is reachable; otherwise fall back to packing all Assets/ files for synthetic test projects.
    let reachable = discovered.reachable_files.and_then(|visited| {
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
                                | "compute"
                        )
                })
        });
        has_packable.then_some(visited)
    });

    let walk = ReachableAssetWalk {
        guid_to_path,
        path_to_unity_rel: discovered.path_to_unity,
        reachable,
        reachable_guids: discovered.reachable_guids,
    };
    (walk, discovered.scenes, discovered.shader_files)
}

fn extract_meta_guid(text: &str) -> Option<String> {
    parse_meta_guid(text).map(|g| g.to_string())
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

/// Callback invoked by `pack_ios_assets_with_scripted` to evaluate `ScriptedImporter` assets in the
/// Editor managed runtime and return `guid -> (main_file_id, unity_yaml)`.
pub type ScriptedImporterFn<'a> =
    &'a mut dyn FnMut(&[ScriptedIosAssetRequest]) -> Result<BTreeMap<String, (i64, String)>>;

/// Internal host-build hooks allowing `build_ios::pipeline` to share one Editor managed runtime
/// across both `ScriptedImporter` evaluation and build-time `OnValidate()` document baking.
pub(crate) trait IosEditorBuildHooks {
    fn import_scripted(
        &mut self,
        reqs: &[ScriptedIosAssetRequest],
    ) -> Result<BTreeMap<String, (i64, String)>>;

    fn validate_scripts_fingerprint(&self) -> Option<&str> {
        None
    }

    fn validate_documents(
        &mut self,
        scratch_dir: &Path,
        candidates: &mut [crate::pack::validate::ValidationCandidate<'_>],
    ) -> Result<usize> {
        let _ = (scratch_dir, candidates);
        Ok(0)
    }
}

struct ScriptedOnlyIosHooks<'a>(Option<ScriptedImporterFn<'a>>);

impl IosEditorBuildHooks for ScriptedOnlyIosHooks<'_> {
    fn import_scripted(
        &mut self,
        reqs: &[ScriptedIosAssetRequest],
    ) -> Result<BTreeMap<String, (i64, String)>> {
        if let Some(cb) = self.0.as_mut() {
            cb(reqs)
        } else {
            Ok(BTreeMap::new())
        }
    }
}

/// Scans the Unity project (`Assets/` and resolved `Packages/`) via `Project::asset_db()` and
/// packs textures (canonical `unbound_bundle::utex` ASTC/RGBA8), models (canonical
/// `unbound_bundle::umesh`), materials (`.mat`), sprites, reachable `Resources/**` assets, and
/// binary scene `.udoc` descriptors into `Data/unbound/` with host disk caching.
pub fn pack_ios_assets(project: &Project, unbound_data_dir: &Path) -> Result<IosAssetPackSummary> {
    pack_ios_assets_with_scenes(project, unbound_data_dir, &[], None)
}

pub fn pack_ios_assets_with_scripted(
    project: &Project,
    unbound_data_dir: &Path,
    scripted_importer: Option<ScriptedImporterFn<'_>>,
) -> Result<IosAssetPackSummary> {
    pack_ios_assets_with_scenes(project, unbound_data_dir, &[], scripted_importer)
}

pub fn pack_ios_assets_with_scenes(
    project: &Project,
    unbound_data_dir: &Path,
    override_scenes: &[String],
    scripted_importer: Option<ScriptedImporterFn<'_>>,
) -> Result<IosAssetPackSummary> {
    pack_ios_assets_with_options(
        project,
        unbound_data_dir,
        override_scenes,
        &[],
        scripted_importer,
    )
}

pub fn pack_ios_assets_with_options(
    project: &Project,
    unbound_data_dir: &Path,
    override_scenes: &[String],
    post_preprocess_preloaded_assets: &[(String, i64)],
    scripted_importer: Option<ScriptedImporterFn<'_>>,
) -> Result<IosAssetPackSummary> {
    let mut hooks = ScriptedOnlyIosHooks(scripted_importer);
    let (summary, _) = pack_ios_assets_incremental(
        project,
        unbound_data_dir,
        override_scenes,
        post_preprocess_preloaded_assets,
        Some(&mut hooks),
        true,
    )?;
    Ok(summary)
}

pub(crate) fn pack_ios_assets_incremental(
    project: &Project,
    unbound_data_dir: &Path,
    override_scenes: &[String],
    post_preprocess_preloaded_assets: &[(String, i64)],
    mut editor_hooks: Option<&mut dyn IosEditorBuildHooks>,
    write_resources_json: bool,
) -> Result<(IosAssetPackSummary, PackedIosResourcesIndex)> {
    let assets_out = unbound_data_dir.join("assets");
    let tex_out = assets_out.join("textures");
    let models_out = assets_out.join("models");
    let docs_out = unbound_data_dir.join("docs");
    let raw_out = unbound_data_dir.join("raw");
    let fonts_out = unbound_data_dir.join("fonts");
    let audio_out = unbound_data_dir.join("audio");
    let scenes_out = unbound_data_dir.join("scenes");
    fs::create_dir_all(&tex_out)?;
    fs::create_dir_all(&models_out)?;
    fs::create_dir_all(&docs_out)?;
    fs::create_dir_all(&raw_out)?;
    fs::create_dir_all(&fonts_out)?;
    fs::create_dir_all(&audio_out)?;
    fs::create_dir_all(&scenes_out)?;

    let cache_root = ios_cache_root(&project.unbound_dir());
    let tex_cache_dir = cache_root.join("textures");
    let model_cache_dir = cache_root.join("models");
    let doc_cache_dir = cache_root.join("docs");
    fs::create_dir_all(&tex_cache_dir)?;
    fs::create_dir_all(&model_cache_dir)?;
    fs::create_dir_all(&doc_cache_dir)?;

    let mut expected_tex_files: BTreeSet<PathBuf> = BTreeSet::new();
    let mut expected_model_files: BTreeSet<PathBuf> = BTreeSet::new();
    let mut expected_doc_files: BTreeSet<PathBuf> = BTreeSet::new();
    let mut expected_raw_files: BTreeSet<PathBuf> = BTreeSet::new();
    let mut expected_font_files: BTreeSet<PathBuf> = BTreeSet::new();
    let mut expected_audio_files: BTreeSet<PathBuf> = BTreeSet::new();
    let mut expected_scene_files: BTreeSet<PathBuf> = BTreeSet::new();
    let mut expected_ps_files: BTreeSet<PathBuf> = BTreeSet::new();
    let mut model_umesh_hashes: HashMap<String, String> = HashMap::new();
    let file_hash_memo = FileHashMemo::new();

    // Warm the global importer source-identity cache once before parallel rayon passes.
    let _ = asset_importers_source_identity();

    let asset_db = project.asset_db();
    let db_fingerprint = compute_model_db_fingerprint(&asset_db);
    let vertex_channel_compression_mask = project.settings.vertex_channel_compression_mask;
    let mesh_strip_plan = MeshChannelStripPlan::analyze_from_db(project, &asset_db);
    let tex_ctx = IosTexturePackContext::for_project(project);

    let mut index = PackedIosAssetIndex::default();
    let mut res_index = PackedIosResourcesIndex::default();
    let mut summary = IosAssetPackSummary::default();
    let (walk, discovered_scenes, mut discovered_shaders) =
        collect_reachable_assets(project, &asset_db, override_scenes);
    {
        let mut asset_sources: Vec<PathBuf> = discovered_scenes
            .iter()
            .map(|(_, p)| p.clone())
            .chain(discovered_shaders.iter().cloned())
            .collect();
        match &walk.reachable {
            Some(files) => asset_sources.extend(files.iter().cloned()),
            None => asset_sources.extend(walk.path_to_unity_rel.keys().cloned()),
        }
        crate::package_gate::verify_player_outputs(project, &asset_sources)?;
    }
    summary.reachable_guids = walk.reachable_guids;
    let mut discovered_shaders_set: BTreeSet<PathBuf> =
        discovered_shaders.iter().cloned().collect();

    let mut guid_map = walk.guid_to_path;
    let mut path_to_unity_rel = walk.path_to_unity_rel;
    let mut unity_rel_to_path: HashMap<String, PathBuf> = HashMap::new();
    for (disk_path, unity_path) in &path_to_unity_rel {
        unity_rel_to_path.insert(unity_path.to_ascii_lowercase(), disk_path.clone());
    }
    for asset in asset_db.iter() {
        if asset.is_folder || !asset.file.is_file() {
            continue;
        }
        let norm_rel = asset.path.replace('\\', "/");
        if crate::asset_discovery::has_test_segment(&norm_rel, false)
            || crate::asset_discovery::has_native_bundle_segment(&norm_rel)
        {
            continue;
        }
        let ext = asset
            .file
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if crate::asset_discovery::has_editor_segment(&norm_rel)
            && matches!(
                ext.as_str(),
                "shader"
                    | "shadergraph"
                    | "shadersubgraph"
                    | "compute"
                    | "urtshader"
                    | "raytrace"
                    | "cs"
                    | "dll"
            )
        {
            continue;
        }
        unity_rel_to_path
            .entry(norm_rel.to_ascii_lowercase())
            .or_insert_with(|| asset.file.clone());
        path_to_unity_rel
            .entry(asset.file.clone())
            .or_insert(norm_rel);
        let guid_key = asset.guid.to_string().to_ascii_lowercase();
        guid_map
            .entry(guid_key)
            .or_insert_with(|| asset.file.clone());
    }
    let alias_to_primary_guid: HashMap<String, String> = asset_db
        .guid_aliases()
        .map(|(alias, target)| {
            (
                alias.to_string().to_ascii_lowercase(),
                target.guid.to_string().to_ascii_lowercase(),
            )
        })
        .collect();
    let models_dir_for_synth = models_out.clone();
    let alias_for_synth = alias_to_primary_guid.clone();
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
            let req_guid = guid.to_string().to_ascii_lowercase();
            let umesh_guid = alias_for_synth.get(&req_guid).unwrap_or(&req_guid);
            let umesh_path = models_dir_for_synth.join(format!("{umesh_guid}.umesh"));
            if umesh_path.is_file() {
                return Some(
                    unbound_bundle::umesh::read_docs_blob_from_file(&umesh_path)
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

    // Merge post-preprocess `PlayerSettings.GetPreloadedAssets()` (captured in memory after
    // `IPreprocessBuildWithReport` callbacks such as `LocalizationBuildPlayer`) with the freshly
    // re-read `ProjectSettings/ProjectSettings.asset` so newly registered preloaded assets and
    // their transitive dependencies are packed into `Data/unbound/` and listed in `resources.json`.
    let mut merged_guids = project.settings.preloaded_assets.clone();
    crate::build_callbacks::merge_post_preprocess_preloaded_assets(
        &mut merged_guids,
        &project.root,
        post_preprocess_preloaded_assets
            .iter()
            .map(|(g, fid)| (g.as_str(), *fid)),
    );
    let merged_preloaded: Vec<(String, i64)> = merged_guids
        .into_iter()
        .filter(|&(_, fid)| fid != 0)
        .map(|(guid, fid)| (guid.to_string().to_ascii_lowercase(), fid))
        .collect();

    // Collect candidate files in deterministic order: all reachable files (across Assets/ and
    // Packages/) or all non-Editor files under Assets/ plus their transitive package references
    // when no build scenes are configured.
    // Models are packed before prefabs/scenes so `.umesh` containers exist when `doc_loader`
    // flattens `PrefabInstance` references to `.fbx`/`.obj` assets.
    let project_settings_root = project.root.join("ProjectSettings");
    let mut files: Vec<PathBuf> = if let Some(ref allow) = walk.reachable {
        allow
            .iter()
            .filter(|p| p.is_file() && !p.starts_with(&project_settings_root))
            .cloned()
            .collect()
    } else {
        let assets_root = project.root.join("Assets");
        if assets_root.is_dir() {
            WalkDir::new(&assets_root)
                .into_iter()
                .filter_entry(|e| {
                    e.depth() == 0
                        || !unbound_project::assetdb::is_hidden(&e.file_name().to_string_lossy())
                })
                .filter_map(|e| e.ok())
                .filter(|e| e.file_type().is_file())
                .filter(|e| {
                    let rel = e
                        .path()
                        .strip_prefix(&project.root)
                        .ok()
                        .map(|r| r.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_default();
                    !crate::asset_discovery::has_editor_segment(&rel)
                        && !crate::asset_discovery::has_test_segment(&rel, false)
                        && !crate::asset_discovery::has_native_bundle_segment(&rel)
                        && !crate::asset_discovery::is_streaming_assets_unity_path(&rel)
                        && !has_hidden_unity_segment(&rel)
                })
                .map(|e| e.into_path())
                .collect()
        } else {
            Vec::new()
        }
    };

    // Enqueue transitive GUID references for (a) post-preprocess `preloadedAssets` (e.g.
    // `LocalizationSettings` + locale/string table assets) and (b) when no build scenes are
    // configured, runtime `Packages/` assets referenced by `Assets/` scenes, prefabs, materials,
    // and `.asset` files (e.g. URP default `ParticlesUnlit.mat` / `Lit.mat`).
    let mut extra_seed_guids: Vec<String> =
        merged_preloaded.iter().map(|(g, _)| g.clone()).collect();
    if walk.reachable.is_none() {
        let mut scanned = Vec::new();
        let mut ps_assets = Vec::new();
        if let Ok(entries) = fs::read_dir(&project_settings_root) {
            for entry in entries.flatten() {
                let p = entry.path();
                let is_asset = p
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("asset"));
                let skip_build_settings = !override_scenes.is_empty()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.eq_ignore_ascii_case("EditorBuildSettings.asset"));
                if is_asset && !skip_build_settings && p.is_file() {
                    ps_assets.push(p);
                }
            }
            ps_assets.sort();
        }
        for p in files
            .iter()
            .chain(discovered_scenes.iter().map(|(_, p)| p))
            .chain(ps_assets.iter())
        {
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default();
            if is_guid_scannable_ext(&ext)
                && let Ok(bytes) = fs::read(p)
            {
                scanned.clear();
                crate::asset_discovery::scan_guid_references(&bytes, &mut scanned);
                for g in &scanned {
                    extra_seed_guids.push(g.to_string().to_ascii_lowercase());
                }
            }
            let meta_path = PathBuf::from(format!("{}.meta", p.display()));
            if meta_path.is_file()
                && let Ok(meta_bytes) = fs::read(&meta_path)
            {
                scanned.clear();
                crate::asset_discovery::scan_guid_references(&meta_bytes, &mut scanned);
                for g in &scanned {
                    extra_seed_guids.push(g.to_string().to_ascii_lowercase());
                }
            }
        }
    }
    if !extra_seed_guids.is_empty() {
        let mut seed_seen: BTreeSet<PathBuf> = files.iter().cloned().collect();
        let mut seed_worklist: VecDeque<PathBuf> = VecDeque::new();
        enqueue_discovered_model_guids(
            &extra_seed_guids,
            &guid_map,
            &project_settings_root,
            &mut summary.reachable_guids,
            &mut seed_seen,
            &mut seed_worklist,
            &mut discovered_shaders,
            &mut discovered_shaders_set,
        );
        files.extend(seed_worklist);
    }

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

    let mut worklist: VecDeque<PathBuf> = files.into_iter().collect();
    let mut seen_files: BTreeSet<PathBuf> = worklist.iter().cloned().collect();

    struct PendingScriptedEntry {
        req: ScriptedIosAssetRequest,
        resource_path: Option<String>,
        ext: String,
        src_path: PathBuf,
    }
    fn queue_shadergraph_scripted_entry(
        guid: &str,
        rel_str: &str,
        path: &Path,
        ext: &str,
        meta_val: &unbound_yaml::Value,
        seen_scripted_guids: &mut BTreeSet<String>,
        pending_scripted: &mut Vec<PendingScriptedEntry>,
    ) {
        if !seen_scripted_guids.insert(guid.to_string()) {
            return;
        }
        let script_ref = meta_val
            .get("ScriptedImporter")
            .and_then(|si| si.get("script"))
            .and_then(|v| v.as_ref());
        pending_scripted.push(PendingScriptedEntry {
            req: ScriptedIosAssetRequest {
                guid: guid.to_string(),
                path: rel_str.to_string(),
                file: path.to_string_lossy().into_owned(),
                importer_guid: script_ref
                    .filter(|r| !r.guid.is_zero())
                    .map(|r| r.guid.to_string().to_ascii_lowercase())
                    .unwrap_or_default(),
                importer_file_id: script_ref.map(|r| r.file_id).unwrap_or(0),
            },
            resource_path: None,
            ext: ext.to_string(),
            src_path: path.to_path_buf(),
        });
    }
    struct QueuedIosAsset {
        path: PathBuf,
        rel_str: String,
        ext: String,
        guid: String,
        meta_val: unbound_yaml::Value,
        main_file_id: i64,
        resource_path: Option<String>,
    }

    #[allow(clippy::too_many_arguments)]
    fn register_packed_asset(
        res_index: &mut PackedIosResourcesIndex,
        summary: &mut IosAssetPackSummary,
        guid: String,
        rel_str: String,
        kind: &'static str,
        main_file_id: i64,
        main_name: Option<String>,
        doc_path: String,
        raw_path: String,
        resource_path: Option<String>,
    ) {
        res_index.assets.insert(
            guid.clone(),
            PackedIosAssetEntry {
                guid: guid.clone(),
                path: rel_str.clone(),
                kind: kind.to_string(),
                main_file_id,
                main_name,
                doc_path,
                raw_path,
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

    let mut pending_scripted: Vec<PendingScriptedEntry> = Vec::new();
    let mut seen_scripted_guids: BTreeSet<String> = BTreeSet::new();
    let mut texture_jobs: Vec<QueuedIosAsset> = Vec::new();
    let mut yaml_doc_jobs: Vec<QueuedIosAsset> = Vec::new();
    let mut raw_copy_jobs: Vec<QueuedIosAsset> = Vec::new();

    // Phased wave discovery + parallel model packing: models must finish before YAML docs
    // (prefabs/scenes) so `.umesh` containers exist for `doc_loader`, and each model wave can
    // discover external `.mat`/texture/shader references that feed the next wave.
    loop {
        let mut wave_models: Vec<QueuedIosAsset> = Vec::new();

        while let Some(path) = worklist.pop_front() {
            let path = &path;
            let rel_str = path_to_unity_rel
                .get(path)
                .cloned()
                .or_else(|| {
                    path.strip_prefix(&project.root)
                        .ok()
                        .map(|r| r.to_string_lossy().replace('\\', "/"))
                })
                .unwrap_or_default();
            if rel_str.is_empty()
                || crate::asset_discovery::has_test_segment(&rel_str, false)
                || crate::asset_discovery::has_native_bundle_segment(&rel_str)
                || crate::asset_discovery::is_streaming_assets_unity_path(&rel_str)
                || has_hidden_unity_segment(&rel_str)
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
            // Match `asset_discovery.rs`: keep explicitly referenced non-shader data assets under
            // `Editor/` (such as built-in 2D default sprites), while excluding Editor-only shaders,
            // compute/raytracing shaders, and scripts.
            if crate::asset_discovery::has_editor_segment(&rel_str)
                && matches!(
                    ext.as_str(),
                    "shader"
                        | "shadergraph"
                        | "shadersubgraph"
                        | "compute"
                        | "urtshader"
                        | "raytrace"
                )
            {
                continue;
            }

            if crate::desktop_pack_helpers::is_ui_toolkit_asset_path(&rel_str) {
                summary.has_ui_toolkit_assets = true;
            }

            // Scan `.tss`, `.uss`, and `.uxml` text files for `@import`, `url(...)`, and `src="..."`
            // asset references (including `project://database/...`, `/Assets/...`, relative paths, and
            // percent-encoded names) and transitively enqueue targets BEFORE checking ScriptedImporter
            // `.meta` entries so UI Toolkit theme/style/sprite dependencies are never dropped.
            if crate::desktop_pack_helpers::is_ui_toolkit_text_path(&rel_str)
                && let Ok(text) = fs::read_to_string(path)
            {
                let mut ui_ref_guids: Vec<String> = Vec::new();
                let mut fallback_paths: Vec<PathBuf> = Vec::new();
                for target in
                    crate::desktop_pack_helpers::scan_ui_toolkit_text_references(&text, &rel_str)
                {
                    let mut resolved: Option<PathBuf> = None;
                    if let Some(ref g) = target.guid {
                        if let Some(p) = guid_map.get(g) {
                            resolved = Some(p.clone());
                        }
                    }
                    if resolved.is_none()
                        && let Some(ref upath) = target.unity_path
                    {
                        resolved = unity_rel_to_path.get(&upath.to_ascii_lowercase()).cloned();
                    }
                    let Some(disk_path) = resolved else {
                        continue;
                    };
                    if !disk_path.is_file() || disk_path.starts_with(&project_settings_root) {
                        continue;
                    }
                    let ref_rel = path_to_unity_rel
                        .get(&disk_path)
                        .cloned()
                        .or_else(|| {
                            disk_path
                                .strip_prefix(&project.root)
                                .ok()
                                .map(|r| r.to_string_lossy().replace('\\', "/"))
                        })
                        .unwrap_or_default();
                    if !ref_rel.is_empty() {
                        let (ref_guid, _) = read_asset_guid_and_meta(&disk_path, &ref_rel)?;
                        summary.reachable_guids.insert(ref_guid.clone());
                        if guid_map.contains_key(&ref_guid) {
                            ui_ref_guids.push(ref_guid);
                            continue;
                        }
                    }
                    fallback_paths.push(disk_path);
                }
                if !ui_ref_guids.is_empty() {
                    enqueue_discovered_model_guids(
                        &ui_ref_guids,
                        &guid_map,
                        &project_settings_root,
                        &mut summary.reachable_guids,
                        &mut seen_files,
                        &mut worklist,
                        &mut discovered_shaders,
                        &mut discovered_shaders_set,
                    );
                }
                for disk_path in fallback_paths {
                    if seen_files.insert(disk_path.clone()) {
                        worklist.push_back(disk_path);
                    }
                }
            }

            let meta_path = PathBuf::from(format!("{}.meta", path.display()));
            if !is_packable_ios_asset_ext(&ext) && !meta_path.is_file() {
                continue;
            }
            let (guid, meta_val) = read_asset_guid_and_meta(path, &rel_str)?;
            let main_file_id = meta_val
                .get("mainObjectFileID")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let resource_path = extract_resources_subpath(&rel_str);

            // Bake reachable `.shadergraph` / `.shadersubgraph` assets through the Editor
            // `ScriptedImporter` (regardless of whether `.meta` uses `ScriptedImporter` or legacy
            // `DefaultImporter`) so `ShaderGraphImporter` writes compiled `.shader` sources into
            // `generated-shaders/` before `precompile_project_shaders` runs.
            if is_shadergraph_ext(&ext) {
                queue_shadergraph_scripted_entry(
                    &guid,
                    &rel_str,
                    path,
                    &ext,
                    &meta_val,
                    &mut seen_scripted_guids,
                    &mut pending_scripted,
                );
                if ext == "shadersubgraph" {
                    continue;
                }
            }

            // Check if this asset uses a custom `ScriptedImporter` in its `.meta` (for example custom
            // certificate/key or data importers producing ScriptableObjects). UI Toolkit text assets
            // (`.tss`, `.uss`, `.uxml`) are parsed directly from raw text at runtime by `UiImporters`.
            if !unbound_assets::texture::EXTENSIONS.contains(&ext.as_str())
                && !is_model_asset_ext(&ext)
                && ext != "mat"
                && ext != "prefab"
                && !is_yaml_doc_asset_ext(&ext)
                && !is_font_asset_ext(&ext)
                && !is_audio_asset_ext(&ext)
                && !is_shader_asset_ext(&ext)
                && !is_compute_asset_ext(&ext)
                && !crate::desktop_pack_helpers::is_ui_toolkit_text_path(&rel_str)
                && let Some(si) = meta_val.get("ScriptedImporter")
                && let Some(script_ref) = si.get("script").and_then(|v| v.as_ref())
                && !script_ref.guid.is_zero()
            {
                if seen_scripted_guids.insert(guid.clone()) {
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
                }
                continue;
            }

            let job = QueuedIosAsset {
                path: path.clone(),
                rel_str,
                ext,
                guid,
                meta_val,
                main_file_id,
                resource_path,
            };
            if unbound_assets::texture::EXTENSIONS.contains(&job.ext.as_str()) {
                texture_jobs.push(job);
            } else if is_model_asset_ext(&job.ext) {
                wave_models.push(job);
            } else if job.ext == "mat" || job.ext == "prefab" || is_yaml_doc_asset_ext(&job.ext) {
                yaml_doc_jobs.push(job);
            } else if is_text_asset_ext(&job.ext)
                || is_font_asset_ext(&job.ext)
                || is_audio_asset_ext(&job.ext)
                || is_shader_asset_ext(&job.ext)
                || is_compute_asset_ext(&job.ext)
            {
                raw_copy_jobs.push(job);
            }
        }

        if wave_models.is_empty() {
            break;
        }

        let model_results = run_parallel_grouped_by_key(
            wave_models,
            |job| job.guid.clone(),
            |job| {
                let strip_decision = unbound_yaml::Guid::parse(&job.guid)
                    .map(|g| mesh_strip_plan.decision_for(g, &job.rel_str))
                    .unwrap_or_else(ModelStripDecision::keep_all);
                let res = pack_single_model_output(
                    &job.path,
                    &job.guid,
                    &job.rel_str,
                    &job.meta_val,
                    &project.version,
                    &asset_db,
                    &db_fingerprint,
                    &models_out,
                    Some(&model_cache_dir),
                    vertex_channel_compression_mask,
                    strip_decision,
                );
                (job, res)
            },
        );

        for (job, res) in model_results {
            match res {
                Err(err) => {
                    tracing::warn!("skipping iOS model {}: {err:#}", job.rel_str);
                }
                Ok(Some(out)) => {
                    summary.model_count += 1;
                    summary.packed_doc_count += 1;
                    if out.cache_hit {
                        summary.model_cache_hits += 1;
                    }
                    if !out.doc_rel.is_empty() {
                        expected_model_files.insert(PathBuf::from(format!("{}.umesh", job.guid)));
                        model_umesh_hashes.insert(job.guid.clone(), out.umesh_blake3);
                    }
                    let main_fid = if out.main_file_id != 0 {
                        out.main_file_id
                    } else {
                        job.main_file_id
                    };
                    enqueue_discovered_model_guids(
                        &out.ref_guids,
                        &guid_map,
                        &project_settings_root,
                        &mut summary.reachable_guids,
                        &mut seen_files,
                        &mut worklist,
                        &mut discovered_shaders,
                        &mut discovered_shaders_set,
                    );
                    register_packed_asset(
                        &mut res_index,
                        &mut summary,
                        job.guid,
                        job.rel_str,
                        "model",
                        main_fid,
                        None,
                        out.doc_rel,
                        String::new(),
                        job.resource_path,
                    );
                }
                Ok(None) => {
                    register_packed_asset(
                        &mut res_index,
                        &mut summary,
                        job.guid,
                        job.rel_str,
                        "model",
                        job.main_file_id,
                        None,
                        String::new(),
                        String::new(),
                        job.resource_path,
                    );
                }
            }
        }
    }

    // Pack all discovered textures (ASTC / RGBA16F / RGBA8) in parallel, merging in deterministic
    // discovery order.
    let texture_results = run_parallel_grouped_by_key(
        texture_jobs,
        |job| job.guid.clone(),
        |job| {
            let res = pack_single_texture_output(
                &job.path,
                &job.guid,
                &job.meta_val,
                tex_ctx,
                &tex_out,
                Some(&tex_cache_dir),
            );
            (job, res)
        },
    );
    for (job, res) in texture_results {
        match res {
            Err(err) => {
                tracing::warn!("skipping iOS texture {}: {err:#}", job.rel_str);
            }
            Ok(out_opt) => {
                if let Some(out) = out_opt {
                    apply_packed_texture_output(&job.guid, out, &mut index, &mut summary);
                }
                expected_tex_files.insert(PathBuf::from(format!("{}.utex", job.guid)));
                register_packed_asset(
                    &mut res_index,
                    &mut summary,
                    job.guid,
                    job.rel_str,
                    "texture",
                    job.main_file_id,
                    None,
                    String::new(),
                    String::new(),
                    job.resource_path,
                );
            }
        }
    }

    // Pack all discovered YAML docs (`.mat`, `.prefab`, `.asset`, `.controller`, etc.) in
    // parallel now that all `.umesh` model containers are finalized on disk.
    struct PackedYamlJobOutcome {
        packed_kind: Option<&'static str>,
        main_file_id: i64,
        main_name: Option<String>,
        doc_rel: String,
        raw_rel: String,
        expected_doc_file: Option<PathBuf>,
        expected_raw_file: Option<PathBuf>,
        material_meta: Option<PackedIosMaterialMeta>,
        serialize_reference_types: Vec<(String, String)>,
        packed_doc: bool,
        doc_cache_hit: bool,
    }

    let validate_fp: Option<String> = editor_hooks
        .as_deref()
        .and_then(|h| h.validate_scripts_fingerprint().map(str::to_owned));
    let validate_fp_ref = validate_fp.as_deref();

    let apply_packed_yaml_doc_result =
        |job: &QueuedIosAsset, doc_res: PackedYamlDocResult, outcome: &mut PackedYamlJobOutcome| {
            outcome.packed_doc = true;
            outcome.doc_cache_hit = doc_res.cache_hit;
            outcome.expected_doc_file = Some(PathBuf::from(format!("{}.udoc", job.guid)));
            outcome.doc_rel = format!("docs/{}.udoc", job.guid);
            if job.ext == "mat" {
                outcome.material_meta = doc_res.material_meta;
                outcome.packed_kind = Some("yaml");
            } else if job.ext == "prefab" {
                if doc_res.main_file_id != 0 {
                    outcome.main_file_id = doc_res.main_file_id;
                }
                outcome.main_name = doc_res.main_name;
                outcome.serialize_reference_types = doc_res.serialize_reference_types;
                outcome.packed_kind = Some("prefab");
            } else {
                outcome.serialize_reference_types = doc_res.serialize_reference_types;
                outcome.packed_kind = Some("yaml");
                if doc_res.is_lighting_data {
                    let raw_file = raw_out.join(format!("{}.bin", job.guid));
                    let compacted = compact_lighting_data_file_cached(
                        &job.path,
                        &doc_cache_dir,
                        file_hash_memo.get_or_hash(&job.path).as_deref(),
                    );
                    let src_for_raw = compacted
                        .as_ref()
                        .map(|c| c.path.as_path())
                        .unwrap_or(job.path.as_path());
                    if copy_file_if_changed(src_for_raw, &raw_file).is_ok() {
                        outcome.expected_raw_file =
                            Some(PathBuf::from(format!("{}.bin", job.guid)));
                        outcome.raw_rel = format!("raw/{}.bin", job.guid);
                        if compacted.is_some() {
                            // Pure LightingData/LightProbes compacted to ULGD: do not also ship a
                            // bloated `.udoc` copy in the iOS app bundle.
                            outcome.packed_doc = false;
                            outcome.expected_doc_file = None;
                            outcome.doc_rel.clear();
                            outcome.packed_kind = Some("binary-asset");
                        }
                    }
                }
            }
        };

    enum YamlJobPhase1 {
        Ready(QueuedIosAsset, PackedYamlJobOutcome),
        Pending(QueuedIosAsset, PendingIosYamlDoc),
    }

    let yaml_phase1_results = run_parallel_grouped_by_key(
        yaml_doc_jobs,
        |job| job.guid.clone(),
        |job| -> Result<YamlJobPhase1> {
            let out_file = docs_out.join(format!("{}.udoc", job.guid));
            let mut outcome = PackedYamlJobOutcome {
                packed_kind: None,
                main_file_id: job.main_file_id,
                main_name: None,
                doc_rel: String::new(),
                raw_rel: String::new(),
                expected_doc_file: None,
                expected_raw_file: None,
                material_meta: None,
                serialize_reference_types: Vec::new(),
                packed_doc: false,
                doc_cache_hit: false,
            };

            // Fast-path binary SerializedFile or YAML lighting assets (e.g. `LightingData.asset`)
            // directly into compact `ULGD` raw payloads without emitting a bloated `.udoc` copy.
            if job.ext == "asset"
                && looks_like_lighting_or_probes_asset(&job.path)
                && let Some(compacted) = compact_lighting_data_file_cached(
                    &job.path,
                    &doc_cache_dir,
                    file_hash_memo.get_or_hash(&job.path).as_deref(),
                )
            {
                let raw_file = raw_out.join(format!("{}.bin", job.guid));
                let _ = copy_file_if_changed(&compacted.path, &raw_file)?;
                outcome.expected_raw_file = Some(PathBuf::from(format!("{}.bin", job.guid)));
                outcome.raw_rel = format!("raw/{}.bin", job.guid);
                outcome.packed_kind = Some("binary-asset");
                return Ok(YamlJobPhase1::Ready(job, outcome));
            }

            match prepare_cached_yaml_doc(
                &doc_loader,
                &job.path,
                &job.guid,
                &job.rel_str,
                &job.ext,
                &out_file,
                &doc_cache_dir,
                &guid_map,
                &alias_to_primary_guid,
                &models_out,
                &model_umesh_hashes,
                &file_hash_memo,
                validate_fp_ref,
            )? {
                Some(PreparedIosYamlDoc::Hit(doc_res)) => {
                    apply_packed_yaml_doc_result(&job, doc_res, &mut outcome);
                    Ok(YamlJobPhase1::Ready(job, outcome))
                }
                Some(PreparedIosYamlDoc::Miss(pending)) => Ok(YamlJobPhase1::Pending(job, pending)),
                None => {
                    if job.ext == "mat" {
                        outcome.material_meta = parse_unity_material(&job.path).ok();
                    } else if job.ext == "asset"
                        && let Ok(bytes) = fs::read(&job.path)
                        && unbound_bundle::serialized::looks_like_binary_header(
                            &bytes,
                            bytes.len() as u64,
                        )
                        && unbound_bundle::serialized::SerializedFile::parse(&bytes).is_ok()
                    {
                        // Binary SerializedFile `.asset` (e.g. `LightingData.asset`, binary
                        // `LightProbes`) cannot parse as YAML; compact to `ULGD` when lossless
                        // and smaller, else pack raw bytes so iOS `lighting-data` decodes them.
                        let raw_file = raw_out.join(format!("{}.bin", job.guid));
                        let compacted = crate::pack::docs::try_compact_lighting_data_asset(&bytes);
                        let packed_bytes = compacted.as_deref().unwrap_or(&bytes);
                        let _ = write_bytes_if_changed(&raw_file, packed_bytes)?;
                        outcome.expected_raw_file =
                            Some(PathBuf::from(format!("{}.bin", job.guid)));
                        outcome.raw_rel = format!("raw/{}.bin", job.guid);
                        outcome.packed_kind = Some("binary-asset");
                    }
                    Ok(YamlJobPhase1::Ready(job, outcome))
                }
            }
        },
    );

    let mut yaml_phase1: Vec<YamlJobPhase1> = Vec::with_capacity(yaml_phase1_results.len());
    for res in yaml_phase1_results {
        yaml_phase1.push(res?);
    }

    if let Some(hooks) = editor_hooks.as_deref_mut() {
        let mut candidates: Vec<crate::pack::validate::ValidationCandidate<'_>> = Vec::new();
        for item in &mut yaml_phase1 {
            if let YamlJobPhase1::Pending(job, pending) = item
                && job.ext != "mat"
            {
                let kind = if job.ext == "prefab" {
                    "prefab"
                } else {
                    "yaml"
                };
                candidates.push(crate::pack::validate::ValidationCandidate {
                    kind,
                    guid: job.guid.clone(),
                    unity_path: job.rel_str.clone(),
                    docs: &mut pending.docs,
                });
            }
        }
        if !candidates.is_empty() {
            let _ = hooks.validate_documents(&doc_cache_dir, &mut candidates)?;
        }
    }

    let yaml_results = run_parallel_grouped_by_key(
        yaml_phase1,
        |item| match item {
            YamlJobPhase1::Ready(job, _) | YamlJobPhase1::Pending(job, _) => job.guid.clone(),
        },
        |item| -> Result<(QueuedIosAsset, PackedYamlJobOutcome)> {
            match item {
                YamlJobPhase1::Ready(job, outcome) => Ok((job, outcome)),
                YamlJobPhase1::Pending(job, pending) => {
                    let mut outcome = PackedYamlJobOutcome {
                        packed_kind: None,
                        main_file_id: job.main_file_id,
                        main_name: None,
                        doc_rel: String::new(),
                        raw_rel: String::new(),
                        expected_doc_file: None,
                        expected_raw_file: None,
                        material_meta: None,
                        serialize_reference_types: Vec::new(),
                        packed_doc: false,
                        doc_cache_hit: false,
                    };
                    let doc_res = finalize_cached_yaml_doc(
                        pending,
                        &guid_map,
                        &alias_to_primary_guid,
                        &models_out,
                        &model_umesh_hashes,
                        &file_hash_memo,
                    )?;
                    apply_packed_yaml_doc_result(&job, doc_res, &mut outcome);
                    Ok((job, outcome))
                }
            }
        },
    );
    for entry in yaml_results {
        let (job, outcome) = entry?;
        if outcome.packed_doc {
            summary.packed_doc_count += 1;
            if outcome.doc_cache_hit {
                summary.doc_cache_hits += 1;
            }
        }
        if let Some(mat) = outcome.material_meta {
            index.materials.insert(job.guid.clone(), mat);
            summary.material_count += 1;
        }
        summary
            .serialize_reference_types
            .extend(outcome.serialize_reference_types);
        if let Some(f) = outcome.expected_doc_file {
            expected_doc_files.insert(f);
        }
        if let Some(f) = outcome.expected_raw_file {
            expected_raw_files.insert(f);
        }
        if let Some(kind) = outcome.packed_kind {
            register_packed_asset(
                &mut res_index,
                &mut summary,
                job.guid,
                job.rel_str,
                kind,
                outcome.main_file_id,
                outcome.main_name,
                outcome.doc_rel,
                outcome.raw_rel,
                job.resource_path,
            );
        }
    }

    // Copy text, font, audio, shader, and compute assets in parallel, merging deterministically.
    struct PackedRawJobOutcome {
        packed_kind: Option<&'static str>,
        main_file_id: i64,
        raw_rel: String,
        expected_raw_file: Option<PathBuf>,
        expected_font_file: Option<PathBuf>,
        expected_audio_file: Option<PathBuf>,
    }

    let has_reachability = walk.reachable.is_some();
    let raw_results = run_parallel_grouped_by_key(
        raw_copy_jobs,
        |job| job.guid.clone(),
        |job| {
            let mut outcome = PackedRawJobOutcome {
                packed_kind: None,
                main_file_id: job.main_file_id,
                raw_rel: String::new(),
                expected_raw_file: None,
                expected_font_file: None,
                expected_audio_file: None,
            };
            if is_text_asset_ext(&job.ext) {
                let out_file = raw_out.join(format!("{}.bin", job.guid));
                if copy_file_if_changed(&job.path, &out_file).is_ok() {
                    outcome.expected_raw_file = Some(PathBuf::from(format!("{}.bin", job.guid)));
                    outcome.raw_rel = format!("raw/{}.bin", job.guid);
                    outcome.packed_kind = Some(text_asset_kind(&job.ext));
                }
            } else if is_font_asset_ext(&job.ext) {
                let out_file = fonts_out.join(format!("{}.{}", job.guid, job.ext));
                if copy_file_if_changed(&job.path, &out_file).is_ok() {
                    outcome.expected_font_file =
                        Some(PathBuf::from(format!("{}.{}", job.guid, job.ext)));
                    outcome.raw_rel = format!("fonts/{}.{}", job.guid, job.ext);
                    outcome.packed_kind = Some("font");
                }
            } else if is_audio_asset_ext(&job.ext) {
                if let Ok(meta) = fs::metadata(&job.path) {
                    if should_pack_audio_bytes(
                        has_reachability,
                        job.resource_path.is_some(),
                        meta.len(),
                    ) {
                        let out_file = audio_out.join(format!("{}.{}", job.guid, job.ext));
                        if copy_file_if_changed(&job.path, &out_file).is_ok() {
                            outcome.expected_audio_file =
                                Some(PathBuf::from(format!("{}.{}", job.guid, job.ext)));
                            outcome.raw_rel = format!("audio/{}.{}", job.guid, job.ext);
                        }
                    }
                    outcome.packed_kind = Some("audio");
                }
            } else if is_shader_asset_ext(&job.ext) {
                outcome.main_file_id = 4_800_000;
                outcome.packed_kind = Some("shader");
            } else if is_compute_asset_ext(&job.ext) {
                let out_file = raw_out.join(format!("{}.bin", job.guid));
                if copy_file_if_changed(&job.path, &out_file).is_ok() {
                    outcome.expected_raw_file = Some(PathBuf::from(format!("{}.bin", job.guid)));
                    outcome.raw_rel = format!("raw/{}.bin", job.guid);
                    outcome.main_file_id = 7_200_000;
                    outcome.packed_kind = Some("compute");
                }
            }
            (job, outcome)
        },
    );
    for (job, outcome) in raw_results {
        if let Some(f) = outcome.expected_raw_file {
            expected_raw_files.insert(f);
        }
        if let Some(f) = outcome.expected_font_file {
            expected_font_files.insert(f);
        }
        if let Some(f) = outcome.expected_audio_file {
            expected_audio_files.insert(f);
        }
        if let Some(kind) = outcome.packed_kind {
            register_packed_asset(
                &mut res_index,
                &mut summary,
                job.guid,
                job.rel_str,
                kind,
                outcome.main_file_id,
                None,
                String::new(),
                outcome.raw_rel,
                job.resource_path,
            );
        }
    }

    // Ensure every non-Editor/non-Tests `.shadergraph` and `.shadersubgraph` asset across the
    // project and packages is baked into `generated-shaders/` before `precompile_project_shaders`
    // runs — even when referenced solely from Addressables bundles rather than `EditorBuildSettings`
    // scenes (which are the only roots in `walk.reachable`).
    let mut extra_shadergraphs: BTreeSet<PathBuf> = BTreeSet::new();
    for p in &discovered_shaders {
        if p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| is_shadergraph_ext(&e.to_ascii_lowercase()))
        {
            extra_shadergraphs.insert(p.clone());
        }
    }
    for p in guid_map.values() {
        if p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| is_shadergraph_ext(&e.to_ascii_lowercase()))
        {
            extra_shadergraphs.insert(p.clone());
        }
    }
    for sg_path in extra_shadergraphs {
        if !sg_path.is_file() {
            continue;
        }
        let rel_str = path_to_unity_rel
            .get(&sg_path)
            .cloned()
            .or_else(|| {
                sg_path
                    .strip_prefix(&project.root)
                    .ok()
                    .map(|r| r.to_string_lossy().replace('\\', "/"))
            })
            .unwrap_or_default();
        if rel_str.is_empty()
            || crate::asset_discovery::has_editor_segment(&rel_str)
            || crate::asset_discovery::has_test_segment(&rel_str, false)
            || rel_str.split('/').any(|seg| seg.ends_with('~'))
        {
            continue;
        }
        let Some(ext) = sg_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
        else {
            continue;
        };
        let (guid, meta_val) = read_asset_guid_and_meta(&sg_path, &rel_str)?;
        queue_shadergraph_scripted_entry(
            &guid,
            &rel_str,
            &sg_path,
            &ext,
            &meta_val,
            &mut seen_scripted_guids,
            &mut pending_scripted,
        );
        if ext == "shadergraph" && !res_index.assets.contains_key(&guid) {
            res_index.assets.insert(
                guid.clone(),
                PackedIosAssetEntry {
                    guid,
                    path: rel_str,
                    kind: "shader".to_string(),
                    main_file_id: 4_800_000,
                    main_name: None,
                    doc_path: String::new(),
                    raw_path: String::new(),
                },
            );
        }
    }

    if !pending_scripted.is_empty() {
        let imported_map = if let Some(hooks) = editor_hooks.as_deref_mut() {
            let reqs: Vec<ScriptedIosAssetRequest> =
                pending_scripted.iter().map(|p| p.req.clone()).collect();
            hooks.import_scripted(&reqs).unwrap_or_default()
        } else {
            BTreeMap::new()
        };
        let mut extra_guids: Vec<unbound_yaml::Guid> = Vec::new();
        for item in pending_scripted {
            if is_shadergraph_ext(&item.ext) {
                // `.shadergraph` entries are already registered as `kind = "shader"` above;
                // importing them via the scripted callback only populates `generated-shaders/`.
                continue;
            }
            let guid = item.req.guid;
            let rel_str = item.req.path;
            let mut packed_kind: Option<&'static str> = None;
            let mut doc_rel = String::new();
            let mut raw_rel = String::new();
            let mut main_file_id = 0i64;

            if let Some((fid, yaml)) = imported_map.get(&guid)
                && let Ok(mut docs) = unbound_yaml::parse_documents(yaml)
                && !docs.is_empty()
            {
                extra_guids.clear();
                crate::asset_discovery::scan_guid_references(yaml.as_bytes(), &mut extra_guids);
                for eg in &extra_guids {
                    summary
                        .reachable_guids
                        .insert(eg.to_string().to_ascii_lowercase());
                }
                collect_serialize_reference_types(&docs, &mut summary.serialize_reference_types);
                unbound_scene::strip_standalone_editor_fields_with_guid(&mut docs, Some(&guid));
                let bin = unbound_bundle::udoc::encode(&unbound_scene::encode_documents(&docs))?;
                let _ = write_bytes_if_changed(&docs_out.join(format!("{guid}.udoc")), &bin)?;
                expected_doc_files.insert(PathBuf::from(format!("{guid}.udoc")));
                doc_rel = format!("docs/{guid}.udoc");
                main_file_id = *fid;
                summary.packed_doc_count += 1;
                packed_kind = Some("yaml");
            } else if is_text_asset_ext(&item.ext)
                && copy_file_if_changed(&item.src_path, &raw_out.join(format!("{guid}.bin")))
                    .is_ok()
            {
                expected_raw_files.insert(PathBuf::from(format!("{guid}.bin")));
                raw_rel = format!("raw/{guid}.bin");
                packed_kind = Some(text_asset_kind(&item.ext));
            }

            if let Some(kind) = packed_kind {
                res_index.assets.insert(
                    guid.clone(),
                    PackedIosAssetEntry {
                        guid: guid.clone(),
                        path: rel_str.clone(),
                        kind: kind.to_string(),
                        main_file_id,
                        main_name: None,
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

    // Pack enabled build scenes (or discovered `.unity` scenes when none are listed in
    // `EditorBuildSettings.asset`) into compact `YBinary` `.udoc` files in parallel so
    // `Unbound.IosHost` and `SceneManager.LoadScene*` instantiate scenes with full
    // prefab/UI/serialized-field fidelity.
    let mut scene_jobs: Vec<(usize, &str, &Path, String)> = Vec::new();
    for (idx, (scene_rel, src)) in discovered_scenes.iter().enumerate() {
        if !src.is_file() {
            continue;
        }
        let (guid, _) = read_asset_guid_and_meta(src, scene_rel)?;
        scene_jobs.push((idx, scene_rel.as_str(), src.as_path(), guid));
    }
    enum SceneJobPhase1<'a> {
        Ready(
            usize,
            &'a str,
            &'a Path,
            String,
            String,
            Option<PackedYamlDocResult>,
        ),
        Pending(usize, &'a str, &'a Path, String, String, PendingIosYamlDoc),
    }

    let scene_phase1_results: Vec<Result<SceneJobPhase1<'_>>> = scene_jobs
        .into_par_iter()
        .map(|(idx, scene_rel, src, guid)| {
            let rel_doc = format!("scenes/{idx}.udoc");
            let out_file = unbound_data_dir.join(&rel_doc);
            match prepare_cached_yaml_doc(
                &doc_loader,
                src,
                &guid,
                scene_rel,
                "unity",
                &out_file,
                &doc_cache_dir,
                &guid_map,
                &alias_to_primary_guid,
                &models_out,
                &model_umesh_hashes,
                &file_hash_memo,
                validate_fp_ref,
            )? {
                Some(PreparedIosYamlDoc::Hit(doc_res)) => Ok(SceneJobPhase1::Ready(
                    idx,
                    scene_rel,
                    src,
                    guid,
                    rel_doc,
                    Some(doc_res),
                )),
                Some(PreparedIosYamlDoc::Miss(pending)) => Ok(SceneJobPhase1::Pending(
                    idx, scene_rel, src, guid, rel_doc, pending,
                )),
                None => Ok(SceneJobPhase1::Ready(
                    idx, scene_rel, src, guid, rel_doc, None,
                )),
            }
        })
        .collect();
    let mut scene_phase1: Vec<SceneJobPhase1<'_>> = Vec::with_capacity(scene_phase1_results.len());
    for res in scene_phase1_results {
        scene_phase1.push(res?);
    }

    if let Some(hooks) = editor_hooks.as_deref_mut() {
        let mut candidates: Vec<crate::pack::validate::ValidationCandidate<'_>> = Vec::new();
        for item in &mut scene_phase1 {
            if let SceneJobPhase1::Pending(_, scene_rel, _, guid, _, pending) = item {
                candidates.push(crate::pack::validate::ValidationCandidate {
                    kind: "scene",
                    guid: guid.clone(),
                    unity_path: (*scene_rel).to_string(),
                    docs: &mut pending.docs,
                });
            }
        }
        if !candidates.is_empty() {
            let _ = hooks.validate_documents(&doc_cache_dir, &mut candidates)?;
        }
    }

    let scene_results: Vec<
        Result<(
            usize,
            &str,
            &Path,
            String,
            String,
            Option<PackedYamlDocResult>,
        )>,
    > = scene_phase1
        .into_par_iter()
        .map(|item| match item {
            SceneJobPhase1::Ready(idx, scene_rel, src, guid, rel_doc, doc_res) => {
                Ok((idx, scene_rel, src, guid, rel_doc, doc_res))
            }
            SceneJobPhase1::Pending(idx, scene_rel, src, guid, rel_doc, pending) => {
                let doc_res = finalize_cached_yaml_doc(
                    pending,
                    &guid_map,
                    &alias_to_primary_guid,
                    &models_out,
                    &model_umesh_hashes,
                    &file_hash_memo,
                )?;
                Ok((idx, scene_rel, src, guid, rel_doc, Some(doc_res)))
            }
        })
        .collect();
    for entry in scene_results {
        let (idx, scene_rel, src, guid, rel_doc, doc_res) = entry?;
        if let Some(doc_res) = doc_res {
            summary.packed_doc_count += 1;
            if doc_res.cache_hit {
                summary.doc_cache_hits += 1;
            }
            summary
                .serialize_reference_types
                .extend(doc_res.serialize_reference_types);
            expected_scene_files.insert(PathBuf::from(format!("{idx}.udoc")));
            let name = src
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Scene")
                .to_string();
            res_index.scenes.push(PackedIosSceneEntry {
                name,
                path: scene_rel.replace('\\', "/"),
                guid,
                build_index: idx as i32,
                doc_path: rel_doc,
            });
        }
    }

    for (guid, file_id) in merged_preloaded {
        res_index
            .preloaded_assets
            .push(PackedIosPreloadedAsset { guid, file_id });
    }

    res_index.resources.sort_by(|a, b| {
        a.resource_path
            .cmp(&b.resource_path)
            .then(a.asset_path.cmp(&b.asset_path))
            .then(a.guid.cmp(&b.guid))
    });

    // Register `unbound-compat.json` GUID aliases in the packed iOS texture, material, sprite,
    // and resource indices so original Unity GUIDs resolve identically to the clean-room GUIDs.
    let mut sprite_alias_additions: Vec<(String, PackedIosSpriteMeta)> = Vec::new();
    for (alias_guid, target_asset) in asset_db.guid_aliases() {
        let orig_key = target_asset.guid.to_string().to_ascii_lowercase();
        let alias_key = alias_guid.to_string().to_ascii_lowercase();
        if orig_key == alias_key {
            continue;
        }
        if let Some(tex) = index.textures.get(&orig_key).cloned() {
            index.textures.entry(alias_key.clone()).or_insert(tex);
        }
        if let Some(mat) = index.materials.get(&orig_key).cloned() {
            index.materials.entry(alias_key.clone()).or_insert(mat);
        }
        let sprite_prefix = format!("{orig_key}:");
        for (k, sp) in index.sprites.range(sprite_prefix.clone()..) {
            let Some(rest) = k.strip_prefix(&sprite_prefix) else {
                break;
            };
            sprite_alias_additions.push((format!("{alias_key}:{rest}"), sp.clone()));
        }
        if let Some(asset_entry) = res_index.assets.get(&orig_key).cloned() {
            res_index.assets.entry(alias_key).or_insert(asset_entry);
        }
    }
    for (k, sp) in sprite_alias_additions {
        index.sprites.entry(k).or_insert(sp);
    }

    // Write asset index JSON only if changed so mtime is preserved across incremental builds.
    let _ = write_str_if_changed(
        &assets_out.join("index.json"),
        &serde_json::to_string_pretty(&index)?,
    )?;
    // Record declared `Shader "<name>"` names, `.shader.meta` GUIDs, and stripped ShaderLab pass
    // headers from project and package `.shader` files discovered via `AssetDb`.
    let parsed_shaders: Vec<Option<(String, Option<String>, Option<String>)>> = discovered_shaders
        .par_iter()
        .map(|shader_path| {
            let ext_lower = shader_path
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if ext_lower == "shadergraph" {
                let text_opt = fs::read_to_string(shader_path).ok();
                let name = crate::shader_precompile::declared_shadergraph_name_from_text(
                    shader_path,
                    text_opt.as_deref(),
                )
                .unwrap_or_else(|| "Shader Graphs/Graph".to_string());
                let header = text_opt
                    .as_deref()
                    .map(|text| synthesize_shadergraph_header(&name, text));
                let meta_path = PathBuf::from(format!("{}.meta", shader_path.display()));
                let guid = fs::read_to_string(&meta_path)
                    .ok()
                    .and_then(|meta_text| extract_meta_guid(&meta_text));
                return Some((name, header, guid));
            }
            if ext_lower != "shader" {
                return None;
            }
            let text = fs::read_to_string(shader_path).ok()?;
            let name = unbound_shaders::shader_tags::declared_shader_name(&text)?;
            let name = name.trim();
            if name.is_empty() {
                return None;
            }
            let header = Some(compact_shaderlab_header(&text));
            let meta_path = PathBuf::from(format!("{}.meta", shader_path.display()));
            let guid = fs::read_to_string(&meta_path)
                .ok()
                .and_then(|meta_text| extract_meta_guid(&meta_text));
            Some((name.to_string(), header, guid))
        })
        .collect();
    let mut shader_names: BTreeSet<String> = BTreeSet::new();
    let mut shader_guids: BTreeMap<String, String> = BTreeMap::new();
    let mut shader_headers: BTreeMap<String, String> = BTreeMap::new();
    for entry in parsed_shaders.into_iter().flatten() {
        let (name, header, guid) = entry;
        shader_names.insert(name.clone());
        if let Some(hdr) = header {
            shader_headers.entry(name.clone()).or_insert(hdr);
        }
        if let Some(g) = guid {
            shader_guids.insert(g, name);
        }
    }
    for (alias_guid, target_asset) in asset_db.guid_aliases() {
        let orig_key = target_asset.guid.to_string().to_ascii_lowercase();
        let alias_key = alias_guid.to_string().to_ascii_lowercase();
        if let Some(name) = shader_guids.get(&orig_key).cloned() {
            shader_guids.entry(alias_key).or_insert(name);
        }
    }
    res_index.shader_names = shader_names.into_iter().collect();
    res_index.shader_guids = shader_guids;
    res_index.shader_headers = shader_headers;
    res_index.project_settings =
        stage_ios_project_settings(project, unbound_data_dir, &mut expected_ps_files)?;

    // Prune any stale files left behind from deleted or excluded assets in owned subdirectories.
    let mut pruned = 0usize;
    pruned += prune_directory_to_expected(&tex_out, &expected_tex_files, false)?;
    pruned += prune_directory_to_expected(&models_out, &expected_model_files, false)?;
    pruned += prune_directory_to_expected(&docs_out, &expected_doc_files, false)?;
    pruned += prune_directory_to_expected(&raw_out, &expected_raw_files, false)?;
    pruned += prune_directory_to_expected(&fonts_out, &expected_font_files, false)?;
    pruned += prune_directory_to_expected(&audio_out, &expected_audio_files, false)?;
    if write_resources_json {
        pruned += prune_directory_to_expected(&scenes_out, &expected_scene_files, false)?;
    }
    pruned += prune_directory_to_expected(
        &unbound_data_dir.join("ProjectSettings"),
        &expected_ps_files,
        true,
    )?;
    summary.pruned_files = pruned;

    if write_resources_json {
        let _ = write_str_if_changed(
            &unbound_data_dir.join("resources.json"),
            &serde_json::to_string_pretty(&res_index)?,
        )?;
    }

    Ok((summary, res_index))
}

/// Reconciles an in-memory `PackedIosResourcesIndex` against the precompiled `shaders.ushader`
/// bundle so callers can write `Data/unbound/resources.json` once without clobbering its mtime.
pub(crate) fn reconcile_ios_shader_bundle_in_memory(
    res_index: &mut PackedIosResourcesIndex,
    shader_bundle_path: &Path,
) -> Result<()> {
    merge_precompiled_shader_headers(shader_bundle_path, &mut res_index.shader_headers)?;

    let base_to_hashed = crate::desktop_pack_helpers::build_hashed_shader_name_map(
        res_index.shader_headers.keys().map(String::as_str),
    );
    if !base_to_hashed.is_empty() {
        let mut stubs_to_remove: BTreeSet<String> = BTreeSet::new();
        for (guid, shader_name) in res_index.shader_guids.iter_mut() {
            if let Some(compiled_name) = base_to_hashed.get(shader_name.as_str()) {
                let is_shadergraph = res_index
                    .assets
                    .get(guid)
                    .is_some_and(|a| a.path.to_ascii_lowercase().ends_with(".shadergraph"));
                if is_shadergraph {
                    stubs_to_remove.insert(shader_name.clone());
                    *shader_name = compiled_name.clone();
                    if let Some(asset) = res_index.assets.get_mut(guid) {
                        asset.main_name = Some(compiled_name.clone());
                    }
                }
            }
        }
        for stub in &stubs_to_remove {
            res_index.shader_headers.remove(stub);
        }
        let mut names: BTreeSet<String> = std::mem::take(&mut res_index.shader_names)
            .into_iter()
            .filter(|n| !stubs_to_remove.contains(n))
            .collect();
        for name in res_index.shader_headers.keys() {
            names.insert(name.clone());
        }
        for name in res_index.shader_guids.values() {
            names.insert(name.clone());
        }
        res_index.shader_names = names.into_iter().collect();
    } else {
        let mut names: BTreeSet<String> = std::mem::take(&mut res_index.shader_names)
            .into_iter()
            .collect();
        for name in res_index.shader_headers.keys() {
            names.insert(name.clone());
        }
        res_index.shader_names = names.into_iter().collect();
    }
    Ok(())
}

/// Reconciles `Data/unbound/resources.json` against the precompiled `shaders.ushader` bundle after
/// `precompile_project_shaders` completes:
/// - merges stripped ShaderLab headers for built-in Unity shaders (e.g. `Hidden/TextCore/Distance
///   Field SSD`, `Hidden/Internal-UIRDefault`) and compiled ShaderGraphs so offline `Shader.Find`
///   and material property metadata (such as `_GradientScale`) match the precompiled bundle;
/// - rewrites `.shadergraph` `shader_guids` / `shader_names` / `assets` entries to their compiled
///   content-hashed shader names (`Name#<16hex>`) and removes unhashed stub headers that would
///   shadow the compiled shader at runtime.
#[cfg(test)]
pub(crate) fn reconcile_ios_shader_bundle_into_resources(
    unbound_data_dir: &Path,
    shader_bundle_path: &Path,
) -> Result<()> {
    let resources_path = unbound_data_dir.join("resources.json");
    let raw = fs::read_to_string(&resources_path)
        .with_context(|| format!("reading {}", resources_path.display()))?;
    let mut res_index: PackedIosResourcesIndex = serde_json::from_str(&raw)
        .with_context(|| format!("parsing {}", resources_path.display()))?;
    reconcile_ios_shader_bundle_in_memory(&mut res_index, shader_bundle_path)?;
    let _ = write_str_if_changed(&resources_path, &serde_json::to_string_pretty(&res_index)?)
        .with_context(|| format!("writing {}", resources_path.display()))?;
    Ok(())
}

/// Stages essential `ProjectSettings/*.asset` YAML files into `Data/unbound/ProjectSettings/`
/// and extracts runtime settings (tags, layers, sorting layers, time, color space, transparency
/// sort mode/axis) for `Unbound.IosHost`.
fn stage_ios_project_settings(
    project: &Project,
    unbound_data_dir: &Path,
    expected_ps_files: &mut BTreeSet<PathBuf>,
) -> Result<PackedIosProjectSettings> {
    let src_dir = project.root.join("ProjectSettings");
    let dst_dir = unbound_data_dir.join("ProjectSettings");
    if src_dir.is_dir() {
        fs::create_dir_all(&dst_dir)?;
        for name in ESSENTIAL_PROJECT_SETTINGS_FILES {
            let src = src_dir.join(name);
            if src.is_file() {
                if copy_file_if_changed(&src, &dst_dir.join(name)).is_ok() {
                    expected_ps_files.insert(PathBuf::from(name));
                }
            }
        }
    }

    let mut out = PackedIosProjectSettings {
        tags: project.settings.tags.clone(),
        layers: project.settings.layers.clone(),
        tier_use_hdr: [
            project
                .settings
                .tier_settings(i64::from(crate::execute_method::BUILD_TARGET_GROUP_IOS), 0)
                .hdr,
            project
                .settings
                .tier_settings(i64::from(crate::execute_method::BUILD_TARGET_GROUP_IOS), 1)
                .hdr,
            project
                .settings
                .tier_settings(i64::from(crate::execute_method::BUILD_TARGET_GROUP_IOS), 2)
                .hdr,
        ],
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
    out.input_axes = parse_input_manager_axes(&src_dir.join("InputManager.asset"));
    Ok(out)
}

fn parse_input_manager_axes(path: &Path) -> Vec<PackedIosInputAxis> {
    let mut axes = Vec::new();
    if let Ok(docs) = unbound_yaml::reads::read_documents(path)
        && let Some(body) = docs.first().map(|d| &d.body)
        && let Some(seq) = body.get("m_Axes").and_then(unbound_yaml::Value::as_seq)
    {
        for item in seq {
            let name = item
                .get("m_Name")
                .and_then(unbound_yaml::Value::as_str)
                .unwrap_or("")
                .to_string();
            if name.is_empty() {
                continue;
            }
            let str_field = |k: &str| {
                item.get(k)
                    .and_then(unbound_yaml::Value::as_str)
                    .unwrap_or("")
                    .to_string()
            };
            let f32_field = |k: &str| {
                item.get(k)
                    .and_then(unbound_yaml::Value::as_f64)
                    .unwrap_or(0.0) as f32
            };
            let i32_field = |k: &str| {
                item.get(k)
                    .and_then(unbound_yaml::Value::as_i64)
                    .unwrap_or(0) as i32
            };
            let bool_field = |k: &str| {
                item.get(k)
                    .and_then(unbound_yaml::Value::as_i64)
                    .unwrap_or(0)
                    != 0
            };
            axes.push(PackedIosInputAxis {
                name,
                negative: str_field("negativeButton"),
                positive: str_field("positiveButton"),
                alt_negative: str_field("altNegativeButton"),
                alt_positive: str_field("altPositiveButton"),
                gravity: f32_field("gravity"),
                dead: f32_field("dead"),
                sensitivity: f32_field("sensitivity"),
                snap: bool_field("snap"),
                invert: bool_field("invert"),
                kind: i32_field("type"),
                axis: i32_field("axis"),
                joy_num: i32_field("joyNum"),
            });
        }
    }
    axes
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedIosDocSidecar {
    format_version: u32,
    deps: Vec<(String, Option<String>)>,
    udoc_blake3: String,
    main_file_id: i64,
    main_name: Option<String>,
    serialize_reference_types: Vec<(String, String)>,
    material_meta: Option<PackedIosMaterialMeta>,
    is_lighting_data: bool,
}

/// Groups items by `key_fn` (preserving original `0..items.len()` indices) so distinct keys
/// execute concurrently via `rayon` without racing on identical output files, while items sharing
/// a key execute sequentially in original order. Results are returned in exact original order.
fn run_parallel_grouped_by_key<T, K, R, KF, F>(items: Vec<T>, key_fn: KF, work: F) -> Vec<R>
where
    T: Send,
    K: Eq + std::hash::Hash + Send,
    R: Send,
    KF: Fn(&T) -> K,
    F: Fn(T) -> R + Sync + Send,
{
    let total = items.len();
    if total == 0 {
        return Vec::new();
    }
    let mut group_idx: HashMap<K, usize> = HashMap::with_capacity(total);
    let mut groups: Vec<Vec<(usize, T)>> = Vec::with_capacity(total);
    for (idx, item) in items.into_iter().enumerate() {
        let key = key_fn(&item);
        if let Some(&gi) = group_idx.get(&key) {
            groups[gi].push((idx, item));
        } else {
            let gi = groups.len();
            group_idx.insert(key, gi);
            groups.push(vec![(idx, item)]);
        }
    }
    let grouped_results: Vec<Vec<(usize, R)>> = groups
        .into_par_iter()
        .map(|group| {
            group
                .into_iter()
                .map(|(idx, item)| (idx, work(item)))
                .collect()
        })
        .collect();
    let mut results: Vec<(usize, R)> = Vec::with_capacity(total);
    for group in grouped_results {
        results.extend(group);
    }
    results.sort_unstable_by_key(|(idx, _)| *idx);
    results.into_iter().map(|(_, r)| r).collect()
}

struct FileHashMemo(RwLock<HashMap<PathBuf, Option<String>>>);

impl FileHashMemo {
    fn new() -> Self {
        Self(RwLock::new(HashMap::new()))
    }

    fn get_or_hash(&self, path: &Path) -> Option<String> {
        if let Ok(guard) = self.0.read()
            && let Some(existing) = guard.get(path)
        {
            return existing.clone();
        }
        let computed = blake3_file_hex(path).ok();
        if let Ok(mut guard) = self.0.write() {
            guard.insert(path.to_path_buf(), computed.clone());
        }
        computed
    }
}

#[derive(Debug, Clone)]
struct PackedYamlDocResult {
    main_file_id: i64,
    main_name: Option<String>,
    serialize_reference_types: Vec<(String, String)>,
    material_meta: Option<PackedIosMaterialMeta>,
    is_lighting_data: bool,
    cache_hit: bool,
}

fn resolve_doc_dep_hash(
    dep_guid: &str,
    guid_map: &BTreeMap<String, PathBuf>,
    alias_to_primary_guid: &HashMap<String, String>,
    models_out: &Path,
    model_umesh_hashes: &HashMap<String, String>,
    file_hash_memo: &FileHashMemo,
) -> Option<String> {
    let dep_path = guid_map.get(dep_guid)?;
    if !dep_path.is_file() {
        return None;
    }
    let fname = dep_path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let ext = dep_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if is_model_asset_ext(&ext) {
        let umesh_guid = alias_to_primary_guid
            .get(dep_guid)
            .map(String::as_str)
            .unwrap_or(dep_guid);
        if let Some(h) = model_umesh_hashes.get(umesh_guid) {
            return Some(format!("{fname}:{h}"));
        }
        let umesh_path = models_out.join(format!("{umesh_guid}.umesh"));
        if umesh_path.is_file() {
            return file_hash_memo
                .get_or_hash(&umesh_path)
                .map(|h| format!("{fname}:{h}"));
        }
        return None;
    }
    file_hash_memo
        .get_or_hash(dep_path)
        .map(|h| format!("{fname}:{h}"))
}

struct PendingIosYamlDoc {
    path: PathBuf,
    guid: String,
    rel_str: String,
    ext: String,
    out_file: PathBuf,
    cached_udoc: PathBuf,
    cached_sidecar: PathBuf,
    docs: Vec<unbound_yaml::Document>,
    deps_opt: Option<Vec<unbound_yaml::Guid>>,
}

enum PreparedIosYamlDoc {
    Hit(PackedYamlDocResult),
    Miss(PendingIosYamlDoc),
}

#[allow(clippy::too_many_arguments)]
fn prepare_cached_yaml_doc<F>(
    loader: &unbound_scene::DocumentLoader<F>,
    path: &Path,
    guid: &str,
    rel_str: &str,
    ext: &str,
    out_file: &Path,
    doc_cache_dir: &Path,
    guid_map: &BTreeMap<String, PathBuf>,
    alias_to_primary_guid: &HashMap<String, String>,
    models_out: &Path,
    model_umesh_hashes: &HashMap<String, String>,
    file_hash_memo: &FileHashMemo,
    validate_fp: Option<&str>,
) -> Result<Option<PreparedIosYamlDoc>>
where
    F: Fn(unbound_yaml::Guid) -> Option<PathBuf> + Send + Sync,
{
    let Some(src_hash) = file_hash_memo.get_or_hash(path) else {
        return Ok(None);
    };

    let mut key_hasher = blake3::Hasher::new();
    key_hasher.update(b"unbound-ios-udoc\0");
    key_hasher.update(&IOS_UDOC_CACHE_VERSION.to_le_bytes());
    key_hasher.update(&unbound_scene::BINARY_FORMAT_VERSION.to_le_bytes());
    key_hasher.update(&unbound_bundle::udoc::UDOC_FORMAT_VERSION.to_le_bytes());
    key_hasher.update(asset_importers_source_identity().as_bytes());
    key_hasher.update(b"\0");
    key_hasher.update(ext.as_bytes());
    key_hasher.update(b"\0");
    key_hasher.update(rel_str.as_bytes());
    key_hasher.update(b"\0");
    key_hasher.update(guid.as_bytes());
    key_hasher.update(b"\0");
    key_hasher.update(src_hash.as_bytes());
    key_hasher.update(b"\0");
    key_hasher.update(validate_fp.unwrap_or("").as_bytes());
    let cache_key = key_hasher.finalize().to_hex().to_string();

    let cached_udoc = doc_cache_dir.join(format!("{cache_key}.udoc"));
    let cached_sidecar = doc_cache_dir.join(format!("{cache_key}.json"));
    if let Ok(sidecar_text) = fs::read_to_string(&cached_sidecar)
        && let Ok(sidecar) = serde_json::from_str::<CachedIosDocSidecar>(&sidecar_text)
        && sidecar.format_version == IOS_UDOC_CACHE_VERSION
        && cached_udoc.is_file()
    {
        let deps_match = sidecar.deps.iter().all(|(dep_guid, expected_hash)| {
            let current = resolve_doc_dep_hash(
                dep_guid,
                guid_map,
                alias_to_primary_guid,
                models_out,
                model_umesh_hashes,
                file_hash_memo,
            );
            &current == expected_hash
        });
        if deps_match {
            let dest_matches = out_file.is_file()
                && blake3_file_hex(out_file).ok().as_deref() == Some(sidecar.udoc_blake3.as_str());
            let cache_valid = if dest_matches {
                true
            } else if blake3_file_hex(&cached_udoc).ok().as_deref()
                == Some(sidecar.udoc_blake3.as_str())
            {
                let _ =
                    sync_file_from_cache_if_changed(&cached_udoc, out_file, &sidecar.udoc_blake3)?;
                true
            } else {
                false
            };
            if cache_valid {
                return Ok(Some(PreparedIosYamlDoc::Hit(PackedYamlDocResult {
                    main_file_id: sidecar.main_file_id,
                    main_name: sidecar.main_name,
                    serialize_reference_types: sidecar.serialize_reference_types,
                    material_meta: sidecar.material_meta,
                    is_lighting_data: sidecar.is_lighting_data,
                    cache_hit: true,
                })));
            }
        }
    }

    let (docs, deps_opt) = match loader.load_with_deps(path) {
        Ok((docs, deps)) if !docs.is_empty() => (docs, Some(deps)),
        _ => {
            let Ok(text) = fs::read_to_string(path) else {
                return Ok(None);
            };
            let Ok(docs) = unbound_yaml::parse_documents(&text) else {
                return Ok(None);
            };
            if docs.is_empty() {
                return Ok(None);
            }
            (docs, None)
        }
    };

    Ok(Some(PreparedIosYamlDoc::Miss(PendingIosYamlDoc {
        path: path.to_path_buf(),
        guid: guid.to_string(),
        rel_str: rel_str.to_string(),
        ext: ext.to_string(),
        out_file: out_file.to_path_buf(),
        cached_udoc,
        cached_sidecar,
        docs,
        deps_opt,
    })))
}

fn finalize_cached_yaml_doc(
    pending: PendingIosYamlDoc,
    guid_map: &BTreeMap<String, PathBuf>,
    alias_to_primary_guid: &HashMap<String, String>,
    models_out: &Path,
    model_umesh_hashes: &HashMap<String, String>,
    file_hash_memo: &FileHashMemo,
) -> Result<PackedYamlDocResult> {
    let (main_file_id, main_name) = if pending.ext == "prefab" {
        extract_prefab_root_info(&pending.rel_str, &pending.docs)
    } else {
        (0, None)
    };

    let material_meta = if pending.ext == "mat" {
        parse_unity_material(&pending.path).ok()
    } else {
        None
    };

    let is_lighting_data = pending.ext == "asset" && is_lighting_or_probes_doc(&pending.docs);

    let mut sr_set = BTreeSet::new();
    if pending.ext != "mat" {
        collect_serialize_reference_types(&pending.docs, &mut sr_set);
    }
    let serialize_reference_types: Vec<(String, String)> = sr_set.into_iter().collect();

    let mut docs = pending.docs;
    unbound_scene::strip_standalone_editor_fields_with_guid(&mut docs, Some(&pending.guid));
    let bin = unbound_bundle::udoc::encode(&unbound_scene::encode_documents(&docs))?;
    let udoc_blake3 = blake3_hex(&bin);
    let _ = write_bytes_if_changed(&pending.out_file, &bin)?;

    if let Some(raw_deps) = pending.deps_opt {
        let mut dep_guids: BTreeSet<String> = BTreeSet::new();
        for g in raw_deps {
            dep_guids.insert(g.to_string().to_ascii_lowercase());
        }
        let deps: Vec<(String, Option<String>)> = dep_guids
            .into_iter()
            .map(|dep_guid| {
                let h = resolve_doc_dep_hash(
                    &dep_guid,
                    guid_map,
                    alias_to_primary_guid,
                    models_out,
                    model_umesh_hashes,
                    file_hash_memo,
                );
                (dep_guid, h)
            })
            .collect();
        let sidecar = CachedIosDocSidecar {
            format_version: IOS_UDOC_CACHE_VERSION,
            deps,
            udoc_blake3,
            main_file_id,
            main_name: main_name.clone(),
            serialize_reference_types: serialize_reference_types.clone(),
            material_meta: material_meta.clone(),
            is_lighting_data,
        };
        if let Ok(sidecar_json) = serde_json::to_string(&sidecar) {
            let _ = write_file_atomic(&pending.cached_udoc, &bin);
            let _ = write_file_atomic(&pending.cached_sidecar, sidecar_json.as_bytes());
        }
    }

    Ok(PackedYamlDocResult {
        main_file_id,
        main_name,
        serialize_reference_types,
        material_meta,
        is_lighting_data,
        cache_hit: false,
    })
}

fn is_valid_unity_guid(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn read_asset_guid_and_meta(path: &Path, rel_str: &str) -> Result<(String, unbound_yaml::Value)> {
    let meta_path = PathBuf::from(format!("{}.meta", path.display()));
    let text = fs::read_to_string(&meta_path).with_context(|| {
        format!(
            "iOS asset packing requires a readable Unity .meta file for '{rel_str}' (expected {})",
            meta_path.display()
        )
    })?;
    let val = unbound_yaml::parse_meta_value(&text).with_context(|| {
        format!(
            "failed to parse corrupt Unity .meta YAML for '{rel_str}' ({})",
            meta_path.display()
        )
    })?;
    let guid = val
        .get("guid")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| is_valid_unity_guid(s))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Unity .meta for '{rel_str}' ({}) is missing a valid 32-hex guid",
                meta_path.display()
            )
        })?;
    Ok((guid.to_ascii_lowercase(), val))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedIosTextureSidecar {
    is_astc: bool,
    utex_blake3: String,
    meta: PackedIosTextureMeta,
    sprites: Vec<(String, PackedIosSpriteMeta)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedIosModelSidecar {
    main_file_id: i64,
    ref_guids: Vec<String>,
    umesh_blake3: String,
}

/// Computes a deterministic fingerprint of only the `AssetDb` entries that
/// `unbound_runtime::models::documents` can consult (textures, `.mat` materials, and `.mask`
/// `AvatarMask` YAML files, including `.mask` file contents). Scoping out unrelated assets such
/// as `.cs` scripts prevents unnecessary `.umesh` cache invalidation while guaranteeing cache
/// invalidation whenever a `.mask` file's contents change.
fn compute_model_db_fingerprint(db: &unbound_project::AssetDb) -> [u8; 32] {
    let entries = collect_scoped_model_db_entries(db, |_, ext| {
        unbound_assets::texture::EXTENSIONS.contains(&ext)
    });
    let mut h = blake3::Hasher::new();
    h.update(b"ios-model-db-v2\0");
    for entry in entries {
        h.update(entry.unity_path.as_bytes());
        h.update(b"\0");
        h.update(entry.guid.as_bytes());
        h.update(b"\0");
        if let Some(mp) = entry.mask_file {
            match blake3_file_hex(mp) {
                Ok(mask_hash) => {
                    h.update(b"mask:");
                    h.update(mask_hash.as_bytes());
                    h.update(b"\0");
                }
                Err(_) => {
                    h.update(b"mask-missing\0");
                }
            }
        }
    }
    *h.finalize().as_bytes()
}

struct PackedTextureOutput {
    is_astc: bool,
    cache_hit: bool,
    meta: PackedIosTextureMeta,
    sprites: Vec<(String, PackedIosSpriteMeta)>,
}

fn apply_packed_texture_output(
    guid: &str,
    out: PackedTextureOutput,
    index: &mut PackedIosAssetIndex,
    summary: &mut IosAssetPackSummary,
) {
    let raw_bytes = out.meta.raw_bytes;
    let packed_bytes = out.meta.packed_bytes;
    if out.is_astc {
        summary.astc_texture_count += 1;
    }
    if out.cache_hit {
        summary.texture_cache_hits += 1;
    }
    summary.sprite_count += out.sprites.len();
    for (k, sp) in out.sprites {
        index.sprites.insert(k, sp);
    }
    index.textures.insert(guid.to_string(), out.meta);
    summary.texture_count += 1;
    summary.texture_raw_bytes += raw_bytes;
    summary.texture_packed_bytes += packed_bytes;
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn pack_single_texture(
    path: &Path,
    guid: &str,
    meta_val: &unbound_yaml::Value,
    tex_ctx: IosTexturePackContext,
    tex_out: &Path,
    cache_dir: Option<&Path>,
    index: &mut PackedIosAssetIndex,
    summary: &mut IosAssetPackSummary,
) -> Result<()> {
    if let Some(out) =
        pack_single_texture_output(path, guid, meta_val, tex_ctx, tex_out, cache_dir)?
    {
        apply_packed_texture_output(guid, out, index, summary);
    }
    Ok(())
}

fn pack_single_texture_output(
    path: &Path,
    guid: &str,
    meta_val: &unbound_yaml::Value,
    tex_ctx: IosTexturePackContext,
    tex_out: &Path,
    cache_dir: Option<&Path>,
) -> Result<Option<PackedTextureOutput>> {
    let bytes = fs::read(path)?;
    let meta_bytes =
        fs::read(PathBuf::from(format!("{}.meta", path.display()))).unwrap_or_default();
    let file_name = format!("{guid}.utex");
    let pack_path = format!("assets/textures/{file_name}");
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(guid)
        .to_string();

    let ext_lower = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();

    let cache_key = cache_dir.map(|_| {
        use unbound_assets::Importer as _;
        let mut h = blake3::Hasher::new();
        h.update(b"unbound-ios-utex\0");
        h.update(&IOS_UTEX_CACHE_VERSION.to_le_bytes());
        h.update(&UTEX_FORMAT_VERSION.to_le_bytes());
        h.update(&unbound_assets::TextureImporter::VERSION.to_le_bytes());
        h.update(asset_importers_source_identity().as_bytes());
        h.update(b"\0");
        h.update(&[
            hdr_encoding_tag(tex_ctx.lighting.lightmap),
            hdr_encoding_tag(tex_ctx.lighting.cubemap),
            u8::from(tex_ctx.gamma),
            u8::from(tex_ctx.measured_import_encoders),
        ]);
        h.update(guid.as_bytes());
        h.update(b"\0");
        h.update(name.as_bytes());
        h.update(b"\0");
        h.update(ext_lower.as_bytes());
        h.update(b"\0");
        h.update(&bytes);
        h.update(b"\0");
        h.update(&meta_bytes);
        h.finalize().to_hex().to_string()
    });

    if let (Some(cdir), Some(key)) = (cache_dir, cache_key.as_deref()) {
        let cached_utex = cdir.join(format!("{key}.utex"));
        let cached_sidecar = cdir.join(format!("{key}.json"));
        if let Ok(sidecar_text) = fs::read_to_string(&cached_sidecar)
            && let Ok(sidecar) = serde_json::from_str::<CachedIosTextureSidecar>(&sidecar_text)
            && !sidecar.utex_blake3.is_empty()
        {
            let dest_path = tex_out.join(&file_name);
            let dest_matches = dest_path.is_file()
                && blake3_file_hex(&dest_path).ok().as_deref()
                    == Some(sidecar.utex_blake3.as_str());
            let synced_ok = if dest_matches {
                true
            } else if cached_utex.is_file()
                && blake3_file_hex(&cached_utex).ok().as_deref()
                    == Some(sidecar.utex_blake3.as_str())
            {
                let _ = sync_file_from_cache_if_changed(
                    &cached_utex,
                    &dest_path,
                    &sidecar.utex_blake3,
                )?;
                true
            } else {
                false
            };
            if synced_ok {
                return Ok(Some(PackedTextureOutput {
                    is_astc: sidecar.is_astc,
                    cache_hit: true,
                    meta: sidecar.meta,
                    sprites: sidecar.sprites,
                }));
            }
        }
    }

    let mut settings = unbound_assets::texture::TextureSettings::read(meta_val, "iPhone");
    // Unity iOS shaders define `UNITY_NO_DXT5nm` and unpack tangent-space XYZ directly (R=X, G=Y, B=Z).
    settings.normal_maps_xyz = true;
    settings.gamma_hdr =
        settings.resolve_gamma_hdr(tex_ctx.gamma, tex_ctx.measured_import_encoders);
    settings.hdr_encoding = settings.resolve_hdr_encoding(tex_ctx.lighting);
    let mut imported = unbound_assets::texture::import_texture(path, &bytes, meta_val, settings)?;
    unbound_assets::texture::encode_lighting(&mut imported);
    let Some(top_mip) = imported.mips.first() else {
        return Ok(None);
    };
    let width = imported.width.max(1);
    let height = imported.height.max(1);
    let srgb = imported.srgb;

    let wrap_u = imported.wrap_u as i32;
    let wrap_v = imported.wrap_v as i32;
    let wrap_w = imported.wrap_w as i32;
    let wrap_mode = wrap_u.max(0) as u32;
    let filter_mode = match imported.settings.filter {
        unbound_assets::texture::FilterMode::Point => 0u32,
        unbound_assets::texture::FilterMode::Bilinear => 1u32,
        unbound_assets::texture::FilterMode::Trilinear => 2u32,
    };

    let (dimension, layer_count, mip_count, flat_subs) = flatten_imported_subresources(&imported)?;

    // Honor `.meta` iOS platform ASTC block-size overrides (48/54=4x4, 50/56=6x6, 51/57=8x8;
    // 66/68/69=ASTC_HDR 4x4/6x6/8x8; compression == 0 disables compression).
    let override_astc_side = match imported.settings.explicit_format {
        Some(48 | 54 | 66) => Some(4u32),
        Some(50 | 56 | 68) => Some(6u32),
        Some(51 | 57 | 69) => Some(8u32),
        _ => None,
    };
    let astc_block_side = override_astc_side.unwrap_or_else(|| {
        if width >= 512 || height >= 512 {
            6u32
        } else {
            4u32
        }
    });

    // Compress 2D/Cube/2DArray RGBA8 textures >= 8x8 to ASTC for iOS Metal unless marked
    // uncompressed or CPU-readable (`isReadable: 1`, which needs uncompressed mips for script APIs).
    let use_astc = imported.format == unbound_assets::texture::TextureFormat::Rgba8
        && dimension != UtexDimension::Tex3D
        && !imported.settings.uncompressed
        && imported.settings.compression != 0
        && !imported.settings.is_readable
        && width >= 8
        && height >= 8;

    let dilate_mips = imported.format == unbound_assets::texture::TextureFormat::Rgba8
        && imported.settings.alpha_is_transparency
        && imported.settings.format_alpha != Some(false);

    let (utex_fmt, fmt_label, srgb_out, mip_payloads): (
        UtexFormat,
        &'static str,
        bool,
        Vec<(u32, u32, Vec<u8>)>,
    ) = if imported.format == unbound_assets::texture::TextureFormat::Rgba32F {
        // Preserve unclamped HDR dynamic range (> 1.0) in compact RGBA16F (.utex v3).
        let mut mips = Vec::with_capacity(flat_subs.len().max(1));
        for &(mw, mh, _level_idx, slice_data) in &flat_subs {
            mips.push((mw, mh, unbound_bundle::utex::rgba32f_to_rgba16f(slice_data)));
        }
        (UtexFormat::Rgba16F, "RGBA16F", false, mips)
    } else if use_astc {
        let quality = imported.settings.compression_quality.clamp(0, 100);
        let mut mips = Vec::with_capacity(flat_subs.len().max(1));
        for &(mw, mh, level_idx, slice_data) in &flat_subs {
            let dilated;
            let rgba_slice = if dilate_mips && level_idx > 0 {
                dilated = {
                    let mut buf = slice_data.to_vec();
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
                slice_data
            };
            let oriented = orient_subresource_for_block_compression(dimension, mh, rgba_slice);
            let blocks = unbound_assets::texture::compress_astc_rgba(
                oriented.as_ref(),
                mw,
                mh,
                astc_block_side,
                quality,
            )
            .context("ASTC compression failed")?;
            mips.push((mw, mh, blocks));
        }
        let (fmt, label) = match (astc_block_side, srgb) {
            (4, true) => (UtexFormat::Astc4x4, "ASTC_4x4_sRGB"),
            (4, false) => (UtexFormat::Astc4x4, "ASTC_4x4"),
            (6, true) => (UtexFormat::Astc6x6, "ASTC_6x6_sRGB"),
            (6, false) => (UtexFormat::Astc6x6, "ASTC_6x6"),
            (_, true) => (UtexFormat::Astc8x8, "ASTC_8x8_sRGB"),
            (_, false) => (UtexFormat::Astc8x8, "ASTC_8x8"),
        };
        (fmt, label, srgb, mips)
    } else {
        let mut mips = Vec::with_capacity(flat_subs.len().max(1));
        for &(mw, mh, level_idx, slice_data) in &flat_subs {
            let mut rgba = slice_data.to_vec();
            if dilate_mips && level_idx > 0 {
                unbound_assets::texture::dilate_rgba8(&mut rgba, mw as usize, mh as usize, false);
            }
            mips.push((mw, mh, rgba));
        }
        let label = if srgb { "RGBA8_sRGB" } else { "RGBA8" };
        (UtexFormat::Rgba8, label, srgb, mips)
    };

    let utex_bytes = unbound_bundle::utex::encode_layered(
        utex_fmt,
        srgb_out,
        dimension,
        width,
        height,
        layer_count,
        mip_count,
        wrap_u.max(0) as u32,
        wrap_v.max(0) as u32,
        wrap_w.max(0) as u32,
        filter_mode,
        &mip_payloads,
    )?;
    let utex_blake3 = blake3_hex(&utex_bytes);
    let _ = write_bytes_if_changed(&tex_out.join(&file_name), &utex_bytes)?;

    let raw_bytes = (top_mip.data.len() as u64).max((width as u64) * (height as u64) * 4);
    let packed_bytes = utex_bytes.len() as u64;

    let is_cubemap = dimension == UtexDimension::Cube;
    let tex_meta = PackedIosTextureMeta {
        name: name.clone(),
        pack_path,
        width,
        height,
        format: fmt_label.to_string(),
        srgb: srgb_out,
        is_cubemap,
        readable: imported.settings.is_readable,
        wrap_mode,
        wrap_u,
        wrap_v,
        wrap_w,
        aniso_level: imported.aniso,
        dimension: dimension.unity_dimension(),
        layers: layer_count,
        usage_mode: imported.usage_mode,
        ignore_mipmap_limit: imported.settings.ignore_mipmap_limit,
        filter_mode,
        raw_bytes,
        packed_bytes,
    };

    // Register default single-sprite entry (fileID 21300000) and any sub-sprites from `.meta`.
    let mut sprites_out: Vec<(String, PackedIosSpriteMeta)> = Vec::new();
    let is_polygon = imported.settings.sprite.mode == unbound_assets::sprite::SpriteMode::Polygon;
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
            let ppu = (imported.settings.sprite.pixels_per_unit * scale_x).max(0.0001);
            let pivot = single_sprite_alignment_pivot(
                imported.settings.sprite.alignment,
                imported.settings.sprite.pivot,
            );
            sprites_out.push((
                format!("{guid}:21300000"),
                PackedIosSpriteMeta {
                    name,
                    sprite_id: String::new(),
                    texture_guid: guid.to_string(),
                    rect: [0.0, 0.0, width as f32, height as f32],
                    pivot,
                    pixels_per_unit: ppu,
                    border: scale_border(imported.settings.sprite.border),
                    mesh_type: imported.settings.sprite.mesh_type as i32,
                    polygon: is_polygon,
                    secondary_textures: Vec::new(),
                },
            ));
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
                let ppu = if sp.texture_pixels_per_unit > 0.0 {
                    sp.texture_pixels_per_unit
                } else {
                    (sp.pixels_per_unit * scale_x).max(0.0001)
                };
                sprites_out.push((
                    key,
                    PackedIosSpriteMeta {
                        name: sp.name.clone(),
                        sprite_id: sp.sprite_id.clone(),
                        texture_guid: guid.to_string(),
                        rect: [rx, ry, rw, rh],
                        pivot: sp.pivot,
                        pixels_per_unit: ppu,
                        border: scale_border(sp.border),
                        mesh_type: sp.mesh_type as i32,
                        polygon: is_polygon,
                        secondary_textures: sp
                            .secondary_textures
                            .iter()
                            .map(|t| PackedIosSecondaryTexture {
                                name: t.name.clone(),
                                guid: t.guid.clone(),
                            })
                            .collect(),
                    },
                ));
            }
        }
    }

    if let (Some(cdir), Some(key)) = (cache_dir, cache_key.as_deref()) {
        let sidecar = CachedIosTextureSidecar {
            is_astc: use_astc,
            utex_blake3,
            meta: tex_meta.clone(),
            sprites: sprites_out.clone(),
        };
        if let Ok(sidecar_json) = serde_json::to_string(&sidecar) {
            let _ = write_file_atomic(&cdir.join(format!("{key}.utex")), &utex_bytes);
            let _ = write_file_atomic(&cdir.join(format!("{key}.json")), sidecar_json.as_bytes());
        }
    }

    Ok(Some(PackedTextureOutput {
        is_astc: use_astc,
        cache_hit: false,
        meta: tex_meta,
        sprites: sprites_out,
    }))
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

fn is_guid_scannable_ext(ext: &str) -> bool {
    matches!(
        ext,
        "mat"
            | "prefab"
            | "asset"
            | "unity"
            | "controller"
            | "overridecontroller"
            | "anim"
            | "playable"
            | "spriteatlas"
            | "spriteatlasv2"
            | "shader"
            | "shadergraph"
            | "shadersubgraph"
            | "rendertexture"
            | "mixer"
            | "terrainlayer"
            | "guiskin"
            | "fontsettings"
            | "physicmaterial"
            | "physicsmaterial2d"
            | "flare"
            | "lighting"
            | "cubemap"
            | "mask"
            | "uss"
            | "tss"
            | "uxml"
    )
}

#[allow(clippy::too_many_arguments)]
fn enqueue_discovered_model_guids(
    seed_guids: &[String],
    guid_map: &BTreeMap<String, PathBuf>,
    project_settings_root: &Path,
    reachable_guids: &mut BTreeSet<String>,
    seen_files: &mut BTreeSet<PathBuf>,
    worklist: &mut VecDeque<PathBuf>,
    discovered_shaders: &mut Vec<PathBuf>,
    discovered_shaders_set: &mut BTreeSet<PathBuf>,
) {
    let mut bfs: VecDeque<String> = seed_guids.iter().cloned().collect();
    let mut visited_guids: BTreeSet<String> = BTreeSet::new();
    let mut scanned = Vec::new();

    while let Some(raw_guid) = bfs.pop_front() {
        let g = raw_guid.to_ascii_lowercase();
        if !visited_guids.insert(g.clone()) {
            continue;
        }
        reachable_guids.insert(g.clone());
        let Some(ref_path) = guid_map.get(&g) else {
            continue;
        };
        if !ref_path.is_file() || ref_path.starts_with(project_settings_root) {
            continue;
        }
        if !seen_files.insert(ref_path.clone()) {
            continue;
        }
        let ext = ref_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if matches!(ext.as_str(), "shader" | "shadergraph")
            && discovered_shaders_set.insert(ref_path.clone())
        {
            discovered_shaders.push(ref_path.clone());
        }
        worklist.push_back(ref_path.clone());

        // Transitively follow GUID references inside newly discovered YAML/text assets (for
        // example legacy external `.mat` files found by `find_material` referencing textures or
        // custom shaders) as well as their `.meta` files.
        let is_scannable = is_guid_scannable_ext(&ext);
        if is_scannable && let Ok(bytes) = fs::read(ref_path) {
            scanned.clear();
            crate::asset_discovery::scan_guid_references(&bytes, &mut scanned);
            for next in &scanned {
                bfs.push_back(next.to_string().to_ascii_lowercase());
            }
        }
        let meta_path = PathBuf::from(format!("{}.meta", ref_path.display()));
        if meta_path.is_file()
            && let Ok(meta_bytes) = fs::read(&meta_path)
        {
            scanned.clear();
            crate::asset_discovery::scan_guid_references(&meta_bytes, &mut scanned);
            for next in &scanned {
                bfs.push_back(next.to_string().to_ascii_lowercase());
            }
        }
    }
}

fn collect_doc_external_guids(docs: &[unbound_yaml::Document], out: &mut Vec<String>) {
    fn walk_value(val: &unbound_yaml::Value, out: &mut BTreeSet<String>) {
        if let Some(r) = val.as_ref() {
            if !r.guid.is_zero() {
                let g = r.guid.to_string().to_ascii_lowercase();
                if g != "0000000000000000e000000000000000"
                    && g != "0000000000000000f000000000000000"
                {
                    out.insert(g);
                }
            }
            return;
        }
        match val {
            unbound_yaml::Value::Seq(items) => {
                for item in items {
                    walk_value(item, out);
                }
            }
            unbound_yaml::Value::Map(map) => {
                for (_, v) in map.iter() {
                    walk_value(v, out);
                }
            }
            unbound_yaml::Value::Null
            | unbound_yaml::Value::Scalar(_)
            | unbound_yaml::Value::Bytes(_) => {}
        }
    }

    let mut set = BTreeSet::new();
    for doc in docs {
        walk_value(&doc.body, &mut set);
    }
    out.extend(set);
}

struct PackedModelOutput {
    main_file_id: i64,
    doc_rel: String,
    ref_guids: Vec<String>,
    umesh_blake3: String,
    cache_hit: bool,
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn pack_single_model(
    path: &Path,
    guid: &str,
    unity_rel_path: &str,
    meta_val: &unbound_yaml::Value,
    unity_version: &unbound_compat::UnityVersion,
    asset_db: &unbound_project::AssetDb,
    db_fingerprint: &[u8; 32],
    models_out: &Path,
    cache_dir: Option<&Path>,
    summary: &mut IosAssetPackSummary,
) -> Result<(i64, String, Vec<String>, String)> {
    match pack_single_model_output(
        path,
        guid,
        unity_rel_path,
        meta_val,
        unity_version,
        asset_db,
        db_fingerprint,
        models_out,
        cache_dir,
        unbound_bundle::umesh::DEFAULT_VERTEX_CHANNEL_COMPRESSION_MASK,
        ModelStripDecision::keep_all(),
    )? {
        Some(out) => {
            summary.model_count += 1;
            summary.packed_doc_count += 1;
            if out.cache_hit {
                summary.model_cache_hits += 1;
            }
            Ok((
                out.main_file_id,
                out.doc_rel,
                out.ref_guids,
                out.umesh_blake3,
            ))
        }
        None => Ok((0, String::new(), Vec::new(), String::new())),
    }
}

#[allow(clippy::too_many_arguments)]
fn pack_single_model_output(
    path: &Path,
    guid: &str,
    unity_rel_path: &str,
    meta_val: &unbound_yaml::Value,
    unity_version: &unbound_compat::UnityVersion,
    asset_db: &unbound_project::AssetDb,
    db_fingerprint: &[u8; 32],
    models_out: &Path,
    cache_dir: Option<&Path>,
    vertex_channel_compression_mask: u32,
    strip_decision: ModelStripDecision,
) -> Result<Option<PackedModelOutput>> {
    use unbound_assets::Importer as _;

    let Some(parsed_guid) = unbound_yaml::Guid::parse(guid) else {
        return Ok(None);
    };
    let bytes = fs::read(path)?;
    let meta_bytes =
        fs::read(PathBuf::from(format!("{}.meta", path.display()))).unwrap_or_default();
    let umesh_name = format!("{guid}.umesh");
    let doc_rel = format!("assets/models/{umesh_name}");

    let model_deps = unbound_assets::ModelImporter::for_release(unity_version)
        .dependencies(path)
        .unwrap_or_default();

    let cache_key = cache_dir.map(|_| {
        let mut h = blake3::Hasher::new();
        h.update(b"unbound-ios-umesh\0");
        h.update(&IOS_UMESH_CACHE_VERSION.to_le_bytes());
        h.update(&unbound_assets::ModelImporter::VERSION.to_le_bytes());
        h.update(&unbound_bundle::umesh::UMESH_FORMAT_VERSION.to_le_bytes());
        h.update(&unbound_scene::BINARY_FORMAT_VERSION.to_le_bytes());
        h.update(&vertex_channel_compression_mask.to_le_bytes());
        h.update(&strip_decision.cache_key_bytes());
        h.update(asset_importers_source_identity().as_bytes());
        h.update(b"\0");
        h.update(unity_version.to_string().as_bytes());
        h.update(db_fingerprint);
        h.update(unity_rel_path.as_bytes());
        h.update(b"\0");
        h.update(guid.as_bytes());
        h.update(b"\0");
        h.update(&bytes);
        h.update(b"\0");
        h.update(&meta_bytes);
        h.update(&(model_deps.len() as u64).to_le_bytes());
        for dep in &model_deps {
            let dep_key = dep.to_string_lossy();
            h.update(&(dep_key.len() as u64).to_le_bytes());
            h.update(dep_key.as_bytes());
            match fs::read(dep) {
                Ok(dep_bytes) => {
                    h.update(&[1u8]);
                    h.update(&(dep_bytes.len() as u64).to_le_bytes());
                    h.update(&dep_bytes);
                }
                Err(_) => {
                    h.update(&[0u8]);
                }
            }
        }
        h.finalize().to_hex().to_string()
    });

    if let (Some(cdir), Some(key)) = (cache_dir, cache_key.as_deref()) {
        let cached_umesh = cdir.join(format!("{key}.umesh"));
        let cached_sidecar = cdir.join(format!("{key}.json"));
        let dest_path = models_out.join(&umesh_name);
        if let Ok(sidecar_text) = fs::read_to_string(&cached_sidecar)
            && let Ok(sidecar) = serde_json::from_str::<CachedIosModelSidecar>(&sidecar_text)
            && !sidecar.umesh_blake3.is_empty()
        {
            let dest_matches = dest_path.is_file()
                && blake3_file_hex(&dest_path).ok().as_deref()
                    == Some(sidecar.umesh_blake3.as_str());
            let synced_ok = if dest_matches {
                true
            } else if cached_umesh.is_file()
                && blake3_file_hex(&cached_umesh).ok().as_deref()
                    == Some(sidecar.umesh_blake3.as_str())
            {
                let _ = sync_file_from_cache_if_changed(
                    &cached_umesh,
                    &dest_path,
                    &sidecar.umesh_blake3,
                )?;
                true
            } else {
                false
            };
            if synced_ok {
                return Ok(Some(PackedModelOutput {
                    main_file_id: sidecar.main_file_id,
                    doc_rel,
                    ref_guids: sidecar.ref_guids,
                    umesh_blake3: sidecar.umesh_blake3,
                    cache_hit: true,
                }));
            }
        }
    }

    let mtl = unbound_compat::MtlRules::of(unity_version);
    let imported = unbound_assets::model::import_model(path, &bytes, meta_val, mtl)?;
    let pack_options = ModelPackOptions {
        vertex_channel_compression_mask,
        required_channels: strip_decision.resolve_for_imported(&imported),
    };
    let Some(encoded_model) = encode_imported_model_umesh_with_options(
        parsed_guid,
        unity_rel_path,
        &imported,
        asset_db,
        true,
        false,
        pack_options,
    )?
    else {
        return Ok(None);
    };
    let mut ref_guids = Vec::new();
    collect_doc_external_guids(&encoded_model.docs, &mut ref_guids);
    let main_file_id = encoded_model.main_file_id;
    let encoded = encoded_model.bytes;
    let umesh_blake3 = blake3_hex(&encoded);
    let _ = write_bytes_if_changed(&models_out.join(&umesh_name), &encoded)?;
    if let (Some(cdir), Some(key)) = (cache_dir, cache_key.as_deref()) {
        let sidecar = CachedIosModelSidecar {
            main_file_id,
            ref_guids: ref_guids.clone(),
            umesh_blake3: umesh_blake3.clone(),
        };
        if let Ok(sidecar_json) = serde_json::to_string(&sidecar) {
            let _ = write_file_atomic(&cdir.join(format!("{key}.umesh")), &encoded);
            let _ = write_file_atomic(&cdir.join(format!("{key}.json")), sidecar_json.as_bytes());
        }
    }
    Ok(Some(PackedModelOutput {
        main_file_id,
        doc_rel,
        ref_guids,
        umesh_blake3,
        cache_hit: false,
    }))
}

/// Extracts `(assembly_name, full_type_name)` entries from Unity `[SerializeReference]`
/// `references` tables (both Unity 2021.2+ `RefIds` sequences and legacy hex-keyed maps) so
/// NativeAOT preserves polymorphic managed reference types referenced by scenes, prefabs, and
/// preloaded/reachable `.asset` files.
pub fn collect_serialize_reference_types(
    docs: &[unbound_yaml::Document],
    out: &mut BTreeSet<(String, String)>,
) {
    fn record_entry(entry: &unbound_yaml::Value, out: &mut BTreeSet<(String, String)>) {
        let Some(ty) = entry.get("type") else {
            return;
        };
        let class = ty
            .get("class")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let ns = ty.get("ns").and_then(|v| v.as_str()).unwrap_or("").trim();
        let asm = ty.get("asm").and_then(|v| v.as_str()).unwrap_or("").trim();
        if class.is_empty() || asm.is_empty() {
            return;
        }
        // Strip optional `.dll` suffix (case-insensitively) or assembly-qualified trailing metadata.
        let asm_head = asm.split(',').next().unwrap_or(asm).trim();
        let asm_clean =
            if asm_head.len() >= 4 && asm_head[asm_head.len() - 4..].eq_ignore_ascii_case(".dll") {
                &asm_head[..asm_head.len() - 4]
            } else {
                asm_head
            };
        if asm_clean.is_empty() {
            return;
        }
        // Normalize CLR nested `+` or Unity `/` syntax to ILLinker `/` syntax and strip closed
        // generic argument lists (`[...]`) so ILLinker preserves the open generic definition.
        let class_base = class.split('[').next().unwrap_or(class).trim();
        if class_base.is_empty() {
            return;
        }
        let class_norm = class_base.replace('+', "/");
        let full = if ns.is_empty() {
            class_norm
        } else {
            format!("{ns}.{class_norm}")
        };
        out.insert((asm_clean.to_string(), full));
    }

    fn try_extract_assembly_qualified_type(s: &str, out: &mut BTreeSet<(String, String)>) {
        if !s.is_ascii() || !s.contains(',') {
            return;
        }
        let s = s.trim();
        // Split at the first top-level comma (outside generic `[...]` brackets).
        let mut depth = 0usize;
        let mut first_comma = None;
        for (i, b) in s.bytes().enumerate() {
            match b {
                b'[' => depth += 1,
                b']' => depth = depth.saturating_sub(1),
                b',' if depth == 0 => {
                    first_comma = Some(i);
                    break;
                }
                _ => {}
            }
        }
        let Some(c1) = first_comma else {
            return;
        };
        let type_raw = s[..c1].trim();
        let after_type = s[c1 + 1..].trim();
        // Accept both 5-part (`Type, Asm, Version=...`) and 2-part (`Namespace.Type, Asm`)
        // .NET assembly-qualified names used by `Type.GetType(...)`.
        let (asm_raw, require_namespace_dot) = if let Some(c2) = after_type.find(',') {
            let rest = after_type[c2 + 1..].trim_start();
            if !rest.starts_with("Version=") {
                return;
            }
            (after_type[..c2].trim(), false)
        } else {
            (after_type, true)
        };
        let asm_clean =
            if asm_raw.len() >= 4 && asm_raw[asm_raw.len() - 4..].eq_ignore_ascii_case(".dll") {
                &asm_raw[..asm_raw.len() - 4]
            } else {
                asm_raw
            };
        if asm_clean.is_empty()
            || !asm_clean
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return;
        }
        let type_base = type_raw.split('[').next().unwrap_or(type_raw).trim();
        if type_base.is_empty()
            || (require_namespace_dot && !type_base.contains('.'))
            || !type_base
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            || !type_base
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'/' | b'`'))
        {
            return;
        }
        let type_norm = type_base.replace('+', "/");
        out.insert((asm_clean.to_string(), type_norm));
    }

    fn walk_value_for_aqn(val: &unbound_yaml::Value, out: &mut BTreeSet<(String, String)>) {
        match val {
            unbound_yaml::Value::Null | unbound_yaml::Value::Bytes(_) => {}
            unbound_yaml::Value::Scalar(s) => try_extract_assembly_qualified_type(s, out),
            unbound_yaml::Value::Seq(items) => {
                for item in items {
                    walk_value_for_aqn(item, out);
                }
            }
            unbound_yaml::Value::Map(map) => {
                for (_, v) in map.iter() {
                    walk_value_for_aqn(v, out);
                }
            }
        }
    }

    for doc in docs {
        walk_value_for_aqn(&doc.body, out);
        let Some(refs) = doc.body.get("references") else {
            continue;
        };
        if let Some(ref_ids) = refs.get("RefIds").and_then(|v| v.as_seq()) {
            for entry in ref_ids {
                record_entry(entry, out);
            }
        } else if let Some(map) = refs.as_map() {
            for (k, entry) in map.iter() {
                if k != "version" && k != "RefIds" {
                    record_entry(entry, out);
                }
            }
        }
    }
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

        let (shader_file_id, shader_is_extra_builtin) = doc
            .body
            .get("m_Shader")
            .and_then(|v| v.as_ref())
            .map(|r| {
                let is_extra =
                    r.guid.is_zero() || r.guid.to_string() == "0000000000000000f000000000000000";
                (r.file_id, is_extra)
            })
            .unwrap_or((46, true));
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

        let (shader_name, shader_kind) = match (shader_is_extra_builtin, shader_file_id) {
            (true, 10753 | 10757 | 10770 | 10782 | 10783) => {
                ("Sprites/Default".to_string(), "sprite".to_string())
            }
            (true, 10750) => ("Unlit/Transparent".to_string(), "unlit".to_string()),
            (true, 10751) => ("Unlit/Transparent Cutout".to_string(), "unlit".to_string()),
            (true, 10752) => ("Unlit/Texture".to_string(), "unlit".to_string()),
            (true, 10755) => ("Unlit/Color".to_string(), "unlit".to_string()),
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

    static TEST_TMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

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
            sprite_id: "sprite-9slice".to_string(),
            texture_guid: "0123456789abcdef0123456789abcdef".to_string(),
            rect: [0.0, 0.0, 128.0, 64.0],
            pivot: [64.0, 32.0],
            pixels_per_unit: 100.0,
            border: [12.0, 10.0, 12.0, 10.0],
            mesh_type: 1,
            polygon: false,
            secondary_textures: Vec::new(),
        };
        let sp_json = serde_json::to_string(&sp).unwrap();
        let sp_dec: PackedIosSpriteMeta = serde_json::from_str(&sp_json).unwrap();
        assert_eq!(sp_dec.border, [12.0, 10.0, 12.0, 10.0]);
        assert_eq!(sp_dec.mesh_type, 1);
        assert_eq!(sp_dec.sprite_id, "sprite-9slice");
    }

    #[test]
    fn pack_single_texture_preserves_hdr_exr_and_six_face_cubemap_and_astc_override() {
        let dir =
            std::env::temp_dir().join(format!("unbound_ios_utex_v3_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let tex_out = dir.join("out");
        fs::create_dir_all(&tex_out).unwrap();

        // 1) HDR EXR (radiance > 1.0) must pack as UtexFormat::Rgba16F without clamping to 1.0.
        let exr_pixels: Vec<f32> = [4.25f32, 1.5, 0.25, 1.0].repeat(8 * 8);
        let exr_bytes =
            unbound_assets::image_io::encode_rgba_f32(8, 8, &exr_pixels, false).unwrap();
        let exr_path = dir.join("Lightmap.exr");
        fs::write(&exr_path, &exr_bytes).unwrap();
        let exr_meta = unbound_yaml::parse_meta_value(
            "fileFormatVersion: 2\nguid: 10000000000000000000000000000001\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  ignoreMipmapLimit: 1\n  textureSettings:\n    serializedVersion: 2\n    aniso: 4\n    wrapU: 1\n    wrapV: 0\n    wrapW: 2\n",
        )
        .unwrap();
        let mut index = PackedIosAssetIndex::default();
        let mut summary = IosAssetPackSummary::default();
        pack_single_texture(
            &exr_path,
            "10000000000000000000000000000001",
            &exr_meta,
            IosTexturePackContext::default(),
            &tex_out,
            None,
            &mut index,
            &mut summary,
        )
        .unwrap();
        let decoded_exr = unbound_bundle::utex::decode(
            &fs::read(tex_out.join("10000000000000000000000000000001.utex")).unwrap(),
        )
        .unwrap();
        assert_eq!(decoded_exr.format, UtexFormat::Rgba16F);
        assert!(!decoded_exr.srgb);
        let hdr_f32 = unbound_bundle::utex::decode_to_rgba32f(
            decoded_exr.format,
            decoded_exr.width,
            decoded_exr.height,
            decoded_exr.blocks(),
        )
        .unwrap();
        let r = f32::from_le_bytes(hdr_f32[0..4].try_into().unwrap());
        assert!((r - 4.25).abs() < 1e-2, "HDR red={r} should preserve 4.25");
        let meta = &index.textures["10000000000000000000000000000001"];
        assert_eq!(meta.aniso_level, 4);
        assert_eq!((meta.wrap_u, meta.wrap_v, meta.wrap_w), (1, 0, 2));
        assert!(meta.ignore_mipmap_limit);

        // 2) 6-face horizontal strip PNG cubemap (24x4 -> 6 distinct 4x4 faces).
        let mut img = image::RgbaImage::new(24, 4);
        let face_colors: [[u8; 4]; 6] = [
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [255, 255, 0, 255],
            [0, 255, 255, 255],
            [255, 0, 255, 255],
        ];
        for (face, col) in face_colors.iter().enumerate() {
            for y in 0..4 {
                for x in 0..4 {
                    img.put_pixel((face as u32) * 4 + x, y, image::Rgba(*col));
                }
            }
        }
        let cube_path = dir.join("Sky.png");
        img.save(&cube_path).unwrap();
        let cube_meta = unbound_yaml::parse_meta_value(
            "fileFormatVersion: 2\nguid: 10000000000000000000000000000002\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  textureShape: 2\n  generateCubemap: 5\n  enableMipMap: 0\n",
        )
        .unwrap();
        pack_single_texture(
            &cube_path,
            "10000000000000000000000000000002",
            &cube_meta,
            IosTexturePackContext::default(),
            &tex_out,
            None,
            &mut index,
            &mut summary,
        )
        .unwrap();
        let decoded_cube = unbound_bundle::utex::decode(
            &fs::read(tex_out.join("10000000000000000000000000000002.utex")).unwrap(),
        )
        .unwrap();
        assert_eq!(decoded_cube.dimension, UtexDimension::Cube);
        assert_eq!(decoded_cube.layer_count, 6);
        // Distinct faces must NOT all equal face 0!
        let f0 = &decoded_cube.subresource(0, 0).unwrap().data;
        let f1 = &decoded_cube.subresource(1, 0).unwrap().data;
        let f2 = &decoded_cube.subresource(2, 0).unwrap().data;
        assert_ne!(f0, f1, "cubemap face 1 must differ from face 0");
        assert_ne!(f0, f2, "cubemap face 2 must differ from face 0");
        assert_ne!(f1, f2, "cubemap face 2 must differ from face 1");

        // 3) iOS platform override to ASTC_8x8 (format 51) on a 16x16 texture must override default 4x4.
        let sq = image::RgbaImage::from_pixel(16, 16, image::Rgba([80, 120, 160, 255]));
        let sq_path = dir.join("OverrideAstc8.png");
        sq.save(&sq_path).unwrap();
        let ov_meta = unbound_yaml::parse_meta_value(
            "fileFormatVersion: 2\nguid: 10000000000000000000000000000003\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  platformSettings:\n  - buildTarget: iPhone\n    overridden: 1\n    textureFormat: 51\n",
        )
        .unwrap();
        pack_single_texture(
            &sq_path,
            "10000000000000000000000000000003",
            &ov_meta,
            IosTexturePackContext::default(),
            &tex_out,
            None,
            &mut index,
            &mut summary,
        )
        .unwrap();
        let decoded_ov = unbound_bundle::utex::decode(
            &fs::read(tex_out.join("10000000000000000000000000000003.utex")).unwrap(),
        )
        .unwrap();
        assert_eq!(decoded_ov.format, UtexFormat::Astc8x8);
        assert_eq!(decoded_ov.format.unity_texture_format(), 51);

        // 4) Texture3D (2x2 flipbook -> 4x4x4 with full mip chain: 4 + 2 + 1 = 7 slices).
        let mut flipbook = image::RgbaImage::new(8, 8);
        let slice_colors = [
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [255, 255, 0, 255],
        ];
        for (idx_s, col) in slice_colors.iter().enumerate() {
            let ox = ((idx_s % 2) * 4) as u32;
            let oy = ((idx_s / 2) * 4) as u32;
            for y in 0..4 {
                for x in 0..4 {
                    flipbook.put_pixel(ox + x, oy + y, image::Rgba(*col));
                }
            }
        }
        let vol_path = dir.join("Volume.png");
        flipbook.save(&vol_path).unwrap();
        let vol_meta = unbound_yaml::parse_meta_value(
            "fileFormatVersion: 2\nguid: 10000000000000000000000000000004\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  textureShape: 8\n  flipbookColumns: 2\n  flipbookRows: 2\n  enableMipMap: 1\n",
        )
        .unwrap();
        pack_single_texture(
            &vol_path,
            "10000000000000000000000000000004",
            &vol_meta,
            IosTexturePackContext::default(),
            &tex_out,
            None,
            &mut index,
            &mut summary,
        )
        .unwrap();
        let decoded_vol = unbound_bundle::utex::decode(
            &fs::read(tex_out.join("10000000000000000000000000000004.utex")).unwrap(),
        )
        .unwrap();
        assert_eq!(decoded_vol.dimension, UtexDimension::Tex3D);
        assert_eq!(decoded_vol.width, 4);
        assert_eq!(decoded_vol.height, 4);
        assert_eq!(decoded_vol.layer_count, 4);
        assert_eq!(decoded_vol.mip_count, 3);
        assert_eq!(decoded_vol.mips.len(), 7);
        assert_ne!(
            decoded_vol.subresource(0, 0).unwrap().data,
            decoded_vol.subresource(1, 0).unwrap().data
        );
        assert!(decoded_vol.subresource(0, 2).is_some());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_single_texture_orients_ios_cubemap_faces_top_down_for_astc_and_preserves_controls() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_ios_cubemap_orient_test_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&dir);
        let tex_out = dir.join("out");
        fs::create_dir_all(&tex_out).unwrap();

        // 2:1 LatLong PNG (64x32 -> 16x16 cubemap faces >= 8x8 so ASTC triggers):
        // upper hemisphere (top half of PNG) = bright red, lower hemisphere = bright blue.
        let mut latlong = image::RgbaImage::new(64, 32);
        for y in 0..32 {
            let px = if y < 16 {
                image::Rgba([240, 20, 20, 255])
            } else {
                image::Rgba([20, 20, 240, 255])
            };
            for x in 0..64 {
                latlong.put_pixel(x, y, px);
            }
        }
        let cube_path = dir.join("EnvLatLong.png");
        latlong.save(&cube_path).unwrap();

        let cube_astc_meta = unbound_yaml::parse_meta_value(
            "fileFormatVersion: 2\nguid: 20000000000000000000000000000001\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  textureShape: 2\n  generateCubemap: 6\n  enableMipMap: 1\n  sRGBTexture: 1\n",
        )
        .unwrap();
        let cube_raw_meta = unbound_yaml::parse_meta_value(
            "fileFormatVersion: 2\nguid: 20000000000000000000000000000002\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  textureShape: 2\n  generateCubemap: 6\n  enableMipMap: 1\n  isReadable: 1\n  sRGBTexture: 1\n",
        )
        .unwrap();
        let tex2d_path = dir.join("Control2D.png");
        let mut tex2d = image::RgbaImage::new(16, 16);
        for y in 0..16 {
            let px = if y < 8 {
                image::Rgba([240, 20, 20, 255])
            } else {
                image::Rgba([20, 20, 240, 255])
            };
            for x in 0..16 {
                tex2d.put_pixel(x, y, px);
            }
        }
        tex2d.save(&tex2d_path).unwrap();
        let tex2d_meta = unbound_yaml::parse_meta_value(
            "fileFormatVersion: 2\nguid: 20000000000000000000000000000003\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  textureShape: 1\n  enableMipMap: 0\n  sRGBTexture: 1\n",
        )
        .unwrap();

        let mut index = PackedIosAssetIndex::default();
        let mut summary = IosAssetPackSummary::default();
        pack_single_texture(
            &cube_path,
            "20000000000000000000000000000001",
            &cube_astc_meta,
            IosTexturePackContext::default(),
            &tex_out,
            None,
            &mut index,
            &mut summary,
        )
        .unwrap();
        pack_single_texture(
            &cube_path,
            "20000000000000000000000000000002",
            &cube_raw_meta,
            IosTexturePackContext::default(),
            &tex_out,
            None,
            &mut index,
            &mut summary,
        )
        .unwrap();
        pack_single_texture(
            &tex2d_path,
            "20000000000000000000000000000003",
            &tex2d_meta,
            IosTexturePackContext::default(),
            &tex_out,
            None,
            &mut index,
            &mut summary,
        )
        .unwrap();

        // 1) ASTC cubemap: side faces (+X=0, -X=1, +Z=4, -Z=5) must be stored top-down for GPU
        //    sampling (row 0 = red upper hemisphere, last row = blue lower hemisphere) across mips.
        let astc_cube = unbound_bundle::utex::decode(
            &fs::read(tex_out.join("20000000000000000000000000000001.utex")).unwrap(),
        )
        .unwrap();
        assert_eq!(astc_cube.dimension, UtexDimension::Cube);
        assert!(astc_cube.format.is_compressed());
        for face in [0u32, 1, 4, 5] {
            for mip in [0u16, 1] {
                let sub = astc_cube.subresource(face, mip).unwrap();
                let rgba = unbound_bundle::utex::decode_to_rgba8(
                    astc_cube.format,
                    sub.width,
                    sub.height,
                    &sub.data,
                )
                .unwrap();
                let w = sub.width as usize;
                let h = sub.height as usize;
                let top_px = &rgba[(w / 2) * 4..(w / 2) * 4 + 4];
                let bot_off = ((h - 1) * w + (w / 2)) * 4;
                let bot_px = &rgba[bot_off..bot_off + 4];
                assert!(
                    top_px[0] > 180 && top_px[2] < 80,
                    "iOS ASTC face {face} mip {mip} row 0 must be red upper hemisphere, got {top_px:?}"
                );
                assert!(
                    bot_px[2] > 180 && bot_px[0] < 80,
                    "iOS ASTC face {face} mip {mip} last row must be blue lower hemisphere, got {bot_px:?}"
                );
            }
        }

        // 2) Readable uncompressed cubemap: `.utex` stays bottom-up for CPU GetPixels
        //    (row 0 = blue lower hemisphere, last row = red upper hemisphere); GPU upload flips it.
        let raw_cube = unbound_bundle::utex::decode(
            &fs::read(tex_out.join("20000000000000000000000000000002.utex")).unwrap(),
        )
        .unwrap();
        assert_eq!(raw_cube.dimension, UtexDimension::Cube);
        assert_eq!(raw_cube.format, UtexFormat::Rgba8);
        let raw_f0 = raw_cube.subresource(0, 0).unwrap();
        let w = raw_f0.width as usize;
        let h = raw_f0.height as usize;
        let raw_row0 = &raw_f0.data[(w / 2) * 4..(w / 2) * 4 + 4];
        let raw_last_off = ((h - 1) * w + (w / 2)) * 4;
        let raw_last = &raw_f0.data[raw_last_off..raw_last_off + 4];
        assert!(
            raw_row0[2] > 180 && raw_row0[0] < 80,
            "uncompressed iOS cubemap `.utex` row 0 must stay bottom-up blue, got {raw_row0:?}"
        );
        assert!(
            raw_last[0] > 180 && raw_last[2] < 80,
            "uncompressed iOS cubemap `.utex` last row must stay bottom-up red, got {raw_last:?}"
        );

        // 3) Control: 2D ASTC texture stays bottom-up (row 0 = blue, last row = red).
        let ctrl_2d = unbound_bundle::utex::decode(
            &fs::read(tex_out.join("20000000000000000000000000000003.utex")).unwrap(),
        )
        .unwrap();
        assert_eq!(ctrl_2d.dimension, UtexDimension::Tex2D);
        assert!(ctrl_2d.format.is_compressed());
        let sub_2d = ctrl_2d.subresource(0, 0).unwrap();
        let rgba_2d = unbound_bundle::utex::decode_to_rgba8(
            ctrl_2d.format,
            sub_2d.width,
            sub_2d.height,
            &sub_2d.data,
        )
        .unwrap();
        let w2 = sub_2d.width as usize;
        let h2 = sub_2d.height as usize;
        let r0_2d = &rgba_2d[(w2 / 2) * 4..(w2 / 2) * 4 + 4];
        let rl_2d_off = ((h2 - 1) * w2 + (w2 / 2)) * 4;
        let rl_2d = &rgba_2d[rl_2d_off..rl_2d_off + 4];
        assert!(
            r0_2d[2] > 180 && r0_2d[0] < 80,
            "iOS 2D ASTC control row 0 must remain bottom-up blue, got {r0_2d:?}"
        );
        assert!(
            rl_2d[0] > 180 && rl_2d[2] < 80,
            "iOS 2D ASTC control last row must remain bottom-up red, got {rl_2d:?}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_single_texture_and_model_hit_disk_cache_on_repeat() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_ios_asset_cache_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let tex_out = dir.join("out_tex");
        let model_out = dir.join("out_models");
        let tex_cache = dir.join("tex_cache");
        let model_cache = dir.join("model_cache");
        fs::create_dir_all(&tex_out).unwrap();
        fs::create_dir_all(&model_out).unwrap();
        fs::create_dir_all(&tex_cache).unwrap();
        fs::create_dir_all(&model_cache).unwrap();

        // 8x8 RGBA TGA texture to trigger ASTC 4x4 compression and disk caching.
        let tga_path = dir.join("albedo.tga");
        let mut tga = vec![0u8; 18 + 8 * 8 * 4];
        tga[2] = 2;
        tga[12] = 8;
        tga[14] = 8;
        tga[16] = 32;
        tga[17] = 8;
        for px in tga[18..].chunks_exact_mut(4) {
            px.copy_from_slice(&[200, 120, 40, 255]);
        }
        fs::write(&tga_path, &tga).unwrap();
        let meta_yaml = "fileFormatVersion: 2\nguid: 11223344556677889900aabbccddeeff\nTextureImporter:\n  mipmapEnabled: 1\n";
        fs::write(dir.join("albedo.tga.meta"), meta_yaml).unwrap();
        let meta_val = unbound_yaml::parse_value(meta_yaml).unwrap();

        let mut idx1 = PackedIosAssetIndex::default();
        let mut sum1 = IosAssetPackSummary::default();
        pack_single_texture(
            &tga_path,
            "11223344556677889900aabbccddeeff",
            &meta_val,
            IosTexturePackContext::default(),
            &tex_out,
            Some(&tex_cache),
            &mut idx1,
            &mut sum1,
        )
        .unwrap();
        assert_eq!(sum1.texture_count, 1);
        assert_eq!(sum1.astc_texture_count, 1);
        assert_eq!(sum1.texture_cache_hits, 0);

        let utex_bytes = fs::read(tex_out.join("11223344556677889900aabbccddeeff.utex")).unwrap();
        let decoded = unbound_bundle::utex::decode(&utex_bytes).unwrap();
        assert_eq!(decoded.format, UtexFormat::Astc4x4);
        assert!(decoded.mips.len() >= 2);

        let mut idx2 = PackedIosAssetIndex::default();
        let mut sum2 = IosAssetPackSummary::default();
        pack_single_texture(
            &tga_path,
            "11223344556677889900aabbccddeeff",
            &meta_val,
            IosTexturePackContext::default(),
            &tex_out,
            Some(&tex_cache),
            &mut idx2,
            &mut sum2,
        )
        .unwrap();
        assert_eq!(sum2.texture_count, 1);
        assert_eq!(sum2.astc_texture_count, 1);
        assert_eq!(sum2.texture_cache_hits, 1);

        // Simple OBJ model with external .mtl -> canonical unbound_bundle::umesh + disk cache hit
        // on repeat, and cache invalidation when the .mtl dependency changes.
        let mtl_path = dir.join("tri.mtl");
        fs::write(&mtl_path, "newmtl Red\nKd 1.0 0.0 0.0\n").unwrap();
        let obj_path = dir.join("tri.obj");
        fs::write(
            &obj_path,
            "mtllib tri.mtl\nusemtl Red\nv 0 0 0\nv 1 0 0\nv 0 1 0\nvn 0 0 1\nvt 0 0\nvt 1 0\nvt 0 1\nf 1/1/1 2/2/1 3/3/1\n",
        )
        .unwrap();
        let obj_meta = "fileFormatVersion: 2\nguid: aabbccdd00112233445566778899aabb\nModelImporter:\n  isReadable: 1\n";
        fs::write(dir.join("tri.obj.meta"), obj_meta).unwrap();
        let obj_meta_val = unbound_yaml::parse_value(obj_meta).unwrap();
        let unity_ver = unbound_compat::UnityVersion::new(6000, 0, 71);
        let db = unbound_project::AssetDb::default();
        let fp = [0u8; 32];

        let mut msum1 = IosAssetPackSummary::default();
        let (fid1, rel1, _, _) = pack_single_model(
            &obj_path,
            "aabbccdd00112233445566778899aabb",
            "Assets/tri.obj",
            &obj_meta_val,
            &unity_ver,
            &db,
            &fp,
            &model_out,
            Some(&model_cache),
            &mut msum1,
        )
        .unwrap();
        assert_ne!(fid1, 0);
        assert_eq!(rel1, "assets/models/aabbccdd00112233445566778899aabb.umesh");
        assert_eq!(msum1.model_count, 1);
        assert_eq!(msum1.model_cache_hits, 0);

        let umesh_file = model_out.join("aabbccdd00112233445566778899aabb.umesh");
        let mesh_json = unbound_bundle::umesh::read_mesh_json_from_file(&umesh_file, 0).unwrap();
        let mesh_val: serde_json::Value = serde_json::from_slice(&mesh_json).unwrap();
        assert_eq!(mesh_val["vertexCount"], 3);

        let mut msum2 = IosAssetPackSummary::default();
        let (fid2, rel2, _, _) = pack_single_model(
            &obj_path,
            "aabbccdd00112233445566778899aabb",
            "Assets/tri.obj",
            &obj_meta_val,
            &unity_ver,
            &db,
            &fp,
            &model_out,
            Some(&model_cache),
            &mut msum2,
        )
        .unwrap();
        assert_eq!(fid2, fid1);
        assert_eq!(rel2, rel1);
        assert_eq!(msum2.model_count, 1);
        assert_eq!(msum2.model_cache_hits, 1);

        // Mutating the referenced .mtl material library must invalidate the .umesh disk cache.
        fs::write(&mtl_path, "newmtl Red\nKd 0.0 1.0 0.0\n").unwrap();
        let mut msum3 = IosAssetPackSummary::default();
        pack_single_model(
            &obj_path,
            "aabbccdd00112233445566778899aabb",
            "Assets/tri.obj",
            &obj_meta_val,
            &unity_ver,
            &db,
            &fp,
            &model_out,
            Some(&model_cache),
            &mut msum3,
        )
        .unwrap();
        assert_eq!(msum3.model_count, 1);
        assert_eq!(
            msum3.model_cache_hits, 0,
            "changing an .obj's external .mtl dependency must miss the .umesh disk cache"
        );

        let _ = fs::remove_dir_all(&dir);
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
    fn parse_unity_material_maps_builtin_extra_shader_file_ids_accurately() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-ios-mat-builtin-ids-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let extra = "0000000000000000f000000000000000";
        let default = "0000000000000000e000000000000000";
        let custom = "1234567890abcdef1234567890abcdef";
        let parse_case = |fname: &str, fid: i64, guid: &str| {
            let p = dir.join(format!("{fname}.mat"));
            fs::write(
                &p,
                format!(
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!21 &2100000\nMaterial:\n  m_Name: {fname}\n  m_Shader: {{fileID: {fid}, guid: {guid}, type: 0}}\n"
                ),
            )
            .unwrap();
            parse_unity_material(&p).unwrap()
        };

        let unlit_color = parse_case("Band", 10755, extra);
        assert_eq!(unlit_color.shader_name, "Unlit/Color");
        assert_eq!(unlit_color.shader_kind, "unlit");

        let unlit_trans = parse_case("Trans", 10750, extra);
        assert_eq!(unlit_trans.shader_name, "Unlit/Transparent");
        assert_eq!(unlit_trans.shader_kind, "unlit");

        let unlit_cutout = parse_case("Cutout", 10751, extra);
        assert_eq!(unlit_cutout.shader_name, "Unlit/Transparent Cutout");
        assert_eq!(unlit_cutout.shader_kind, "unlit");

        let unlit_tex = parse_case("Tex", 10752, extra);
        assert_eq!(unlit_tex.shader_name, "Unlit/Texture");
        assert_eq!(unlit_tex.shader_kind, "unlit");

        let sprites_mask = parse_case("Mask", 10757, extra);
        assert_eq!(sprites_mask.shader_name, "Sprites/Default");
        assert_eq!(sprites_mask.shader_kind, "sprite");

        let ui_etc1 = parse_case("Etc1", 10783, extra);
        assert_eq!(ui_etc1.shader_name, "Sprites/Default");
        assert_eq!(ui_etc1.shader_kind, "sprite");

        // Controls: default 10755 and custom non-builtin GUID with fileID 10755 must NOT match
        // unity_builtin_extra's Unlit/Color entry.
        let default_10755 = parse_case("DebugDisplay", 10755, default);
        assert_eq!(default_10755.shader_name, "Standard");
        assert_eq!(default_10755.shader_kind, "lit");

        let custom_10755 = parse_case("CustomAsset", 10755, custom);
        assert_eq!(custom_10755.shader_name, "Standard");
        assert_eq!(custom_10755.shader_kind, "lit");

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
            IosTexturePackContext::default(),
            &dir,
            None,
            &mut index,
            &mut summary,
        )
        .unwrap();

        let utex_bytes = fs::read(dir.join("11223344556677889900aabbccddeeff.utex")).unwrap();
        let decoded = unbound_bundle::utex::decode(&utex_bytes).unwrap();
        assert_eq!(decoded.format, UtexFormat::Rgba8);
        let rgba = decoded.blocks();
        assert!(rgba.len() >= 4);
        let r = rgba[0];
        let g = rgba[1];
        let b = rgba[2];
        assert!(
            r < 120,
            "expected XYZ tangent normal R (~64), not DXT5nm R=255 (got rgba=[{r},{g},{b},{}])",
            rgba[3]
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
        crate::asset_discovery::scan_guid_references(model_meta.as_bytes(), &mut model_refs);
        assert!(
            model_refs
                .iter()
                .any(|g| g.to_string() == "a0f36fc0d25b946499ac2f95f2b6ab9b"),
            "ModelImporter.externalObjects material GUID must be discovered from .fbx.meta"
        );
        let mut mat_refs = Vec::new();
        crate::asset_discovery::scan_guid_references(mat_yaml.as_bytes(), &mut mat_refs);
        assert!(
            mat_refs
                .iter()
                .any(|g| g.to_string() == "e20889403221e4d4a939367b675af181"),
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

    #[test]
    fn reachable_audio_assets_exceeding_fallback_size_cap_are_packed() {
        let large_wav = 921_644; // > 512 KiB
        assert!(should_pack_audio_bytes(true, false, large_wav));
        assert!(should_pack_audio_bytes(false, true, large_wav));
        assert!(should_pack_audio_bytes(false, false, 512 * 1024));
        assert!(!should_pack_audio_bytes(false, false, large_wav));
    }

    #[test]
    fn shader_assets_in_resources_are_recognized() {
        assert!(is_shader_asset_ext("shader"));
        assert!(is_shader_asset_ext("shadergraph"));
        assert!(!is_shader_asset_ext("cginc"));
        assert_eq!(
            extract_resources_subpath("Assets/Utils/SoftMask/Shaders/Resources/SoftMask.shader"),
            Some("SoftMask".to_string())
        );
    }

    #[test]
    fn collects_serialize_reference_types_from_ref_ids_and_legacy_tables() {
        let yaml = r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!114 &11400000
MonoBehaviour:
  m_Name: Settings
  references:
    version: 2
    RefIds:
    - rid: 100
      type: {class: LocalizedStringDatabase, ns: UnityEngine.Localization.Settings,
        asm: Unity.Localization}
      data:
        m_UseFallback: 1
    - rid: 101
      type: {class: Outer+InnerNode, ns: Game.Data, asm: Game.Core}
      data: {}
    - rid: 102
      type: {class: GlobalRef, ns: '', asm: Assembly-CSharp}
      data: {}
    - rid: 103
      type: {class: 'GenericBox`1[System.String]', ns: Game.Data, asm: Game.Core}
      data: {}
"#;
        let docs = unbound_yaml::parse_documents(yaml).unwrap();
        let mut out = BTreeSet::new();
        collect_serialize_reference_types(&docs, &mut out);
        assert!(out.contains(&(
            "Unity.Localization".to_string(),
            "UnityEngine.Localization.Settings.LocalizedStringDatabase".to_string(),
        )));
        assert!(out.contains(&(
            "Game.Core".to_string(),
            "Game.Data.Outer/InnerNode".to_string(),
        )));
        assert!(out.contains(&("Assembly-CSharp".to_string(), "GlobalRef".to_string())));
        assert!(out.contains(&(
            "Game.Core".to_string(),
            "Game.Data.GenericBox`1".to_string(),
        )));

        // Legacy Unity `version: 1` hex-keyed `references:` table plus empty sentinel and `.DLL` suffix.
        let legacy_yaml = r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!114 &11400001
MonoBehaviour:
  m_Name: LegacySettings
  references:
    version: 1
    00000000:
      type: {class: '', ns: '', asm: ''}
    00000001:
      type: {class: LegacyEntry, ns: Game.Legacy, asm: Game.Core.DLL}
      data: {}
"#;
        let legacy_docs = unbound_yaml::parse_documents(legacy_yaml).unwrap();
        let mut legacy_out = BTreeSet::new();
        collect_serialize_reference_types(&legacy_docs, &mut legacy_out);
        assert_eq!(legacy_out.len(), 1);
        assert!(legacy_out.contains(&(
            "Game.Core".to_string(),
            "Game.Legacy.LegacyEntry".to_string(),
        )));

        // Also extracts .NET assembly-qualified type names serialized in plain YAML string fields
        // (e.g. reflection-based service queues and polymorphic config assets).
        let aqn_yaml = r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!114 &11400000
MonoBehaviour:
  m_Name: ServiceConfig
  serviceBindings:
  - serviceClass: Sample.Core.StateService, Sample.Core, Version=0.0.0.0, Culture=neutral, PublicKeyToken=null
  - serviceClass: Sample.Core.Outer+NestedService, Sample.Core.dll, Version=1.0.0.0, Culture=neutral, PublicKeyToken=null
  - serviceClass: Sample.Core.Box`1[[System.Int32, mscorlib]], Sample.Core, Version=0.0.0.0, Culture=neutral, PublicKeyToken=null
  - shortClass: Sample.Consent.ConsentManager, Sample.Consent
  - plainPhrase: Hello, World
  - utf8Phrase: "Привет, мирш"
  - label: Not a type, just a note, Version=1
  - empty: ""
"#;
        let aqn_docs = unbound_yaml::parse_documents(aqn_yaml).unwrap();
        let mut aqn_out = BTreeSet::new();
        collect_serialize_reference_types(&aqn_docs, &mut aqn_out);
        assert_eq!(aqn_out.len(), 4);
        assert!(aqn_out.contains(&(
            "Sample.Core".to_string(),
            "Sample.Core.StateService".to_string(),
        )));
        assert!(aqn_out.contains(&(
            "Sample.Core".to_string(),
            "Sample.Core.Outer/NestedService".to_string(),
        )));
        assert!(aqn_out.contains(&("Sample.Core".to_string(), "Sample.Core.Box`1".to_string())));
        assert!(aqn_out.contains(&(
            "Sample.Consent".to_string(),
            "Sample.Consent.ConsentManager".to_string(),
        )));
    }

    #[test]
    fn pack_single_texture_scales_sprite_ppu_when_iphone_max_size_downscales() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_ios_sprite_ppu_scale_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let tex_out = dir.join("out_tex");
        fs::create_dir_all(&tex_out).unwrap();

        // 64x128 RGBA TGA sprite texture with spritePixelsToUnits=10 (world size 6.4 x 12.8).
        let tga_path = dir.join("sky.tga");
        let (w, h) = (64usize, 128usize);
        let mut tga = vec![0u8; 18 + w * h * 4];
        tga[2] = 2;
        tga[12] = (w & 0xff) as u8;
        tga[13] = ((w >> 8) & 0xff) as u8;
        tga[14] = (h & 0xff) as u8;
        tga[15] = ((h >> 8) & 0xff) as u8;
        tga[16] = 32;
        tga[17] = 8;
        for px in tga[18..].chunks_exact_mut(4) {
            px.copy_from_slice(&[80, 180, 250, 255]);
        }
        fs::write(&tga_path, &tga).unwrap();

        let guid = "aabbccddeeff00112233445566778899";
        let meta_downscaled = format!(
            "fileFormatVersion: 2\nguid: {guid}\nTextureImporter:\n  textureType: 8\n  spriteMode: 1\n  spritePixelsToUnits: 10\n  platformSettings:\n  - buildTarget: iPhone\n    maxTextureSize: 32\n    overridden: 1\n"
        );
        fs::write(dir.join("sky.tga.meta"), &meta_downscaled).unwrap();
        let meta_val = unbound_yaml::parse_value(&meta_downscaled).unwrap();

        let mut idx = PackedIosAssetIndex::default();
        let mut sum = IosAssetPackSummary::default();
        pack_single_texture(
            &tga_path,
            guid,
            &meta_val,
            IosTexturePackContext::default(),
            &tex_out,
            None,
            &mut idx,
            &mut sum,
        )
        .unwrap();

        let tex = idx.textures.get(guid).expect("packed texture");
        assert_eq!((tex.width, tex.height), (16, 32));
        let sp = idx
            .sprites
            .get(&format!("{guid}:21300000"))
            .expect("packed sprite");
        assert_eq!(sp.rect, [0.0, 0.0, 16.0, 32.0]);
        assert!(
            (sp.pixels_per_unit - 2.5).abs() < 1e-4,
            "expected scaled PPU 2.5 to preserve 6.4x12.8 world size, got {}",
            sp.pixels_per_unit
        );
        assert!((sp.rect[2] / sp.pixels_per_unit - 6.4).abs() < 1e-3);
        assert!((sp.rect[3] / sp.pixels_per_unit - 12.8).abs() < 1e-3);

        // Control: without downscaling, PPU stays 10.0.
        let meta_full = format!(
            "fileFormatVersion: 2\nguid: {guid}\nTextureImporter:\n  textureType: 8\n  spriteMode: 1\n  spritePixelsToUnits: 10\n  platformSettings:\n  - buildTarget: iPhone\n    maxTextureSize: 2048\n    overridden: 1\n"
        );
        fs::write(dir.join("sky.tga.meta"), &meta_full).unwrap();
        let meta_full_val = unbound_yaml::parse_value(&meta_full).unwrap();
        let mut idx_full = PackedIosAssetIndex::default();
        let mut sum_full = IosAssetPackSummary::default();
        pack_single_texture(
            &tga_path,
            guid,
            &meta_full_val,
            IosTexturePackContext::default(),
            &tex_out,
            None,
            &mut idx_full,
            &mut sum_full,
        )
        .unwrap();
        let sp_full = idx_full
            .sprites
            .get(&format!("{guid}:21300000"))
            .expect("packed full sprite");
        assert_eq!(sp_full.rect, [0.0, 0.0, 64.0, 128.0]);
        assert!((sp_full.pixels_per_unit - 10.0).abs() < 1e-4);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_project_input_manager_custom_axes() {
        let dir =
            std::env::temp_dir().join(format!("unbound-ios-input-axes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let asset = dir.join("InputManager.asset");
        fs::write(
            &asset,
            r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!13 &1
InputManager:
  m_ObjectHideFlags: 0
  serializedVersion: 2
  m_Axes:
  - serializedVersion: 3
    m_Name: Tap
    negativeButton:
    positiveButton: mouse 0
    altNegativeButton:
    altPositiveButton: space
    gravity: 1000
    dead: 0.001
    sensitivity: 1000
    snap: 1
    invert: 0
    type: 0
    axis: 0
    joyNum: 0
  - serializedVersion: 3
    m_Name: Music
    negativeButton:
    positiveButton: m
    altNegativeButton:
    altPositiveButton:
    gravity: 3
    dead: 0.001
    sensitivity: 3
    snap: 0
    invert: 1
    type: 0
    axis: 0
    joyNum: 0
"#,
        )
        .unwrap();
        let axes = parse_input_manager_axes(&asset);
        assert_eq!(axes.len(), 2);
        assert_eq!(axes[0].name, "Tap");
        assert_eq!(axes[0].positive, "mouse 0");
        assert_eq!(axes[0].alt_positive, "space");
        assert!(axes[0].snap);
        assert_eq!(axes[1].name, "Music");
        assert_eq!(axes[1].positive, "m");
        assert!(axes[1].invert);
        assert!(parse_input_manager_axes(&dir.join("Missing.asset")).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn packs_compute_shaders_and_bakes_shadergraphs_on_ios() {
        let dir =
            std::env::temp_dir().join(format!("unbound-ios-compute-sg-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let assets = dir.join("Assets");
        let res_compute = assets.join("Resources/Compute");
        let shaders_dir = assets.join("Shaders");
        let settings = dir.join("ProjectSettings");
        let packages = dir.join("Packages");
        fs::create_dir_all(&res_compute).unwrap();
        fs::create_dir_all(&shaders_dir).unwrap();
        fs::create_dir_all(&settings).unwrap();
        fs::create_dir_all(&packages).unwrap();

        fs::write(packages.join("manifest.json"), r#"{"dependencies":{}}"#).unwrap();
        fs::write(
            settings.join("ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            res_compute.join("Grid.compute"),
            "#pragma kernel Build\n[numthreads(64,1,1)]\nvoid Build() {}\n",
        )
        .unwrap();
        fs::write(
            res_compute.join("Grid.compute.meta"),
            "fileFormatVersion: 2\nguid: 11111111111111111111111111111111\nComputeShaderImporter:\n",
        )
        .unwrap();
        fs::write(
            shaders_dir.join("Ocean.shadergraph"),
            r#"{"m_Type":"UnityEditor.Rendering.Universal.ShaderGraph.UniversalLitSubTarget","m_SurfaceType":0}"#,
        )
        .unwrap();
        fs::write(
            shaders_dir.join("Ocean.shadergraph.meta"),
            "fileFormatVersion: 2\nguid: 22222222222222222222222222222222\nDefaultImporter:\n",
        )
        .unwrap();
        fs::write(shaders_dir.join("Common.shadersubgraph"), "{}").unwrap();
        fs::write(
            shaders_dir.join("Common.shadersubgraph.meta"),
            "fileFormatVersion: 2\nguid: 33333333333333333333333333333333\nScriptedImporter:\n  script: {fileID: 11500000, guid: 44444444444444444444444444444444, type: 3}\n",
        )
        .unwrap();

        let project = Project::open(&dir).expect("open temp project");
        let out_dir = dir.join("out");
        let mut seen_scripted: Vec<String> = Vec::new();
        let mut cb = |reqs: &[ScriptedIosAssetRequest]| -> Result<BTreeMap<String, (i64, String)>> {
            for r in reqs {
                seen_scripted.push(r.path.clone());
            }
            Ok(BTreeMap::new())
        };
        let summary = pack_ios_assets_with_scripted(&project, &out_dir, Some(&mut cb))
            .expect("pack iOS assets");
        assert!(summary.resource_count >= 1);

        let res_json: PackedIosResourcesIndex =
            serde_json::from_str(&fs::read_to_string(out_dir.join("resources.json")).unwrap())
                .unwrap();

        let compute = res_json
            .assets
            .get("11111111111111111111111111111111")
            .expect("compute shader packed");
        assert_eq!(compute.kind, "compute");
        assert_eq!(compute.main_file_id, 7_200_000);
        assert_eq!(compute.raw_path, "raw/11111111111111111111111111111111.bin");
        assert!(out_dir.join(&compute.raw_path).is_file());
        assert!(res_json.resources.iter().any(|r| {
            r.resource_path == "Compute/Grid"
                && r.guid == "11111111111111111111111111111111"
                && r.kind == "compute"
        }));

        let sg = res_json
            .assets
            .get("22222222222222222222222222222222")
            .expect("shadergraph stays registered as shader");
        assert_eq!(sg.kind, "shader");
        assert_eq!(sg.main_file_id, 4_800_000);
        assert!(
            !res_json
                .assets
                .contains_key("33333333333333333333333333333333"),
            "shadersubgraph should not emit runtime asset entry"
        );
        assert!(
            seen_scripted
                .iter()
                .any(|p| p.ends_with("Ocean.shadergraph")),
            "legacy DefaultImporter .shadergraph should be passed to scripted importer: {seen_scripted:?}"
        );
        assert!(
            seen_scripted
                .iter()
                .any(|p| p.ends_with("Common.shadersubgraph")),
            ".shadersubgraph should be passed to scripted importer: {seen_scripted:?}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bakes_addressables_only_shadergraphs_when_build_scene_filters_reachability() {
        let dir = std::env::temp_dir().join(format!("unbound-ios-addr-sg-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let assets = dir.join("Assets");
        let scenes_dir = assets.join("Scenes");
        let fx_dir = assets.join("Effects");
        let editor_dir = assets.join("Editor");
        let settings = dir.join("ProjectSettings");
        let packages = dir.join("Packages");
        fs::create_dir_all(&scenes_dir).unwrap();
        fs::create_dir_all(&fx_dir).unwrap();
        fs::create_dir_all(&editor_dir).unwrap();
        fs::create_dir_all(&settings).unwrap();
        fs::create_dir_all(&packages).unwrap();

        fs::write(packages.join("manifest.json"), r#"{"dependencies":{}}"#).unwrap();
        fs::write(
            settings.join("ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            settings.join("EditorBuildSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Boot.unity\n    guid: 10000000000000000000000000000001\n",
        )
        .unwrap();
        fs::write(
            scenes_dir.join("Boot.unity"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  m_Name: Root\n--- !u!114 &2\nMonoBehaviour:\n  m_Asset: {fileID: 2100000, guid: 10000000000000000000000000000002, type: 2}\n",
        )
        .unwrap();
        fs::write(
            scenes_dir.join("Boot.unity.meta"),
            "fileFormatVersion: 2\nguid: 10000000000000000000000000000001\nDefaultImporter:\n",
        )
        .unwrap();
        fs::write(
            scenes_dir.join("BootMat.mat"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!21 &2100000\nMaterial:\n  m_Name: BootMat\n",
        )
        .unwrap();
        fs::write(
            scenes_dir.join("BootMat.mat.meta"),
            "fileFormatVersion: 2\nguid: 10000000000000000000000000000002\nNativeFormatImporter:\n",
        )
        .unwrap();
        // Unreachable from Boot.unity (simulating an Addressables-only ShaderGraph + SubGraph).
        fs::write(
            fx_dir.join("Banner.shadergraph"),
            r#"{"m_SGVersion":2,"m_Type":"UnityEditor.ShaderGraph.GraphData","m_Path":"Custom Graphs"}"#,
        )
        .unwrap();
        fs::write(
            fx_dir.join("Banner.shadergraph.meta"),
            "fileFormatVersion: 2\nguid: 20000000000000000000000000000001\nScriptedImporter:\n  script: {fileID: 11500000, guid: 625f186215c104763be7675aa2d941aa, type: 3}\n",
        )
        .unwrap();
        fs::write(fx_dir.join("BannerHelper.shadersubgraph"), "{}").unwrap();
        fs::write(
            fx_dir.join("BannerHelper.shadersubgraph.meta"),
            "fileFormatVersion: 2\nguid: 20000000000000000000000000000002\nScriptedImporter:\n  script: {fileID: 11500000, guid: 625f186215c104763be7675aa2d941aa, type: 3}\n",
        )
        .unwrap();
        // Control: Editor-folder ShaderGraph must not be baked.
        fs::write(editor_dir.join("Preview.shadergraph"), "{}").unwrap();
        fs::write(
            editor_dir.join("Preview.shadergraph.meta"),
            "fileFormatVersion: 2\nguid: 20000000000000000000000000000003\nDefaultImporter:\n",
        )
        .unwrap();

        let project = Project::open(&dir).expect("open temp project");
        let out_dir = dir.join("out");
        let mut seen_scripted: Vec<String> = Vec::new();
        let mut cb = |reqs: &[ScriptedIosAssetRequest]| -> Result<BTreeMap<String, (i64, String)>> {
            for r in reqs {
                seen_scripted.push(r.path.clone());
            }
            Ok(BTreeMap::new())
        };
        pack_ios_assets_with_scripted(&project, &out_dir, Some(&mut cb)).expect("pack iOS assets");

        assert!(
            seen_scripted
                .iter()
                .any(|p| p.ends_with("Banner.shadergraph")),
            "Addressables-only .shadergraph must be baked even with build-scene reachability filtering: {seen_scripted:?}"
        );
        assert!(
            seen_scripted
                .iter()
                .any(|p| p.ends_with("BannerHelper.shadersubgraph")),
            "Addressables-only .shadersubgraph must be baked: {seen_scripted:?}"
        );
        assert!(
            !seen_scripted
                .iter()
                .any(|p| p.ends_with("Preview.shadergraph")),
            "Editor/ .shadergraph control must remain excluded: {seen_scripted:?}"
        );
        let res_json: PackedIosResourcesIndex =
            serde_json::from_str(&fs::read_to_string(out_dir.join("resources.json")).unwrap())
                .unwrap();
        assert_eq!(
            res_json
                .shader_guids
                .get("20000000000000000000000000000001")
                .map(String::as_str),
            Some("Custom Graphs/Banner")
        );
        assert!(
            res_json
                .assets
                .contains_key("20000000000000000000000000000001"),
            "Addressables-only .shadergraph should also be registered in resources.json assets"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_ios_assets_discovers_model_embedded_material_textures_and_external_materials() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-ios-model-tex-discover-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Assets/Models")).unwrap();
        fs::create_dir_all(dir.join("Assets/Textures")).unwrap();
        fs::create_dir_all(dir.join("Assets/Scenes")).unwrap();
        fs::create_dir_all(dir.join("Packages")).unwrap();
        fs::create_dir_all(dir.join("ProjectSettings")).unwrap();
        fs::write(
            dir.join("Packages/manifest.json"),
            "{\"dependencies\":{}}\n",
        )
        .unwrap();
        fs::write(
            dir.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            dir.join("ProjectSettings/EditorBuildSettings.asset"),
            "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n    guid: 10000000000000000000000000000001\n",
        )
        .unwrap();

        // Model referenced by the enabled scene; its embedded `.mtl` references `FloorTex.png`,
        // which is NOT referenced by any YAML scene/prefab/material file.
        let model_guid = "20000000000000000000000000000002";
        let used_tex_guid = "30000000000000000000000000000003";
        let unused_tex_guid = "40000000000000000000000000000004";

        fs::write(
            dir.join("Assets/Scenes/Main.unity"),
            format!(
                "%YAML 1.1\n--- !u!1001 &10\nPrefabInstance:\n  m_SourcePrefab: {{fileID: 100100000, guid: {model_guid}, type: 3}}\n"
            ),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Scenes/Main.unity.meta"),
            "fileFormatVersion: 2\nguid: 10000000000000000000000000000001\n",
        )
        .unwrap();

        fs::write(
            dir.join("Assets/Models/Room.mtl"),
            "newmtl FloorMat\nKd 1.0 1.0 1.0\nmap_Kd FloorTex.png\n",
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Models/Room.obj"),
            "mtllib Room.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 0 1\nusemtl FloorMat\nf 1/1 2/2 3/3\n",
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Models/Room.obj.meta"),
            format!(
                "fileFormatVersion: 2\nguid: {model_guid}\nModelImporter:\n  materials:\n    materialImportMode: 2\n    materialLocation: 1\n"
            ),
        )
        .unwrap();

        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([120, 180, 90, 255]));
        img.save(dir.join("Assets/Textures/FloorTex.png")).unwrap();
        fs::write(
            dir.join("Assets/Textures/FloorTex.png.meta"),
            format!("fileFormatVersion: 2\nguid: {used_tex_guid}\nTextureImporter:\n  serializedVersion: 11\n"),
        )
        .unwrap();

        // Control: an unrelated texture that must remain pruned when reachability is active.
        img.save(dir.join("Assets/Textures/Unused.png")).unwrap();
        fs::write(
            dir.join("Assets/Textures/Unused.png.meta"),
            format!("fileFormatVersion: 2\nguid: {unused_tex_guid}\nTextureImporter:\n  serializedVersion: 11\n"),
        )
        .unwrap();

        let project = Project::open(&dir).expect("open temp project");
        // Run twice: first populates `ios-model-cache` (cache miss), second hits `ios-model-cache`.
        for (pass, out_name) in [(1, "out1"), (2, "out2")] {
            let out_dir = dir.join(out_name);
            let summary =
                pack_ios_assets_with_scripted(&project, &out_dir, None).expect("pack iOS assets");
            if pass == 2 {
                assert!(
                    summary.model_cache_hits >= 1,
                    "second pass must exercise .umesh cache hit path"
                );
            }
            let res_json: PackedIosResourcesIndex =
                serde_json::from_str(&fs::read_to_string(out_dir.join("resources.json")).unwrap())
                    .unwrap();
            assert!(
                res_json.assets.contains_key(used_tex_guid),
                "pass {pass}: embedded model material texture FloorTex.png must be packed"
            );
            assert!(
                summary.reachable_guids.contains(used_tex_guid),
                "pass {pass}: FloorTex.png GUID must be recorded in reachable_guids"
            );
            assert!(
                !res_json.assets.contains_key(unused_tex_guid),
                "pass {pass}: unreferenced control texture must stay excluded"
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_single_texture_preserves_is_readable_uncompressed_rgba8() {
        let dir =
            std::env::temp_dir().join(format!("unbound-ios-readable-tex-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let tex_out = dir.join("out");
        fs::create_dir_all(&tex_out).unwrap();

        let img = image::RgbaImage::from_pixel(16, 16, image::Rgba([20, 80, 200, 255]));
        let rw_path = dir.join("Canvas.png");
        let ro_path = dir.join("Opaque.png");
        img.save(&rw_path).unwrap();
        img.save(&ro_path).unwrap();

        let rw_meta = unbound_yaml::parse_value(
            "fileFormatVersion: 2\nguid: 11111111111111111111111111111111\nTextureImporter:\n  serializedVersion: 11\n  isReadable: 1\n",
        )
        .unwrap();
        let ro_meta = unbound_yaml::parse_value(
            "fileFormatVersion: 2\nguid: 22222222222222222222222222222222\nTextureImporter:\n  serializedVersion: 11\n  isReadable: 0\n",
        )
        .unwrap();

        let mut index = PackedIosAssetIndex::default();
        let mut summary = IosAssetPackSummary::default();
        pack_single_texture(
            &rw_path,
            "11111111111111111111111111111111",
            &rw_meta,
            IosTexturePackContext::default(),
            &tex_out,
            None,
            &mut index,
            &mut summary,
        )
        .unwrap();
        pack_single_texture(
            &ro_path,
            "22222222222222222222222222222222",
            &ro_meta,
            IosTexturePackContext::default(),
            &tex_out,
            None,
            &mut index,
            &mut summary,
        )
        .unwrap();

        let rw = &index.textures["11111111111111111111111111111111"];
        assert!(rw.readable);
        assert!(
            rw.format.starts_with("RGBA8"),
            "readable texture must stay RGBA8, got {}",
            rw.format
        );
        let decoded = unbound_bundle::utex::decode(
            &fs::read(tex_out.join("11111111111111111111111111111111.utex")).unwrap(),
        )
        .unwrap();
        assert_eq!(decoded.format, UtexFormat::Rgba8);

        let ro = &index.textures["22222222222222222222222222222222"];
        assert!(!ro.readable);
        assert!(
            ro.format.starts_with("ASTC"),
            "non-readable 16x16 texture should compress to ASTC, got {}",
            ro.format
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_ios_assets_packs_ui_toolkit_tss_imports_and_project_database_urls() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-ios-uitk-refs-{}-{}",
            std::process::id(),
            TEST_TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Assets/Scenes")).unwrap();
        fs::create_dir_all(dir.join("Assets/UI/Themes")).unwrap();
        fs::create_dir_all(dir.join("Assets/UI/Styles")).unwrap();
        fs::create_dir_all(dir.join("Assets/UI/Icons")).unwrap();
        fs::create_dir_all(dir.join("Assets/Fonts")).unwrap();
        fs::create_dir_all(dir.join("Packages")).unwrap();
        fs::create_dir_all(dir.join("ProjectSettings")).unwrap();

        fs::write(dir.join("Packages/manifest.json"), r#"{"dependencies":{}}"#).unwrap();
        fs::write(
            dir.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();

        let scene_guid = "10000000000000000000000000000011";
        let portrait_tss_guid = "20000000000000000000000000000021";
        let base_tss_guid = "20000000000000000000000000000022";
        let screen_uss_guid = "20000000000000000000000000000023";
        let icon_guid = "20000000000000000000000000000024";
        let font_guid = "20000000000000000000000000000025";
        let unused_icon_guid = "20000000000000000000000000000026";
        let layout_uxml_guid = "20000000000000000000000000000027";
        let uxml_uss_guid = "20000000000000000000000000000028";

        fs::write(
            dir.join("ProjectSettings/EditorBuildSettings.asset"),
            format!(
                "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n    guid: {scene_guid}\n"
            ),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Scenes/Main.unity"),
            format!(
                "%YAML 1.1\n--- !u!114 &1\nMonoBehaviour:\n  themeUss: {{fileID: -4733365628477956816, guid: {portrait_tss_guid}, type: 3}}\n  sourceAsset: {{fileID: 9197481963319205126, guid: {layout_uxml_guid}, type: 3}}\n"
            ),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Scenes/Main.unity.meta"),
            format!("fileFormatVersion: 2\nguid: {scene_guid}\n"),
        )
        .unwrap();

        // Simulate Unity's ScriptedImporter .meta on .tss/.uss/.uxml files.
        let tss_meta = |g: &str| {
            format!(
                "fileFormatVersion: 2\nguid: {g}\nScriptedImporter:\n  script: {{fileID: 11500000, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}}\n"
            )
        };
        fs::write(
            dir.join("Assets/UI/Themes/RuntimeTheme-Portrait.tss"),
            "@import url(\"RuntimeTheme-Default.tss\");\n@import url(\"/Assets/UI/Styles/Screen.uss\");\n",
        )
        .unwrap();
        fs::write(
            dir.join("Assets/UI/Themes/RuntimeTheme-Portrait.tss.meta"),
            tss_meta(portrait_tss_guid),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/UI/Themes/RuntimeTheme-Default.tss"),
            "@import url(\"unity-theme://default\");\n",
        )
        .unwrap();
        fs::write(
            dir.join("Assets/UI/Themes/RuntimeTheme-Default.tss.meta"),
            tss_meta(base_tss_guid),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/UI/Styles/Screen.uss"),
            ":root {\n  -unity-font: url('project://database/Assets/Fonts/Custom%20Font.ttf');\n}\n.icon {\n  background-image: url('project://database/Assets/UI/Icons/Target%20Icon.png#Target');\n}\n",
        )
        .unwrap();
        fs::write(
            dir.join("Assets/UI/Styles/Screen.uss.meta"),
            tss_meta(screen_uss_guid),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/UI/Styles/Layout.uxml"),
            format!(
                "<ui:UXML xmlns:ui=\"UnityEngine.UIElements\">\n  <Style src=\"project://database/Assets/UI/Styles/Extra.uss?fileID=7433441132597879392&amp;guid={uxml_uss_guid}&amp;type=3#Extra\" />\n</ui:UXML>\n"
            ),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/UI/Styles/Layout.uxml.meta"),
            tss_meta(layout_uxml_guid),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/UI/Styles/Extra.uss"),
            ".extra { opacity: 1; }\n",
        )
        .unwrap();
        fs::write(
            dir.join("Assets/UI/Styles/Extra.uss.meta"),
            tss_meta(uxml_uss_guid),
        )
        .unwrap();

        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 200, 30, 255]));
        img.save(dir.join("Assets/UI/Icons/Target Icon.png"))
            .unwrap();
        fs::write(
            dir.join("Assets/UI/Icons/Target Icon.png.meta"),
            format!("fileFormatVersion: 2\nguid: {icon_guid}\n"),
        )
        .unwrap();
        img.save(dir.join("Assets/UI/Icons/Unused.png")).unwrap();
        fs::write(
            dir.join("Assets/UI/Icons/Unused.png.meta"),
            format!("fileFormatVersion: 2\nguid: {unused_icon_guid}\n"),
        )
        .unwrap();
        fs::write(dir.join("Assets/Fonts/Custom Font.ttf"), b"FAKEFONT").unwrap();
        fs::write(
            dir.join("Assets/Fonts/Custom Font.ttf.meta"),
            format!("fileFormatVersion: 2\nguid: {font_guid}\n"),
        )
        .unwrap();

        let project = Project::open(&dir).expect("open test project");
        let out_dir = dir.join("out");
        let summary = pack_ios_assets_with_options(&project, &out_dir, &[], &[], None)
            .expect("pack iOS assets");
        assert!(
            summary.has_ui_toolkit_assets,
            "UI Toolkit assets must set has_ui_toolkit_assets"
        );

        let res_json: PackedIosResourcesIndex =
            serde_json::from_str(&fs::read_to_string(out_dir.join("resources.json")).unwrap())
                .unwrap();
        for (label, g) in [
            ("RuntimeTheme-Portrait.tss", portrait_tss_guid),
            ("RuntimeTheme-Default.tss", base_tss_guid),
            ("Screen.uss", screen_uss_guid),
            ("Layout.uxml", layout_uxml_guid),
            ("Extra.uss (via UXML Style src)", uxml_uss_guid),
            ("Target Icon.png", icon_guid),
            ("Custom Font.ttf", font_guid),
        ] {
            assert!(
                res_json.assets.contains_key(g),
                "{label} ({g}) must be packed via UI Toolkit text references"
            );
        }
        assert!(
            !res_json.assets.contains_key(unused_icon_guid),
            "unreferenced control texture must stay excluded"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_ios_assets_stages_post_preprocess_preloaded_assets_transitively() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-ios-preloaded-{}-{}",
            std::process::id(),
            TEST_TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Assets/Scenes")).unwrap();
        fs::create_dir_all(dir.join("Assets/Settings")).unwrap();
        fs::create_dir_all(dir.join("Packages")).unwrap();
        fs::create_dir_all(dir.join("ProjectSettings")).unwrap();

        fs::write(dir.join("Packages/manifest.json"), r#"{"dependencies":{}}"#).unwrap();
        fs::write(
            dir.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();

        let scene_guid = "30000000000000000000000000000001";
        let settings_guid = "30000000000000000000000000000002";
        let child_table_guid = "30000000000000000000000000000003";
        let unused_guid = "30000000000000000000000000000004";

        fs::write(
            dir.join("ProjectSettings/EditorBuildSettings.asset"),
            format!(
                "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n    guid: {scene_guid}\n"
            ),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Scenes/Main.unity"),
            "%YAML 1.1\n--- !u!1 &1\nGameObject:\n  m_Name: Root\n",
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Scenes/Main.unity.meta"),
            format!("fileFormatVersion: 2\nguid: {scene_guid}\n"),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Settings/LocalizationConfig.asset"),
            format!(
                "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: LocalizationConfig\n  m_Table: {{fileID: 11400000, guid: {child_table_guid}, type: 2}}\n"
            ),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Settings/LocalizationConfig.asset.meta"),
            format!("fileFormatVersion: 2\nguid: {settings_guid}\n"),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Settings/StringTable.asset"),
            "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: StringTable\n",
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Settings/StringTable.asset.meta"),
            format!("fileFormatVersion: 2\nguid: {child_table_guid}\n"),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Settings/Unused.asset"),
            "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: Unused\n",
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Settings/Unused.asset.meta"),
            format!("fileFormatVersion: 2\nguid: {unused_guid}\n"),
        )
        .unwrap();

        let project = Project::open(&dir).expect("open test project");
        let out_dir = dir.join("out");
        let preloaded = vec![(settings_guid.to_string(), 11400000i64)];
        let _ = pack_ios_assets_with_options(&project, &out_dir, &[], &preloaded, None)
            .expect("pack iOS assets");

        let res_json: PackedIosResourcesIndex =
            serde_json::from_str(&fs::read_to_string(out_dir.join("resources.json")).unwrap())
                .unwrap();
        assert!(
            res_json.assets.contains_key(settings_guid),
            "post-preprocess preloaded asset must be packed"
        );
        assert!(
            res_json.assets.contains_key(child_table_guid),
            "transitive dependency of preloaded asset must be packed"
        );
        assert!(
            !res_json.assets.contains_key(unused_guid),
            "unreferenced control asset must stay excluded"
        );
        assert!(
            res_json
                .preloaded_assets
                .iter()
                .any(|p| p.guid == settings_guid && p.file_id == 11400000),
            "resources.json preloaded_assets must include post-preprocess entry"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_ios_assets_without_build_scenes_packs_referenced_package_runtime_assets() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-ios-no-build-scenes-pkg-{}-{}",
            std::process::id(),
            TEST_TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Assets/Scenes")).unwrap();
        fs::create_dir_all(dir.join("Packages/com.example.rp/Runtime/Materials")).unwrap();
        fs::create_dir_all(dir.join("Packages/com.example.rp/Editor")).unwrap();
        fs::create_dir_all(dir.join("ProjectSettings")).unwrap();

        fs::write(
            dir.join("Packages/com.example.rp/package.json"),
            r#"{"name":"com.example.rp","version":"1.0.0"}"#,
        )
        .unwrap();
        fs::write(
            dir.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.example.rp":"file:com.example.rp"}}"#,
        )
        .unwrap();
        fs::write(
            dir.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();

        let scene_guid = "40000000000000000000000000000001";
        let pkg_mat_guid = "40000000000000000000000000000002";
        let editor_shader_guid = "40000000000000000000000000000003";
        let gfx_pkg_asset_guid = "40000000000000000000000000000004";

        // Intentionally NO ProjectSettings/EditorBuildSettings.asset.
        // GraphicsSettings.asset references a runtime package asset not referenced by scenes.
        fs::write(
            dir.join("ProjectSettings/GraphicsSettings.asset"),
            format!(
                "%YAML 1.1\n--- !u!30 &1\nGraphicsSettings:\n  m_CustomRenderPipeline: {{fileID: 11400000, guid: {gfx_pkg_asset_guid}, type: 2}}\n"
            ),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Scenes/Demo.unity"),
            format!(
                "%YAML 1.1\n--- !u!23 &1\nMeshRenderer:\n  m_Materials:\n  - {{fileID: 2100000, guid: {pkg_mat_guid}, type: 2}}\n  m_Bake: {{fileID: 4800000, guid: {editor_shader_guid}, type: 3}}\n"
            ),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Scenes/Demo.unity.meta"),
            format!("fileFormatVersion: 2\nguid: {scene_guid}\n"),
        )
        .unwrap();
        fs::write(
            dir.join("Packages/com.example.rp/Runtime/Materials/Default.mat"),
            "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: Default\n",
        )
        .unwrap();
        fs::write(
            dir.join("Packages/com.example.rp/Runtime/Materials/Default.mat.meta"),
            format!("fileFormatVersion: 2\nguid: {pkg_mat_guid}\n"),
        )
        .unwrap();
        fs::write(
            dir.join("Packages/com.example.rp/Runtime/Materials/PipelineSettings.asset"),
            "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: PipelineSettings\n",
        )
        .unwrap();
        fs::write(
            dir.join("Packages/com.example.rp/Runtime/Materials/PipelineSettings.asset.meta"),
            format!("fileFormatVersion: 2\nguid: {gfx_pkg_asset_guid}\n"),
        )
        .unwrap();
        fs::write(
            dir.join("Packages/com.example.rp/Editor/Bake.shader"),
            "Shader \"Hidden/Example/Bake\" { SubShader { Pass {} } }\n",
        )
        .unwrap();
        fs::write(
            dir.join("Packages/com.example.rp/Editor/Bake.shader.meta"),
            format!("fileFormatVersion: 2\nguid: {editor_shader_guid}\n"),
        )
        .unwrap();

        let project = Project::open(&dir).expect("open test project");
        let out_dir = dir.join("out");
        let _ = pack_ios_assets_with_options(&project, &out_dir, &[], &[], None)
            .expect("pack iOS assets");

        let res_json: PackedIosResourcesIndex =
            serde_json::from_str(&fs::read_to_string(out_dir.join("resources.json")).unwrap())
                .unwrap();
        assert!(
            res_json.assets.contains_key(pkg_mat_guid),
            "runtime package material referenced by scene must be packed even without EditorBuildSettings"
        );
        assert!(
            res_json.assets.contains_key(gfx_pkg_asset_guid),
            "runtime package asset referenced only by ProjectSettings/GraphicsSettings.asset must be packed even without EditorBuildSettings"
        );
        assert!(
            !res_json.assets.contains_key(editor_shader_guid),
            "Editor-only package shader control must remain excluded"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reconcile_ios_shader_bundle_merges_builtin_headers_and_hashed_shadergraphs() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-ios-shader-reconcile-{}-{}",
            std::process::id(),
            TEST_TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let sg_guid = "50000000000000000000000000000001";
        let regular_shader_guid = "50000000000000000000000000000002";
        let mut res = PackedIosResourcesIndex::default();
        res.assets.insert(
            sg_guid.to_string(),
            PackedIosAssetEntry {
                guid: sg_guid.to_string(),
                path: "Assets/Shaders/Dissolve.shadergraph".to_string(),
                kind: "shader".to_string(),
                main_file_id: 4_800_000,
                main_name: None,
                doc_path: String::new(),
                raw_path: String::new(),
            },
        );
        res.assets.insert(
            regular_shader_guid.to_string(),
            PackedIosAssetEntry {
                guid: regular_shader_guid.to_string(),
                path: "Assets/Shaders/CustomUnlit.shader".to_string(),
                kind: "shader".to_string(),
                main_file_id: 4_800_000,
                main_name: Some("Custom/Unlit".to_string()),
                doc_path: String::new(),
                raw_path: String::new(),
            },
        );
        res.shader_names.push("Shader Graphs/Dissolve".to_string());
        res.shader_names.push("Custom/Unlit".to_string());
        res.shader_guids
            .insert(sg_guid.to_string(), "Shader Graphs/Dissolve".to_string());
        res.shader_guids
            .insert(regular_shader_guid.to_string(), "Custom/Unlit".to_string());
        res.shader_headers.insert(
            "Shader Graphs/Dissolve".to_string(),
            "Shader \"Shader Graphs/Dissolve\" { SubShader { Pass {} } }".to_string(),
        );
        res.shader_headers.insert(
            "Custom/Unlit".to_string(),
            "Shader \"Custom/Unlit\" { Properties { _Color (\"Color\", Color) = (1,1,1,1) } SubShader { Pass {} } }".to_string(),
        );
        fs::write(
            dir.join("resources.json"),
            serde_json::to_string_pretty(&res).unwrap(),
        )
        .unwrap();

        let bundle = unbound_shaders::bundle::PrecompiledShaderBundle {
            device: "Metal".to_string(),
            unity_version: "6000.0.71f1".to_string(),
            shaders: vec![
                unbound_shaders::bundle::PackedShaderEntry {
                    name: "Hidden/TextCore/Distance Field SSD".to_string(),
                    guid: None,
                    virtual_path: "precompiled/TMP_SSD.shader".to_string(),
                    stripped_shaderlab: "Shader \"Hidden/TextCore/Distance Field SSD\" {\nProperties {\n    _GradientScale (\"Gradient Scale\", Float) = 5.0\n}\nSubShader {\nPass {\nCGPROGRAM\n// __UNBOUND_PRECOMPILED__:a\nENDCG\n}\n}\n}".to_string(),
                },
                unbound_shaders::bundle::PackedShaderEntry {
                    name: "Shader Graphs/Dissolve#0123456789abcdef".to_string(),
                    guid: None,
                    virtual_path: "generated/Dissolve.shader".to_string(),
                    stripped_shaderlab: "Shader \"Shader Graphs/Dissolve#0123456789abcdef\" {\nProperties {\n    _DissolveAmount (\"Amount\", Range(0, 1)) = 0.5\n}\nSubShader {\nTags { \"RenderPipeline\"=\"UniversalPipeline\" }\nPass {}\n}\n}".to_string(),
                },
            ],
            variants: Vec::new(),
            compute_kernels: Vec::new(),
        };
        let bundle_path = dir.join("shaders.ushader");
        fs::write(&bundle_path, bundle.encode().unwrap()).unwrap();

        reconcile_ios_shader_bundle_into_resources(&dir, &bundle_path)
            .expect("reconcile iOS shader bundle");

        // Preserve the exact resources.json bytes produced before shader reconciliation moved.
        assert_eq!(
            blake3_file_hex(&dir.join("resources.json")).unwrap(),
            "812ec96af792c90cde7fa1a45247496f60af8a09a7347fe495195806aaa58691"
        );
        let updated: PackedIosResourcesIndex =
            serde_json::from_str(&fs::read_to_string(dir.join("resources.json")).unwrap()).unwrap();
        let ssd = updated
            .shader_headers
            .get("Hidden/TextCore/Distance Field SSD")
            .expect("built-in shader header merged");
        assert!(ssd.contains("_GradientScale"), "got: {ssd}");
        assert!(!ssd.contains("CGPROGRAM"), "got: {ssd}");
        assert!(
            updated
                .shader_names
                .contains(&"Hidden/TextCore/Distance Field SSD".to_string())
        );

        let hashed = "Shader Graphs/Dissolve#0123456789abcdef";
        assert_eq!(
            updated.shader_guids.get(sg_guid).map(String::as_str),
            Some(hashed)
        );
        assert_eq!(updated.assets[sg_guid].main_name.as_deref(), Some(hashed));
        assert!(updated.shader_headers.contains_key(hashed));
        assert!(
            !updated
                .shader_headers
                .contains_key("Shader Graphs/Dissolve"),
            "unhashed stub header must be removed after reconciliation"
        );
        assert!(updated.shader_names.contains(&hashed.to_string()));
        assert!(
            !updated
                .shader_names
                .contains(&"Shader Graphs/Dissolve".to_string())
        );
        // Control: regular `.shader` entries must remain intact and unhashed.
        assert_eq!(
            updated
                .shader_guids
                .get(regular_shader_guid)
                .map(String::as_str),
            Some("Custom/Unlit")
        );
        assert_eq!(
            updated.assets[regular_shader_guid].main_name.as_deref(),
            Some("Custom/Unlit")
        );
        assert!(updated.shader_headers.contains_key("Custom/Unlit"));
        assert!(updated.shader_names.contains(&"Custom/Unlit".to_string()));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_ios_assets_doc_cache_invalidates_on_nested_prefab_edit_and_prunes_deletions() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-ios-doc-inc-{}-{}",
            std::process::id(),
            TEST_TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Assets/Scenes")).unwrap();
        fs::create_dir_all(dir.join("Assets/Prefabs")).unwrap();
        fs::create_dir_all(dir.join("Assets/Textures")).unwrap();
        fs::create_dir_all(dir.join("Packages")).unwrap();
        fs::create_dir_all(dir.join("ProjectSettings")).unwrap();

        fs::write(dir.join("Packages/manifest.json"), r#"{"dependencies":{}}"#).unwrap();
        fs::write(
            dir.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();

        let scene_guid = "60000000000000000000000000000001";
        let prefab_guid = "60000000000000000000000000000002";
        let mat_guid = "60000000000000000000000000000003";
        let tex_keep_guid = "60000000000000000000000000000004";
        let tex_del_guid = "60000000000000000000000000000005";

        fs::write(
            dir.join("ProjectSettings/EditorBuildSettings.asset"),
            format!(
                "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n    guid: {scene_guid}\n"
            ),
        )
        .unwrap();
        let write_scene = |with_del: bool| {
            let del = if with_del {
                format!("  m_ExtraTex: {{fileID: 2800000, guid: {tex_del_guid}, type: 3}}\n")
            } else {
                String::new()
            };
            fs::write(
                dir.join("Assets/Scenes/Main.unity"),
                format!(
                    "%YAML 1.1\n--- !u!1001 &100\nPrefabInstance:\n  m_Modification:\n    m_TransformParent: {{fileID: 0}}\n    m_Modifications: []\n    m_RemovedComponents: []\n  m_SourcePrefab: {{fileID: 100100000, guid: {prefab_guid}, type: 3}}\n--- !u!23 &200\nMeshRenderer:\n  m_Materials:\n  - {{fileID: 2100000, guid: {mat_guid}, type: 2}}\n  m_KeepTex: {{fileID: 2800000, guid: {tex_keep_guid}, type: 3}}\n{del}"
                ),
            )
            .unwrap();
        };
        write_scene(true);
        fs::write(
            dir.join("Assets/Scenes/Main.unity.meta"),
            format!("fileFormatVersion: 2\nguid: {scene_guid}\n"),
        )
        .unwrap();
        let write_prefab = |pos_x: i32| {
            fs::write(
                dir.join("Assets/Prefabs/Widget.prefab"),
                format!(
                    "%YAML 1.1\n--- !u!1 &100100000\nGameObject:\n  m_Name: Widget\n  m_Component:\n  - component: {{fileID: 400100000}}\n--- !u!4 &400100000\nTransform:\n  m_GameObject: {{fileID: 100100000}}\n  m_LocalPosition: {{x: {pos_x}, y: 0, z: 0}}\n"
                ),
            )
            .unwrap();
        };
        write_prefab(1);
        fs::write(
            dir.join("Assets/Prefabs/Widget.prefab.meta"),
            format!("fileFormatVersion: 2\nguid: {prefab_guid}\n"),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Textures/Static.mat"),
            "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: StaticMat\n",
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Textures/Static.mat.meta"),
            format!("fileFormatVersion: 2\nguid: {mat_guid}\n"),
        )
        .unwrap();
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([50, 100, 150, 255]));
        img.save(dir.join("Assets/Textures/Keep.png")).unwrap();
        fs::write(
            dir.join("Assets/Textures/Keep.png.meta"),
            format!("fileFormatVersion: 2\nguid: {tex_keep_guid}\n"),
        )
        .unwrap();
        img.save(dir.join("Assets/Textures/Del.png")).unwrap();
        fs::write(
            dir.join("Assets/Textures/Del.png.meta"),
            format!("fileFormatVersion: 2\nguid: {tex_del_guid}\n"),
        )
        .unwrap();

        let out = dir.join("out");
        let p1 = Project::open(&dir).unwrap();
        let s1 = pack_ios_assets(&p1, &out).unwrap();
        assert_eq!(s1.doc_cache_hits, 0);
        assert_eq!(s1.texture_cache_hits, 0);
        assert_eq!(s1.pruned_files, 0);

        let scene_udoc = out.join("scenes/0.udoc");
        let prefab_udoc = out.join(format!("docs/{prefab_guid}.udoc"));
        let mat_udoc = out.join(format!("docs/{mat_guid}.udoc"));
        let keep_utex = out.join(format!("assets/textures/{tex_keep_guid}.utex"));
        let del_utex = out.join(format!("assets/textures/{tex_del_guid}.utex"));
        let res_json = out.join("resources.json");
        assert!(scene_udoc.is_file());
        assert!(del_utex.is_file());

        let m_scene_1 = fs::metadata(&scene_udoc).unwrap().modified().unwrap();
        let m_mat_1 = fs::metadata(&mat_udoc).unwrap().modified().unwrap();
        let m_keep_1 = fs::metadata(&keep_utex).unwrap().modified().unwrap();
        let m_res_1 = fs::metadata(&res_json).unwrap().modified().unwrap();
        let scene_hash_1 = blake3_file_hex(&scene_udoc).unwrap();

        // No-op: 100% cache hits and exact mtimes preserved.
        std::thread::sleep(std::time::Duration::from_millis(30));
        let p2 = Project::open(&dir).unwrap();
        let s2 = pack_ios_assets(&p2, &out).unwrap();
        assert_eq!(s2.texture_cache_hits, 2);
        assert_eq!(s2.doc_cache_hits, 3);
        assert_eq!(s2.pruned_files, 0);
        assert_eq!(
            m_scene_1,
            fs::metadata(&scene_udoc).unwrap().modified().unwrap()
        );
        assert_eq!(
            m_mat_1,
            fs::metadata(&mat_udoc).unwrap().modified().unwrap()
        );
        assert_eq!(
            m_keep_1,
            fs::metadata(&keep_utex).unwrap().modified().unwrap()
        );
        assert_eq!(
            m_res_1,
            fs::metadata(&res_json).unwrap().modified().unwrap()
        );

        // Edit the nested prefab: scene .udoc and prefab .udoc must invalidate, while mat + tex keep mtimes.
        std::thread::sleep(std::time::Duration::from_millis(30));
        write_prefab(42);
        let p3 = Project::open(&dir).unwrap();
        let s3 = pack_ios_assets(&p3, &out).unwrap();
        assert_eq!(s3.texture_cache_hits, 2);
        assert_eq!(
            s3.doc_cache_hits, 1,
            "only untouched material doc should hit cache"
        );
        assert_ne!(
            scene_hash_1,
            blake3_file_hex(&scene_udoc).unwrap(),
            "flattened scene .udoc must invalidate when referenced prefab changes"
        );
        assert_ne!(
            m_scene_1,
            fs::metadata(&scene_udoc).unwrap().modified().unwrap()
        );
        assert_eq!(
            m_mat_1,
            fs::metadata(&mat_udoc).unwrap().modified().unwrap()
        );
        assert_eq!(
            m_keep_1,
            fs::metadata(&keep_utex).unwrap().modified().unwrap()
        );
        assert!(prefab_udoc.is_file());

        // Rename the nested prefab while keeping its GUID and YAML bytes identical:
        // DocumentLoader names the prefab root GameObject from the file stem, so the
        // flattened scene .udoc must invalidate and update.
        let scene_hash_3 = blake3_file_hex(&scene_udoc).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        fs::rename(
            dir.join("Assets/Prefabs/Widget.prefab"),
            dir.join("Assets/Prefabs/WidgetRenamed.prefab"),
        )
        .unwrap();
        fs::rename(
            dir.join("Assets/Prefabs/Widget.prefab.meta"),
            dir.join("Assets/Prefabs/WidgetRenamed.prefab.meta"),
        )
        .unwrap();
        let p3b = Project::open(&dir).unwrap();
        let s3b = pack_ios_assets(&p3b, &out).unwrap();
        assert_eq!(s3b.texture_cache_hits, 2);
        assert_eq!(
            s3b.doc_cache_hits, 1,
            "renamed prefab and dependent scene must miss doc cache while untouched mat hits"
        );
        assert_ne!(
            scene_hash_3,
            blake3_file_hex(&scene_udoc).unwrap(),
            "flattened scene .udoc must invalidate when referenced prefab is renamed"
        );

        // Delete Del.png and its reference: stale .utex must be pruned cleanly.
        std::thread::sleep(std::time::Duration::from_millis(30));
        write_scene(false);
        fs::remove_file(dir.join("Assets/Textures/Del.png")).unwrap();
        fs::remove_file(dir.join("Assets/Textures/Del.png.meta")).unwrap();
        let p4 = Project::open(&dir).unwrap();
        let s4 = pack_ios_assets(&p4, &out).unwrap();
        assert_eq!(s4.pruned_files, 1);
        assert!(!del_utex.exists(), "deleted texture .utex must be pruned");
        assert_eq!(
            m_keep_1,
            fs::metadata(&keep_utex).unwrap().modified().unwrap()
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_single_texture_encodes_lightmaps_by_hdr_encoding_and_invalidates_cache() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-ios-lightmap-hdr-{}-{}",
            std::process::id(),
            TEST_TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        let tex_out = dir.join("out");
        let cache_dir = dir.join("cache");
        fs::create_dir_all(&tex_out).unwrap();
        fs::create_dir_all(&cache_dir).unwrap();

        let exr_pixels: Vec<f32> = [2.0f32, 0.5, 0.25, 1.0].repeat(4 * 4);
        let exr_bytes =
            unbound_assets::image_io::encode_rgba_f32(4, 4, &exr_pixels, false).unwrap();
        let exr_path = dir.join("Lightmap-0_comp_light.exr");
        fs::write(&exr_path, &exr_bytes).unwrap();
        let guid = "70000000000000000000000000000001";
        let meta_yaml = format!(
            "fileFormatVersion: 2\nguid: {guid}\nTextureImporter:\n  serializedVersion: 12\n  textureType: 6\n  sRGBTexture: 1\n  mipmapEnabled: 0\n  textureCompression: 0\n"
        );
        fs::write(dir.join("Lightmap-0_comp_light.exr.meta"), &meta_yaml).unwrap();
        let meta_val = unbound_yaml::parse_meta_value(&meta_yaml).unwrap();

        // 1) DoubleLDR lightmap encoding (Unity iOS Low / default on 6000.0):
        let ctx_dldr = IosTexturePackContext {
            lighting: unbound_compat::LightingEncodings {
                lightmap: unbound_compat::HdrEncoding::DoubleLdr,
                cubemap: unbound_compat::HdrEncoding::Native,
            },
            gamma: false,
            measured_import_encoders: true,
        };
        let mut idx_dldr = PackedIosAssetIndex::default();
        let mut sum_dldr = IosAssetPackSummary::default();
        pack_single_texture(
            &exr_path,
            guid,
            &meta_val,
            ctx_dldr,
            &tex_out,
            Some(&cache_dir),
            &mut idx_dldr,
            &mut sum_dldr,
        )
        .unwrap();
        let meta_dldr = &idx_dldr.textures[guid];
        assert_eq!(
            meta_dldr.usage_mode,
            unbound_assets::texture::usage_mode::LIGHTMAP_DOUBLE_LDR
        );
        let utex_dldr =
            unbound_bundle::utex::decode(&fs::read(tex_out.join(format!("{guid}.utex"))).unwrap())
                .unwrap();
        assert_eq!(utex_dldr.format, UtexFormat::Rgba8);
        assert_eq!(sum_dldr.texture_cache_hits, 0);

        // 2) Switching to RGBM must miss cache and encode RGBA8 RGBM (usage_mode == LIGHTMAP_RGBM).
        let ctx_rgbm = IosTexturePackContext {
            lighting: unbound_compat::LightingEncodings {
                lightmap: unbound_compat::HdrEncoding::Rgbm,
                cubemap: unbound_compat::HdrEncoding::Native,
            },
            gamma: false,
            measured_import_encoders: true,
        };
        let mut idx_rgbm = PackedIosAssetIndex::default();
        let mut sum_rgbm = IosAssetPackSummary::default();
        pack_single_texture(
            &exr_path,
            guid,
            &meta_val,
            ctx_rgbm,
            &tex_out,
            Some(&cache_dir),
            &mut idx_rgbm,
            &mut sum_rgbm,
        )
        .unwrap();
        assert_eq!(
            sum_rgbm.texture_cache_hits, 0,
            "changing lighting encoding must miss .utex cache"
        );
        let meta_rgbm = &idx_rgbm.textures[guid];
        assert_eq!(
            meta_rgbm.usage_mode,
            unbound_assets::texture::usage_mode::LIGHTMAP_RGBM
        );
        let utex_rgbm =
            unbound_bundle::utex::decode(&fs::read(tex_out.join(format!("{guid}.utex"))).unwrap())
                .unwrap();
        assert_eq!(utex_rgbm.format, UtexFormat::Rgba8);
        assert_ne!(
            utex_dldr.blocks(),
            utex_rgbm.blocks(),
            "DoubleLDR and RGBM lightmap encodings must produce distinct payloads"
        );

        // 3) Control: Native/High HDR lightmap encoding preserves unclamped Rgba16F (usage_mode == 0).
        let ctx_native = IosTexturePackContext {
            lighting: unbound_compat::LightingEncodings {
                lightmap: unbound_compat::HdrEncoding::Native,
                cubemap: unbound_compat::HdrEncoding::Native,
            },
            gamma: false,
            measured_import_encoders: true,
        };
        let mut idx_native = PackedIosAssetIndex::default();
        let mut sum_native = IosAssetPackSummary::default();
        pack_single_texture(
            &exr_path,
            guid,
            &meta_val,
            ctx_native,
            &tex_out,
            Some(&cache_dir),
            &mut idx_native,
            &mut sum_native,
        )
        .unwrap();
        assert_eq!(sum_native.texture_cache_hits, 0);
        assert_eq!(idx_native.textures[guid].usage_mode, 0);
        let utex_native =
            unbound_bundle::utex::decode(&fs::read(tex_out.join(format!("{guid}.utex"))).unwrap())
                .unwrap();
        assert_eq!(utex_native.format, UtexFormat::Rgba16F);
        let f32_px = unbound_bundle::utex::decode_to_rgba32f(
            utex_native.format,
            utex_native.width,
            utex_native.height,
            utex_native.blocks(),
        )
        .unwrap();
        let r = f32::from_le_bytes(f32_px[0..4].try_into().unwrap());
        assert!(
            (r - 2.0).abs() < 1e-2,
            "Native HDR lightmap should preserve r=2.0, got {r}"
        );

        // Repeat Native call hits cache.
        let mut idx_hit = PackedIosAssetIndex::default();
        let mut sum_hit = IosAssetPackSummary::default();
        pack_single_texture(
            &exr_path,
            guid,
            &meta_val,
            ctx_native,
            &tex_out,
            Some(&cache_dir),
            &mut idx_hit,
            &mut sum_hit,
        )
        .unwrap();
        assert_eq!(sum_hit.texture_cache_hits, 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_single_texture_applies_gamma_hdr_for_2d_default_exr_and_invalidates_cache() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-ios-gamma-hdr-{}-{}",
            std::process::id(),
            TEST_TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        let tex_out = dir.join("out");
        let cache_dir = dir.join("cache");
        fs::create_dir_all(&tex_out).unwrap();
        fs::create_dir_all(&cache_dir).unwrap();

        let exr_pixels: Vec<f32> = [0.25f32, 0.25, 0.25, 1.0].repeat(4 * 4);
        let exr_bytes =
            unbound_assets::image_io::encode_rgba_f32(4, 4, &exr_pixels, false).unwrap();
        let exr_path = dir.join("Env2D.exr");
        fs::write(&exr_path, &exr_bytes).unwrap();
        let guid = "70000000000000000000000000000002";
        let meta_yaml = format!(
            "fileFormatVersion: 2\nguid: {guid}\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  sRGBTexture: 0\n  mipmapEnabled: 0\n"
        );
        fs::write(dir.join("Env2D.exr.meta"), &meta_yaml).unwrap();
        let meta_val = unbound_yaml::parse_meta_value(&meta_yaml).unwrap();

        let read_r = |tex_out: &Path| {
            let dec = unbound_bundle::utex::decode(
                &fs::read(tex_out.join(format!("{guid}.utex"))).unwrap(),
            )
            .unwrap();
            assert_eq!(dec.format, UtexFormat::Rgba16F);
            let f32_px = unbound_bundle::utex::decode_to_rgba32f(
                dec.format,
                dec.width,
                dec.height,
                dec.blocks(),
            )
            .unwrap();
            f32::from_le_bytes(f32_px[0..4].try_into().unwrap())
        };

        // Linear color space (control): keeps raw 0.25.
        let ctx_linear = IosTexturePackContext {
            lighting: unbound_compat::LightingEncodings::default(),
            gamma: false,
            measured_import_encoders: true,
        };
        let mut idx_lin = PackedIosAssetIndex::default();
        let mut sum_lin = IosAssetPackSummary::default();
        pack_single_texture(
            &exr_path,
            guid,
            &meta_val,
            ctx_linear,
            &tex_out,
            Some(&cache_dir),
            &mut idx_lin,
            &mut sum_lin,
        )
        .unwrap();
        let r_linear = read_r(&tex_out);
        assert!(
            (r_linear - 0.25).abs() < 1e-2,
            "Linear 2D EXR must stay 0.25, got {r_linear}"
        );

        // Gamma color space: resolve_gamma_hdr applies linear->sRGB gamma lift (~0.535) and misses cache.
        let ctx_gamma = IosTexturePackContext {
            lighting: unbound_compat::LightingEncodings::default(),
            gamma: true,
            measured_import_encoders: true,
        };
        let mut idx_gam = PackedIosAssetIndex::default();
        let mut sum_gam = IosAssetPackSummary::default();
        pack_single_texture(
            &exr_path,
            guid,
            &meta_val,
            ctx_gamma,
            &tex_out,
            Some(&cache_dir),
            &mut idx_gam,
            &mut sum_gam,
        )
        .unwrap();
        assert_eq!(
            sum_gam.texture_cache_hits, 0,
            "switching color space Gamma vs Linear must miss .utex cache"
        );
        let r_gamma = read_r(&tex_out);
        assert!(
            r_gamma > 0.45 && r_gamma < 0.6,
            "Gamma 2D EXR must apply sRGB lift (~0.535), got {r_gamma}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_ios_assets_model_cache_survives_cs_rename_and_invalidates_on_mask_edit() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-ios-model-fp-{}-{}",
            std::process::id(),
            TEST_TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Assets/Scenes")).unwrap();
        fs::create_dir_all(dir.join("Assets/Models")).unwrap();
        fs::create_dir_all(dir.join("Assets/Animations")).unwrap();
        fs::create_dir_all(dir.join("Assets/Scripts")).unwrap();
        fs::create_dir_all(dir.join("Packages")).unwrap();
        fs::create_dir_all(dir.join("ProjectSettings")).unwrap();

        fs::write(dir.join("Packages/manifest.json"), r#"{"dependencies":{}}"#).unwrap();
        fs::write(
            dir.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();

        let scene_guid = "80000000000000000000000000000001";
        let model_guid = "80000000000000000000000000000002";
        let mask_guid = "80000000000000000000000000000003";
        let script_guid = "80000000000000000000000000000004";

        fs::write(
            dir.join("ProjectSettings/EditorBuildSettings.asset"),
            format!(
                "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n    guid: {scene_guid}\n"
            ),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Scenes/Main.unity"),
            format!(
                "%YAML 1.1\n--- !u!33 &1\nMeshFilter:\n  m_Mesh: {{fileID: 4300000, guid: {model_guid}, type: 3}}\n"
            ),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Scenes/Main.unity.meta"),
            format!("fileFormatVersion: 2\nguid: {scene_guid}\n"),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Models/Quad.obj"),
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nvn 0 0 1\nf 1//1 2//1 3//1\n",
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Models/Quad.obj.meta"),
            format!("fileFormatVersion: 2\nguid: {model_guid}\nModelImporter:\n  isReadable: 1\n"),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Animations/UpperBody.mask"),
            "%YAML 1.1\n--- !u!319 &31900000\nAvatarMask:\n  m_Name: UpperBody\n  m_Mask: 0100000001000000\n",
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Animations/UpperBody.mask.meta"),
            format!("fileFormatVersion: 2\nguid: {mask_guid}\n"),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Scripts/Gameplay.cs"),
            "public class Gameplay {}\n",
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Scripts/Gameplay.cs.meta"),
            format!("fileFormatVersion: 2\nguid: {script_guid}\n"),
        )
        .unwrap();

        let out = dir.join("out");
        let p1 = Project::open(&dir).unwrap();
        let s1 = pack_ios_assets(&p1, &out).unwrap();
        assert_eq!(s1.model_count, 1);
        assert_eq!(s1.model_cache_hits, 0);

        // Renaming an unrelated `.cs` script must NOT invalidate the `.umesh` model cache.
        fs::rename(
            dir.join("Assets/Scripts/Gameplay.cs"),
            dir.join("Assets/Scripts/GameplayRenamed.cs"),
        )
        .unwrap();
        fs::rename(
            dir.join("Assets/Scripts/Gameplay.cs.meta"),
            dir.join("Assets/Scripts/GameplayRenamed.cs.meta"),
        )
        .unwrap();
        let p2 = Project::open(&dir).unwrap();
        let s2 = pack_ios_assets(&p2, &out).unwrap();
        assert_eq!(s2.model_count, 1);
        assert_eq!(
            s2.model_cache_hits, 1,
            "renaming an unrelated .cs file must not invalidate cached iOS models"
        );

        // Editing an `.mask` AvatarMask file's contents MUST invalidate the `.umesh` model cache.
        fs::write(
            dir.join("Assets/Animations/UpperBody.mask"),
            "%YAML 1.1\n--- !u!319 &31900000\nAvatarMask:\n  m_Name: UpperBody\n  m_Mask: 0000000001000000\n",
        )
        .unwrap();
        let p3 = Project::open(&dir).unwrap();
        let s3 = pack_ios_assets(&p3, &out).unwrap();
        assert_eq!(s3.model_count, 1);
        assert_eq!(
            s3.model_cache_hits, 0,
            "editing an AvatarMask (.mask) file must invalidate cached iOS models"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_asset_guid_and_meta_fails_loudly_on_missing_corrupt_or_invalid_meta() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-ios-corrupt-meta-{}-{}",
            std::process::id(),
            TEST_TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Assets/Textures")).unwrap();
        fs::create_dir_all(dir.join("Packages")).unwrap();
        fs::create_dir_all(dir.join("ProjectSettings")).unwrap();

        fs::write(dir.join("Packages/manifest.json"), r#"{"dependencies":{}}"#).unwrap();
        fs::write(
            dir.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();

        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255]));
        let tex_path = dir.join("Assets/Textures/Broken.png");
        img.save(&tex_path).unwrap();

        // 1) Missing .meta must return Err (no synthetic GUID fabricated).
        let err_missing = read_asset_guid_and_meta(&tex_path, "Assets/Textures/Broken.png")
            .expect_err("missing .meta must fail loudly");
        assert!(
            format!("{err_missing:#}").contains("readable Unity .meta"),
            "unexpected error: {err_missing:#}"
        );

        // 2) Corrupt YAML .meta must return Err.
        let meta_path = dir.join("Assets/Textures/Broken.png.meta");
        fs::write(&meta_path, "fileFormatVersion: 2\nguid: [unterminated\n").unwrap();
        let err_corrupt = read_asset_guid_and_meta(&tex_path, "Assets/Textures/Broken.png")
            .expect_err("corrupt YAML .meta must fail loudly");
        assert!(
            format!("{err_corrupt:#}").contains("corrupt Unity .meta")
                || format!("{err_corrupt:#}").contains("missing a valid 32-hex guid"),
            "unexpected error: {err_corrupt:#}"
        );

        // 3) Valid YAML with invalid/non-32-hex GUID must return Err.
        fs::write(&meta_path, "fileFormatVersion: 2\nguid: not-a-valid-guid\n").unwrap();
        let err_invalid = read_asset_guid_and_meta(&tex_path, "Assets/Textures/Broken.png")
            .expect_err("non-32-hex guid must fail loudly");
        assert!(
            format!("{err_invalid:#}").contains("missing a valid 32-hex guid"),
            "unexpected error: {err_invalid:#}"
        );

        // 4) End-to-end pack_ios_assets must propagate the corrupt .meta error loudly.
        let project = Project::open(&dir).unwrap();
        let out = dir.join("out");
        let pack_err = pack_ios_assets(&project, &out)
            .expect_err("pack_ios_assets must fail loudly on corrupt .meta");
        assert!(
            format!("{pack_err:#}").contains("Broken.png"),
            "error should name the offending asset, got: {pack_err:#}"
        );

        // 5) Control: valid 32-hex uppercase GUID parses and normalizes to lowercase.
        fs::write(
            &meta_path,
            "fileFormatVersion: 2\nguid: 99AABBCCDD00112233445566778899AA\n",
        )
        .unwrap();
        let (guid, _) = read_asset_guid_and_meta(&tex_path, "Assets/Textures/Broken.png").unwrap();
        assert_eq!(guid, "99aabbccdd00112233445566778899aa");

        // 6) Control: Unity-ignored hidden paths, native Apple bundles, and StreamingAssets
        // without `.meta` files must NOT fail `pack_ios_assets` in the fallback WalkDir scan.
        fs::create_dir_all(dir.join("Assets/Plugins/iOS/Sdk.xcframework/ios-arm64")).unwrap();
        fs::write(
            dir.join("Assets/Plugins/iOS/Sdk.xcframework/Info.plist"),
            "<plist></plist>",
        )
        .unwrap();
        fs::create_dir_all(dir.join("Assets/Docs~")).unwrap();
        fs::write(dir.join("Assets/Docs~/README.md"), "# Ignored docs").unwrap();
        fs::create_dir_all(dir.join("Assets/.vscode")).unwrap();
        fs::write(dir.join("Assets/.vscode/settings.json"), "{}").unwrap();
        fs::create_dir_all(dir.join("Assets/StreamingAssets")).unwrap();
        fs::write(dir.join("Assets/StreamingAssets/config.json"), "{}").unwrap();
        let project_ok = Project::open(&dir).unwrap();
        let summary_ok = pack_ios_assets(&project_ok, &out)
            .expect("meta-less native bundles, hidden dirs, and StreamingAssets must be skipped");
        assert_eq!(summary_ok.texture_count, 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ios_host_managed_sources_enforce_colorspace_compute_audio_and_shutdown_parity() {
        let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("workspace root");
        let loader_src =
            fs::read_to_string(workspace_root.join("managed/Unbound.IosHost/IosResourceLoader.cs"))
                .expect("read IosResourceLoader.cs");
        let host_src =
            fs::read_to_string(workspace_root.join("managed/Unbound.IosHost/IosHost.cs"))
                .expect("read IosHost.cs");
        let runtime_src = fs::read_to_string(
            workspace_root.join("managed/Unbound.StandaloneHost/StandaloneHostRuntime.cs"),
        )
        .expect("read StandaloneHostRuntime.cs");

        assert!(
            loader_src.contains("StandaloneHostRuntime.SyncActiveColorSpace()")
                && runtime_src.contains("GfxStream.SetColorSpace(QualitySettings.s_ColorSpace)"),
            "IosResourceLoader must sync project ColorSpace to GfxStream on startup"
        );
        assert!(
            loader_src.contains(
                "AssetDatabaseRuntime.Importers[\"compute\"] = ComputeShaderImporter.Import;"
            ),
            "IosResourceLoader must wire compute assets to ComputeShaderImporter.Import"
        );
        assert!(
            !loader_src.contains("AudioClip.Create(name, 1, 1, 44100"),
            "IosResourceLoader must not silently fabricate a 1-sample AudioClip on failure"
        );
        assert!(
            host_src.contains("StandaloneHostRuntime.ShutdownEngine();")
                && runtime_src.contains("PlayerLoopDriver.Quit();")
                && runtime_src.contains("Transform.SyncJobs();"),
            "IosHost.ShutdownCore must run PlayerLoopDriver.Quit() and Transform.SyncJobs()"
        );
    }

    #[test]
    fn run_parallel_grouped_by_key_preserves_order_and_serializes_same_key() {
        use std::sync::Mutex;

        // Distinct keys + colliding keys interleaved: results must match input order exactly,
        // and items sharing a key must execute in strict ascending original order without overlap.
        let items: Vec<(u32, usize)> = (0..64usize).map(|i| ((i % 8) as u32, i)).collect();
        let active_per_key: Vec<Mutex<Vec<usize>>> =
            (0..8).map(|_| Mutex::new(Vec::new())).collect();

        let outputs = run_parallel_grouped_by_key(
            items,
            |(key, _)| *key,
            |(key, idx)| {
                // Deliberately vary work duration so distinct keys finish out of order.
                if idx % 3 == 0 {
                    std::thread::yield_now();
                }
                {
                    let mut log = active_per_key[key as usize].lock().unwrap();
                    log.push(idx);
                }
                (key, idx * 10 + 1)
            },
        );

        assert_eq!(outputs.len(), 64);
        for (i, (key, val)) in outputs.iter().enumerate() {
            assert_eq!(*key, (i % 8) as u32);
            assert_eq!(*val, i * 10 + 1);
        }
        for (k, log_mtx) in active_per_key.iter().enumerate() {
            let log = log_mtx.lock().unwrap();
            let expected: Vec<usize> = (0..64).filter(|i| i % 8 == k).collect();
            assert_eq!(
                *log, expected,
                "items sharing key {k} must execute sequentially in original order"
            );
        }
    }

    #[test]
    fn pack_ios_assets_parallel_packing_is_byte_deterministic_across_clean_runs() {
        let create_project = |root: &Path| {
            let _ = fs::remove_dir_all(root);
            fs::create_dir_all(root.join("Assets/Scenes")).unwrap();
            fs::create_dir_all(root.join("Assets/Models")).unwrap();
            fs::create_dir_all(root.join("Assets/Materials")).unwrap();
            fs::create_dir_all(root.join("Assets/Textures")).unwrap();
            fs::create_dir_all(root.join("Assets/Prefabs")).unwrap();
            fs::create_dir_all(root.join("Assets/Resources/Data")).unwrap();
            fs::create_dir_all(root.join("Assets/Shaders")).unwrap();
            fs::create_dir_all(root.join("Packages")).unwrap();
            fs::create_dir_all(root.join("ProjectSettings")).unwrap();

            fs::write(
                root.join("Packages/manifest.json"),
                r#"{"dependencies":{}}"#,
            )
            .unwrap();
            fs::write(
                root.join("ProjectSettings/ProjectVersion.txt"),
                "m_EditorVersion: 6000.0.71f1\n",
            )
            .unwrap();

            let mut scene_entries = String::new();
            for s in 0..3 {
                let s_guid = format!("9100000000000000000000000000000{s}");
                scene_entries.push_str(&format!(
                    "  - enabled: 1\n    path: Assets/Scenes/Level{s}.unity\n    guid: {s_guid}\n"
                ));
                let prefab_guid = format!("9200000000000000000000000000000{s}");
                let model_guid = format!("9300000000000000000000000000000{s}");
                let mat_guid = format!("9400000000000000000000000000000{s}");
                let tex_guid = format!("9500000000000000000000000000000{s}");
                let shader_guid = format!("9600000000000000000000000000000{s}");

                fs::write(
                    root.join(format!("Assets/Scenes/Level{s}.unity")),
                    format!(
                        "%YAML 1.1\n--- !u!1001 &100\nPrefabInstance:\n  m_Modification:\n    m_TransformParent: {{fileID: 0}}\n    m_Modifications: []\n    m_RemovedComponents: []\n  m_SourcePrefab: {{fileID: 100100000, guid: {prefab_guid}, type: 3}}\n--- !u!33 &200\nMeshFilter:\n  m_Mesh: {{fileID: 4300000, guid: {model_guid}, type: 3}}\n--- !u!23 &201\nMeshRenderer:\n  m_Materials:\n  - {{fileID: 2100000, guid: {mat_guid}, type: 2}}\n"
                    ),
                )
                .unwrap();
                fs::write(
                    root.join(format!("Assets/Scenes/Level{s}.unity.meta")),
                    format!("fileFormatVersion: 2\nguid: {s_guid}\n"),
                )
                .unwrap();

                fs::write(
                    root.join(format!("Assets/Prefabs/Prop{s}.prefab")),
                    format!(
                        "%YAML 1.1\n--- !u!1 &100100000\nGameObject:\n  m_Name: Prop{s}\n  m_Component:\n  - component: {{fileID: 400100000}}\n--- !u!4 &400100000\nTransform:\n  m_GameObject: {{fileID: 100100000}}\n  m_LocalPosition: {{x: {s}, y: 0, z: 0}}\n"
                    ),
                )
                .unwrap();
                fs::write(
                    root.join(format!("Assets/Prefabs/Prop{s}.prefab.meta")),
                    format!("fileFormatVersion: 2\nguid: {prefab_guid}\n"),
                )
                .unwrap();

                fs::write(
                    root.join(format!("Assets/Models/Mesh{s}.obj")),
                    format!(
                        "v 0 0 0\nv {} 0 0\nv 0 {} 0\nvn 0 0 1\nvt 0 0\nvt 1 0\nvt 0 1\nf 1/1/1 2/2/1 3/3/1\n",
                        s + 1,
                        s + 1
                    ),
                )
                .unwrap();
                fs::write(
                    root.join(format!("Assets/Models/Mesh{s}.obj.meta")),
                    format!(
                        "fileFormatVersion: 2\nguid: {model_guid}\nModelImporter:\n  isReadable: 1\n"
                    ),
                )
                .unwrap();

                fs::write(
                    root.join(format!("Assets/Shaders/Custom{s}.shader")),
                    format!("Shader \"Custom/Parallel{s}\" {{ SubShader {{ Pass {{}} }} }}\n"),
                )
                .unwrap();
                fs::write(
                    root.join(format!("Assets/Shaders/Custom{s}.shader.meta")),
                    format!("fileFormatVersion: 2\nguid: {shader_guid}\n"),
                )
                .unwrap();

                fs::write(
                    root.join(format!("Assets/Materials/Mat{s}.mat")),
                    format!(
                        "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: Mat{s}\n  m_Shader: {{fileID: 4800000, guid: {shader_guid}, type: 3}}\n  m_SavedProperties:\n    m_TexEnvs:\n    - _MainTex:\n        m_Texture: {{fileID: 2800000, guid: {tex_guid}, type: 3}}\n        m_Scale: {{x: 1, y: 1}}\n        m_Offset: {{x: 0, y: 0}}\n"
                    ),
                )
                .unwrap();
                fs::write(
                    root.join(format!("Assets/Materials/Mat{s}.mat.meta")),
                    format!("fileFormatVersion: 2\nguid: {mat_guid}\n"),
                )
                .unwrap();

                let mut img = image::RgbaImage::new(16, 16);
                for y in 0..16 {
                    for x in 0..16 {
                        img.put_pixel(
                            x,
                            y,
                            image::Rgba([
                                ((x * 16 + s as u32 * 31) % 256) as u8,
                                ((y * 16 + s as u32 * 53) % 256) as u8,
                                (80 + s as u32 * 40) as u8,
                                255,
                            ]),
                        );
                    }
                }
                img.save(root.join(format!("Assets/Textures/Tex{s}.png")))
                    .unwrap();
                fs::write(
                    root.join(format!("Assets/Textures/Tex{s}.png.meta")),
                    format!(
                        "fileFormatVersion: 2\nguid: {tex_guid}\nTextureImporter:\n  textureType: 8\n  mipmapEnabled: 1\n"
                    ),
                )
                .unwrap();
            }

            // Extra textures + Resources text assets to exercise concurrent rayon batches.
            for i in 0..8u32 {
                let res_tex_guid = format!("970000000000000000000000000000{i:02}");
                let img = image::RgbaImage::from_pixel(
                    16,
                    16,
                    image::Rgba([(i * 29) as u8, (i * 47) as u8, (i * 71) as u8, 255]),
                );
                img.save(root.join(format!("Assets/Resources/Data/Icon{i}.png")))
                    .unwrap();
                fs::write(
                    root.join(format!("Assets/Resources/Data/Icon{i}.png.meta")),
                    format!(
                        "fileFormatVersion: 2\nguid: {res_tex_guid}\nTextureImporter:\n  textureType: 8\n  mipmapEnabled: 0\n"
                    ),
                )
                .unwrap();

                let txt_guid = format!("980000000000000000000000000000{i:02}");
                fs::write(
                    root.join(format!("Assets/Resources/Data/Note{i}.txt")),
                    format!("payload-{i}"),
                )
                .unwrap();
                fs::write(
                    root.join(format!("Assets/Resources/Data/Note{i}.txt.meta")),
                    format!("fileFormatVersion: 2\nguid: {txt_guid}\n"),
                )
                .unwrap();
            }

            fs::write(
                root.join("ProjectSettings/EditorBuildSettings.asset"),
                format!(
                    "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n{scene_entries}"
                ),
            )
            .unwrap();
        };

        let base = std::env::temp_dir().join(format!(
            "unbound-ios-parallel-det-{}-{}",
            std::process::id(),
            TEST_TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&base);
        let proj_a = base.join("proj_a");
        let proj_b = base.join("proj_b");
        let out_a = base.join("out_a");
        let out_b = base.join("out_b");
        create_project(&proj_a);
        create_project(&proj_b);

        let pa = Project::open(&proj_a).unwrap();
        let pb = Project::open(&proj_b).unwrap();
        let sa = pack_ios_assets(&pa, &out_a).unwrap();
        let sb = pack_ios_assets(&pb, &out_b).unwrap();

        assert_eq!(sa.texture_count, 11);
        assert_eq!(sa.astc_texture_count, 11);
        assert_eq!(sa.model_count, 3);
        assert_eq!(sa.material_count, 3);
        assert_eq!(sa.sprite_count, 11);
        assert_eq!(sa.resource_count, 16);
        assert_eq!(sa.texture_count, sb.texture_count);
        assert_eq!(sa.astc_texture_count, sb.astc_texture_count);
        assert_eq!(sa.model_count, sb.model_count);
        assert_eq!(sa.material_count, sb.material_count);
        assert_eq!(sa.sprite_count, sb.sprite_count);
        assert_eq!(sa.resource_count, sb.resource_count);
        assert_eq!(sa.packed_doc_count, sb.packed_doc_count);
        assert_eq!(sa.texture_raw_bytes, sb.texture_raw_bytes);
        assert_eq!(sa.texture_packed_bytes, sb.texture_packed_bytes);
        assert_eq!(sa.reachable_guids, sb.reachable_guids);

        // Compare full directory content hashes (every JSON, .utex, .umesh, .udoc, and raw file).
        let hash_a = crate::ios_incremental::hash_dir_contents(&out_a, false).unwrap();
        let hash_b = crate::ios_incremental::hash_dir_contents(&out_b, false).unwrap();
        assert_eq!(
            hash_a, hash_b,
            "two independent parallel iOS asset packs must produce byte-identical outputs"
        );
        assert_eq!(
            fs::read_to_string(out_a.join("assets/index.json")).unwrap(),
            fs::read_to_string(out_b.join("assets/index.json")).unwrap()
        );
        assert_eq!(
            fs::read_to_string(out_a.join("resources.json")).unwrap(),
            fs::read_to_string(out_b.join("resources.json")).unwrap()
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn pack_ios_assets_compacts_binary_and_yaml_lighting_data_to_ulgd_without_udoc() {
        let base = std::env::temp_dir().join(format!(
            "unbound-ios-ulgd-{}-{}",
            std::process::id(),
            TEST_TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&base);
        let root = base.join("proj");
        let out = base.join("out");
        fs::create_dir_all(root.join("Assets/Scenes")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::write(
            root.join("Packages/manifest.json"),
            "{\"dependencies\":{}}\n",
        )
        .unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();

        let bin_fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/realtimegi/Assets/Scenes/RoomTurned/LightingData.asset");
        let bin_raw = fs::read(&bin_fixture).unwrap();
        let bin_guid = "11111111111111111111111111111111";
        fs::write(root.join("Assets/Scenes/BinLightingData.asset"), &bin_raw).unwrap();
        fs::write(
            root.join("Assets/Scenes/BinLightingData.asset.meta"),
            format!("fileFormatVersion: 2\nguid: {bin_guid}\n"),
        )
        .unwrap();

        let yaml_guid = "22222222222222222222222222222222";
        let sh_lines: String = (0..27)
            .map(|i| format!("    sh[{i:2}]: {:.3}\n", i as f32 * 0.1))
            .collect();
        let huge_hex = "ab".repeat(65536);
        let ind = "  ";
        let yaml_raw = format!(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1120 &112000000\n\
             LightingDataAsset:\n\
             {ind}m_Name: YamlIosLighting\n\
             {ind}m_LightmapsMode: 1\n\
             {ind}m_BakedAmbientProbeInLinear:\n\
             {sh_lines}\
             {ind}m_EnlightenData: {huge_hex}\n\
             {ind}m_EnlightenDataVersion: 112\n"
        );
        fs::write(root.join("Assets/Scenes/YamlLightingData.asset"), &yaml_raw).unwrap();
        fs::write(
            root.join("Assets/Scenes/YamlLightingData.asset.meta"),
            format!("fileFormatVersion: 2\nguid: {yaml_guid}\n"),
        )
        .unwrap();

        let scene_guid = "33333333333333333333333333333333";
        fs::write(
            root.join("Assets/Scenes/Main.unity"),
            format!(
                "%YAML 1.1\n--- !u!157 &3\nLightmapSettings:\n  m_LightingDataAsset: {{fileID: 112000000, guid: {bin_guid}, type: 2}}\n\
                 --- !u!114 &4\nMonoBehaviour:\n  extraRef: {{fileID: 112000000, guid: {yaml_guid}, type: 2}}\n"
            ),
        )
        .unwrap();
        fs::write(
            root.join("Assets/Scenes/Main.unity.meta"),
            format!("fileFormatVersion: 2\nguid: {scene_guid}\n"),
        )
        .unwrap();
        fs::write(
            root.join("ProjectSettings/EditorBuildSettings.asset"),
            "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n",
        )
        .unwrap();

        let project = Project::open(&root).unwrap();
        let _summary = pack_ios_assets(&project, &out).unwrap();

        for (label, guid, raw) in [
            ("binary", bin_guid, bin_raw.as_slice()),
            ("yaml", yaml_guid, yaml_raw.as_bytes()),
        ] {
            let packed_raw_path = out.join(format!("raw/{guid}.bin"));
            assert!(
                packed_raw_path.is_file(),
                "{label} LightingData must be packed to raw/{guid}.bin"
            );
            assert!(
                !out.join(format!("docs/{guid}.udoc")).exists(),
                "{label} compacted LightingData must not also ship a bloated docs/{guid}.udoc"
            );
            let packed = fs::read(&packed_raw_path).unwrap();
            assert!(
                unbound_bundle::lighting::is_ulgd_bytes(&packed),
                "{label} LightingData must be compacted to ULGD"
            );
            assert!(
                packed.len() < raw.len(),
                "{label} ULGD ({} B) must be strictly smaller than raw ({} B)",
                packed.len(),
                raw.len()
            );

            let orig_ld = unbound_bundle::lighting::try_read_lighting_data_bytes(raw, 112000000)
                .unwrap()
                .unwrap();
            let ulgd_ld =
                unbound_bundle::lighting::try_read_lighting_data_bytes(&packed, 112000000)
                    .unwrap()
                    .unwrap();
            assert_eq!(
                unbound_bundle::lighting::lighting_data_to_json(&orig_ld, guid, None),
                unbound_bundle::lighting::lighting_data_to_json(&ulgd_ld, guid, None),
                "{label} LightingData JSON must match raw byte-for-byte"
            );
        }

        let _ = fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod package_tests;
