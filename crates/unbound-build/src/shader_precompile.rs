//! Host-side shader precompilation for standalone mobile builds (Android & iOS).
//!
//! Compiles built-in engine shaders, render-pipeline shaders, project `.shader` files, generated
//! ShaderGraph shaders, and material keyword variants on the build host via `unbound-shaders`,
//! packing the resulting WGSL modules, reflection metadata, and stripped ShaderLab descriptions
//! into a versioned LZ4-compressed `shaders.ushader` bundle.

use anyhow::{Context, Result};
use rayon::prelude::*;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};
use unbound_graphics::GraphicsDevice;
use unbound_project::Project;
use unbound_shaders::{
    Program, Settings, ShaderCompiler, SharedShaderCache,
    bundle::{
        BUNDLE_FORMAT_VERSION, PackedShaderEntry, PrecompiledComputeKernel,
        PrecompiledShaderBundle, PrecompiledVariant, program_key, qualify_program_key,
        strip_shaderlab_for_bundle,
    },
    compute::ComputeProgram,
    shaderlab::{SelectionRules, ShaderIndex, ShaderLab},
};
use walkdir::WalkDir;

/// Target platform options for host shader precompilation.
#[derive(Debug, Clone)]
pub struct PrecompileTarget {
    /// Unity build target name (`"ios"` or `"android"`).
    pub target_name: &'static str,
    /// Graphics backend the compiled WGSL targets (`Metal` on iOS, `Vulkan` on Android).
    pub device: GraphicsDevice,
    /// Optional explicit list of `.shader` / `.shadergraph` paths discovered for this build.
    pub extra_shader_files: Vec<PathBuf>,
}

/// Summary metrics returned by [`precompile_project_shaders`].
#[derive(Debug, Clone, Default)]
pub struct PrecompileSummary {
    pub shader_count: usize,
    pub variant_count: usize,
    pub compute_kernel_count: usize,
    pub bundle_bytes: usize,
    pub from_cache: bool,
}

/// Built-in shaders always included when present in the scanned Unity / package shader roots.
const ESSENTIAL_BUILTIN_SHADERS: &[&str] = &[
    "Hidden/InternalErrorShader",
    "Hidden/InternalClear",
    "Hidden/Internal-Colored",
    "Hidden/Internal-StencilWrite",
    "Hidden/BlitCopy",
    "Hidden/BlitCopyDepth",
    "Hidden/BlitCopyWithDepth",
    "Hidden/Internal-ScreenSpaceShadows",
    "Hidden/Internal-DepthNormalsTexture",
    "Hidden/Internal-DeferredShading",
    "Hidden/Internal-DeferredReflections",
    "Hidden/Internal-GUITexture",
    "Hidden/Internal-GUITextureClip",
    "Hidden/Internal-GUITextureClipText",
    "Hidden/Internal-GUIRoundedRect",
    "Hidden/Internal-GUIRoundedRectWithColorPerBorderRadius",
    "Hidden/Internal-UIRDefault",
    "Hidden/Unbound/Masked/Hidden/Internal-UIRDefault",
    "Hidden/Internal-UIE-ColorConversionBlit",
    "Hidden/TextCore/Distance Field SSD",
    "Hidden/TextCore/Sprite",
    "Hidden/CubeBlend",
    "Hidden/CubeBlur",
    "Hidden/CubeCopy",
    "Standard",
    "Standard (Specular setup)",
    "Unlit/Texture",
    "Unlit/Color",
    "Unlit/Transparent",
    "Unlit/Transparent Cutout",
    "Sprites/Default",
    "Sprites/Diffuse",
    "Sprites/Mask",
    "UI/Default",
    "UI/DefaultETC1",
    "UI/Default Font",
    "UI/Lit/Transparent",
    "Skybox/Procedural",
    "Skybox/6 Sided",
    "Skybox/Cubemap",
    "Skybox/Panoramic",
    "Particles/Standard Unlit",
    "Particles/Standard Surface",
    "Mobile/Particles/Additive",
    "Mobile/Particles/Alpha Blended",
    "Legacy Shaders/Particles/Additive",
    "Legacy Shaders/Particles/Alpha Blended",
    "Mobile/Diffuse",
    "Mobile/Bumped Diffuse",
    "Legacy Shaders/Diffuse",
    "Legacy Shaders/Specular",
    "Legacy Shaders/Bumped Diffuse",
    "Legacy Shaders/VertexLit",
    "TextMeshPro/Distance Field",
    "TextMeshPro/Mobile/Distance Field",
    "TextMeshPro/Bitmap",
    "TextMeshPro/Mobile/Bitmap",
    "TextMeshPro/Sprite",
];

/// URP shaders included automatically whenever `com.unity.render-pipelines.universal` is installed.
const ESSENTIAL_URP_SHADERS: &[&str] = &[
    "Universal Render Pipeline/Lit",
    "Universal Render Pipeline/Simple Lit",
    "Universal Render Pipeline/Complex Lit",
    "Universal Render Pipeline/Baked Lit",
    "Universal Render Pipeline/Unlit",
    "Universal Render Pipeline/Terrain/Lit",
    "Universal Render Pipeline/Particles/Unlit",
    "Universal Render Pipeline/Particles/Lit",
    "Universal Render Pipeline/Particles/Simple Lit",
    "Universal Render Pipeline/2D/Sprite-Lit-Default",
    "Universal Render Pipeline/2D/Sprite-Unlit-Default",
    "Universal Render Pipeline/2D/Sprite-Mask",
    "Hidden/CoreSRP/CoreCopy",
    "Hidden/Core/FallbackError",
    "Hidden/Core/Blit",
    "Hidden/Universal/CoreBlit",
    "Hidden/Universal/CoreBlitColorAndDepth",
    "Hidden/Universal/BlitHDROverlay",
    "Hidden/Universal/FallbackError",
    "Hidden/Universal Render Pipeline/Blit",
    "Hidden/Universal Render Pipeline/CopyColor",
    "Hidden/Universal Render Pipeline/CopyDepth",
    "Hidden/Universal Render Pipeline/Sampling",
    "Hidden/Universal Render Pipeline/Scaling Setup",
    "Hidden/Universal Render Pipeline/ScreenSpaceShadows",
    "Hidden/Universal Render Pipeline/ScreenSpaceAmbientOcclusion",
    "Hidden/Universal Render Pipeline/StencilDeferred",
    "Hidden/Universal Render Pipeline/FinalPost",
    "Hidden/Universal Render Pipeline/UberPost",
    "Hidden/Universal Render Pipeline/Bloom",
    "Hidden/Universal Render Pipeline/GaussianDepthOfField",
    "Hidden/Universal Render Pipeline/BokehDepthOfField",
    "Hidden/Universal Render Pipeline/PaniniProjection",
    "Hidden/Universal Render Pipeline/CameraMotionBlur",
    "Hidden/Universal Render Pipeline/SubpixelMorphologicalAntialiasing",
    "Hidden/Universal Render Pipeline/Edge Adaptive Spatial Upsampling",
    "Hidden/Universal Render Pipeline/TemporalAA",
    "Hidden/Universal Render Pipeline/LensFlareScreenSpace",
    "Hidden/Universal Render Pipeline/LensFlareDataDriven",
    "Hidden/Universal Render Pipeline/LutBuilderLdr",
    "Hidden/Universal Render Pipeline/LutBuilderHdr",
    "Hidden/Universal Render Pipeline/Stop NaN",
    "Hidden/Universal Render Pipeline/FallbackError",
    "Hidden/Universal Render Pipeline/MaterialError",
    "Hidden/Light2D",
    "Hidden/ShadowProjected2D",
    "Hidden/Shadow2DShadowGeometry",
    "Hidden/Shadow2DShadowSprite",
    "Hidden/Shadow2DUnshadowGeometry",
    "Hidden/Shadow2DUnshadowSprite",
];

/// Post-Processing Stack v2 shaders included automatically whenever `com.unity.postprocessing`
/// is installed (referenced from `PostProcessResources.asset` outside any `Resources/` folder).
const ESSENTIAL_POSTPROCESSING_SHADERS: &[&str] = &[
    "Hidden/PostProcessing/CopyStd",
    "Hidden/PostProcessing/Copy",
    "Hidden/PostProcessing/CopyStdFromDoubleWide",
    "Hidden/PostProcessing/Uber",
    "Hidden/PostProcessing/FinalPass",
    "Hidden/PostProcessing/Bloom",
    "Hidden/PostProcessing/Lut2DBaker",
    "Hidden/PostProcessing/GrainBaker",
    "Hidden/PostProcessing/DiscardAlpha",
    "Hidden/PostProcessing/DeferredFog",
    "Hidden/PostProcessing/DepthOfField",
    "Hidden/PostProcessing/AutoExposure",
    "Hidden/PostProcessing/MotionBlur",
    "Hidden/PostProcessing/ScalableAO",
    "Hidden/PostProcessing/MultiScaleVO",
    "Hidden/PostProcessing/ScreenSpaceReflections",
    "Hidden/PostProcessing/SubpixelMorphologicalAntialiasing",
    "Hidden/PostProcessing/TemporalAntialiasing",
];

/// Cache version for host-side mobile/standalone shader precompilation selection, compute kernels & UAV rules.
const PRECOMPILE_CACHE_VERSION: u32 = 36;

/// Script GUID of `ScreenSpaceAmbientOcclusion.cs` in Unity's `com.unity.render-pipelines.universal` package.
const UNITY_URP_SSAO_SCRIPT_GUID: &str = "f62c9c65cf3354c93be831c8bc075510";
/// Script GUID of `ScreenSpaceAmbientOcclusion.cs` in Unbound's `com.unbound.render-pipelines.universal` package.
const UNBOUND_URP_SSAO_SCRIPT_GUID: &str = "424d9f4c96b84b3d988183c8413bb640";

/// URP render-pipeline and renderer-asset features detected in the project's `.asset` files so
/// standalone precompilation includes the exact runtime keyword combinations (GPU Resident Drawer,
/// Forward+, Adaptive Probe Volumes, soft-shadow quality tiers, reflection probe blending, SSAO,
/// additional lights & additional light shadows) without unnecessary variant explosion on projects
/// that do not enable them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct UrpPrecompileProfile {
    gpu_resident_drawer: bool,
    forward: bool,
    deferred: bool,
    forward_plus: bool,
    probe_volumes_l1: bool,
    probe_volumes_l2: bool,
    reflection_probe_blending: bool,
    reflection_probe_box_projection: bool,
    soft_shadows_low: bool,
    soft_shadows_medium: bool,
    soft_shadows_high: bool,
    ssao: bool,
    additional_lights: bool,
    additional_light_shadows: bool,
}

impl UrpPrecompileProfile {
    fn fold_into(&self, hasher: &mut blake3::Hasher) {
        hasher.update(&[
            u8::from(self.gpu_resident_drawer),
            u8::from(self.forward),
            u8::from(self.deferred),
            u8::from(self.forward_plus),
            u8::from(self.probe_volumes_l1),
            u8::from(self.probe_volumes_l2),
            u8::from(self.reflection_probe_blending),
            u8::from(self.reflection_probe_box_projection),
            u8::from(self.soft_shadows_low),
            u8::from(self.soft_shadows_medium),
            u8::from(self.soft_shadows_high),
            u8::from(self.ssao),
            u8::from(self.additional_lights),
            u8::from(self.additional_light_shadows),
        ]);
    }

    fn scan_yaml_text(&mut self, text: &str) {
        let mut has_probe_volumes = false;
        let mut sh_bands: Option<i32> = None;
        let mut soft_shadows_supported = false;
        let mut soft_shadow_quality: Option<i32> = None;
        for line in text.lines() {
            let trimmed = line.trim();
            if let Some(val) = trimmed.strip_prefix("m_GPUResidentDrawerMode:") {
                if matches!(val.trim(), "1" | "2") {
                    self.gpu_resident_drawer = true;
                }
            } else if let Some(val) = trimmed.strip_prefix("m_RenderingMode:") {
                match val.trim() {
                    "0" => self.forward = true,
                    "1" => self.deferred = true,
                    "2" => self.forward_plus = true,
                    _ => {}
                }
            } else if let Some(val) = trimmed.strip_prefix("m_LightProbeSystem:") {
                if val.trim() == "1" {
                    has_probe_volumes = true;
                }
            } else if let Some(val) = trimmed.strip_prefix("m_ProbeVolumeSHBands:") {
                sh_bands = val.trim().parse::<i32>().ok();
            } else if let Some(val) = trimmed.strip_prefix("m_ReflectionProbeBlending:") {
                if val.trim() == "1" {
                    self.reflection_probe_blending = true;
                }
            } else if let Some(val) = trimmed.strip_prefix("m_ReflectionProbeBoxProjection:") {
                if val.trim() == "1" {
                    self.reflection_probe_box_projection = true;
                }
            } else if let Some(val) = trimmed.strip_prefix("m_SoftShadowsSupported:") {
                if val.trim() == "1" {
                    soft_shadows_supported = true;
                }
            } else if let Some(val) = trimmed.strip_prefix("m_SoftShadowQuality:") {
                soft_shadow_quality = val.trim().parse::<i32>().ok();
            } else if let Some(val) = trimmed.strip_prefix("m_AdditionalLightsRenderingMode:") {
                if val.trim() == "1" {
                    self.additional_lights = true;
                }
            } else if let Some(val) = trimmed.strip_prefix("m_AdditionalLightShadowsSupported:") {
                if val.trim() == "1" {
                    self.additional_light_shadows = true;
                }
            } else if (trimmed.starts_with("m_Name:")
                && trimmed.contains("ScreenSpaceAmbientOcclusion"))
                || trimmed.contains(UNITY_URP_SSAO_SCRIPT_GUID)
                || trimmed.contains(UNBOUND_URP_SSAO_SCRIPT_GUID)
                || trimmed.starts_with("AOMethod:")
            {
                self.ssao = true;
            }
        }
        if has_probe_volumes {
            match sh_bands {
                Some(2) => self.probe_volumes_l2 = true,
                _ => self.probe_volumes_l1 = true,
            }
        }
        if soft_shadows_supported {
            match soft_shadow_quality {
                Some(1) => self.soft_shadows_low = true,
                Some(2) => self.soft_shadows_medium = true,
                Some(3) => self.soft_shadows_high = true,
                _ => {}
            }
        }
    }
}

fn quality_platform_key(target_name: &str) -> &'static str {
    if target_name.eq_ignore_ascii_case("android") {
        "Android"
    } else if target_name.eq_ignore_ascii_case("ios") || target_name.eq_ignore_ascii_case("iphone")
    {
        "iPhone"
    } else if target_name.eq_ignore_ascii_case("webgl") {
        "WebGL"
    } else {
        "Standalone"
    }
}

/// Resolves the active URP pipeline asset GUID for `target_name` from `QualitySettings.asset`
/// (platform default quality level's `customRenderPipeline`) falling back to `GraphicsSettings.asset`
/// (`m_CustomRenderPipeline`).
fn active_urp_pipeline_guid(project_root: &Path, target_name: &str) -> Option<String> {
    let qs_path = project_root.join("ProjectSettings/QualitySettings.asset");
    if let Ok(text) = fs::read_to_string(&qs_path)
        && let Ok(docs) = unbound_yaml::parse_documents(&text)
    {
        for doc in docs {
            if doc.type_name != "QualitySettings" {
                continue;
            }
            let platform_key = quality_platform_key(target_name);
            let level = doc
                .body
                .get("m_PerPlatformDefaultQuality")
                .and_then(|m| m.get(platform_key))
                .and_then(|v| v.as_i64())
                .or_else(|| doc.body.get("m_CurrentQuality").and_then(|v| v.as_i64()))
                .unwrap_or(0)
                .max(0) as usize;
            if let Some(levels) = doc.body.get("m_QualitySettings").and_then(|v| v.as_seq())
                && let Some(entry) = levels.get(level)
                && let Some(guid) = entry
                    .get("customRenderPipeline")
                    .and_then(|r| r.get("guid"))
                    .and_then(|g| g.as_str())
                && !guid.is_empty()
            {
                return Some(guid.to_ascii_lowercase());
            }
        }
    }
    let gs_path = project_root.join("ProjectSettings/GraphicsSettings.asset");
    if let Ok(text) = fs::read_to_string(&gs_path)
        && let Ok(docs) = unbound_yaml::parse_documents(&text)
    {
        for doc in docs {
            if doc.type_name != "GraphicsSettings" {
                continue;
            }
            if let Some(guid) = doc
                .body
                .get("m_CustomRenderPipeline")
                .and_then(|r| r.get("guid"))
                .and_then(|g| g.as_str())
                && !guid.is_empty()
            {
                return Some(guid.to_ascii_lowercase());
            }
        }
    }
    None
}

fn maybe_record_urp_asset_guid(path: &Path, map: &mut HashMap<String, PathBuf>) {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    if !name.to_ascii_lowercase().ends_with(".asset.meta") {
        return;
    }
    if let Ok(text) = fs::read_to_string(path) {
        for line in text.lines() {
            if let Some(g) = line.trim().strip_prefix("guid:") {
                let guid = g.trim().to_ascii_lowercase();
                if !guid.is_empty() {
                    let asset_path = path.with_extension("");
                    if asset_path.is_file() {
                        map.insert(guid, asset_path);
                    }
                }
                break;
            }
        }
    }
}

const MAX_URP_ASSET_SCAN_BYTES: u64 = 1024 * 1024;

fn detect_urp_precompile_profile_from_assets(
    project: &Project,
    target_name: &str,
    has_urp: bool,
    asset_guids: &HashMap<String, PathBuf>,
    fallback_assets: &[PathBuf],
) -> UrpPrecompileProfile {
    let mut profile = UrpPrecompileProfile::default();
    if !has_urp || !project.assets.is_dir() {
        return profile;
    }
    if let Some(pipe_guid) = active_urp_pipeline_guid(&project.root, target_name) {
        if let Some(pipe_path) = asset_guids.get(&pipe_guid)
            && let Ok(pipe_text) = fs::read_to_string(pipe_path)
        {
            profile.scan_yaml_text(&pipe_text);
            // Follow `m_RendererDataList` / `m_RendererData` GUID references to the active
            // renderer asset(s) (Forward+, SSAO, etc.) without pulling in unused quality tiers.
            if let Ok(docs) = unbound_yaml::parse_documents(&pipe_text) {
                for doc in docs {
                    if let Some(list) = doc.body.get("m_RendererDataList").and_then(|v| v.as_seq())
                    {
                        for item in list {
                            if let Some(rg) = item.get("guid").and_then(|v| v.as_str())
                                && let Some(rpath) = asset_guids.get(&rg.to_ascii_lowercase())
                                && let Ok(rtext) = fs::read_to_string(rpath)
                            {
                                profile.scan_yaml_text(&rtext);
                            }
                        }
                    }
                    if let Some(rg) = doc
                        .body
                        .get("m_RendererData")
                        .and_then(|v| v.get("guid"))
                        .and_then(|v| v.as_str())
                        && let Some(rpath) = asset_guids.get(&rg.to_ascii_lowercase())
                        && let Ok(rtext) = fs::read_to_string(rpath)
                    {
                        profile.scan_yaml_text(&rtext);
                    }
                }
            }
            return profile;
        }
    }
    // Fallback when no active pipeline asset was referenced in ProjectSettings.
    for path in fallback_assets {
        if let Ok(text) = fs::read_to_string(path) {
            profile.scan_yaml_text(&text);
        }
    }
    profile
}

/// Resolves ShaderLab selection rules from `unbound-compat`'s measured release family
/// (`None` for unmeasured Unity releases).
fn selection_rules_for_release(version: unbound_compat::UnityVersion) -> Option<SelectionRules> {
    unbound_runtime::shader_declarations::selection_rules(
        unbound_compat::ShaderKeywordRules::for_release(version),
    )
}

enum ScanRootKind<'a> {
    Assets,
    Package(&'a unbound_project::Package),
    Generated,
    BuiltinShaders,
    CgIncludes,
}

/// Results of a single directory walk across `Assets/`, `Packages/`, `GeneratedShaders/`,
/// built-in shader roots, `CGIncludes/`, and project-root includes.
struct ProjectShaderScan {
    guid_to_shader_name: HashMap<String, String>,
    material_files: Vec<PathBuf>,
    shader_variant_files: Vec<PathBuf>,
    urp_asset_guids: HashMap<String, PathBuf>,
    urp_fallback_assets: Vec<PathBuf>,
    wanted_shader_names: BTreeSet<String>,
    include_files: BTreeMap<String, PathBuf>,
    compute_files: Vec<(String, PathBuf, Vec<u8>)>,
}

fn is_compute_excluded_rel(rel: &Path) -> bool {
    rel.parent().is_some_and(|parent| {
        parent.components().any(|c| {
            c.as_os_str().to_str().is_some_and(|n| {
                n.ends_with('~')
                    || n.eq_ignore_ascii_case("Editor")
                    || n.eq_ignore_ascii_case("Tests")
                    || n.eq_ignore_ascii_case("Test")
            })
        })
    })
}

fn is_package_resources_shader_rel(rel: &Path) -> bool {
    let Some(parent) = rel.parent() else {
        return false;
    };
    let mut in_resources = false;
    for c in parent.components() {
        let Some(s) = c.as_os_str().to_str() else {
            continue;
        };
        if s.starts_with('.')
            || s.ends_with('~')
            || s.eq_ignore_ascii_case("Editor")
            || s.eq_ignore_ascii_case("Tests")
        {
            return false;
        }
        if s.eq_ignore_ascii_case("Resources") {
            in_resources = true;
        }
    }
    in_resources
}

impl ProjectShaderScan {
    fn scan(
        project: &Project,
        generated_dirs: &[PathBuf],
        builtin_roots: &[PathBuf],
        cg_includes: Option<&Path>,
        extra_shader_files: &[PathBuf],
        has_urp: bool,
    ) -> Self {
        let mut guid_to_shader_name = HashMap::new();
        let mut material_files = Vec::new();
        let mut shader_variant_files = Vec::new();
        let mut urp_asset_guids = HashMap::new();
        let mut urp_fallback_assets = Vec::new();
        let mut wanted_shader_names = BTreeSet::new();
        let mut include_files: BTreeMap<String, PathBuf> = BTreeMap::new();
        let mut compute_by_key: BTreeMap<String, (PathBuf, Vec<u8>)> = BTreeMap::new();
        let virtual_aliases: HashMap<&str, &str> = project
            .virtual_package_aliases()
            .into_iter()
            .map(|(alias, pkg)| (pkg.name.as_str(), alias))
            .collect();

        let mut scan_roots: Vec<(&Path, ScanRootKind<'_>)> = Vec::new();
        scan_roots.push((project.assets.as_path(), ScanRootKind::Assets));
        for pkg in &project.packages {
            scan_roots.push((pkg.root.as_path(), ScanRootKind::Package(pkg)));
        }
        for gen_dir in generated_dirs {
            scan_roots.push((gen_dir.as_path(), ScanRootKind::Generated));
        }
        for b in builtin_roots {
            scan_roots.push((b.as_path(), ScanRootKind::BuiltinShaders));
        }
        if let Some(cg) = cg_includes
            && cg.is_dir()
        {
            scan_roots.push((cg, ScanRootKind::CgIncludes));
        }

        for (root_idx, (root, kind)) in scan_roots.into_iter().enumerate() {
            if !root.is_dir() {
                continue;
            }
            let skip_unbound = !matches!(kind, ScanRootKind::Generated);
            for entry in WalkDir::new(root)
                .into_iter()
                .filter_entry(|e| !skip_unbound || !unbound_project::is_unbound_dir(e.path()))
                .filter_map(|e| e.ok())
            {
                if !entry.file_type().is_file() {
                    continue;
                }
                let path = entry.path();
                if is_shader_include_file(path) {
                    let rel = path.strip_prefix(root).unwrap_or(path);
                    include_files.insert(
                        format!("{root_idx}:{}", rel.to_string_lossy()),
                        path.to_path_buf(),
                    );
                    continue;
                }

                let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                if ext.eq_ignore_ascii_case("shader") {
                    if !matches!(kind, ScanRootKind::CgIncludes) {
                        let wants_name = match kind {
                            ScanRootKind::Assets | ScanRootKind::Generated => true,
                            ScanRootKind::Package(_) => path
                                .strip_prefix(root)
                                .is_ok_and(is_package_resources_shader_rel),
                            ScanRootKind::BuiltinShaders | ScanRootKind::CgIncludes => false,
                        };
                        let meta_path = PathBuf::from(format!("{}.meta", path.display()));
                        let guid = fs::read_to_string(&meta_path)
                            .ok()
                            .and_then(|t| extract_meta_guid(&t));
                        if wants_name || guid.is_some() {
                            if let Ok(bytes) = fs::read(path) {
                                let text = String::from_utf8_lossy(&bytes);
                                if let Some(name) =
                                    unbound_shaders::shader_tags::declared_shader_name(&text)
                                {
                                    if let Some(g) = guid {
                                        guid_to_shader_name
                                            .insert(g.to_ascii_lowercase(), name.to_string());
                                    }
                                    if wants_name {
                                        wanted_shader_names.insert(name.to_string());
                                    }
                                }
                            }
                        }
                    }
                    continue;
                }
                if ext.eq_ignore_ascii_case("shadergraph") {
                    if !matches!(kind, ScanRootKind::CgIncludes) {
                        let meta_path = PathBuf::from(format!("{}.meta", path.display()));
                        if let Ok(meta_text) = fs::read_to_string(&meta_path)
                            && let Some(guid) = extract_meta_guid(&meta_text)
                            && let Some(name) = declared_shadergraph_name(path)
                        {
                            guid_to_shader_name.insert(guid.to_ascii_lowercase(), name);
                        }
                    }
                    continue;
                }
                if ext.eq_ignore_ascii_case("mat") {
                    if matches!(kind, ScanRootKind::Assets | ScanRootKind::Package(_)) {
                        material_files.push(path.to_path_buf());
                    }
                    continue;
                }
                if ext.eq_ignore_ascii_case("shadervariants") {
                    if matches!(kind, ScanRootKind::Assets | ScanRootKind::Package(_)) {
                        shader_variant_files.push(path.to_path_buf());
                    }
                    continue;
                }
                if ext.eq_ignore_ascii_case("compute") {
                    match kind {
                        ScanRootKind::Assets => {
                            if let Ok(rel) = path.strip_prefix(root)
                                && !is_compute_excluded_rel(rel)
                                && let Ok(bytes) = fs::read(path)
                            {
                                let key =
                                    format!("Assets/{}", rel.to_string_lossy().replace('\\', "/"));
                                compute_by_key.insert(key, (path.to_path_buf(), bytes));
                            }
                        }
                        ScanRootKind::Package(pkg) => {
                            if let Ok(rel) = path.strip_prefix(root)
                                && !is_compute_excluded_rel(rel)
                                && let Ok(bytes) = fs::read(path)
                            {
                                let rel_norm = rel.to_string_lossy().replace('\\', "/");
                                let key = format!("Packages/{}/{rel_norm}", pkg.name);
                                compute_by_key.insert(key, (path.to_path_buf(), bytes.clone()));
                                if let Some(orig) = virtual_aliases.get(pkg.name.as_str()) {
                                    let alias_key = format!("Packages/{orig}/{rel_norm}");
                                    compute_by_key
                                        .entry(alias_key)
                                        .or_insert_with(|| (path.to_path_buf(), bytes));
                                }
                            }
                        }
                        ScanRootKind::Generated => {
                            if let Ok(rel) = path.strip_prefix(root)
                                && let Ok(bytes) = fs::read(path)
                            {
                                let rel_norm = rel.to_string_lossy().replace('\\', "/");
                                let key = format!("GeneratedShaders/{rel_norm}");
                                compute_by_key.insert(key, (path.to_path_buf(), bytes));
                            }
                        }
                        ScanRootKind::BuiltinShaders | ScanRootKind::CgIncludes => {}
                    }
                    continue;
                }
                if has_urp && matches!(kind, ScanRootKind::Assets) {
                    if ext.eq_ignore_ascii_case("meta") {
                        maybe_record_urp_asset_guid(path, &mut urp_asset_guids);
                    } else if ext.eq_ignore_ascii_case("asset")
                        && !entry
                            .metadata()
                            .is_ok_and(|m| m.len() > MAX_URP_ASSET_SCAN_BYTES)
                    {
                        urp_fallback_assets.push(path.to_path_buf());
                    }
                }
            }
        }

        // Walk project-root-relative include directories outside `Assets/` and `Packages/`
        // (such as `Modules/...`).
        if project.root.is_dir() {
            for entry in WalkDir::new(&project.root)
                .into_iter()
                .filter_entry(|e| {
                    if unbound_project::is_unbound_dir(e.path()) {
                        return false;
                    }
                    if e.depth() == 1 && e.file_type().is_dir() {
                        return !skip_project_root_include_dir(e.file_name());
                    }
                    true
                })
                .filter_map(|e| e.ok())
            {
                if !entry.file_type().is_file() {
                    continue;
                }
                let path = entry.path();
                if is_shader_include_file(path) {
                    let rel = path.strip_prefix(&project.root).unwrap_or(path);
                    include_files.insert(
                        format!("project-root:{}", rel.to_string_lossy()),
                        path.to_path_buf(),
                    );
                }
            }
        }

        // Incorporate explicitly supplied extra shader and compute files.
        for p in extra_shader_files {
            if !p.is_file() {
                continue;
            }
            let is_compute = p
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("compute"));
            if is_compute {
                if let Ok(bytes) = fs::read(p) {
                    let key = if let Ok(rel) = p.strip_prefix(&project.root) {
                        rel.to_string_lossy().replace('\\', "/")
                    } else {
                        p.to_string_lossy().replace('\\', "/")
                    };
                    compute_by_key.insert(key, (p.clone(), bytes));
                }
            } else if let Ok(bytes) = fs::read(p) {
                let text = String::from_utf8_lossy(&bytes);
                if let Some(name) = unbound_shaders::shader_tags::declared_shader_name(&text) {
                    wanted_shader_names.insert(name.to_string());
                }
            }
        }

        Self {
            guid_to_shader_name,
            material_files,
            shader_variant_files,
            urp_asset_guids,
            urp_fallback_assets,
            wanted_shader_names,
            include_files,
            compute_files: compute_by_key
                .into_iter()
                .map(|(k, (p, b))| (k, p, b))
                .collect(),
        }
    }
}

/// Maps a precompile target name (`"android"`, `"Android"`, `"ios"`, `"iOS"`, `"webgl"`, ...) to
/// the canonical Unity `BuildTargetGroup` expected by [`unbound_project::Settings::shader_defines`].
fn shader_define_group(target_name: &str) -> &str {
    if target_name.eq_ignore_ascii_case("android") {
        "Android"
    } else if target_name.eq_ignore_ascii_case("ios") || target_name.eq_ignore_ascii_case("iphone")
    {
        "iOS"
    } else if target_name.eq_ignore_ascii_case("webgl") {
        "WebGL"
    } else {
        target_name
    }
}

/// Precompiles project, package, and built-in Unity shaders into `output_path` (`shaders.ushader`).
pub fn precompile_project_shaders(
    project: &Project,
    target: &PrecompileTarget,
    output_path: &Path,
) -> Result<PrecompileSummary> {
    let has_urp = project
        .packages
        .iter()
        .any(|p| p.matches_name("com.unity.render-pipelines.universal"));
    let has_postprocessing = project
        .packages
        .iter()
        .any(|p| p.matches_name("com.unity.postprocessing"));
    let linear = project_uses_linear_color_space(project);
    let active_pipeline = detect_active_pipeline(project, has_urp);

    // 1. Locate Unity CGIncludes and built-in + project + package + generated shader roots.
    let mut roots = vec![project.assets.clone()];
    roots.extend(project.packages.iter().map(|p| p.root.clone()));
    let generated = unbound_runtime::shader_declarations::generated_shaders(&project.root);
    let mut generated_dirs: Vec<PathBuf> = Vec::new();
    if generated.is_dir() {
        roots.push(generated.clone());
        generated_dirs.push(generated.clone());
    }

    let mut cg_includes = project.install.data.join("CGIncludes");
    let mut builtin_roots: Vec<PathBuf> = Vec::new();
    match project.builtin_shaders() {
        Ok(builtin) => {
            if !cg_includes.join("UnityCG.cginc").is_file() {
                cg_includes = builtin.cg_includes();
            }
            builtin_roots.extend(builtin.shader_roots());
            if let Ok(ui_dir) = unbound_assets::builtin_shaders::write_generated(
                &project.install.data,
                &unbound_project::cache_root(),
                &project.version.to_string(),
            ) {
                builtin_roots.push(ui_dir);
            }
            roots.extend(builtin_roots.iter().cloned());
        }
        Err(err) => {
            tracing::warn!(
                "precompile_project_shaders: Unity built-in shaders unavailable ({err:#}); compiling project/package shaders only"
            );
        }
    }

    let rules = selection_rules_for_release(project.version);
    let mut index = ShaderIndex::scan_with(&roots, rules, Some(unbound_project::is_unbound_dir));
    index.set_pipeline(&active_pipeline);

    // 2. Perform a single directory walk across Assets/, Packages/, GeneratedShaders/,
    //    built-in shader roots, CGIncludes/, and project-root includes to collect shader GUIDs,
    //    materials, URP assets, authored/Resources shaders, include files, and `.compute` files.
    let mut scan = ProjectShaderScan::scan(
        project,
        &generated_dirs,
        &builtin_roots,
        Some(cg_includes.as_path()),
        &target.extra_shader_files,
        has_urp,
    );
    add_compat_shader_guid_aliases(project, &mut scan.guid_to_shader_name);
    let builtin_file_ids = collect_builtin_shader_file_ids(&project.install.data);
    let (mut material_usage, instanced_shaders) = harvest_material_keywords_from_paths(
        &scan.material_files,
        &scan.guid_to_shader_name,
        &builtin_file_ids,
    );
    harvest_shader_variant_collection_keywords(
        &scan.shader_variant_files,
        &scan.guid_to_shader_name,
        &builtin_file_ids,
        &mut material_usage,
    );
    let urp_profile = detect_urp_precompile_profile_from_assets(
        project,
        target.target_name,
        has_urp,
        &scan.urp_asset_guids,
        &scan.urp_fallback_assets,
    );

    // 3. Build the closed set of shader names to pack and precompile.
    let mut wanted: BTreeSet<String> = BTreeSet::new();
    for &name in ESSENTIAL_BUILTIN_SHADERS {
        if index.path_of(name).is_some() {
            wanted.insert(name.to_string());
        }
    }
    if has_urp {
        for &name in ESSENTIAL_URP_SHADERS {
            if index.path_of(name).is_some() {
                wanted.insert(name.to_string());
            }
        }
    }
    if has_postprocessing {
        for &name in ESSENTIAL_POSTPROCESSING_SHADERS {
            if index.path_of(name).is_some() {
                wanted.insert(name.to_string());
            }
        }
    }
    // Include every `.shader` authored under Assets/, under any resolved package's `Resources/`
    // directory (excluding Editor/Tests/hidden `~` folders), generated from ShaderGraph, or
    // explicitly discovered.
    wanted.extend(scan.wanted_shader_names);
    // Include every shader listed in ProjectSettings/GraphicsSettings.asset `m_AlwaysIncludedShaders`.
    for name in
        collect_always_included_shaders(&project.root, &scan.guid_to_shader_name, &builtin_file_ids)
    {
        if index.path_of(&name).is_some() {
            wanted.insert(name);
        }
    }
    // Include every shader referenced by a project material.
    for name in material_usage.keys() {
        if index.path_of(name).is_some() {
            wanted.insert(name.clone());
        }
    }
    // Expand transitive `Fallback` and `UsePass` dependencies under both Built-in and active RP.
    let closed_shaders =
        expand_shader_closure(&mut index, &wanted, &active_pipeline, target.device, rules);

    // 4. Read each selected shader's source & compute a bundle cache key.
    let mut shader_sources: Vec<(String, PathBuf, Option<String>, String)> = Vec::new();
    let mut name_to_guid: BTreeMap<String, String> = BTreeMap::new();
    for (g, n) in &scan.guid_to_shader_name {
        name_to_guid
            .entry(n.clone())
            .and_modify(|existing| {
                if g < existing {
                    *existing = g.clone();
                }
            })
            .or_insert_with(|| g.clone());
    }

    let mut cache_hasher = blake3::Hasher::new();
    cache_hasher.update(&PRECOMPILE_CACHE_VERSION.to_le_bytes());
    cache_hasher.update(&BUNDLE_FORMAT_VERSION.to_le_bytes());
    cache_hasher.update(&unbound_shaders::FORMAT_VERSION.to_le_bytes());
    cache_hasher.update(unbound_shaders::COMPILER.as_bytes());
    cache_hasher.update(target.target_name.as_bytes());
    cache_hasher.update(target.device.pragma_renderer().as_bytes());
    cache_hasher.update(&[
        u8::from(linear),
        u8::from(has_urp),
        u8::from(has_postprocessing),
    ]);
    urp_profile.fold_into(&mut cache_hasher);
    cache_hasher.update(active_pipeline.as_bytes());
    cache_hasher.update(project.version.to_string().as_bytes());
    let define_group = shader_define_group(target.target_name);
    let platform_defines = project.settings.shader_defines(define_group, target.device);
    for def in &platform_defines {
        cache_hasher.update(def.as_bytes());
        cache_hasher.update(b"\0");
    }
    hash_collected_shader_includes(&mut cache_hasher, &scan.include_files);
    cache_hasher.update(b"pkg_includes\0");
    for (name, root) in project.shader_include_packages() {
        cache_hasher.update(name.as_bytes());
        cache_hasher.update(b"=");
        cache_hasher.update(root.to_string_lossy().as_bytes());
        cache_hasher.update(b"\0");
    }

    for name in &closed_shaders {
        let Some(path) = index.path_of(name).cloned() else {
            continue;
        };
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let guid = name_to_guid
            .get(name)
            .or_else(|| {
                unbound_shaders::bundle::strip_content_key_suffix(name)
                    .and_then(|base| name_to_guid.get(base))
            })
            .cloned();
        cache_hasher.update(name.as_bytes());
        cache_hasher.update(b"\0");
        if let Some(g) = &guid {
            cache_hasher.update(g.as_bytes());
        }
        cache_hasher.update(b"\0");
        cache_hasher.update(blake3::hash(&bytes).as_bytes());
        if let Some(kw_sets) = material_usage.get(name).or_else(|| {
            unbound_shaders::bundle::strip_content_key_suffix(name)
                .and_then(|base| material_usage.get(base))
        }) {
            for kws in kw_sets {
                for k in kws {
                    cache_hasher.update(k.as_bytes());
                    cache_hasher.update(b",");
                }
                cache_hasher.update(b";");
            }
        }
        if instanced_shaders.contains(name)
            || unbound_shaders::bundle::strip_content_key_suffix(name)
                .is_some_and(|base| instanced_shaders.contains(base))
        {
            cache_hasher.update(b"inst\0");
        }
        shader_sources.push((name.clone(), path, guid, text));
    }

    // 4b. Fold discovered project, package, and generated `.compute` shaders into the bundle cache key.
    let compute_files = scan.compute_files;
    cache_hasher.update(b"compute\0");
    for (rel_key, path, bytes) in &compute_files {
        cache_hasher.update(rel_key.as_bytes());
        cache_hasher.update(b"\0");
        cache_hasher.update(blake3::hash(bytes).as_bytes());
        let _ = path;
    }

    let bundle_key = cache_hasher.finalize().to_hex().to_string();
    let bundle_cache_dir = unbound_project::cache_root().join("mobile-shader-bundles");
    let cached_bundle_path = bundle_cache_dir.join(format!("{bundle_key}.ushader"));
    if cached_bundle_path.is_file()
        && let Ok(bytes) = fs::read(&cached_bundle_path)
        && let Ok(decoded) = PrecompiledShaderBundle::decode(&bytes)
    {
        if let Some(parent) = output_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(output_path, &bytes)
            .with_context(|| format!("writing cached {}", output_path.display()))?;
        return Ok(PrecompileSummary {
            shader_count: decoded.shaders.len(),
            variant_count: decoded.variants.len(),
            compute_kernel_count: decoded.compute_kernels.len(),
            bundle_bytes: bytes.len(),
            from_cache: true,
        });
    }

    // 5. Build compile jobs per pass (deduplicated by `program_key` + candidate keyword sets).
    let settings = build_mobile_shader_settings(project, target, Some(cg_includes));
    let (packed_entries, compile_jobs) = build_compile_jobs(
        &shader_sources,
        &material_usage,
        &instanced_shaders,
        &active_pipeline,
        target.device,
        linear,
        has_urp,
        urp_profile,
        rules,
    );

    // 6. Compile all graphics pass variants and compute shader kernels in parallel across CPU
    //    cores, sharing one `SharedShaderCache` (parsed `#include`s, discovered pragmas, stage
    //    SPIR-V, and content-addressed compiled variants) while preserving deterministic order.
    let shared_cache = SharedShaderCache::new();
    let compiled_variants = compile_jobs_parallel(
        &compile_jobs,
        &settings,
        &shared_cache,
        &project.assets,
        &generated,
    );
    let compiled_compute_kernels =
        compile_compute_files_parallel(&compute_files, &settings, &shared_cache);

    let bundle = PrecompiledShaderBundle {
        device: format!("{:?}", target.device),
        unity_version: project.version.to_string(),
        shaders: packed_entries,
        variants: compiled_variants,
        compute_kernels: compiled_compute_kernels,
    };

    let encoded = if target.target_name.eq_ignore_ascii_case("Standalone") {
        bundle.encode_compact()?
    } else {
        bundle.encode()?
    };
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(output_path, &encoded)
        .with_context(|| format!("writing {}", output_path.display()))?;

    // Save to host bundle cache atomically via unique per-thread temp file + rename.
    if fs::create_dir_all(&bundle_cache_dir).is_ok() {
        static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = bundle_cache_dir.join(format!("{bundle_key}.tmp.{}.{seq}", std::process::id()));
        if fs::write(&tmp, &encoded)
            .and_then(|()| fs::rename(&tmp, &cached_bundle_path))
            .is_err()
        {
            let _ = fs::remove_file(&tmp);
        }
    }

    Ok(PrecompileSummary {
        shader_count: bundle.shaders.len(),
        variant_count: bundle.variants.len(),
        compute_kernel_count: bundle.compute_kernels.len(),
        bundle_bytes: encoded.len(),
        from_cache: false,
    })
}

fn build_mobile_shader_settings(
    project: &Project,
    target: &PrecompileTarget,
    cg_includes: Option<PathBuf>,
) -> Settings {
    Settings {
        includes: unbound_shaders::Includes {
            project: project.root.clone(),
            packages: project.shader_include_packages(),
            cg_includes,
        },
        unity_version: unbound_runtime::shader_declarations::unity_version_macro(project.version),
        cache_dir: Some(unbound_project::cache_root().join("shaders")),
        platform_defines: project
            .settings
            .shader_defines(shader_define_group(target.target_name), target.device)
            .into_iter()
            .map(String::from)
            .collect(),
        device: target.device,
        opengl_shading_language: false,
    }
}

struct PassCompileJob {
    shader_name: String,
    program_key: String,
    program: Program,
    linear: bool,
    candidate_keyword_sets: Vec<Vec<String>>,
}

#[allow(clippy::too_many_arguments)]
fn build_compile_jobs(
    shader_sources: &[(String, PathBuf, Option<String>, String)],
    material_usage: &BTreeMap<String, BTreeSet<Vec<String>>>,
    instanced_shaders: &BTreeSet<String>,
    active_pipeline: &str,
    device: GraphicsDevice,
    linear: bool,
    has_urp: bool,
    urp_profile: UrpPrecompileProfile,
    rules: Option<SelectionRules>,
) -> (Vec<PackedShaderEntry>, Vec<PassCompileJob>) {
    let mut entries = Vec::with_capacity(shader_sources.len());
    let mut jobs_by_key: BTreeMap<(String, bool), (PassCompileJob, HashSet<Vec<String>>)> =
        BTreeMap::new();
    let renderer_name = device.pragma_renderer();

    for (idx, (name, path, guid, source)) in shader_sources.iter().enumerate() {
        let stripped = strip_shaderlab_for_bundle(source);
        let safe_stem: String = name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        entries.push(PackedShaderEntry {
            name: name.clone(),
            guid: guid.clone(),
            virtual_path: format!("precompiled/{idx:04}_{safe_stem}.shader"),
            stripped_shaderlab: stripped,
        });

        let Some(mut lab) = ShaderLab::parse_file_for_rules(source, path, renderer_name, rules)
        else {
            continue;
        };

        // Select passes under the active pipeline (and built-in fallback if URP is active, since
        // UI/Sprites/Blit/Skybox shaders have untagged SubShaders).
        let mut pipelines_to_scan = vec![active_pipeline];
        if !active_pipeline.is_empty() {
            pipelines_to_scan.push("");
        }

        let mat_sets: Vec<Vec<String>> = material_usage
            .get(name)
            .or_else(|| {
                unbound_shaders::bundle::strip_content_key_suffix(name)
                    .and_then(|base| material_usage.get(base))
            })
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default();
        let material_instancing = instanced_shaders.contains(name)
            || unbound_shaders::bundle::strip_content_key_suffix(name)
                .is_some_and(|base| instanced_shaders.contains(base));

        for pipe in pipelines_to_scan {
            lab.select(pipe);
            for pass in &lab.passes {
                if pass.glsl || pass.grab.is_some() || pass.unsupported_surface_pass() {
                    continue;
                }
                let raw_light_mode = pass.states.tags.get("LightMode").cloned();
                let (cg, source, light_mode) = match pass.program.as_ref() {
                    Some(pass_prog) => {
                        let lm = if pass_prog.surface {
                            raw_light_mode.or_else(|| Some("ForwardBase".into()))
                        } else {
                            raw_light_mode
                        };
                        (pass_prog.cg, pass_prog.code.clone(), lm)
                    }
                    None => {
                        if pass.use_pass.is_some() && pass.states.fixed.stages.is_empty() {
                            continue;
                        }
                        let Ok(generated) =
                            unbound_shaders::fixed::generate(&pass.states.fixed_function())
                        else {
                            continue;
                        };
                        (true, generated, raw_light_mode)
                    }
                };
                let key = qualify_program_key(&program_key(cg, &source), light_mode.as_deref());
                let candidates = build_candidate_keyword_sets_with_profile(
                    name,
                    light_mode.as_deref(),
                    &mat_sets,
                    has_urp,
                    urp_profile,
                    material_instancing,
                );
                let (entry, entry_seen) =
                    jobs_by_key.entry((key.clone(), linear)).or_insert_with(|| {
                        (
                            PassCompileJob {
                                shader_name: name.clone(),
                                program_key: key,
                                program: Program {
                                    file: path.clone(),
                                    source,
                                    cg,
                                    light_mode,
                                },
                                linear,
                                candidate_keyword_sets: Vec::new(),
                            },
                            HashSet::new(),
                        )
                    });
                for set in candidates {
                    if entry_seen.insert(set.clone()) {
                        entry.candidate_keyword_sets.push(set);
                    }
                }
            }
        }
    }

    (
        entries,
        jobs_by_key.into_values().map(|(job, _)| job).collect(),
    )
}

#[cfg(test)]
fn build_candidate_keyword_sets(
    shader_name: &str,
    light_mode: Option<&str>,
    material_sets: &[Vec<String>],
    has_urp: bool,
) -> Vec<Vec<String>> {
    build_candidate_keyword_sets_with_profile(
        shader_name,
        light_mode,
        material_sets,
        has_urp,
        UrpPrecompileProfile::default(),
        false,
    )
}

fn build_candidate_keyword_sets_with_profile(
    shader_name: &str,
    light_mode: Option<&str>,
    material_sets: &[Vec<String>],
    has_urp: bool,
    urp_profile: UrpPrecompileProfile,
    material_instancing: bool,
) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    let mut seen: HashSet<Vec<String>> = HashSet::new();
    let mut push = |mut set: Vec<String>| {
        set.sort();
        set.dedup();
        if seen.insert(set.clone()) {
            out.push(set);
        }
    };

    // Always include base variant (`[]`) and every exact material keyword set. For up to the
    // first 12 material keyword sets with 2..=6 normalized keywords, also include single-keyword
    // removal subsets (covering runtime `material.DisableKeyword(...)` toggles such as
    // screenshot/render-to-texture cameras temporarily disabling a feature keyword on a
    // serialized material).
    push(Vec::new());
    for m in material_sets {
        push(m.clone());
    }

    // Dynamic global keywords toggled by FrameBuilder / Built-in RP / URP / CanvasRenderer.
    let mode_lower = light_mode.unwrap_or("").to_ascii_lowercase();
    let is_ui = shader_name.starts_with("UI/")
        || shader_name.starts_with("TextMeshPro/")
        || shader_name.starts_with("Sprites/");

    let mut base_sets: Vec<Vec<String>> = vec![Vec::new()];
    let mut base_seen: HashSet<Vec<String>> = HashSet::new();
    base_seen.insert(Vec::new());
    let mut subset_bases = 0usize;
    for m in material_sets {
        let mut norm = m.clone();
        norm.sort();
        norm.dedup();
        if !norm.is_empty() && base_seen.insert(norm.clone()) {
            base_sets.push(norm.clone());
        }
        // Single-keyword subsets for up to the first 12 small material keyword sets (2..=6
        // keywords) so runtime `DisableKeyword` on a material with 2+ keywords still matches an
        // exact precompiled variant instead of falling back to an unrelated variant.
        if subset_bases < 12 && norm.len() >= 2 && norm.len() <= 6 {
            subset_bases += 1;
            for skip in 0..norm.len() {
                let mut sub = Vec::with_capacity(norm.len() - 1);
                for (i, kw) in norm.iter().enumerate() {
                    if i != skip {
                        sub.push(kw.clone());
                    }
                }
                if base_seen.insert(sub.clone()) {
                    push(sub.clone());
                    base_sets.push(sub);
                }
            }
        }
    }

    let mut dynamic_extras: Vec<&[&str]> = Vec::new();
    if is_ui {
        dynamic_extras.push(&["FOG_LINEAR"]);
        dynamic_extras.push(&["PIXELSNAP_ON"]);
        dynamic_extras.push(&["UNITY_UI_CLIP_RECT"]);
        dynamic_extras.push(&["UNITY_UI_ALPHACLIP"]);
        dynamic_extras.push(&["UNITY_UI_CLIP_RECT", "UNITY_UI_ALPHACLIP"]);
        dynamic_extras.push(&["UNITY_UI_CLIP_RECT", "FOG_LINEAR"]);
        dynamic_extras.push(&["UNITY_UI_ALPHACLIP", "FOG_LINEAR"]);
        dynamic_extras.push(&["UNITY_UI_CLIP_RECT", "UNITY_UI_ALPHACLIP", "FOG_LINEAR"]);
    }
    if shader_name.starts_with("TextMeshPro/") {
        dynamic_extras.push(&["OUTLINE_ON"]);
        dynamic_extras.push(&["UNDERLAY_ON"]);
        dynamic_extras.push(&["OUTLINE_ON", "UNDERLAY_ON"]);
        dynamic_extras.push(&["FOG_LINEAR", "OUTLINE_ON"]);
        dynamic_extras.push(&["FOG_LINEAR", "UNDERLAY_ON"]);
        dynamic_extras.push(&["FOG_LINEAR", "OUTLINE_ON", "UNDERLAY_ON"]);
    }
    if mode_lower == "forwardbase" || mode_lower.is_empty() {
        dynamic_extras.push(&["SHADOWS_SCREEN"]);
        dynamic_extras.push(&["FOG_LINEAR"]);
        dynamic_extras.push(&["FOG_LINEAR", "SHADOWS_SCREEN"]);
        dynamic_extras.push(&["FOG_EXP"]);
        dynamic_extras.push(&["FOG_EXP", "SHADOWS_SCREEN"]);
        dynamic_extras.push(&["FOG_EXP2"]);
        dynamic_extras.push(&["FOG_EXP2", "SHADOWS_SCREEN"]);
        dynamic_extras.push(&["LIGHTMAP_ON"]);
        dynamic_extras.push(&["LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED"]);
        dynamic_extras.push(&["LIGHTMAP_ON", "SHADOWS_SCREEN"]);
        dynamic_extras.push(&["LIGHTMAP_ON", "FOG_LINEAR"]);
        dynamic_extras.push(&["LIGHTMAP_ON", "SHADOWS_SCREEN", "FOG_LINEAR"]);
        if mode_lower.is_empty() {
            dynamic_extras.push(&["PIXELSNAP_ON"]);
        }
        dynamic_extras.push(&["DIRECTIONAL"]);
        dynamic_extras.push(&["DIRECTIONAL", "SHADOWS_SCREEN"]);
        dynamic_extras.push(&["DIRECTIONAL", "LIGHTMAP_ON"]);
        dynamic_extras.push(&["DIRECTIONAL", "LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED"]);
        dynamic_extras.push(&["DIRECTIONAL", "LIGHTMAP_ON", "FOG_LINEAR"]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_ON",
            "DIRLIGHTMAP_COMBINED",
            "FOG_LINEAR",
        ]);
        dynamic_extras.push(&["DIRECTIONAL", "LIGHTMAP_ON", "FOG_EXP2"]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_ON",
            "DIRLIGHTMAP_COMBINED",
            "FOG_EXP2",
        ]);
        dynamic_extras.push(&["DIRECTIONAL", "LIGHTMAP_ON", "SHADOWS_SCREEN", "FOG_LINEAR"]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_ON",
            "DIRLIGHTMAP_COMBINED",
            "SHADOWS_SCREEN",
            "FOG_LINEAR",
        ]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_ON",
            "LIGHTMAP_SHADOW_MIXING",
            "SHADOWS_SCREEN",
        ]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_ON",
            "LIGHTMAP_SHADOW_MIXING",
            "SHADOWS_SCREEN",
            "FOG_LINEAR",
        ]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_ON",
            "DIRLIGHTMAP_COMBINED",
            "LIGHTMAP_SHADOW_MIXING",
            "SHADOWS_SCREEN",
            "FOG_LINEAR",
        ]);
        dynamic_extras.push(&["DIRECTIONAL", "SHADOWS_SCREEN", "FOG_LINEAR"]);
        dynamic_extras.push(&["DIRECTIONAL", "SHADOWS_SCREEN", "FOG_EXP2"]);
        dynamic_extras.push(&["DIRECTIONAL", "FOG_LINEAR"]);
        dynamic_extras.push(&["DIRECTIONAL", "FOG_EXP2"]);
    }
    if mode_lower == "forwardadd" {
        dynamic_extras.push(&["POINT"]);
        dynamic_extras.push(&["SPOT"]);
        dynamic_extras.push(&["DIRECTIONAL"]);
        dynamic_extras.push(&["POINT", "FOG_LINEAR"]);
        dynamic_extras.push(&["SPOT", "FOG_LINEAR"]);
        dynamic_extras.push(&["DIRECTIONAL", "FOG_LINEAR"]);
        dynamic_extras.push(&["POINT", "SHADOWS_CUBE"]);
        dynamic_extras.push(&["SPOT", "SHADOWS_DEPTH"]);
    }
    if mode_lower == "shadowcaster" {
        dynamic_extras.push(&["SHADOWS_DEPTH"]);
        dynamic_extras.push(&["SHADOWS_CUBE"]);
        dynamic_extras.push(&["FOG_LINEAR", "SHADOWS_DEPTH"]);
        dynamic_extras.push(&["FOG_LINEAR", "SHADOWS_CUBE"]);
        if has_urp {
            dynamic_extras.push(&["_CASTING_PUNCTUAL_LIGHT_SHADOW"]);
        }
    }
    if shader_name == "Hidden/Internal-ScreenSpaceShadows" {
        dynamic_extras.push(&["SHADOWS_SINGLE_CASCADE"]);
        dynamic_extras.push(&["SHADOWS_SPLIT_SPHERES"]);
        dynamic_extras.push(&["SHADOWS_SINGLE_CASCADE", "SHADOWS_SPLIT_SPHERES"]);
        dynamic_extras.push(&["UNITY_HDR_ON"]);
        dynamic_extras.push(&["SHADOWS_SINGLE_CASCADE", "UNITY_HDR_ON"]);
        dynamic_extras.push(&["SHADOWS_SPLIT_SPHERES", "UNITY_HDR_ON"]);
        dynamic_extras.push(&[
            "SHADOWS_SINGLE_CASCADE",
            "SHADOWS_SPLIT_SPHERES",
            "UNITY_HDR_ON",
        ]);
    }
    if shader_name == "Hidden/Internal-DeferredShading"
        || shader_name == "Hidden/Internal-DeferredReflections"
    {
        dynamic_extras.push(&["UNITY_HDR_ON"]);
        dynamic_extras.push(&["DIRECTIONAL"]);
        dynamic_extras.push(&["DIRECTIONAL", "UNITY_HDR_ON"]);
        dynamic_extras.push(&["DIRECTIONAL", "SHADOWS_SCREEN"]);
        dynamic_extras.push(&["DIRECTIONAL", "SHADOWS_SCREEN", "UNITY_HDR_ON"]);
        dynamic_extras.push(&["DIRECTIONAL_COOKIE"]);
        dynamic_extras.push(&["DIRECTIONAL_COOKIE", "UNITY_HDR_ON"]);
        dynamic_extras.push(&["POINT"]);
        dynamic_extras.push(&["POINT", "UNITY_HDR_ON"]);
        dynamic_extras.push(&["POINT", "SHADOWS_CUBE"]);
        dynamic_extras.push(&["POINT", "SHADOWS_CUBE", "UNITY_HDR_ON"]);
        dynamic_extras.push(&["SPOT"]);
        dynamic_extras.push(&["SPOT", "UNITY_HDR_ON"]);
        dynamic_extras.push(&["SPOT", "SHADOWS_DEPTH"]);
        dynamic_extras.push(&["SPOT", "SHADOWS_DEPTH", "UNITY_HDR_ON"]);
    }
    if shader_name == "Hidden/PostProcessing/FinalPass" {
        for aa in ["", "FXAA", "FXAA_LOW"] {
            for alpha in ["", "FXAA_KEEP_ALPHA", "FXAA_NO_ALPHA"] {
                let mut v = Vec::new();
                if !aa.is_empty() {
                    v.push(aa.to_string());
                }
                if !alpha.is_empty() {
                    v.push(alpha.to_string());
                }
                push(v);
            }
        }
    }
    if shader_name == "Hidden/PostProcessing/Uber" {
        for bloom in ["", "BLOOM", "BLOOM_LOW"] {
            for grade in ["", "COLOR_GRADING_LDR_2D", "COLOR_GRADING_HDR_2D"] {
                for final_pass in ["", "FINALPASS"] {
                    let mut v = Vec::new();
                    for k in [bloom, grade, final_pass] {
                        if !k.is_empty() {
                            v.push(k.to_string());
                        }
                    }
                    push(v);
                }
            }
        }
        for extra in [
            "VIGNETTE",
            "CHROMATIC_ABERRATION",
            "CHROMATIC_ABERRATION_LOW",
            "GRAIN",
            "DISTORT",
        ] {
            push(vec![extra.to_string()]);
            push(vec![extra.to_string(), "FINALPASS".to_string()]);
            push(vec![
                extra.to_string(),
                "BLOOM_LOW".to_string(),
                "COLOR_GRADING_LDR_2D".to_string(),
            ]);
        }
    }
    if shader_name == "Skybox/Procedural" {
        dynamic_extras.push(&["_SUNDISK_NONE"]);
        dynamic_extras.push(&["_SUNDISK_SIMPLE"]);
        dynamic_extras.push(&["_SUNDISK_HIGH_QUALITY"]);
    }
    if shader_name == "Skybox/Panoramic" {
        dynamic_extras.push(&["_MAPPING_6_FRAMES_LAYOUT"]);
        dynamic_extras.push(&["_MAPPING_LATITUDE_LONGITUDE_LAYOUT"]);
    }
    if has_urp {
        if shader_name.contains("Blit")
            || shader_name == "Hidden/Universal Render Pipeline/FinalPost"
        {
            dynamic_extras.push(&["_LINEAR_TO_SRGB_CONVERSION"]);
            dynamic_extras.push(&["BLIT_DECODE_HDR"]);
            dynamic_extras.push(&["_LINEAR_TO_SRGB_CONVERSION", "BLIT_DECODE_HDR"]);
        }
        if shader_name == "Hidden/Universal Render Pipeline/StencilDeferred" {
            for render_pass in [false, true] {
                for ssao in [false, true] {
                    let mut append = |kws: &[&str]| {
                        let mut v: Vec<String> = kws.iter().map(|s| (*s).to_string()).collect();
                        if ssao {
                            v.push("_SCREEN_SPACE_OCCLUSION".to_string());
                        }
                        if render_pass {
                            v.push("_RENDER_PASS_ENABLED".to_string());
                        }
                        push(v);
                    };
                    // Punctual point & spot deferred lighting passes.
                    for kind in ["_POINT", "_SPOT"] {
                        append(&[kind]);
                        append(&[kind, "_ADDITIONAL_LIGHT_SHADOWS"]);
                        append(&[kind, "_ADDITIONAL_LIGHT_SHADOWS", "_SHADOWS_SOFT"]);
                        append(&[kind, "_SHADOWS_SOFT"]);
                    }
                    // Directional deferred lighting passes (main & additional, first light & subsequent).
                    for dir_flags in [
                        &["_DIRECTIONAL"][..],
                        &["_DIRECTIONAL", "_DEFERRED_MAIN_LIGHT"],
                        &["_DIRECTIONAL", "_DEFERRED_FIRST_LIGHT"],
                        &[
                            "_DIRECTIONAL",
                            "_DEFERRED_MAIN_LIGHT",
                            "_DEFERRED_FIRST_LIGHT",
                        ],
                    ] {
                        append(dir_flags);
                        for shadow_flags in [
                            &["_MAIN_LIGHT_SHADOWS"][..],
                            &["_MAIN_LIGHT_SHADOWS_CASCADE"],
                            &["_MAIN_LIGHT_SHADOWS", "_SHADOWS_SOFT"],
                            &["_MAIN_LIGHT_SHADOWS_CASCADE", "_SHADOWS_SOFT"],
                        ] {
                            let mut combined: Vec<&str> = dir_flags.to_vec();
                            combined.extend_from_slice(shadow_flags);
                            append(&combined);
                        }
                    }
                    // ClearStencil / SSAO & Fog passes.
                    append(&[]);
                    append(&["FOG_LINEAR"]);
                    append(&["FOG_EXP"]);
                    append(&["FOG_EXP2"]);
                }
            }
        } else if shader_name == "Hidden/Universal Render Pipeline/ScreenSpaceAmbientOcclusion" {
            for noise in ["_INTERLEAVED_GRADIENT", "_BLUE_NOISE"] {
                for count in ["_SAMPLE_COUNT_LOW", "_SAMPLE_COUNT_MEDIUM"] {
                    for source in [
                        "_SOURCE_DEPTH_LOW",
                        "_SOURCE_DEPTH_MEDIUM",
                        "_SOURCE_DEPTH_HIGH",
                        "_SOURCE_DEPTH_NORMALS",
                    ] {
                        push(vec![
                            noise.to_string(),
                            count.to_string(),
                            source.to_string(),
                        ]);
                    }
                }
            }
        } else if shader_name == "Hidden/Universal Render Pipeline/LutBuilderHdr"
            || shader_name == "Hidden/Universal Render Pipeline/LutBuilderLdr"
        {
            dynamic_extras.push(&["_TONEMAP_ACES"]);
            dynamic_extras.push(&["_TONEMAP_NEUTRAL"]);
        } else if shader_name == "Hidden/Light2D" {
            for shape in [
                "USE_SHAPE_LIGHT_TYPE_0",
                "USE_SHAPE_LIGHT_TYPE_1",
                "USE_SHAPE_LIGHT_TYPE_2",
                "USE_SHAPE_LIGHT_TYPE_3",
            ] {
                push(vec![shape.to_string()]);
                push(vec![shape.to_string(), "USE_ADDITIVE_BLENDING".to_string()]);
                push(vec![shape.to_string(), "USE_SHADOW_MAP".to_string()]);
                push(vec![
                    shape.to_string(),
                    "USE_ADDITIVE_BLENDING".to_string(),
                    "USE_SHADOW_MAP".to_string(),
                ]);
                push(vec![shape.to_string(), "USE_NORMAL_MAP".to_string()]);
                push(vec![
                    shape.to_string(),
                    "USE_ADDITIVE_BLENDING".to_string(),
                    "USE_NORMAL_MAP".to_string(),
                ]);
                push(vec![
                    shape.to_string(),
                    "USE_ADDITIVE_BLENDING".to_string(),
                    "USE_NORMAL_MAP".to_string(),
                    "USE_SHADOW_MAP".to_string(),
                ]);
                push(vec![
                    shape.to_string(),
                    "USE_NORMAL_MAP".to_string(),
                    "USE_SHADOW_MAP".to_string(),
                ]);
            }
            push(vec!["USE_VOLUMETRIC".to_string()]);
            push(vec![
                "USE_SHADOW_MAP".to_string(),
                "USE_VOLUMETRIC".to_string(),
            ]);
            push(vec![
                "USE_NORMAL_MAP".to_string(),
                "USE_VOLUMETRIC".to_string(),
            ]);
            push(vec![
                "USE_NORMAL_MAP".to_string(),
                "USE_SHADOW_MAP".to_string(),
                "USE_VOLUMETRIC".to_string(),
            ]);
        } else if shader_name == "Hidden/Universal Render Pipeline/Bloom" {
            dynamic_extras.push(&["_BLOOM_HQ"]);
            dynamic_extras.push(&["_ENABLE_ALPHA_OUTPUT"]);
            dynamic_extras.push(&["_BLOOM_HQ", "_ENABLE_ALPHA_OUTPUT"]);
        } else if shader_name == "Hidden/Universal Render Pipeline/CopyDepth" {
            dynamic_extras.push(&["_DEPTH_MSAA_2"]);
            dynamic_extras.push(&["_DEPTH_MSAA_4"]);
            dynamic_extras.push(&["_DEPTH_MSAA_8"]);
            dynamic_extras.push(&["_OUTPUT_DEPTH"]);
            dynamic_extras.push(&["_DEPTH_MSAA_2", "_OUTPUT_DEPTH"]);
            dynamic_extras.push(&["_DEPTH_MSAA_4", "_OUTPUT_DEPTH"]);
            dynamic_extras.push(&["_DEPTH_MSAA_8", "_OUTPUT_DEPTH"]);
        } else if shader_name == "Hidden/Universal Render Pipeline/GaussianDepthOfField" {
            dynamic_extras.push(&["_HIGH_QUALITY_SAMPLING"]);
            dynamic_extras.push(&["_ENABLE_ALPHA_OUTPUT"]);
            dynamic_extras.push(&["_HIGH_QUALITY_SAMPLING", "_ENABLE_ALPHA_OUTPUT"]);
        } else if shader_name == "Hidden/Universal Render Pipeline/BokehDepthOfField" {
            dynamic_extras.push(&["_USE_FAST_SRGB_LINEAR_CONVERSION"]);
            dynamic_extras.push(&["_ENABLE_ALPHA_OUTPUT"]);
            dynamic_extras.push(&["_USE_FAST_SRGB_LINEAR_CONVERSION", "_ENABLE_ALPHA_OUTPUT"]);
        } else if shader_name == "Hidden/Universal Render Pipeline/PaniniProjection" {
            dynamic_extras.push(&["_GENERIC"]);
            dynamic_extras.push(&["_UNIT_DISTANCE"]);
        } else if shader_name
            == "Hidden/Universal Render Pipeline/SubpixelMorphologicalAntialiasing"
        {
            dynamic_extras.push(&["_SMAA_PRESET_LOW"]);
            dynamic_extras.push(&["_SMAA_PRESET_MEDIUM"]);
            dynamic_extras.push(&["_SMAA_PRESET_HIGH"]);
        } else if shader_name == "Hidden/Universal Render Pipeline/TemporalAA" {
            dynamic_extras.push(&["_ENABLE_ALPHA_OUTPUT"]);
            dynamic_extras.push(&["TAA_LOW_PRECISION_SOURCE"]);
            dynamic_extras.push(&["_ENABLE_ALPHA_OUTPUT", "TAA_LOW_PRECISION_SOURCE"]);
        } else if shader_name == "Hidden/Universal Render Pipeline/CameraMotionBlur"
            || shader_name == "Hidden/Universal Render Pipeline/Edge Adaptive Spatial Upsampling"
        {
            dynamic_extras.push(&["_ENABLE_ALPHA_OUTPUT"]);
        } else if shader_name == "Hidden/Universal Render Pipeline/UberPost" {
            for bloom in ["", "_BLOOM_LQ", "_BLOOM_HQ"] {
                for grade in ["", "_HDR_GRADING", "_TONEMAP_ACES", "_TONEMAP_NEUTRAL"] {
                    for distort in ["", "_DISTORTION"] {
                        for srgb in [
                            "",
                            "_LINEAR_TO_SRGB_CONVERSION",
                            "_USE_FAST_SRGB_LINEAR_CONVERSION",
                        ] {
                            let mut v = Vec::new();
                            for k in [bloom, grade, distort, srgb] {
                                if !k.is_empty() {
                                    v.push(k.to_string());
                                }
                            }
                            push(v);
                        }
                    }
                }
            }
        }
        if mode_lower == "universalgbuffer" {
            dynamic_extras.push(&["_RENDER_PASS_ENABLED"]);
            dynamic_extras.push(&["_REFLECTION_PROBE_BLENDING"]);
            dynamic_extras.push(&["_RENDER_PASS_ENABLED", "_REFLECTION_PROBE_BLENDING"]);
            dynamic_extras.push(&[
                "_MAIN_LIGHT_SHADOWS",
                "_SHADOWS_SOFT",
                "_REFLECTION_PROBE_BLENDING",
                "_RENDER_PASS_ENABLED",
            ]);
            dynamic_extras.push(&[
                "_MAIN_LIGHT_SHADOWS_CASCADE",
                "_SHADOWS_SOFT",
                "_REFLECTION_PROBE_BLENDING",
                "_RENDER_PASS_ENABLED",
            ]);
            dynamic_extras.push(&["LIGHTMAP_ON"]);
            dynamic_extras.push(&["LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED"]);
            dynamic_extras.push(&["LIGHTMAP_ON", "_RENDER_PASS_ENABLED"]);
            dynamic_extras.push(&[
                "LIGHTMAP_ON",
                "DIRLIGHTMAP_COMBINED",
                "_RENDER_PASS_ENABLED",
            ]);
            dynamic_extras.push(&[
                "LIGHTMAP_ON",
                "DIRLIGHTMAP_COMBINED",
                "_MAIN_LIGHT_SHADOWS",
                "_SHADOWS_SOFT",
                "_REFLECTION_PROBE_BLENDING",
                "_RENDER_PASS_ENABLED",
            ]);
            dynamic_extras.push(&[
                "LIGHTMAP_ON",
                "DIRLIGHTMAP_COMBINED",
                "_MAIN_LIGHT_SHADOWS_CASCADE",
                "_SHADOWS_SOFT",
                "_REFLECTION_PROBE_BLENDING",
                "_RENDER_PASS_ENABLED",
            ]);
            dynamic_extras.push(&[
                "LIGHTMAP_ON",
                "DIRLIGHTMAP_COMBINED",
                "SHADOWS_SHADOWMASK",
                "_RENDER_PASS_ENABLED",
            ]);
        }
        if mode_lower == "srpdefaultunlit" {
            dynamic_extras.push(&["FOG_LINEAR"]);
            dynamic_extras.push(&["FOG_EXP2"]);
        }
        if mode_lower == "universalforward"
            || mode_lower == "universalforwardonly"
            || mode_lower == "universal2d"
        {
            dynamic_extras.push(&["_MAIN_LIGHT_SHADOWS"]);
            dynamic_extras.push(&["_MAIN_LIGHT_SHADOWS_CASCADE"]);
            dynamic_extras.push(&["_MAIN_LIGHT_SHADOWS", "_ADDITIONAL_LIGHTS"]);
            dynamic_extras.push(&["_MAIN_LIGHT_SHADOWS_CASCADE", "_ADDITIONAL_LIGHTS"]);
            dynamic_extras.push(&[
                "_MAIN_LIGHT_SHADOWS_CASCADE",
                "_ADDITIONAL_LIGHTS",
                "_SHADOWS_SOFT",
            ]);
            dynamic_extras.push(&[
                "_MAIN_LIGHT_SHADOWS_CASCADE",
                "_ADDITIONAL_LIGHTS",
                "_ADDITIONAL_LIGHT_SHADOWS",
                "_SHADOWS_SOFT",
                "_SCREEN_SPACE_OCCLUSION",
                "_REFLECTION_PROBE_BLENDING",
            ]);
            dynamic_extras.push(&["_ADDITIONAL_LIGHTS"]);
            dynamic_extras.push(&["_FORWARD_PLUS"]);
            dynamic_extras.push(&["_MAIN_LIGHT_SHADOWS_CASCADE", "_FORWARD_PLUS"]);
            dynamic_extras.push(&[
                "_MAIN_LIGHT_SHADOWS_CASCADE",
                "_SHADOWS_SOFT",
                "_FORWARD_PLUS",
            ]);
            // URP forward fog variants (scenes using RenderSettings.fog enable FOG_LINEAR /
            // FOG_EXP / FOG_EXP2 globally alongside main/additional light & Forward+ keywords).
            dynamic_extras.push(&["FOG_LINEAR"]);
            dynamic_extras.push(&["FOG_LINEAR", "_FORWARD_PLUS"]);
            dynamic_extras.push(&["FOG_LINEAR", "_MAIN_LIGHT_SHADOWS"]);
            dynamic_extras.push(&["FOG_LINEAR", "_MAIN_LIGHT_SHADOWS", "_FORWARD_PLUS"]);
            dynamic_extras.push(&["FOG_LINEAR", "_MAIN_LIGHT_SHADOWS_CASCADE"]);
            dynamic_extras.push(&["FOG_LINEAR", "_MAIN_LIGHT_SHADOWS_CASCADE", "_FORWARD_PLUS"]);
            dynamic_extras.push(&["FOG_LINEAR", "_ADDITIONAL_LIGHTS"]);
            dynamic_extras.push(&["FOG_LINEAR", "_MAIN_LIGHT_SHADOWS", "_ADDITIONAL_LIGHTS"]);
            dynamic_extras.push(&[
                "FOG_LINEAR",
                "_MAIN_LIGHT_SHADOWS_CASCADE",
                "_ADDITIONAL_LIGHTS",
            ]);
            dynamic_extras.push(&[
                "FOG_LINEAR",
                "_MAIN_LIGHT_SHADOWS_CASCADE",
                "_ADDITIONAL_LIGHTS",
                "_SHADOWS_SOFT",
            ]);
            dynamic_extras.push(&[
                "FOG_LINEAR",
                "_MAIN_LIGHT_SHADOWS_CASCADE",
                "_SHADOWS_SOFT",
                "_FORWARD_PLUS",
            ]);
            dynamic_extras.push(&["FOG_EXP"]);
            dynamic_extras.push(&["FOG_EXP", "_FORWARD_PLUS"]);
            dynamic_extras.push(&["FOG_EXP2"]);
            dynamic_extras.push(&["FOG_EXP2", "_FORWARD_PLUS"]);
            dynamic_extras.push(&["FOG_EXP2", "_MAIN_LIGHT_SHADOWS_CASCADE"]);
            dynamic_extras.push(&["FOG_EXP2", "_MAIN_LIGHT_SHADOWS_CASCADE", "_FORWARD_PLUS"]);
            dynamic_extras.push(&[
                "FOG_EXP2",
                "_MAIN_LIGHT_SHADOWS_CASCADE",
                "_ADDITIONAL_LIGHTS",
            ]);
            // URP baked & directional lightmap variants (scenes with baked LightingData enable
            // LIGHTMAP_ON and optionally DIRLIGHTMAP_COMBINED / SHADOWS_SHADOWMASK /
            // LIGHTMAP_SHADOW_MIXING / DYNAMICLIGHTMAP_ON alongside fog, shadows, and Forward+).
            dynamic_extras.push(&["LIGHTMAP_ON"]);
            dynamic_extras.push(&["LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED"]);
            dynamic_extras.push(&["LIGHTMAP_ON", "_FORWARD_PLUS"]);
            dynamic_extras.push(&["LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED", "_FORWARD_PLUS"]);
            dynamic_extras.push(&["LIGHTMAP_ON", "FOG_LINEAR"]);
            dynamic_extras.push(&["LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED", "FOG_LINEAR"]);
            dynamic_extras.push(&["LIGHTMAP_ON", "FOG_LINEAR", "_FORWARD_PLUS"]);
            dynamic_extras.push(&[
                "LIGHTMAP_ON",
                "DIRLIGHTMAP_COMBINED",
                "FOG_LINEAR",
                "_FORWARD_PLUS",
            ]);
            dynamic_extras.push(&["LIGHTMAP_ON", "FOG_EXP"]);
            dynamic_extras.push(&["LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED", "FOG_EXP"]);
            dynamic_extras.push(&["LIGHTMAP_ON", "FOG_EXP2"]);
            dynamic_extras.push(&["LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED", "FOG_EXP2"]);
            dynamic_extras.push(&[
                "LIGHTMAP_ON",
                "DIRLIGHTMAP_COMBINED",
                "FOG_EXP2",
                "_FORWARD_PLUS",
            ]);
            dynamic_extras.push(&["LIGHTMAP_ON", "SHADOWS_SHADOWMASK"]);
            dynamic_extras.push(&["LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED", "SHADOWS_SHADOWMASK"]);
            dynamic_extras.push(&[
                "LIGHTMAP_ON",
                "LIGHTMAP_SHADOW_MIXING",
                "_MAIN_LIGHT_SHADOWS_CASCADE",
            ]);
            dynamic_extras.push(&[
                "LIGHTMAP_ON",
                "DIRLIGHTMAP_COMBINED",
                "LIGHTMAP_SHADOW_MIXING",
                "_MAIN_LIGHT_SHADOWS_CASCADE",
                "FOG_LINEAR",
            ]);
            dynamic_extras.push(&[
                "LIGHTMAP_ON",
                "DIRLIGHTMAP_COMBINED",
                "SHADOWS_SHADOWMASK",
                "_MAIN_LIGHT_SHADOWS_CASCADE",
                "FOG_LINEAR",
            ]);
            dynamic_extras.push(&[
                "LIGHTMAP_ON",
                "_MAIN_LIGHT_SHADOWS_CASCADE",
                "_ADDITIONAL_LIGHTS",
                "_SHADOWS_SOFT",
            ]);
            dynamic_extras.push(&[
                "LIGHTMAP_ON",
                "DIRLIGHTMAP_COMBINED",
                "_MAIN_LIGHT_SHADOWS_CASCADE",
                "_ADDITIONAL_LIGHTS",
                "_SHADOWS_SOFT",
            ]);
            dynamic_extras.push(&[
                "LIGHTMAP_ON",
                "DIRLIGHTMAP_COMBINED",
                "_MAIN_LIGHT_SHADOWS_CASCADE",
                "_ADDITIONAL_LIGHTS",
                "_SHADOWS_SOFT",
                "_REFLECTION_PROBE_BLENDING",
                "_REFLECTION_PROBE_BOX_PROJECTION",
            ]);
            dynamic_extras.push(&[
                "LIGHTMAP_ON",
                "DIRLIGHTMAP_COMBINED",
                "_MAIN_LIGHT_SHADOWS_CASCADE",
                "_SHADOWS_SOFT",
                "_FORWARD_PLUS",
            ]);
            dynamic_extras.push(&[
                "_MAIN_LIGHT_SHADOWS_CASCADE",
                "_ADDITIONAL_LIGHTS",
                "_SHADOWS_SOFT",
                "_REFLECTION_PROBE_BLENDING",
                "_REFLECTION_PROBE_BOX_PROJECTION",
            ]);
            dynamic_extras.push(&[
                "LIGHTMAP_ON",
                "DIRLIGHTMAP_COMBINED",
                "_MAIN_LIGHT_SHADOWS_CASCADE",
                "_ADDITIONAL_LIGHTS",
                "_SHADOWS_SOFT",
                "FOG_LINEAR",
            ]);
            dynamic_extras.push(&[
                "LIGHTMAP_ON",
                "DIRLIGHTMAP_COMBINED",
                "_MAIN_LIGHT_SHADOWS_CASCADE",
                "_SHADOWS_SOFT",
                "_FORWARD_PLUS",
                "FOG_LINEAR",
            ]);
            dynamic_extras.push(&["LIGHTMAP_ON", "DYNAMICLIGHTMAP_ON"]);
            dynamic_extras.push(&[
                "LIGHTMAP_ON",
                "DIRLIGHTMAP_COMBINED",
                "DYNAMICLIGHTMAP_ON",
                "FOG_LINEAR",
            ]);
            if mode_lower == "universal2d" {
                dynamic_extras.push(&["PIXELSNAP_ON"]);
                // URP 2D Light2D blend-style channel combinations (4 blend styles, bitmask 1..15).
                dynamic_extras.push(&["USE_SHAPE_LIGHT_TYPE_0"]);
                dynamic_extras.push(&["USE_SHAPE_LIGHT_TYPE_1"]);
                dynamic_extras.push(&["USE_SHAPE_LIGHT_TYPE_2"]);
                dynamic_extras.push(&["USE_SHAPE_LIGHT_TYPE_3"]);
                dynamic_extras.push(&["USE_SHAPE_LIGHT_TYPE_0", "USE_SHAPE_LIGHT_TYPE_1"]);
                dynamic_extras.push(&["USE_SHAPE_LIGHT_TYPE_0", "USE_SHAPE_LIGHT_TYPE_2"]);
                dynamic_extras.push(&["USE_SHAPE_LIGHT_TYPE_0", "USE_SHAPE_LIGHT_TYPE_3"]);
                dynamic_extras.push(&["USE_SHAPE_LIGHT_TYPE_1", "USE_SHAPE_LIGHT_TYPE_2"]);
                dynamic_extras.push(&["USE_SHAPE_LIGHT_TYPE_1", "USE_SHAPE_LIGHT_TYPE_3"]);
                dynamic_extras.push(&["USE_SHAPE_LIGHT_TYPE_2", "USE_SHAPE_LIGHT_TYPE_3"]);
                dynamic_extras.push(&[
                    "USE_SHAPE_LIGHT_TYPE_0",
                    "USE_SHAPE_LIGHT_TYPE_1",
                    "USE_SHAPE_LIGHT_TYPE_2",
                ]);
                dynamic_extras.push(&[
                    "USE_SHAPE_LIGHT_TYPE_0",
                    "USE_SHAPE_LIGHT_TYPE_1",
                    "USE_SHAPE_LIGHT_TYPE_3",
                ]);
                dynamic_extras.push(&[
                    "USE_SHAPE_LIGHT_TYPE_0",
                    "USE_SHAPE_LIGHT_TYPE_2",
                    "USE_SHAPE_LIGHT_TYPE_3",
                ]);
                dynamic_extras.push(&[
                    "USE_SHAPE_LIGHT_TYPE_1",
                    "USE_SHAPE_LIGHT_TYPE_2",
                    "USE_SHAPE_LIGHT_TYPE_3",
                ]);
                dynamic_extras.push(&[
                    "USE_SHAPE_LIGHT_TYPE_0",
                    "USE_SHAPE_LIGHT_TYPE_1",
                    "USE_SHAPE_LIGHT_TYPE_2",
                    "USE_SHAPE_LIGHT_TYPE_3",
                ]);
                dynamic_extras.push(&["ETC1_EXTERNAL_ALPHA", "USE_SHAPE_LIGHT_TYPE_0"]);
                dynamic_extras.push(&[
                    "ETC1_EXTERNAL_ALPHA",
                    "USE_SHAPE_LIGHT_TYPE_0",
                    "USE_SHAPE_LIGHT_TYPE_3",
                ]);
                dynamic_extras.push(&[
                    "ETC1_EXTERNAL_ALPHA",
                    "USE_SHAPE_LIGHT_TYPE_0",
                    "USE_SHAPE_LIGHT_TYPE_2",
                    "USE_SHAPE_LIGHT_TYPE_3",
                ]);
            }
        }
    }

    for base in &base_sets {
        for extra in &dynamic_extras {
            let mut combined = base.clone();
            combined.extend(extra.iter().map(|s| (*s).to_string()));
            push(combined);
        }
    }

    // Project-driven URP 6000.0 Forward+ / APV / soft-shadow tier / SSAO / reflection-blending
    // combinations detected from the active URP pipeline & renderer `.asset` files.
    let mut active_profile_extras: Vec<Vec<&str>> = Vec::new();
    if has_urp
        && (mode_lower == "universalforward"
            || mode_lower == "universalforwardonly"
            || mode_lower == "universalgbuffer")
    {
        let mut soft_tiers: Vec<&str> = Vec::new();
        if urp_profile.soft_shadows_high {
            soft_tiers.push("_SHADOWS_SOFT_HIGH");
        }
        if urp_profile.soft_shadows_medium {
            soft_tiers.push("_SHADOWS_SOFT_MEDIUM");
        }
        if urp_profile.soft_shadows_low {
            soft_tiers.push("_SHADOWS_SOFT_LOW");
        }
        let has_modern_profile = urp_profile.forward_plus
            || urp_profile.probe_volumes_l1
            || urp_profile.probe_volumes_l2
            || !soft_tiers.is_empty()
            || urp_profile.ssao
            || urp_profile.reflection_probe_blending
            || urp_profile.reflection_probe_box_projection
            || urp_profile.additional_lights
            || urp_profile.additional_light_shadows;
        if has_modern_profile {
            if soft_tiers.is_empty() {
                soft_tiers.push("_SHADOWS_SOFT");
            }
            let mut probe_opts: Vec<Option<&str>> = Vec::new();
            if urp_profile.probe_volumes_l1 {
                probe_opts.push(Some("PROBE_VOLUMES_L1"));
            }
            if urp_profile.probe_volumes_l2 {
                probe_opts.push(Some("PROBE_VOLUMES_L2"));
            }
            if probe_opts.is_empty() {
                probe_opts.push(None);
            }
            // Keep both SSAO-off and SSAO-on candidates across forward and GBuffer passes:
            // passes that do not declare `_SCREEN_SPACE_OCCLUSION` collapse in `pragmas.select`
            // at zero compile cost, while GBuffer passes that sample SSAO directly retain it.
            let ssao_opts: &[bool] = if urp_profile.ssao {
                &[false, true]
            } else {
                &[false]
            };
            // Include both the configured cascade+soft-shadow tier AND single-cascade
            // `_MAIN_LIGHT_SHADOWS` + `_SHADOWS_SOFT` + shadowless combinations so URP 6000.0
            // Forward+/APV scenes hit exact variants across shadow and pre-shadow passes.
            let mut shadow_pairs: Vec<(Option<&str>, Option<&str>)> = vec![
                (None, None),
                (Some("_MAIN_LIGHT_SHADOWS"), Some("_SHADOWS_SOFT")),
                (Some("_MAIN_LIGHT_SHADOWS_CASCADE"), Some("_SHADOWS_SOFT")),
            ];
            for &soft in &soft_tiers {
                if soft != "_SHADOWS_SOFT" {
                    shadow_pairs.push((Some("_MAIN_LIGHT_SHADOWS_CASCADE"), Some(soft)));
                }
            }
            // Forward & Deferred-transparent (`UniversalForward` / `UniversalForwardOnly`)
            // per-pixel punctual light combinations are tracked separately so Deferred projects
            // apply them only to transparent materials (or shaders without a GBuffer pass),
            // avoiding opaque `UniversalForward` variant bloat.
            let mut forward_add_light_extras: Vec<Vec<&str>> = Vec::new();
            for &(sh, soft) in &shadow_pairs {
                for &probe in &probe_opts {
                    for &with_ssao in ssao_opts {
                        let mut kws = Vec::with_capacity(10);
                        if let Some(s) = sh {
                            kws.push(s);
                        }
                        if let Some(sf) = soft {
                            kws.push(sf);
                        }
                        if urp_profile.forward_plus {
                            kws.push("_FORWARD_PLUS");
                        }
                        if urp_profile.reflection_probe_blending {
                            kws.push("_REFLECTION_PROBE_BLENDING");
                        }
                        if urp_profile.reflection_probe_box_projection {
                            kws.push("_REFLECTION_PROBE_BOX_PROJECTION");
                        }
                        if with_ssao {
                            kws.push("_SCREEN_SPACE_OCCLUSION");
                        }
                        if let Some(p) = probe {
                            kws.push(p);
                        }
                        active_profile_extras.push(kws.clone());
                        if mode_lower == "universalgbuffer" {
                            // Deferred GBuffer passes with Native RenderPass enabled require
                            // `_RENDER_PASS_ENABLED` to match `StencilDeferred`, plus baked
                            // lightmap variants (`LIGHTMAP_ON` + `DIRLIGHTMAP_COMBINED`) so
                            // `pick_best_variant` never drops lightmaps or render-pass encoding.
                            let mut with_rp = kws.clone();
                            with_rp.push("_RENDER_PASS_ENABLED");
                            active_profile_extras.push(with_rp.clone());
                            if probe.is_none() && sh.is_some() {
                                let mut with_lm_rp = with_rp;
                                with_lm_rp.push("LIGHTMAP_ON");
                                with_lm_rp.push("DIRLIGHTMAP_COMBINED");
                                active_profile_extras.push(with_lm_rp);
                            }
                        }
                        if urp_profile.gpu_resident_drawer {
                            let mut with_legacy_lm = kws.clone();
                            with_legacy_lm.push("USE_LEGACY_LIGHTMAPS");
                            if mode_lower == "universalgbuffer" {
                                with_legacy_lm.push("_RENDER_PASS_ENABLED");
                            }
                            active_profile_extras.push(with_legacy_lm);
                        }
                        if !with_ssao && sh == Some("_MAIN_LIGHT_SHADOWS_CASCADE") {
                            let mut with_fog = kws.clone();
                            with_fog.push("FOG_LINEAR");
                            active_profile_extras.push(with_fog);
                        }
                        if probe.is_none() && sh == Some("_MAIN_LIGHT_SHADOWS_CASCADE") {
                            let mut with_lm = kws.clone();
                            with_lm.push("LIGHTMAP_ON");
                            active_profile_extras.push(with_lm);
                        }
                        // Forward & Deferred-transparent (`UniversalForward` / `UniversalForwardOnly`)
                        // passes evaluate per-pixel punctual lights and their shadows directly when
                        // Forward+ is not active. Precompile those combinations (including directional
                        // lightmaps) for the primary `_SHADOWS_SOFT` pairs so `pick_best_variant`
                        // never drops `_ADDITIONAL_LIGHTS` or `LIGHTMAP_ON` on transparent/forward
                        // surfaces while keeping variant counts compact.
                        if (mode_lower == "universalforward"
                            || mode_lower == "universalforwardonly")
                            && urp_profile.additional_lights
                            && !urp_profile.forward_plus
                            && sh.is_some()
                            && soft == Some("_SHADOWS_SOFT")
                        {
                            let mut with_add = kws;
                            with_add.push("_ADDITIONAL_LIGHTS");
                            if urp_profile.additional_light_shadows {
                                with_add.push("_ADDITIONAL_LIGHT_SHADOWS");
                            }
                            forward_add_light_extras.push(with_add.clone());
                            if probe.is_none() {
                                let mut with_add_lm = with_add;
                                with_add_lm.push("LIGHTMAP_ON");
                                with_add_lm.push("DIRLIGHTMAP_COMBINED");
                                forward_add_light_extras.push(with_add_lm);
                            }
                        }
                    }
                }
            }
            if shader_name == "Universal Render Pipeline/Terrain/Lit" {
                let n = active_profile_extras.len();
                for i in 0..n {
                    let mut terrain = active_profile_extras[i].clone();
                    terrain.push("_TERRAIN_INSTANCED_PERPIXEL_NORMAL");
                    active_profile_extras.push(terrain);
                }
            }
            // Only skip opaque `UniversalForward` SSAO/additional-light combinations when the
            // active pipeline is deferred-only (no Forward or Forward+ renderer in the profile).
            let deferred_gbuffer_shader = urp_profile.deferred
                && !urp_profile.forward
                && !urp_profile.forward_plus
                && mode_lower == "universalforward"
                && matches!(
                    shader_name,
                    "Universal Render Pipeline/Lit"
                        | "Universal Render Pipeline/Simple Lit"
                        | "Universal Render Pipeline/Terrain/Lit"
                );
            for base in &base_sets {
                let is_transparent_base = base.iter().any(|k| k == "_SURFACE_TYPE_TRANSPARENT");
                for extra in &active_profile_extras {
                    if deferred_gbuffer_shader
                        && !is_transparent_base
                        && extra.contains(&"_SCREEN_SPACE_OCCLUSION")
                    {
                        continue;
                    }
                    let mut combined = base.clone();
                    combined.extend(extra.iter().map(|s| (*s).to_string()));
                    push(combined);
                }
                if !forward_add_light_extras.is_empty()
                    && (!deferred_gbuffer_shader || is_transparent_base)
                {
                    for extra in &forward_add_light_extras {
                        let mut combined = base.clone();
                        combined.extend(extra.iter().map(|s| (*s).to_string()));
                        push(combined);
                    }
                }
            }
        }
    }

    // GPU Resident Drawer (BatchRendererGroup DOTS instancing): when the active URP pipeline asset
    // enables GRD (`m_GPUResidentDrawerMode: 1|2`), add `DOTS_INSTANCING_ON` variants for the
    // active profile + base material keyword sets (and `USE_LEGACY_LIGHTMAPS` on lit passes).
    // Passes whose pragmas do not declare `DOTS_INSTANCING_ON` collapse cheaply in `pragmas.select`.
    let is_grd_pass = has_urp
        && urp_profile.gpu_resident_drawer
        && !is_ui
        && !shader_name.starts_with("Hidden/")
        && !shader_name.starts_with("Skybox/")
        && matches!(
            mode_lower.as_str(),
            "universalforward"
                | "universalforwardonly"
                | "universalgbuffer"
                | "shadowcaster"
                | "depthonly"
                | "depthnormals"
                | "depthnormalsonly"
                | "motionvectors"
                | "gbuffer"
                | ""
        );
    if is_grd_pass {
        let is_lit_pass = matches!(
            mode_lower.as_str(),
            "universalforward" | "universalforwardonly" | "universalgbuffer"
        );
        let mut dots_extras: Vec<Vec<&str>> = vec![Vec::new()];
        if mode_lower == "shadowcaster" {
            dots_extras.push(vec!["_CASTING_PUNCTUAL_LIGHT_SHADOW"]);
        } else if is_lit_pass {
            if !active_profile_extras.is_empty() {
                dots_extras.extend(active_profile_extras.iter().cloned());
            } else {
                dots_extras.push(vec!["_MAIN_LIGHT_SHADOWS_CASCADE", "_SHADOWS_SOFT"]);
                dots_extras.push(vec![
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_SHADOWS_SOFT",
                    "_FORWARD_PLUS",
                ]);
            }
        }
        for base in &base_sets {
            for extra in &dots_extras {
                let mut dots = base.clone();
                dots.extend(extra.iter().map(|s| (*s).to_string()));
                dots.push("DOTS_INSTANCING_ON".to_string());
                dots.sort();
                dots.dedup();
                if seen.insert(dots.clone()) {
                    out.push(dots.clone());
                }
                if is_lit_pass {
                    dots.push("USE_LEGACY_LIGHTMAPS".to_string());
                    dots.sort();
                    dots.dedup();
                    if seen.insert(dots.clone()) {
                        out.push(dots);
                    }
                }
            }
        }
    }

    // Hardware GPU instancing batches (`Material.enableInstancing` -> `INSTANCING_ON` +
    // `UNBOUND_GPU_INSTANCING_BATCH`): precompile instanced variants for materials that opt in
    // across their base sets and active lighting extras (skipping only engine-internal `Hidden/`
    // utility shaders, not custom/asset-pack `Hidden/` variant shaders referenced by `.mat`s).
    let is_engine_hidden = shader_name.starts_with("Hidden/Internal")
        || shader_name.starts_with("Hidden/Universal")
        || shader_name.starts_with("Hidden/Core")
        || shader_name.starts_with("Hidden/PostProcessing")
        || shader_name.starts_with("Hidden/Blit")
        || shader_name.starts_with("Hidden/Cube");
    if material_instancing
        && !is_ui
        && !is_engine_hidden
        && matches!(
            mode_lower.as_str(),
            "forwardbase"
                | "forwardadd"
                | "shadowcaster"
                | "depthonly"
                | "depthnormals"
                | "depthnormalsonly"
                | "universalforward"
                | "universalforwardonly"
                | "universalgbuffer"
                | ""
        )
    {
        let mut inst_extras: Vec<Vec<&str>> = vec![Vec::new()];
        if mode_lower == "forwardbase" || mode_lower.is_empty() {
            inst_extras.push(vec!["SHADOWS_SCREEN"]);
            inst_extras.push(vec!["DIRECTIONAL"]);
            inst_extras.push(vec!["DIRECTIONAL", "SHADOWS_SCREEN"]);
        } else if mode_lower == "shadowcaster" {
            inst_extras.push(vec!["SHADOWS_DEPTH"]);
            if has_urp {
                inst_extras.push(vec!["_CASTING_PUNCTUAL_LIGHT_SHADOW"]);
            }
        } else if !active_profile_extras.is_empty() {
            inst_extras.extend(active_profile_extras.iter().cloned());
        } else if has_urp {
            inst_extras.push(vec!["_MAIN_LIGHT_SHADOWS_CASCADE", "_SHADOWS_SOFT"]);
            inst_extras.push(vec![
                "_MAIN_LIGHT_SHADOWS_CASCADE",
                "_SHADOWS_SOFT",
                "_FORWARD_PLUS",
            ]);
        }
        for base in &base_sets {
            for extra in &inst_extras {
                let mut inst = base.clone();
                inst.extend(extra.iter().map(|s| (*s).to_string()));
                inst.push("INSTANCING_ON".to_string());
                inst.push(unbound_shaders::GPU_INSTANCING_BATCH.to_string());
                inst.sort();
                inst.dedup();
                if seen.insert(inst.clone()) {
                    out.push(inst);
                }
            }
        }
    }

    let is_terrain = shader_name.contains("Terrain") || shader_name.contains("terrain");
    if is_terrain {
        // TerrainRenderer dynamically toggles `_NORMALMAP`, `_MASKMAP`, and `_ALPHATEST_ON` (holes)
        // on cloned terrain materials and generates `AddPass`/`BasePass` materials that have no
        // direct `.mat` reference in the project, while instanced terrain (`Terrain.drawInstanced`)
        // requests `INSTANCING_ON` paired with `UNBOUND_GPU_INSTANCING_BATCH` (multi-patch runs)
        // or `UNBOUND_MESH_INSTANCE_REPLAY` (single-patch draws). Keep this table surgical rather
        // than crossing synthetic terrain bases with the full non-terrain lightmap/fog matrix so
        // precompiled shader bundles stay compact.
        let mut terrain_bases: Vec<Vec<String>> = base_sets.clone();
        for terrain_base in [
            &["_NORMALMAP"][..],
            &["_ALPHATEST_ON"],
            &["_TERRAIN_INSTANCED_PERPIXEL_NORMAL"],
            &["_ALPHATEST_ON", "_TERRAIN_INSTANCED_PERPIXEL_NORMAL"],
            &["_NORMALMAP", "_TERRAIN_INSTANCED_PERPIXEL_NORMAL"],
            &["_NORMALMAP", "_MASKMAP"],
            &[
                "_NORMALMAP",
                "_MASKMAP",
                "_TERRAIN_INSTANCED_PERPIXEL_NORMAL",
            ],
            &[
                "_ALPHATEST_ON",
                "_NORMALMAP",
                "_TERRAIN_INSTANCED_PERPIXEL_NORMAL",
            ],
            &[
                "_ALPHATEST_ON",
                "_NORMALMAP",
                "_MASKMAP",
                "_TERRAIN_INSTANCED_PERPIXEL_NORMAL",
            ],
        ] {
            let mut norm: Vec<String> = terrain_base.iter().map(|s| (*s).to_string()).collect();
            norm.sort();
            norm.dedup();
            if !terrain_bases.contains(&norm) {
                terrain_bases.push(norm);
            }
        }

        let terrain_lighting: &[&[&str]] = if mode_lower == "universalgbuffer" {
            &[
                &[],
                &["_REFLECTION_PROBE_BLENDING"],
                &["_RENDER_PASS_ENABLED", "_REFLECTION_PROBE_BLENDING"],
                &[
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_SHADOWS_SOFT",
                    "_REFLECTION_PROBE_BLENDING",
                    "_RENDER_PASS_ENABLED",
                ],
            ]
        } else if mode_lower.is_empty()
            || mode_lower == "universalforward"
            || mode_lower == "universalforwardonly"
            || mode_lower == "forwardbase"
            || mode_lower == "forwardadd"
            || mode_lower == "deferred"
        {
            &[
                &[],
                &["_MAIN_LIGHT_SHADOWS"],
                &["_MAIN_LIGHT_SHADOWS_CASCADE"],
                &["_FORWARD_PLUS", "_REFLECTION_PROBE_BLENDING"],
                &[
                    "_MAIN_LIGHT_SHADOWS",
                    "_SHADOWS_SOFT",
                    "_FORWARD_PLUS",
                    "_REFLECTION_PROBE_BLENDING",
                ],
                &[
                    "_MAIN_LIGHT_SHADOWS",
                    "_SHADOWS_SOFT",
                    "_FORWARD_PLUS",
                    "_REFLECTION_PROBE_BLENDING",
                    "_SCREEN_SPACE_OCCLUSION",
                ],
                &[
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_SHADOWS_SOFT",
                    "_FORWARD_PLUS",
                    "_REFLECTION_PROBE_BLENDING",
                ],
                &[
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_SHADOWS_SOFT",
                    "_FORWARD_PLUS",
                    "_REFLECTION_PROBE_BLENDING",
                    "_SCREEN_SPACE_OCCLUSION",
                ],
                &[
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_ADDITIONAL_LIGHTS",
                    "_SHADOWS_SOFT",
                    "_FORWARD_PLUS",
                ],
                &[
                    "FOG_LINEAR",
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_SHADOWS_SOFT",
                    "_FORWARD_PLUS",
                ],
                &[
                    "LIGHTMAP_ON",
                    "DIRLIGHTMAP_COMBINED",
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_SHADOWS_SOFT",
                    "_FORWARD_PLUS",
                ],
            ]
        } else {
            // DepthOnly, DepthNormals, ShadowCaster, Meta, etc.
            &[&[]]
        };

        let mut push_terrain = |mut set: Vec<String>| {
            set.sort();
            set.dedup();
            if seen.insert(set.clone()) {
                out.push(set);
            }
        };

        for base in &terrain_bases {
            for light in terrain_lighting {
                let mut combined = base.clone();
                combined.extend(light.iter().map(|s| (*s).to_string()));
                push_terrain(combined.clone());
                for mode_kw in [
                    unbound_shaders::GPU_INSTANCING_BATCH,
                    unbound_shaders::MESH_INSTANCE_REPLAY,
                ] {
                    let mut inst = combined.clone();
                    inst.push("INSTANCING_ON".to_string());
                    inst.push(mode_kw.to_string());
                    push_terrain(inst);
                }
            }
            for extra in &active_profile_extras {
                if extra.contains(&"USE_LEGACY_LIGHTMAPS")
                    || extra.contains(&"_TERRAIN_INSTANCED_PERPIXEL_NORMAL")
                {
                    continue;
                }
                let mut combined = base.clone();
                combined.extend(extra.iter().map(|s| (*s).to_string()));
                push_terrain(combined.clone());
                for mode_kw in [
                    unbound_shaders::GPU_INSTANCING_BATCH,
                    unbound_shaders::MESH_INSTANCE_REPLAY,
                ] {
                    let mut inst = combined.clone();
                    inst.push("INSTANCING_ON".to_string());
                    inst.push(mode_kw.to_string());
                    push_terrain(inst);
                }
            }
        }
    }

    out
}

fn is_project_or_generated_shader(
    path: &Path,
    project_assets_root: &Path,
    generated_shaders_root: &Path,
) -> bool {
    (!project_assets_root.as_os_str().is_empty() && path.starts_with(project_assets_root))
        || (!generated_shaders_root.as_os_str().is_empty()
            && path.starts_with(generated_shaders_root))
}

fn resolve_job_selected_variants(
    compiler: &mut ShaderCompiler,
    job: &PassCompileJob,
    is_project_shader: bool,
) -> Vec<Vec<String>> {
    let pragmas = match compiler.pragmas(&job.program, job.linear) {
        Ok(p) => p,
        Err(err) => {
            if is_project_shader {
                tracing::warn!(
                    "precompile: failed reading pragmas for project shader `{}` ({}): {err:#}",
                    job.shader_name,
                    job.program.file.display()
                );
            } else {
                tracing::debug!(
                    "precompile: failed reading pragmas for `{}` ({}): {err:#}",
                    job.shader_name,
                    job.program.file.display()
                );
            }
            return Vec::new();
        }
    };
    if pragmas.unsupported.is_some() || pragmas.vertex.is_none() || pragmas.fragment.is_none() {
        if let Some(reason) = &pragmas.unsupported {
            if is_project_shader {
                tracing::warn!(
                    "precompile: skipping unsupported project shader `{}` ({}): {reason}",
                    job.shader_name,
                    job.program.file.display()
                );
            } else {
                tracing::debug!(
                    "precompile: skipping unsupported shader `{}` ({}): {reason}",
                    job.shader_name,
                    job.program.file.display()
                );
            }
        }
        return Vec::new();
    }

    // Deduplicate candidate keyword sets through `pragmas.select` BEFORE calling glslang/naga,
    // preserving Unbound's internal instancing-mode keywords whenever the pass offers
    // `INSTANCING_ON` (matching `ShaderCompiler::compile`).
    let mut unique_selected: Vec<Vec<String>> = Vec::new();
    let mut seen: HashSet<Vec<String>> = HashSet::new();
    let select_and_push = |cand: &[String],
                           unique_selected: &mut Vec<Vec<String>>,
                           seen: &mut HashSet<Vec<String>>| {
        let mut selected = pragmas.select(cand);
        let has_instancing = selected.iter().any(|k| k == "INSTANCING_ON");
        if has_instancing {
            if cand
                .iter()
                .any(|k| k == unbound_shaders::MESH_INSTANCE_REPLAY)
            {
                selected.push(unbound_shaders::MESH_INSTANCE_REPLAY.to_string());
            }
            if cand
                .iter()
                .any(|k| k == unbound_shaders::GPU_INSTANCING_BATCH)
            {
                selected.push(unbound_shaders::GPU_INSTANCING_BATCH.to_string());
            }
        }
        selected.sort();
        selected.dedup();
        if seen.insert(selected.clone()) {
            unique_selected.push(selected);
        }
    };
    for cand in &job.candidate_keyword_sets {
        select_and_push(cand, &mut unique_selected, &mut seen);
    }

    // For project shaders declaring custom `#pragma multi_compile*` or `#pragma dynamic_branch*`
    // keywords (beyond engine-managed lighting/fog/shadow/instancing/RP keywords), ensure their
    // runtime-toggleable variants are included within a strict per-pass expansion budget even if
    // no `.mat` file enables them statically.
    if is_project_shader && !pragmas.custom_multi_compile_sets.is_empty() {
        // Keep the full source set (`orig_set`) alongside the filtered custom choices so
        // non-default keywords in multi-keyword sets (e.g., `#pragma multi_compile A B` where
        // every base in `existing_snapshot` already contains `A`) replace the earlier keyword
        // cleanly instead of being shadowed by `Pragmas::select`.
        let custom_sets: Vec<(&[String], Vec<String>, bool)> = pragmas
            .custom_multi_compile_sets
            .iter()
            .filter_map(|(set, allow_none)| {
                let filtered: Vec<String> = set
                    .iter()
                    .filter(|k| {
                        !pragmas.skipped_keywords.contains(k) && !is_engine_managed_keyword(k)
                    })
                    .cloned()
                    .collect();
                if filtered.is_empty() {
                    None
                } else {
                    Some((set.as_slice(), filtered, *allow_none))
                }
            })
            .collect();
        if !custom_sets.is_empty() {
            const MAX_CUSTOM_PRODUCT: usize = 16;
            const MAX_ADDED_VARIANTS: usize = 64;
            let mut combos: Vec<Vec<String>> = vec![Vec::new()];
            let mut product_ok = true;
            for (_, filtered, allow_none) in &custom_sets {
                let mut choices: Vec<Option<&String>> = Vec::new();
                if *allow_none {
                    choices.push(None);
                }
                for kw in filtered {
                    choices.push(Some(kw));
                }
                if choices.is_empty() {
                    continue;
                }
                if combos.len().saturating_mul(choices.len()) > MAX_CUSTOM_PRODUCT {
                    product_ok = false;
                    break;
                }
                let mut next = Vec::with_capacity(combos.len() * choices.len());
                for base in &combos {
                    for choice in &choices {
                        let mut v = base.clone();
                        if let Some(kw) = choice {
                            v.push((*kw).clone());
                        }
                        next.push(v);
                    }
                }
                combos = next;
            }
            let existing_snapshot = unique_selected.clone();
            let before = unique_selected.len();
            if product_ok {
                let all_custom_orig: HashSet<&str> = custom_sets
                    .iter()
                    .flat_map(|(orig, _, _)| orig.iter().map(String::as_str))
                    .collect();
                // Iterate `base` outer / `combo` inner so primary bases (base `[]`,
                // `[DIRECTIONAL, SHADOWS_SCREEN]`, primary material sets) receive all custom
                // keyword combinations before budget is spent on secondary fog/lightmap bases.
                'outer: for base in &existing_snapshot {
                    let stripped_base: Vec<String> = base
                        .iter()
                        .filter(|k| !all_custom_orig.contains(k.as_str()))
                        .cloned()
                        .collect();
                    for extra in &combos {
                        if unique_selected.len().saturating_sub(before) >= MAX_ADDED_VARIANTS {
                            break 'outer;
                        }
                        let mut combined = stripped_base.clone();
                        combined.extend(extra.iter().cloned());
                        select_and_push(&combined, &mut unique_selected, &mut seen);
                    }
                }
            } else {
                // Single-keyword fallback when Cartesian product exceeds `MAX_CUSTOM_PRODUCT`:
                // pair each keyword with its own `orig_set` so replacing a non-first keyword in a
                // multi-keyword set strips only its own group from `base`.
                let singles: Vec<(&[String], &String)> = custom_sets
                    .iter()
                    .flat_map(|(orig, filtered, _)| filtered.iter().map(move |k| (*orig, k)))
                    .collect();
                'outer: for base in &existing_snapshot {
                    for &(orig_set, kw) in &singles {
                        if unique_selected.len().saturating_sub(before) >= MAX_ADDED_VARIANTS {
                            break 'outer;
                        }
                        let mut combined: Vec<String> = base
                            .iter()
                            .filter(|k| !orig_set.contains(k))
                            .cloned()
                            .collect();
                        combined.push(kw.clone());
                        select_and_push(&combined, &mut unique_selected, &mut seen);
                    }
                }
            }
        }
    }

    unique_selected
}

/// Returns `true` for engine-, render-pipeline-, or platform-managed keywords that are already
/// driven by `dynamic_extras` / `active_profile_extras` rather than user/material shader toggles.
fn is_engine_managed_keyword(kw: &str) -> bool {
    matches!(
        kw,
        "DIRECTIONAL"
            | "DIRECTIONAL_COOKIE"
            | "POINT"
            | "POINT_COOKIE"
            | "SPOT"
            | "LIGHTPROBE_SH"
            | "LIGHTMAP_ON"
            | "DIRLIGHTMAP_COMBINED"
            | "DYNAMICLIGHTMAP_ON"
            | "LIGHTMAP_SHADOW_MIXING"
            | "SHADOWS_SHADOWMASK"
            | "SHADOWS_SCREEN"
            | "SHADOWS_DEPTH"
            | "SHADOWS_CUBE"
            | "SHADOWS_SOFT"
            | "SHADOWS_SPLIT_SPHERES"
            | "SHADOWS_SINGLE_CASCADE"
            | "VERTEXLIGHT_ON"
            | "FOG_LINEAR"
            | "FOG_EXP"
            | "FOG_EXP2"
            | "INSTANCING_ON"
            | "PROCEDURAL_INSTANCING_ON"
            | "DOTS_INSTANCING_ON"
            | "SOFTPARTICLES_ON"
            | "UNITY_HDR_ON"
            | "EDITOR_VISUALIZATION"
            | "STEREO_INSTANCING_ON"
            | "UNITY_SINGLE_PASS_STEREO"
            | "STEREO_MULTIVIEW_ON"
            | "STEREO_CUBEMAP_RENDER_ON"
            | "UNITY_UI_CLIP_RECT"
            | "UNITY_UI_ALPHACLIP"
            | "PIXELSNAP_ON"
            | "ETC1_EXTERNAL_ALPHA"
            | "PROBE_VOLUMES_L1"
            | "PROBE_VOLUMES_L2"
            | "USE_LEGACY_LIGHTMAPS"
            | "DEBUG_DISPLAY"
            | "_MAIN_LIGHT_SHADOWS"
            | "_MAIN_LIGHT_SHADOWS_CASCADE"
            | "_MAIN_LIGHT_SHADOWS_SCREEN"
            | "_ADDITIONAL_LIGHTS"
            | "_ADDITIONAL_LIGHTS_VERTEX"
            | "_ADDITIONAL_LIGHT_SHADOWS"
            | "_SHADOWS_SOFT"
            | "_SHADOWS_SOFT_LOW"
            | "_SHADOWS_SOFT_MEDIUM"
            | "_SHADOWS_SOFT_HIGH"
            | "_FORWARD_PLUS"
            | "_CLUSTER_LIGHT_LOOP"
            | "_SCREEN_SPACE_OCCLUSION"
            | "_REFLECTION_PROBE_BLENDING"
            | "_REFLECTION_PROBE_BOX_PROJECTION"
            | "_RENDER_PASS_ENABLED"
            | "_CASTING_PUNCTUAL_LIGHT_SHADOW"
            | "_WRITE_RENDERING_LAYERS"
            | "_LIGHT_LAYERS"
            | "_LIGHT_COOKIES"
            | "_DBUFFER_MRT1"
            | "_DBUFFER_MRT2"
            | "_DBUFFER_MRT3"
            | "EVALUATE_SH_MIXED"
            | "EVALUATE_SH_VERTEX"
    )
}

fn compile_single_job_variant(
    compiler: &mut ShaderCompiler,
    job: &PassCompileJob,
    selected: Vec<String>,
    is_project_shader: bool,
) -> std::result::Result<Vec<PrecompiledVariant>, (Vec<String>, String)> {
    match compiler.compile(&job.program, &selected, job.linear) {
        Ok(compiled) => {
            let mut out = Vec::with_capacity(2);
            let declared_uavs: Vec<(u32, String)> = compiled
                .storage_textures
                .iter()
                .map(|st| (st.register, st.format.clone()))
                .collect();
            out.push(PrecompiledVariant {
                shader_name: job.shader_name.clone(),
                program_key: job.program_key.clone(),
                keywords: selected.clone(),
                linear: job.linear,
                uav_formats: declared_uavs.clone(),
                compiled: (*compiled).clone(),
            });
            // If the pass declares storage textures (UAVs) defaulting to `Rgba8Unorm`, also
            // precompile an HDR `Rgba16Float` UAV specialization (`PrecompiledShaderIndex` aliases
            // the default variant under `uav_formats: []` in memory without duplicating serialized
            // bytes).
            if !declared_uavs.is_empty() && declared_uavs.iter().any(|(_, f)| f == "Rgba8Unorm") {
                let hdr_uavs: Vec<(u32, String)> = declared_uavs
                    .iter()
                    .map(|(reg, f)| {
                        (
                            *reg,
                            if f == "Rgba8Unorm" {
                                "Rgba16Float".to_string()
                            } else {
                                f.clone()
                            },
                        )
                    })
                    .collect();
                if let Ok(hdr_compiled) = compiler.compile_with_uav_formats(
                    &job.program,
                    &selected,
                    job.linear,
                    &hdr_uavs,
                ) {
                    out.push(PrecompiledVariant {
                        shader_name: job.shader_name.clone(),
                        program_key: job.program_key.clone(),
                        keywords: selected,
                        linear: job.linear,
                        uav_formats: hdr_uavs,
                        compiled: (*hdr_compiled).clone(),
                    });
                }
            }
            Ok(out)
        }
        Err(err) => {
            if is_project_shader && selected.is_empty() {
                tracing::warn!(
                    "precompile: failed compiling project shader `{}` ({}) base variant (linear={}): {err:#}",
                    job.shader_name,
                    job.program.file.display(),
                    job.linear
                );
            } else {
                tracing::debug!(
                    "precompile skip `{}` (keywords={:?}, linear={}): {err:#}",
                    job.shader_name,
                    selected,
                    job.linear
                );
            }
            Err((selected, format!("{err:#}")))
        }
    }
}

fn compile_jobs_parallel(
    compile_jobs: &[PassCompileJob],
    settings: &Settings,
    shared_cache: &SharedShaderCache,
    project_assets_root: &Path,
    generated_shaders_root: &Path,
) -> Vec<PrecompiledVariant> {
    if compile_jobs.is_empty() {
        return Vec::new();
    }
    let is_project_flags: Vec<bool> = compile_jobs
        .iter()
        .map(|job| {
            is_project_or_generated_shader(
                &job.program.file,
                project_assets_root,
                generated_shaders_root,
            )
        })
        .collect();

    // Phase 1: discover pragmas and deduplicate candidate keyword sets per pass in parallel.
    let job_selected: Vec<Vec<Vec<String>>> = compile_jobs
        .par_iter()
        .enumerate()
        .map_init(
            || ShaderCompiler::with_shared_cache(settings.clone(), shared_cache.clone()).ok(),
            |compiler_opt, (job_idx, job)| {
                let Some(compiler) = compiler_opt.as_mut() else {
                    return Vec::new();
                };
                resolve_job_selected_variants(compiler, job, is_project_flags[job_idx])
            },
        )
        .collect();

    // Phase 2: flatten all `(job_idx, selected)` variants across passes so large multi-variant
    // shaders (e.g. Standard, URP/Lit) saturate all CPU cores instead of straggling on one core,
    // while keeping deterministic `(job_idx, selected_idx)` ordering via Rayon indexed `collect`.
    let total_variants: usize = job_selected.iter().map(Vec::len).sum();
    let mut flat_tasks: Vec<(usize, Vec<String>)> = Vec::with_capacity(total_variants);
    for (job_idx, selected_sets) in job_selected.iter().enumerate() {
        for selected in selected_sets {
            flat_tasks.push((job_idx, selected.clone()));
        }
    }

    let results: Vec<Option<std::result::Result<Vec<PrecompiledVariant>, (Vec<String>, String)>>> =
        flat_tasks
            .par_iter()
            .map_init(
                || ShaderCompiler::with_shared_cache(settings.clone(), shared_cache.clone()).ok(),
                |compiler_opt, (job_idx, selected)| {
                    let compiler = compiler_opt.as_mut()?;
                    Some(compile_single_job_variant(
                        compiler,
                        &compile_jobs[*job_idx],
                        selected.clone(),
                        is_project_flags[*job_idx],
                    ))
                },
            )
            .collect();

    let mut out = Vec::with_capacity(total_variants);
    let mut succeeded_counts = vec![0usize; compile_jobs.len()];
    let mut first_errors: Vec<Option<(Vec<String>, String)>> = vec![None; compile_jobs.len()];
    for ((job_idx, _), res) in flat_tasks.iter().zip(results) {
        match res {
            Some(Ok(variants)) => {
                succeeded_counts[*job_idx] += variants.len();
                out.extend(variants);
            }
            Some(Err(err_info)) => {
                if is_project_flags[*job_idx] && first_errors[*job_idx].is_none() {
                    first_errors[*job_idx] = Some(err_info);
                }
            }
            None => {}
        }
    }
    for (job_idx, job) in compile_jobs.iter().enumerate() {
        let attempted = job_selected[job_idx].len();
        if is_project_flags[job_idx]
            && succeeded_counts[job_idx] == 0
            && attempted > 0
            && let Some((sample_keywords, sample_err)) = first_errors[job_idx].take()
        {
            tracing::warn!(
                "precompile: project shader `{}` ({}) produced 0 compiled variants ({attempted} attempted, linear={}, sample keywords={sample_keywords:?}): {sample_err}",
                job.shader_name,
                job.program.file.display(),
                job.linear
            );
        }
    }
    out
}

#[cfg(test)]
fn compile_job_variants(
    compiler: &mut ShaderCompiler,
    job: &PassCompileJob,
    project_assets_root: &Path,
    generated_shaders_root: &Path,
) -> Vec<PrecompiledVariant> {
    let is_project_shader = is_project_or_generated_shader(
        &job.program.file,
        project_assets_root,
        generated_shaders_root,
    );
    let unique_selected = resolve_job_selected_variants(compiler, job, is_project_shader);
    let attempted_variants = unique_selected.len();
    let mut first_error: Option<(Vec<String>, String)> = None;
    let mut out = Vec::new();
    for selected in unique_selected {
        match compile_single_job_variant(compiler, job, selected, is_project_shader) {
            Ok(variants) => out.extend(variants),
            Err(err_info) => {
                if is_project_shader && first_error.is_none() {
                    first_error = Some(err_info);
                }
            }
        }
    }
    if is_project_shader
        && out.is_empty()
        && attempted_variants > 0
        && let Some((sample_keywords, sample_err)) = first_error
    {
        tracing::warn!(
            "precompile: project shader `{}` ({}) produced 0 compiled variants ({attempted_variants} attempted, linear={}, sample keywords={sample_keywords:?}): {sample_err}",
            job.shader_name,
            job.program.file.display(),
            job.linear
        );
    }
    out
}

/// Builds bounded candidate keyword sets for a compute shader from its `#pragma multi_compile` /
/// `#pragma shader_feature` sets (full product when <= 32 combinations, otherwise base + each
/// individual branch keyword).
fn compute_candidate_keyword_sets(
    pragmas: &unbound_shaders::compute::ComputePragmas,
) -> Vec<Vec<String>> {
    const MAX_PRODUCT_VARIANTS: usize = 32;
    let mut combos: Vec<Vec<String>> = vec![Vec::new()];
    let mut product_ok = true;
    for (set, allow_none) in &pragmas.keyword_sets {
        let mut choices: Vec<Option<&String>> = Vec::new();
        if *allow_none {
            choices.push(None);
        }
        for kw in set {
            choices.push(Some(kw));
        }
        if choices.is_empty() {
            continue;
        }
        if combos.len().saturating_mul(choices.len()) > MAX_PRODUCT_VARIANTS {
            product_ok = false;
            break;
        }
        let mut next = Vec::with_capacity(combos.len() * choices.len());
        for base in &combos {
            for choice in &choices {
                let mut v = base.clone();
                if let Some(kw) = choice {
                    v.push((*kw).clone());
                }
                next.push(v);
            }
        }
        combos = next;
    }

    let mut raw_candidates = if product_ok {
        combos
    } else {
        let mut cands = vec![Vec::new()];
        for (set, _) in &pragmas.keyword_sets {
            for kw in set {
                cands.push(vec![kw.clone()]);
            }
        }
        cands
    };

    let mut unique = Vec::new();
    let mut seen: HashSet<Vec<String>> = HashSet::new();
    for cand in raw_candidates.drain(..) {
        let selected = pragmas.select(&cand);
        if seen.insert(selected.clone()) {
            unique.push(selected);
        }
    }
    if unique.is_empty() {
        unique.push(Vec::new());
    }
    unique
}

fn prepare_compute_file(
    compiler: &mut ShaderCompiler,
    rel_key: &str,
    path: &Path,
    bytes: &[u8],
) -> Option<(ComputeProgram, Vec<String>, Vec<Vec<String>>)> {
    let source = String::from_utf8_lossy(bytes).into_owned();
    let program = ComputeProgram {
        file: path.to_path_buf(),
        source,
    };
    let pragmas = match compiler.compute_pragmas(&program) {
        Ok(p) => p,
        Err(err) => {
            tracing::warn!("precompile compute `{rel_key}`: pragma scan failed: {err:#}");
            return None;
        }
    };
    if pragmas.kernels.is_empty() {
        return None;
    }
    let keyword_sets = compute_candidate_keyword_sets(&pragmas);
    let kernel_names: Vec<String> = pragmas.kernels.into_iter().map(|k| k.name).collect();
    Some((program, kernel_names, keyword_sets))
}

fn compile_single_compute_kernel(
    compiler: &mut ShaderCompiler,
    rel_key: &str,
    program: &ComputeProgram,
    kernel_name: &str,
    keywords: &[String],
) -> Option<PrecompiledComputeKernel> {
    match compiler.compile_kernel(program, kernel_name, keywords, &[]) {
        Ok(compiled) => Some(PrecompiledComputeKernel {
            file: rel_key.to_string(),
            kernel: kernel_name.to_string(),
            keywords: compiled.keywords.clone(),
            compiled: (*compiled).clone(),
        }),
        Err(err) => {
            tracing::warn!(
                "precompile compute `{rel_key}`::{kernel_name} (keywords={keywords:?}) failed: {err:#}"
            );
            None
        }
    }
}

fn compile_compute_files_parallel(
    compute_files: &[(String, PathBuf, Vec<u8>)],
    settings: &Settings,
    shared_cache: &SharedShaderCache,
) -> Vec<PrecompiledComputeKernel> {
    if compute_files.is_empty() {
        return Vec::new();
    }
    // Phase 1: parse `.compute` pragmas and expand candidate keyword sets in parallel.
    let prepared: Vec<Option<(ComputeProgram, Vec<String>, Vec<Vec<String>>)>> = compute_files
        .par_iter()
        .map_init(
            || ShaderCompiler::with_shared_cache(settings.clone(), shared_cache.clone()).ok(),
            |compiler_opt, (rel_key, path, bytes)| {
                let compiler = compiler_opt.as_mut()?;
                prepare_compute_file(compiler, rel_key, path, bytes)
            },
        )
        .collect();

    // Phase 2: flatten `(file_idx, kernel_idx, kw_idx)` so multi-kernel compute files saturate
    // all CPU cores while keeping exact deterministic order.
    let mut flat_tasks: Vec<(usize, usize, usize)> = Vec::new();
    for (file_idx, entry) in prepared.iter().enumerate() {
        if let Some((_, kernels, kw_sets)) = entry {
            for k_idx in 0..kernels.len() {
                for kw_idx in 0..kw_sets.len() {
                    flat_tasks.push((file_idx, k_idx, kw_idx));
                }
            }
        }
    }

    flat_tasks
        .par_iter()
        .map_init(
            || ShaderCompiler::with_shared_cache(settings.clone(), shared_cache.clone()).ok(),
            |compiler_opt, &(file_idx, k_idx, kw_idx)| {
                let compiler = compiler_opt.as_mut()?;
                let (rel_key, _, _) = &compute_files[file_idx];
                let (program, kernels, kw_sets) = prepared[file_idx].as_ref()?;
                compile_single_compute_kernel(
                    compiler,
                    rel_key,
                    program,
                    &kernels[k_idx],
                    &kw_sets[kw_idx],
                )
            },
        )
        .filter_map(|v| v)
        .collect()
}

#[cfg(test)]
fn compile_compute_file_kernels(
    compiler: &mut ShaderCompiler,
    rel_key: &str,
    path: &Path,
    bytes: &[u8],
) -> Vec<PrecompiledComputeKernel> {
    let Some((program, kernels, kw_sets)) = prepare_compute_file(compiler, rel_key, path, bytes)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for kernel_name in &kernels {
        for keywords in &kw_sets {
            if let Some(k) =
                compile_single_compute_kernel(compiler, rel_key, &program, kernel_name, keywords)
            {
                out.push(k);
            }
        }
    }
    out
}

fn expand_shader_closure(
    index: &mut ShaderIndex,
    seed: &BTreeSet<String>,
    active_pipeline: &str,
    device: GraphicsDevice,
    rules: Option<SelectionRules>,
) -> BTreeSet<String> {
    let mut closed = BTreeSet::new();
    let mut queue: Vec<String> = seed.iter().cloned().collect();
    let renderer_name = device.pragma_renderer();

    while let Some(name) = queue.pop() {
        if !closed.insert(name.clone()) {
            continue;
        }
        let Some(path) = index.path_of(&name).cloned() else {
            continue;
        };
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        let Some(mut lab) = ShaderLab::parse_file_for_rules(&text, &path, renderer_name, rules)
        else {
            continue;
        };
        if let Some(fb) = &lab.fallback
            && !fb.eq_ignore_ascii_case("off")
            && index.path_of(fb).is_some()
            && !closed.contains(fb)
        {
            queue.push(fb.clone());
        }
        for (_, dep) in &lab.dependencies {
            if index.path_of(dep).is_some() && !closed.contains(dep) {
                queue.push(dep.clone());
            }
        }
        for pipe in [active_pipeline, ""] {
            lab.select(pipe);
            for pass in &lab.passes {
                if let Some(use_pass) = &pass.use_pass
                    && let Some((target_shader, _)) = use_pass.rsplit_once('/')
                    && index.path_of(target_shader).is_some()
                    && !closed.contains(target_shader)
                {
                    queue.push(target_shader.to_string());
                }
            }
        }
    }
    closed
}

fn is_shader_include_file(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        e.eq_ignore_ascii_case("hlsl")
            || e.eq_ignore_ascii_case("cginc")
            || e.eq_ignore_ascii_case("glslinc")
            || e.eq_ignore_ascii_case("hlslinc")
    })
}

/// Top-level Unity project directories that either are already walked via `roots` (`Assets`,
/// `Packages`) or hold build/editor/VCS artifacts rather than project-root-relative shader
/// includes (such as `Modules/...`).
fn skip_project_root_include_dir(name: &std::ffi::OsStr) -> bool {
    name.to_str().is_some_and(|s| {
        s.starts_with('.')
            || matches!(
                s,
                "Assets"
                    | "Packages"
                    | "Library"
                    | "Temp"
                    | "Obj"
                    | "Logs"
                    | "Build"
                    | "Builds"
                    | "UserSettings"
                    | "ProjectSettings"
                    | "MemoryCaptures"
                    | "Recordings"
                    | "node_modules"
            )
    })
}

fn hash_collected_shader_includes(hasher: &mut blake3::Hasher, files: &BTreeMap<String, PathBuf>) {
    hasher.update(b"includes\0");
    for (rel, path) in files {
        if let Ok(bytes) = fs::read(path) {
            hasher.update(rel.as_bytes());
            hasher.update(b"\0");
            hasher.update(blake3::hash(&bytes).as_bytes());
        }
    }
}

pub(crate) fn declared_shadergraph_name_from_text(
    path: &Path,
    text: Option<&str>,
) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    let mut prefix = String::from("Shader Graphs");
    if let Some(raw) = text {
        // Unity `.shadergraph` files begin with the serialized `GraphData` JSON object, which
        // optionally declares `"m_Path": "Custom/Folder"`. Strip any UTF-8 BOM before parsing.
        let clean = raw.strip_prefix('\u{feff}').unwrap_or(raw);
        let mut de = serde_json::Deserializer::from_str(clean).into_iter::<serde_json::Value>();
        if let Some(Ok(first)) = de.next()
            && let Some(p) = first.get("m_Path").and_then(|v| v.as_str())
        {
            let trimmed = p.trim().trim_matches('/');
            if !trimmed.is_empty() {
                prefix = trimmed.to_string();
            }
        }
    }
    Some(format!("{prefix}/{stem}"))
}

fn declared_shadergraph_name(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok();
    declared_shadergraph_name_from_text(path, text.as_deref())
}

fn add_compat_shader_guid_aliases(project: &Project, map: &mut HashMap<String, String>) {
    for pkg in &project.packages {
        let Some(compat) = &pkg.compat else {
            continue;
        };
        for (guid_str, rel_path) in &compat.guid_map {
            let rel_norm = rel_path.replace('\\', "/");
            let rel_norm = rel_norm.trim_start_matches('/');
            let path = pkg.root.join(rel_norm);
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            let is_shader = ext.eq_ignore_ascii_case("shader");
            let is_shadergraph = ext.eq_ignore_ascii_case("shadergraph");
            if !is_shader && !is_shadergraph {
                continue;
            }
            let Some(parsed_guid) = unbound_yaml::Guid::parse(guid_str) else {
                continue;
            };
            let alias_key = parsed_guid.to_string();
            if is_shader {
                if let Ok(bytes) = fs::read(&path) {
                    let text = String::from_utf8_lossy(&bytes);
                    if let Some(name) = unbound_shaders::shader_tags::declared_shader_name(&text) {
                        map.entry(alias_key).or_insert_with(|| name.to_string());
                    }
                }
            } else {
                let text = fs::read_to_string(&path).ok();
                if let Some(name) = declared_shadergraph_name_from_text(&path, text.as_deref()) {
                    map.entry(alias_key).or_insert(name);
                }
            }
        }
    }
}

fn extract_meta_guid(meta_text: &str) -> Option<String> {
    for line in meta_text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("guid:") {
            let g = rest.trim();
            if !g.is_empty() {
                return Some(g.to_string());
            }
        }
    }
    None
}

/// Extracts shader names listed in `ProjectSettings/GraphicsSettings.asset` under
/// `m_AlwaysIncludedShaders:` using `unbound_yaml` and `resolve_material_shader_name`
/// (covering both GUID-referenced project/package shaders and built-in `fileID` shaders).
fn collect_always_included_shaders(
    project_root: &Path,
    guid_to_shader_name: &HashMap<String, String>,
    builtin_file_ids: &HashMap<(String, i64), String>,
) -> Vec<String> {
    let gs = project_root
        .join("ProjectSettings")
        .join("GraphicsSettings.asset");
    let Ok(text) = fs::read_to_string(gs) else {
        return Vec::new();
    };
    let Ok(docs) = unbound_yaml::parse_documents(&text) else {
        return Vec::new();
    };
    let mut out = BTreeSet::new();
    for doc in docs {
        let Some(entries) = doc
            .body
            .get("m_AlwaysIncludedShaders")
            .and_then(|v| v.as_seq())
        else {
            continue;
        };
        for entry in entries {
            if let Some(name) =
                resolve_material_shader_name(entry, guid_to_shader_name, builtin_file_ids)
            {
                out.insert(name);
            }
        }
    }
    out.into_iter().collect()
}

const BUILTIN_EXTRA_GUID: &str = "0000000000000000f000000000000000";
const BUILTIN_DEFAULT_GUID: &str = "0000000000000000e000000000000000";

/// Reads built-in `Shader` (`class_id == 48`) `(guid, fileID) -> shader_name` entries directly
/// from the selected Unity installation's `Resources/unity_builtin_extra` and
/// `Resources/unity default resources` serialized archives so every built-in shader referenced by
/// `.mat` or `GraphicsSettings.asset` is discovered accurately for that Unity release.
fn collect_builtin_shader_file_ids(unity_data: &Path) -> HashMap<(String, i64), String> {
    let mut map = HashMap::new();
    for (guid, rel) in [
        (BUILTIN_EXTRA_GUID, "Resources/unity_builtin_extra"),
        (BUILTIN_DEFAULT_GUID, "Resources/unity default resources"),
    ] {
        let path = unity_data.join(rel);
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let Ok(file) = unbound_bundle::serialized::SerializedFile::parse(&bytes) else {
            continue;
        };
        for object in file.objects.iter().filter(|o| o.class_id == 48) {
            let Ok(shader) = file.read(object.path_id) else {
                continue;
            };
            let name = shader
                .get("m_ParsedForm")
                .and_then(|p| p.get("m_Name"))
                .and_then(|v| v.as_str())
                .or_else(|| shader.get("m_Name").and_then(|v| v.as_str()))
                .unwrap_or("");
            if !name.is_empty() {
                map.insert((guid.to_string(), object.path_id), name.to_string());
            }
        }
    }
    map
}

struct ParsedMaterialRecord {
    shader_name: Option<String>,
    parent_guid: Option<String>,
    own_kws: Vec<String>,
    has_own_kws: bool,
    instancing: bool,
}

fn harvest_material_keywords_from_paths(
    material_files: &[PathBuf],
    guid_to_shader_name: &HashMap<String, String>,
    builtin_file_ids: &HashMap<(String, i64), String>,
) -> (BTreeMap<String, BTreeSet<Vec<String>>>, BTreeSet<String>) {
    let mut out: BTreeMap<String, BTreeSet<Vec<String>>> = BTreeMap::new();
    let mut instanced_shaders: BTreeSet<String> = BTreeSet::new();
    let mut records: Vec<ParsedMaterialRecord> = Vec::new();
    let mut by_guid: HashMap<String, usize> = HashMap::new();

    for path in material_files {
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        let Ok(docs) = unbound_yaml::parse_documents(&text) else {
            continue;
        };
        let meta_path = PathBuf::from(format!("{}.meta", path.display()));
        let mat_guid = fs::read_to_string(&meta_path)
            .ok()
            .and_then(|t| extract_meta_guid(&t))
            .map(|g| g.to_ascii_lowercase());

        for doc in docs {
            if doc.type_name != "Material" {
                continue;
            }
            let mat = &doc.body;
            let shader_name = mat.get("m_Shader").and_then(|shader_ref| {
                resolve_material_shader_name(shader_ref, guid_to_shader_name, builtin_file_ids)
            });
            let parent_guid = mat
                .get("m_Parent")
                .and_then(|p| p.get("guid"))
                .and_then(|v| v.as_str())
                .filter(|g| !g.is_empty())
                .map(|g| g.to_ascii_lowercase());

            let mut kws = Vec::new();
            // Match runtime `Material.ReadSerialized`, which loads `m_ValidKeywords`,
            // `m_InvalidKeywords`, and legacy `m_ShaderKeywords` (`pragmas.select` drops any
            // keyword not actually declared by the shader at zero compile cost).
            for list_name in ["m_ValidKeywords", "m_InvalidKeywords"] {
                if let Some(arr) = mat.get(list_name).and_then(|v| v.as_seq()) {
                    for item in arr {
                        if let Some(s) = item.as_str()
                            && !s.is_empty()
                        {
                            kws.push(s.to_string());
                        }
                    }
                }
            }
            if let Some(legacy) = mat.get("m_ShaderKeywords").and_then(|v| v.as_str()) {
                for s in legacy.split_whitespace() {
                    if !s.is_empty() {
                        kws.push(s.to_string());
                    }
                }
            }
            kws.sort();
            kws.dedup();
            let has_own_kws = !kws.is_empty();
            let instancing = mat
                .get("m_EnableInstancingVariants")
                .and_then(|v| v.as_i64())
                == Some(1);

            let idx = records.len();
            records.push(ParsedMaterialRecord {
                shader_name,
                parent_guid,
                own_kws: kws,
                has_own_kws,
                instancing,
            });
            if let Some(ref g) = mat_guid {
                by_guid.entry(g.clone()).or_insert(idx);
            }
        }
    }

    for i in 0..records.len() {
        let mut shader_name = records[i].shader_name.clone();
        let mut kws = records[i].own_kws.clone();
        let mut has_kws = records[i].has_own_kws;
        let mut instancing = records[i].instancing;
        let mut cur_parent = records[i].parent_guid.clone();
        let mut hops = 0usize;
        while let Some(pg) = cur_parent.take() {
            if hops >= 16 || (shader_name.is_some() && has_kws && instancing) {
                break;
            }
            hops += 1;
            let Some(&pidx) = by_guid.get(&pg) else {
                break;
            };
            if pidx == i {
                break;
            }
            let parent = &records[pidx];
            if shader_name.is_none() {
                shader_name = parent.shader_name.clone();
            }
            if !has_kws && parent.has_own_kws {
                kws = parent.own_kws.clone();
                has_kws = true;
            }
            if !instancing && parent.instancing {
                instancing = true;
            }
            cur_parent = parent.parent_guid.clone();
        }
        let Some(shader_name) = shader_name else {
            continue;
        };
        if instancing {
            instanced_shaders.insert(shader_name.clone());
        }
        out.entry(shader_name).or_default().insert(kws);
    }
    (out, instanced_shaders)
}

/// Harvests shader variant keyword sets declared in `.shadervariants` (`ShaderVariantCollection`)
/// YAML assets and merges them into `material_usage` so every authored collection variant is
/// precompiled into the bundle.
fn harvest_shader_variant_collection_keywords(
    variant_files: &[PathBuf],
    guid_to_shader_name: &HashMap<String, String>,
    builtin_file_ids: &HashMap<(String, i64), String>,
    material_usage: &mut BTreeMap<String, BTreeSet<Vec<String>>>,
) {
    for path in variant_files {
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        let Ok(docs) = unbound_yaml::parse_documents(&text) else {
            continue;
        };
        for doc in docs {
            if doc.type_name != "ShaderVariantCollection" {
                continue;
            }
            let Some(entries) = doc.body.get("m_Shaders").and_then(|v| v.as_seq()) else {
                continue;
            };
            for entry in entries {
                let Some(shader_ref) = entry.get("first") else {
                    continue;
                };
                let Some(shader_name) =
                    resolve_material_shader_name(shader_ref, guid_to_shader_name, builtin_file_ids)
                else {
                    continue;
                };
                let Some(variants) = entry
                    .get("second")
                    .and_then(|s| s.get("variants"))
                    .and_then(|v| v.as_seq())
                else {
                    continue;
                };
                let set = material_usage.entry(shader_name).or_default();
                for variant in variants {
                    let mut kws: Vec<String> = variant
                        .get("keywords")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .split_whitespace()
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                        .collect();
                    kws.sort();
                    kws.dedup();
                    set.insert(kws);
                }
            }
        }
    }
}

fn resolve_material_shader_name(
    shader_ref: &unbound_yaml::Value,
    guid_to_shader_name: &HashMap<String, String>,
    builtin_file_ids: &HashMap<(String, i64), String>,
) -> Option<String> {
    let guid = shader_ref
        .get("guid")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let file_id = shader_ref
        .get("fileID")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let is_builtin_guid =
        guid.is_empty() || guid == BUILTIN_EXTRA_GUID || guid == BUILTIN_DEFAULT_GUID;
    if !is_builtin_guid {
        if let Some(name) = guid_to_shader_name.get(&guid) {
            return Some(name.clone());
        }
    } else {
        let lookup_guid = if guid.is_empty() {
            BUILTIN_EXTRA_GUID
        } else {
            guid.as_str()
        };
        if let Some(name) = builtin_file_ids.get(&(lookup_guid.to_string(), file_id)) {
            return Some(name.clone());
        }
    }
    builtin_shader_name_for_file_id(file_id).map(String::from)
}

fn builtin_shader_name_for_file_id(file_id: i64) -> Option<&'static str> {
    match file_id {
        46 => Some("Standard"),
        45 => Some("Standard (Specular setup)"),
        103 => Some("Skybox/Cubemap"),
        104 => Some("Skybox/6 Sided"),
        105 => Some("Skybox/Panoramic"),
        106 => Some("Skybox/Procedural"),
        10750 => Some("Unlit/Texture"),
        10751 => Some("Unlit/Transparent"),
        10752 => Some("Unlit/Transparent Cutout"),
        10753 => Some("Sprites/Default"),
        10755 => Some("Sprites/Mask"),
        10770 => Some("UI/Default"),
        10771 => Some("UI/DefaultETC1"),
        10782 => Some("UI/Default Font"),
        _ => None,
    }
}

pub(crate) fn project_uses_linear_color_space(project: &Project) -> bool {
    let ps = project
        .root
        .join("ProjectSettings")
        .join("ProjectSettings.asset");
    let Ok(text) = fs::read_to_string(ps) else {
        // Match `unbound_runtime::config` default (Gamma = 0) when ProjectSettings.asset is absent.
        return false;
    };
    for line in text.lines() {
        if let Some(rest) = line.trim().strip_prefix("m_ActiveColorSpace:") {
            return rest.trim() == "1";
        }
    }
    false
}

pub fn detect_active_pipeline_for_project(project: &Project) -> String {
    let has_urp = project
        .packages
        .iter()
        .any(|p| p.matches_name("com.unity.render-pipelines.universal"));
    detect_active_pipeline(project, has_urp)
}

fn detect_active_pipeline(project: &Project, has_urp: bool) -> String {
    detect_active_pipeline_in_root(&project.root, has_urp)
}

fn detect_active_pipeline_in_root(project_root: &Path, has_urp: bool) -> String {
    if !has_urp {
        return String::new();
    }
    let settings_dir = project_root.join("ProjectSettings");
    let gs = settings_dir.join("GraphicsSettings.asset");
    if let Ok(text) = fs::read_to_string(gs) {
        for line in text.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("m_CustomRenderPipeline:")
                && rest.contains("guid:")
                && !rest.contains("fileID: 0")
            {
                return "UniversalPipeline".to_string();
            }
        }
    }
    // Projects configured via per-quality-level `customRenderPipeline` in `QualitySettings.asset`
    // leave `GraphicsSettings.m_CustomRenderPipeline` null while still rendering with URP.
    let qs = settings_dir.join("QualitySettings.asset");
    if let Ok(text) = fs::read_to_string(qs) {
        for line in text.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("customRenderPipeline:")
                && rest.contains("guid:")
                && !rest.contains("fileID: 0")
            {
                return "UniversalPipeline".to_string();
            }
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_precompile_compiles_shader_and_round_trips_bundle() {
        let tmp =
            std::env::temp_dir().join(format!("unbound_precompile_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let shader_path = tmp.join("SimpleUnlit.shader");
        let source = r#"Shader "Test/HostPrecompileUnlit" {
            Properties {
                _Color ("Color", Color) = (1, 1, 1, 1)
            }
            SubShader {
                Tags { "RenderType"="Opaque" }
                Pass {
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma multi_compile _ TINT_HALF
                    float4 _Color;
                    struct appdata { float4 vertex : POSITION; };
                    struct v2f { float4 pos : SV_POSITION; };
                    v2f vert(appdata v) {
                        v2f o;
                        o.pos = v.vertex;
                        return o;
                    }
                    float4 frag(v2f i) : SV_Target {
                        #ifdef TINT_HALF
                        return _Color * 0.5;
                        #else
                        return _Color;
                        #endif
                    }
                    ENDHLSL
                }
            }
        }"#;
        fs::write(&shader_path, source).unwrap();

        let mut mat_usage = BTreeMap::new();
        let mut kws = BTreeSet::new();
        kws.insert(vec!["TINT_HALF".to_string()]);
        mat_usage.insert("Test/HostPrecompileUnlit".to_string(), kws);

        let sources = vec![(
            "Test/HostPrecompileUnlit".to_string(),
            shader_path.clone(),
            Some("deadbeef".to_string()),
            source.to_string(),
        )];
        let (entries, jobs) = build_compile_jobs(
            &sources,
            &mat_usage,
            &BTreeSet::new(),
            "",
            GraphicsDevice::Metal,
            true,
            false,
            UrpPrecompileProfile::default(),
            Some(SelectionRules::Unity6000_0),
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(jobs.len(), 1);

        let settings = Settings {
            unity_version: 6000071,
            device: GraphicsDevice::Metal,
            ..Default::default()
        };
        let mut compiler = ShaderCompiler::new(settings).unwrap();
        let variants = compile_job_variants(
            &mut compiler,
            &jobs[0],
            &tmp.join("Assets"),
            &unbound_runtime::shader_declarations::generated_shaders(&tmp),
        );
        assert_eq!(variants.len(), 2, "expected base and TINT_HALF variants");

        let bundle = PrecompiledShaderBundle {
            device: "Metal".to_string(),
            unity_version: "6000.0.71f1".to_string(),
            shaders: entries,
            variants,
            compute_kernels: Vec::new(),
        };
        let encoded = bundle.encode().unwrap();
        let decoded = PrecompiledShaderBundle::decode(&encoded).unwrap();
        assert_eq!(decoded.shaders.len(), 1);
        assert_eq!(decoded.variants.len(), 2);

        let mut idx = decoded.build_shader_index(Some(SelectionRules::Unity6000_0));
        let lab = idx.get("Test/HostPrecompileUnlit").unwrap();
        let prog = Program {
            file: PathBuf::from("precompiled/0000_Test_HostPrecompileUnlit.shader"),
            source: lab.passes[0].program.as_ref().unwrap().code.clone(),
            cg: lab.passes[0].program.as_ref().unwrap().cg,
            light_mode: None,
        };
        let lookup = unbound_shaders::bundle::PrecompiledShaderIndex::from_bundle(decoded);
        let base = lookup
            .lookup_graphics("Test/HostPrecompileUnlit", &prog, &[], true, &[])
            .unwrap();
        let half = lookup
            .lookup_graphics(
                "Test/HostPrecompileUnlit",
                &prog,
                &["TINT_HALF".to_string()],
                true,
                &[],
            )
            .unwrap();
        assert_ne!(base.fragment, half.fragment);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn shadergraph_guids_quality_pipeline_and_include_hash_work() {
        let tmp = std::env::temp_dir().join(format!(
            "unbound_precompile_meta_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let assets = tmp.join("Assets");
        let ps = tmp.join("ProjectSettings");
        fs::create_dir_all(&assets).unwrap();
        fs::create_dir_all(&ps).unwrap();
        fs::create_dir_all(tmp.join("Packages")).unwrap();
        fs::write(
            ps.join("ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(tmp.join("Packages/manifest.json"), "{}\n").unwrap();

        // 1. `.shadergraph` `.meta` GUIDs resolve to `"Shader Graphs/<stem>"` or `"<m_Path>/<stem>"`.
        let sg_default = assets.join("Triplanar.shadergraph");
        fs::write(&sg_default, r#"{"m_SGVersion":3,"m_Path":"Shader Graphs"}"#).unwrap();
        fs::write(
            format!("{}.meta", sg_default.display()),
            "fileFormatVersion: 2\nguid: aaaa1111bbbb2222cccc3333dddd4444\n",
        )
        .unwrap();
        let sg_custom = assets.join("Water.shadergraph");
        fs::write(&sg_custom, r#"{"m_SGVersion":3,"m_Path":"Custom/Env"}"#).unwrap();
        fs::write(
            format!("{}.meta", sg_custom.display()),
            "fileFormatVersion: 2\nguid: 11112222333344445555666677778888\n",
        )
        .unwrap();

        let project = Project::open(&tmp).expect("open temp project");
        let scan1 = ProjectShaderScan::scan(&project, &[], &[], None, &[], false);
        assert_eq!(
            scan1
                .guid_to_shader_name
                .get("aaaa1111bbbb2222cccc3333dddd4444")
                .map(String::as_str),
            Some("Shader Graphs/Triplanar")
        );
        assert_eq!(
            scan1
                .guid_to_shader_name
                .get("11112222333344445555666677778888")
                .map(String::as_str),
            Some("Custom/Env/Water")
        );

        // 2. QualitySettings-only URP project detects `UniversalPipeline`.
        fs::write(
            ps.join("GraphicsSettings.asset"),
            "m_CustomRenderPipeline: {fileID: 0}\n",
        )
        .unwrap();
        fs::write(
            ps.join("QualitySettings.asset"),
            "  - name: High\n    customRenderPipeline: {fileID: 11400000, guid: deadbeef, type: 2}\n",
        )
        .unwrap();
        assert_eq!(
            detect_active_pipeline_in_root(&tmp, true),
            "UniversalPipeline"
        );
        assert_eq!(detect_active_pipeline_in_root(&tmp, false), "");

        // 3. Editing an `.hlsl` include file changes the include hash.
        let inc = assets.join("Common.hlsl");
        fs::write(&inc, "float foo() { return 1.0; }\n").unwrap();
        let mut h1 = blake3::Hasher::new();
        hash_collected_shader_includes(
            &mut h1,
            &ProjectShaderScan::scan(&project, &[], &[], None, &[], false).include_files,
        );
        fs::write(&inc, "float foo() { return 2.0; }\n").unwrap();
        let mut h2 = blake3::Hasher::new();
        hash_collected_shader_includes(
            &mut h2,
            &ProjectShaderScan::scan(&project, &[], &[], None, &[], false).include_files,
        );
        assert_ne!(h1.finalize(), h2.finalize());

        // 4. Editing a project-root-relative include under `Modules/` also invalidates the hash.
        let mod_inc = tmp.join("Modules/Sub/Common.cginc");
        fs::create_dir_all(mod_inc.parent().unwrap()).unwrap();
        fs::write(&mod_inc, "#define MOD_A 1\n").unwrap();
        let mut h3 = blake3::Hasher::new();
        hash_collected_shader_includes(
            &mut h3,
            &ProjectShaderScan::scan(&project, &[], &[], None, &[], false).include_files,
        );
        assert_ne!(h2.finalize(), h3.finalize());
        fs::write(&mod_inc, "#define MOD_A 2\n").unwrap();
        let mut h4 = blake3::Hasher::new();
        hash_collected_shader_includes(
            &mut h4,
            &ProjectShaderScan::scan(&project, &[], &[], None, &[], false).include_files,
        );
        assert_ne!(h3.finalize(), h4.finalize());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn fixed_function_particle_shader_generates_matching_precompile_job() {
        let ff_shader = r#"Shader "Mobile/Particles/Alpha Blended" {
Properties {
    _MainTex ("Particle Texture", 2D) = "white" {}
}
Category {
    Tags { "Queue"="Transparent" "IgnoreProjector"="True" "RenderType"="Transparent" }
    Blend SrcAlpha OneMinusSrcAlpha
    Cull Off Lighting Off ZWrite Off
    BindChannels {
        Bind "Color", color
        Bind "Vertex", vertex
        Bind "TexCoord", texcoord
    }
    SubShader {
        Pass {
            SetTexture [_MainTex] {
                combine texture * primary
            }
        }
    }
}
}"#;
        let grab_only_shader = r#"Shader "Custom/GrabOnly" {
SubShader {
    GrabPass { "_GrabTex" }
}
}"#;
        let sources = vec![
            (
                "Mobile/Particles/Alpha Blended".to_string(),
                PathBuf::from("Mobile-Particle-Alpha.shader"),
                None,
                ff_shader.to_string(),
            ),
            (
                "Custom/GrabOnly".to_string(),
                PathBuf::from("GrabOnly.shader"),
                None,
                grab_only_shader.to_string(),
            ),
        ];
        let (entries, jobs) = build_compile_jobs(
            &sources,
            &BTreeMap::new(),
            &BTreeSet::new(),
            "",
            GraphicsDevice::Metal,
            false,
            false,
            UrpPrecompileProfile::default(),
            Some(SelectionRules::Unity6000_0),
        );
        assert_eq!(entries.len(), 2);
        assert_eq!(
            jobs.len(),
            1,
            "fixed-function pass must produce a compile job while GrabPass must be skipped"
        );
        let job = &jobs[0];
        assert_eq!(job.shader_name, "Mobile/Particles/Alpha Blended");
        assert!(job.program.cg);

        // Verify the runtime parser produces the exact same program_key from stripped_shaderlab.
        let mut parsed = ShaderLab::parse_file_for_rules(
            &entries[0].stripped_shaderlab,
            Path::new(&entries[0].virtual_path),
            GraphicsDevice::Metal.pragma_renderer(),
            Some(SelectionRules::Unity6000_0),
        )
        .expect("stripped fixed-function shader should parse");
        parsed.select("");
        let generated = unbound_shaders::fixed::generate(&parsed.passes[0].states.fixed_function())
            .expect("fixed-function codegen should succeed");
        assert_eq!(program_key(true, &generated), job.program_key);
    }

    #[test]
    fn surface_shader_forward_base_and_forward_add_get_distinct_compile_jobs() {
        let surf_shader = r#"Shader "Test/SurfaceMultiPass" {
            Properties { _MainTex ("Base", 2D) = "white" {} }
            SubShader {
                Tags { "RenderType"="Opaque" }
                CGPROGRAM
                #pragma surface surf Lambert
                sampler2D _MainTex;
                struct Input { float2 uv_MainTex; };
                void surf(Input IN, inout SurfaceOutput o) {
                    o.Albedo = tex2D(_MainTex, IN.uv_MainTex).rgb;
                }
                ENDCG
            }
        }"#;
        let sources = vec![(
            "Test/SurfaceMultiPass".to_string(),
            PathBuf::from("Assets/Shaders/SurfaceMultiPass.shader"),
            None,
            surf_shader.to_string(),
        )];
        let (_entries, jobs) = build_compile_jobs(
            &sources,
            &BTreeMap::new(),
            &BTreeSet::new(),
            "",
            GraphicsDevice::Metal,
            false,
            false,
            UrpPrecompileProfile::default(),
            Some(SelectionRules::Unity6000_0),
        );
        let base_job = jobs
            .iter()
            .find(|j| j.program.light_mode.as_deref() == Some("ForwardBase"))
            .expect("ForwardBase job must exist");
        let add_job = jobs
            .iter()
            .find(|j| j.program.light_mode.as_deref() == Some("ForwardAdd"))
            .expect("ForwardAdd job must exist separately from ForwardBase");
        assert_ne!(
            base_job.program_key, add_job.program_key,
            "ForwardBase and ForwardAdd must not share one program_key"
        );
        assert!(add_job.program_key.ends_with(":forwardadd"));
        assert!(
            base_job.candidate_keyword_sets.contains(&vec![
                "DIRECTIONAL".to_string(),
                "FOG_LINEAR".to_string(),
                "LIGHTMAP_ON".to_string(),
                "LIGHTMAP_SHADOW_MIXING".to_string(),
                "SHADOWS_SCREEN".to_string(),
            ]),
            "ForwardBase must precompile Subtractive LIGHTMAP_SHADOW_MIXING variant"
        );
        assert!(
            add_job
                .candidate_keyword_sets
                .contains(&vec!["FOG_LINEAR".to_string(), "SPOT".to_string()])
        );
    }

    #[test]
    fn collects_package_resources_and_always_included_shaders() {
        let tmp =
            std::env::temp_dir().join(format!("unbound-pkg-res-shaders-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let pkg = tmp.join("Packages").join("com.example.effects");
        let ps = tmp.join("ProjectSettings");
        fs::create_dir_all(pkg.join("Resources/Sub")).unwrap();
        fs::create_dir_all(pkg.join("Shaders")).unwrap();
        fs::create_dir_all(pkg.join("Editor/Resources")).unwrap();
        fs::create_dir_all(pkg.join("Tests/Resources")).unwrap();
        fs::create_dir_all(pkg.join("Samples~/Demo/Resources")).unwrap();
        fs::create_dir_all(&ps).unwrap();

        fs::create_dir_all(tmp.join("Assets")).unwrap();
        fs::write(
            ps.join("ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            pkg.join("package.json"),
            r#"{"name":"com.example.effects","version":"1.0.0"}"#,
        )
        .unwrap();
        fs::write(
            tmp.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.example.effects":"file:com.example.effects"}}"#,
        )
        .unwrap();

        let runtime_res = pkg.join("Resources/Sub/Effect.shader");
        fs::write(&runtime_res, "Shader \"Hidden/Example/Effect\" {}").unwrap();
        fs::write(
            pkg.join("Shaders/Unused.shader"),
            "Shader \"Example/Unused\" {}",
        )
        .unwrap();
        fs::write(
            pkg.join("Editor/Resources/Ed.shader"),
            "Shader \"Example/Ed\" {}",
        )
        .unwrap();
        fs::write(
            pkg.join("Tests/Resources/Test.shader"),
            "Shader \"Example/Test\" {}",
        )
        .unwrap();
        fs::write(
            pkg.join("Samples~/Demo/Resources/Sample.shader"),
            "Shader \"Example/Sample\" {}",
        )
        .unwrap();

        let project = Project::open_with_options(
            &tmp,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();
        let scan = ProjectShaderScan::scan(&project, &[], &[], None, &[], false);
        assert_eq!(
            scan.wanted_shader_names,
            BTreeSet::from(["Hidden/Example/Effect".to_string()])
        );

        // Also test GraphicsSettings.asset `m_AlwaysIncludedShaders`.
        fs::write(
            ps.join("GraphicsSettings.asset"),
            r#"%YAML 1.1
--- !u!30 &1
GraphicsSettings:
  m_AlwaysIncludedShaders:
  - {fileID: 4800000, guid: aabbccdd11223344556677889900aabb, type: 3}
  - {fileID: 4800000, guid: 0000000000000000f000000000000000, type: 0}
  m_PreloadedShaders: []
"#,
        )
        .unwrap();
        let mut guids = HashMap::new();
        guids.insert(
            "aabbccdd11223344556677889900aabb".to_string(),
            "Custom/AlwaysIncluded".to_string(),
        );
        let mut builtins = HashMap::new();
        builtins.insert(
            (BUILTIN_EXTRA_GUID.to_string(), 202),
            "Legacy Shaders/Particles/Additive (Soft)".to_string(),
        );
        builtins.insert(
            (BUILTIN_EXTRA_GUID.to_string(), 200),
            "Legacy Shaders/Particles/Additive".to_string(),
        );
        let always = collect_always_included_shaders(&tmp, &guids, &builtins);
        assert_eq!(always, vec!["Custom/AlwaysIncluded".to_string()]);

        // Verify built-in archive lookup resolves fileIDs beyond the static fallback table
        // and takes precedence over fallback IDs for the active Unity release.
        let mat_ref = unbound_yaml::parse_value(
            "{fileID: 202, guid: 0000000000000000f000000000000000, type: 0}",
        )
        .unwrap();
        assert_eq!(
            resolve_material_shader_name(&mat_ref, &guids, &builtins).as_deref(),
            Some("Legacy Shaders/Particles/Additive (Soft)")
        );
        let mat_ref_200 = unbound_yaml::parse_value(
            "{fileID: 200, guid: 0000000000000000f000000000000000, type: 0}",
        )
        .unwrap();
        assert_eq!(
            resolve_material_shader_name(&mat_ref_200, &guids, &builtins).as_deref(),
            Some("Legacy Shaders/Particles/Additive")
        );
        // Missing directory returns empty map without failing.
        assert!(collect_builtin_shader_file_ids(&tmp.join("nonexistent")).is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn urp_post_processing_and_copy_depth_precompile_coverage() {
        for required in [
            "Hidden/Universal Render Pipeline/GaussianDepthOfField",
            "Hidden/Universal Render Pipeline/BokehDepthOfField",
            "Hidden/Universal Render Pipeline/PaniniProjection",
            "Hidden/Universal Render Pipeline/CameraMotionBlur",
            "Hidden/Universal Render Pipeline/SubpixelMorphologicalAntialiasing",
            "Hidden/Universal Render Pipeline/Edge Adaptive Spatial Upsampling",
            "Hidden/Universal Render Pipeline/TemporalAA",
            "Hidden/Universal Render Pipeline/LensFlareScreenSpace",
            "Hidden/Universal Render Pipeline/LensFlareDataDriven",
        ] {
            assert!(
                ESSENTIAL_URP_SHADERS.contains(&required),
                "missing essential URP post-processing shader: {required}"
            );
        }

        let copy_depth = build_candidate_keyword_sets(
            "Hidden/Universal Render Pipeline/CopyDepth",
            None,
            &[],
            true,
        );
        assert!(copy_depth.contains(&vec!["_DEPTH_MSAA_4".to_string()]));
        assert!(copy_depth.contains(&vec![
            "_DEPTH_MSAA_4".to_string(),
            "_OUTPUT_DEPTH".to_string()
        ]));

        let dof = build_candidate_keyword_sets(
            "Hidden/Universal Render Pipeline/GaussianDepthOfField",
            None,
            &[],
            true,
        );
        assert!(dof.contains(&vec!["_HIGH_QUALITY_SAMPLING".to_string()]));
        assert!(dof.contains(&vec!["_ENABLE_ALPHA_OUTPUT".to_string()]));

        let panini = build_candidate_keyword_sets(
            "Hidden/Universal Render Pipeline/PaniniProjection",
            None,
            &[],
            true,
        );
        assert!(panini.contains(&vec!["_GENERIC".to_string()]));
        assert!(panini.contains(&vec!["_UNIT_DISTANCE".to_string()]));

        let urp_lit = build_candidate_keyword_sets(
            "Universal Render Pipeline/Lit",
            Some("UniversalForward"),
            &[],
            true,
        );
        assert!(urp_lit.contains(&vec![
            "FOG_LINEAR".to_string(),
            "_ADDITIONAL_LIGHTS".to_string(),
            "_MAIN_LIGHT_SHADOWS_CASCADE".to_string(),
        ]));
        assert!(urp_lit.contains(&vec![
            "FOG_EXP2".to_string(),
            "_MAIN_LIGHT_SHADOWS_CASCADE".to_string(),
        ]));

        let skybox = build_candidate_keyword_sets("Skybox/Procedural", None, &[], false);
        assert!(skybox.contains(&vec!["_SUNDISK_NONE".to_string()]));
        assert!(skybox.contains(&vec!["_SUNDISK_SIMPLE".to_string()]));
        assert!(skybox.contains(&vec!["_SUNDISK_HIGH_QUALITY".to_string()]));
    }

    #[test]
    fn tmp_shaders_include_outline_and_underlay_candidate_keywords() {
        let tmp_sets =
            build_candidate_keyword_sets("TextMeshPro/Mobile/Distance Field", None, &[], false);
        assert!(tmp_sets.contains(&vec!["OUTLINE_ON".to_string()]));
        assert!(tmp_sets.contains(&vec!["UNDERLAY_ON".to_string()]));
        assert!(tmp_sets.contains(&vec!["OUTLINE_ON".to_string(), "UNDERLAY_ON".to_string()]));
        assert!(tmp_sets.contains(&vec!["UNITY_UI_CLIP_RECT".to_string()]));

        // Non-TMP UI shaders must not pick up TMP-specific keywords.
        let ui_sets = build_candidate_keyword_sets("UI/Default", None, &[], false);
        assert!(!ui_sets.contains(&vec!["UNDERLAY_ON".to_string()]));
        assert!(!ui_sets.contains(&vec!["OUTLINE_ON".to_string()]));
    }

    #[test]
    fn fog_shadows_ui_tmp_and_custom_sprite_variants_are_collected_without_blowup() {
        // Built-in RP Standard: ShadowCaster and ForwardBase with FOG_LINEAR + shadows + material keywords.
        let std_mats = vec![vec![
            "_GLOSSYREFLECTIONS_OFF".to_string(),
            "_SMOOTHNESS_TEXTURE_ALBEDO_CHANNEL_A".to_string(),
        ]];
        let std_shadow =
            build_candidate_keyword_sets("Standard", Some("ShadowCaster"), &std_mats, false);
        assert!(std_shadow.contains(&vec!["FOG_LINEAR".to_string(), "SHADOWS_DEPTH".to_string(),]));
        assert!(std_shadow.contains(&vec![
            "FOG_LINEAR".to_string(),
            "SHADOWS_DEPTH".to_string(),
            "_GLOSSYREFLECTIONS_OFF".to_string(),
            "_SMOOTHNESS_TEXTURE_ALBEDO_CHANNEL_A".to_string(),
        ]));
        assert!(
            std_shadow.len() < 64,
            "ShadowCaster candidate count blew up: {}",
            std_shadow.len()
        );

        let std_fwd =
            build_candidate_keyword_sets("Standard", Some("ForwardBase"), &std_mats, false);
        assert!(std_fwd.contains(&vec![
            "FOG_LINEAR".to_string(),
            "SHADOWS_SCREEN".to_string(),
        ]));

        // UI/Default & TextMeshPro/Distance Field with FOG_LINEAR.
        let ui_sets = build_candidate_keyword_sets("UI/Default", None, &[], false);
        assert!(ui_sets.contains(&vec!["FOG_LINEAR".to_string()]));

        let tmp_sets = build_candidate_keyword_sets("TextMeshPro/Distance Field", None, &[], false);
        assert!(tmp_sets.contains(&vec!["FOG_LINEAR".to_string(), "UNDERLAY_ON".to_string(),]));

        // Custom URP shader with SRPDefaultUnlit + material keywords + FOG_LINEAR.
        let custom_mats = vec![
            vec!["_DISABLE_DEPTH_TEX".to_string()],
            vec![
                "_DISABLE_DEPTH_TEX".to_string(),
                "_SHARP_INERSECTION".to_string(),
            ],
            vec![
                "_SHARP_INERSECTION".to_string(),
                "_SMOOTH_INTERSECTION".to_string(),
            ],
        ];
        let custom_urp = build_candidate_keyword_sets(
            "Custom/WaterEffect",
            Some("SRPDefaultUnlit"),
            &custom_mats,
            true,
        );
        assert!(custom_urp.contains(&vec!["FOG_LINEAR".to_string()]));
        assert!(custom_urp.contains(&vec!["_DISABLE_DEPTH_TEX".to_string()]));
        assert!(custom_urp.contains(&vec![
            "_DISABLE_DEPTH_TEX".to_string(),
            "_SHARP_INERSECTION".to_string(),
        ]));
        assert!(custom_urp.contains(&vec![
            "_SHARP_INERSECTION".to_string(),
            "_SMOOTH_INTERSECTION".to_string(),
        ]));
        assert!(custom_urp.contains(&vec![
            "FOG_LINEAR".to_string(),
            "_DISABLE_DEPTH_TEX".to_string(),
        ]));
        assert!(
            custom_urp.len() < 64,
            "Custom URP candidate count blew up: {}",
            custom_urp.len()
        );

        // Custom Sprite shader (untagged pass or Universal2D) gets PIXELSNAP_ON.
        let custom_sprite = build_candidate_keyword_sets("Custom/MySprite", None, &[], false);
        assert!(custom_sprite.contains(&vec!["PIXELSNAP_ON".to_string()]));
        let custom_sprite_2d =
            build_candidate_keyword_sets("Custom/MySprite", Some("Universal2D"), &[], true);
        assert!(custom_sprite_2d.contains(&vec!["PIXELSNAP_ON".to_string()]));
    }

    #[test]
    fn deferred_and_postprocessing_shaders_include_hdr_and_effect_variants() {
        assert!(ESSENTIAL_BUILTIN_SHADERS.contains(&"Hidden/Internal-DeferredShading"));
        assert!(ESSENTIAL_BUILTIN_SHADERS.contains(&"Hidden/Internal-DeferredReflections"));
        assert!(ESSENTIAL_POSTPROCESSING_SHADERS.contains(&"Hidden/PostProcessing/CopyStd"));
        assert!(ESSENTIAL_POSTPROCESSING_SHADERS.contains(&"Hidden/PostProcessing/Uber"));
        assert!(ESSENTIAL_POSTPROCESSING_SHADERS.contains(&"Hidden/PostProcessing/FinalPass"));

        let sss =
            build_candidate_keyword_sets("Hidden/Internal-ScreenSpaceShadows", None, &[], false);
        assert!(sss.contains(&vec![
            "SHADOWS_SPLIT_SPHERES".to_string(),
            "UNITY_HDR_ON".to_string()
        ]));

        let def = build_candidate_keyword_sets("Hidden/Internal-DeferredShading", None, &[], false);
        assert!(def.contains(&vec![
            "DIRECTIONAL".to_string(),
            "SHADOWS_SCREEN".to_string(),
            "UNITY_HDR_ON".to_string()
        ]));

        let final_pass =
            build_candidate_keyword_sets("Hidden/PostProcessing/FinalPass", None, &[], false);
        assert!(final_pass.contains(&vec!["FXAA_LOW".to_string()]));

        let uber = build_candidate_keyword_sets("Hidden/PostProcessing/Uber", None, &[], false);
        assert!(uber.contains(&vec![
            "BLOOM_LOW".to_string(),
            "COLOR_GRADING_LDR_2D".to_string(),
            "FINALPASS".to_string()
        ]));
    }

    #[test]
    fn compute_shaders_precompile_for_android_vulkan_and_ios_metal() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_precompile_compute_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let compute_dir = dir.join("Assets/Shaders");
        fs::create_dir_all(&compute_dir).unwrap();
        let compute_src = r#"
#pragma kernel CSMain
#pragma multi_compile _ DOUBLE_SCALE

RWStructuredBuffer<float> Result;
float _Factor;

[numthreads(8, 4, 1)]
void CSMain(uint3 id : SV_DispatchThreadID)
{
    float v = float(id.x) * _Factor;
#ifdef DOUBLE_SCALE
    v *= 2.0;
#endif
    Result[id.x] = v;
}
"#;
        let compute_path = compute_dir.join("Scale.compute");
        fs::write(&compute_path, compute_src).unwrap();

        for (target_name, device) in [
            ("android", GraphicsDevice::Vulkan),
            ("ios", GraphicsDevice::Metal),
        ] {
            let settings = Settings {
                includes: unbound_shaders::Includes {
                    project: dir.clone(),
                    packages: Vec::new(),
                    cg_includes: None,
                },
                unity_version: 6000071,
                cache_dir: None,
                platform_defines: Vec::new(),
                device,
                opengl_shading_language: false,
            };
            let mut compiler = ShaderCompiler::new(settings).expect("compiler");
            let kernels = compile_compute_file_kernels(
                &mut compiler,
                "Assets/Shaders/Scale.compute",
                &compute_path,
                compute_src.as_bytes(),
            );
            assert!(
                kernels.len() >= 2,
                "{target_name}: expected base + DOUBLE_SCALE compute kernels, got {}",
                kernels.len()
            );
            let bundle = PrecompiledShaderBundle {
                device: format!("{device:?}"),
                unity_version: "6000.0.71f1".to_string(),
                shaders: Vec::new(),
                variants: Vec::new(),
                compute_kernels: kernels,
            };
            let encoded = bundle.encode().expect("encode bundle");
            let decoded = PrecompiledShaderBundle::decode(&encoded).expect("decode bundle");
            let index = unbound_shaders::bundle::PrecompiledShaderIndex::from_bundle(decoded);
            assert!(index.compute_kernel_count() >= 2);
            // Lookup must work both by Unity-relative path and by absolute device path!
            let base = index
                .lookup_compute(
                    "/data/app/unbound/assets/Assets/Shaders/Scale.compute",
                    "CSMain",
                    &[],
                )
                .expect("base compute kernel");
            assert_eq!(base.workgroup_size, [8, 4, 1]);
            assert!(!base.wgsl.is_empty());
            let scaled = index
                .lookup_compute(
                    "Assets/Shaders/Scale.compute",
                    "CSMain",
                    &["DOUBLE_SCALE".to_string()],
                )
                .expect("DOUBLE_SCALE compute kernel");
            assert_eq!(scaled.workgroup_size, [8, 4, 1]);
            assert_eq!(
                index.compute_kernel_threads("Assets/Shaders/Scale.compute", "CSMain", &[]),
                Some([8, 4, 1])
            );
            let kws = index
                .compute_keywords_for_file("/tmp/Assets/Shaders/Scale.compute")
                .expect("compute keywords");
            assert!(kws.iter().any(|k| k == "DOUBLE_SCALE"));
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn candidate_keyword_sets_include_single_keyword_disable_subsets() {
        let mat_sets = vec![vec!["FEATURE_A".to_string(), "FEATURE_B".to_string()]];
        let cands = build_candidate_keyword_sets(
            "Custom/TestShader",
            Some("ForwardBase"),
            &mat_sets,
            false,
        );
        assert!(
            cands.contains(&vec!["FEATURE_A".to_string(), "FEATURE_B".to_string()]),
            "exact material keyword set must be present"
        );
        assert!(
            cands.contains(&vec!["FEATURE_B".to_string()]),
            "single-keyword DisableKeyword subset (without FEATURE_A) must be present"
        );
        assert!(
            cands.contains(&vec![
                "DIRECTIONAL".to_string(),
                "FEATURE_B".to_string(),
                "SHADOWS_SCREEN".to_string(),
            ]),
            "single-keyword subset must also combine with ForwardBase dynamic lighting keywords"
        );

        // Unsorted / duplicate input keywords are normalized before generating subsets.
        let dup_mat_sets = vec![vec![
            "KW_B".to_string(),
            "KW_A".to_string(),
            "KW_B".to_string(),
        ]];
        let dup_cands =
            build_candidate_keyword_sets("Custom/TestShader", Some("Always"), &dup_mat_sets, false);
        assert!(dup_cands.contains(&vec!["KW_A".to_string(), "KW_B".to_string()]));
        assert!(dup_cands.contains(&vec!["KW_A".to_string()]));
        assert!(dup_cands.contains(&vec!["KW_B".to_string()]));

        // Boundary len == 1: exact + base `[]` present, no extra bogus subsets.
        let one = vec![vec!["ONLY_ONE".to_string()]];
        let one_cands =
            build_candidate_keyword_sets("Custom/TestShader", Some("Always"), &one, false);
        assert_eq!(one_cands.len(), 2);
        assert!(one_cands.contains(&vec![]));
        assert!(one_cands.contains(&vec!["ONLY_ONE".to_string()]));

        // Boundary len == 6: single-keyword removal subsets ARE generated (1 base + 1 full + 6 subsets = 8).
        let six: Vec<String> = (1..=6).map(|i| format!("K{i}")).collect();
        let six_cands = build_candidate_keyword_sets(
            "Custom/TestShader",
            Some("Always"),
            std::slice::from_ref(&six),
            false,
        );
        assert_eq!(six_cands.len(), 8);
        assert!(six_cands.contains(&vec![
            "K1".to_string(),
            "K2".to_string(),
            "K3".to_string(),
            "K4".to_string(),
            "K5".to_string(),
        ]));

        // Boundary len == 7: above cap (<= 6), so only base `[]` and exact 7-keyword set are emitted.
        let seven: Vec<String> = (1..=7).map(|i| format!("K{i}")).collect();
        let seven_cands = build_candidate_keyword_sets(
            "Custom/TestShader",
            Some("Always"),
            std::slice::from_ref(&seven),
            false,
        );
        assert_eq!(seven_cands.len(), 2);
        assert!(seven_cands.contains(&vec![]));
        assert!(seven_cands.contains(&seven));
    }

    #[test]
    fn urp_forward_and_gbuffer_passes_include_lightmap_forward_plus_and_skybox_variants() {
        let normal_base = vec![vec!["_NORMALMAP".to_string()]];
        let urp_fwd = build_candidate_keyword_sets(
            "Custom/BakedLit",
            Some("UniversalForwardOnly"),
            &normal_base,
            true,
        );
        assert!(urp_fwd.contains(&vec![
            "DIRLIGHTMAP_COMBINED".to_string(),
            "FOG_LINEAR".to_string(),
            "LIGHTMAP_ON".to_string(),
            "_FORWARD_PLUS".to_string(),
            "_NORMALMAP".to_string(),
        ]));
        assert!(urp_fwd.contains(&vec![
            "DIRLIGHTMAP_COMBINED".to_string(),
            "FOG_LINEAR".to_string(),
            "LIGHTMAP_ON".to_string(),
            "_FORWARD_PLUS".to_string(),
        ]));
        assert!(urp_fwd.contains(&vec!["LIGHTMAP_ON".to_string()]));
        assert!(urp_fwd.contains(&vec![
            "DIRLIGHTMAP_COMBINED".to_string(),
            "LIGHTMAP_ON".to_string(),
            "SHADOWS_SHADOWMASK".to_string(),
        ]));

        let urp_gbuf = build_candidate_keyword_sets(
            "Universal Render Pipeline/Lit",
            Some("UniversalGBuffer"),
            &[],
            true,
        );
        assert!(urp_gbuf.contains(&vec![
            "DIRLIGHTMAP_COMBINED".to_string(),
            "LIGHTMAP_ON".to_string(),
            "_RENDER_PASS_ENABLED".to_string(),
        ]));

        // Control: non-URP projects do not receive URP UniversalForwardOnly extras.
        let non_urp = build_candidate_keyword_sets(
            "Custom/BakedLit",
            Some("UniversalForwardOnly"),
            &[],
            false,
        );
        assert!(!non_urp.contains(&vec![
            "DIRLIGHTMAP_COMBINED".to_string(),
            "LIGHTMAP_ON".to_string(),
            "_FORWARD_PLUS".to_string(),
        ]));

        let panoramic = build_candidate_keyword_sets("Skybox/Panoramic", None, &[], true);
        assert!(panoramic.contains(&vec!["_MAPPING_LATITUDE_LONGITUDE_LAYOUT".to_string()]));
        assert!(panoramic.contains(&vec!["_MAPPING_6_FRAMES_LAYOUT".to_string()]));

        let core_blit = build_candidate_keyword_sets("Hidden/Universal/CoreBlit", None, &[], true);
        assert!(core_blit.contains(&vec!["BLIT_DECODE_HDR".to_string()]));
        assert!(core_blit.contains(&vec![
            "BLIT_DECODE_HDR".to_string(),
            "_LINEAR_TO_SRGB_CONVERSION".to_string(),
        ]));
    }

    #[test]
    fn android_precompile_target_resolves_mobile_and_lightmap_shader_defines() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_precompile_android_defines_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("ProjectSettings")).unwrap();
        fs::write(
            dir.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            dir.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: Demo\n",
        )
        .unwrap();
        let settings = unbound_project::Settings::read(&dir).unwrap();

        // Both lowercase "android" and canonical "Android" must resolve Android mobile defines
        // (SHADER_API_MOBILE, UNITY_NO_DXT5nm, UNITY_LIGHTMAP_DLDR_ENCODING) rather than falling
        // back to desktop Standalone defines.
        for tag in ["android", "Android"] {
            let defines = settings.shader_defines(shader_define_group(tag), GraphicsDevice::Vulkan);
            assert!(defines.contains(&"SHADER_API_MOBILE"), "{tag}: {defines:?}");
            assert!(defines.contains(&"UNITY_NO_DXT5nm"), "{tag}: {defines:?}");
            assert!(
                defines.contains(&"UNITY_LIGHTMAP_DLDR_ENCODING"),
                "{tag}: {defines:?}"
            );
            assert!(
                !defines.contains(&"SHADER_API_DESKTOP"),
                "{tag}: {defines:?}"
            );
        }

        // Control: High lightmap encoding quality on Android selects UNITY_LIGHTMAP_FULL_HDR.
        fs::write(
            dir.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: Demo\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - serializedVersion: 2\n    m_BuildTarget: Android\n    m_EncodingQuality: 2\n",
        )
        .unwrap();
        let high_settings = unbound_project::Settings::read(&dir).unwrap();
        let high_defines =
            high_settings.shader_defines(shader_define_group("android"), GraphicsDevice::Vulkan);
        assert!(high_defines.contains(&"UNITY_LIGHTMAP_FULL_HDR"));
        assert!(!high_defines.contains(&"UNITY_LIGHTMAP_DLDR_ENCODING"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ios_shader_define_group_matches_lightmap_encoding_quality() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_ios_shader_define_group_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("ProjectSettings")).unwrap();
        fs::write(
            dir.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            dir.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: Demo\n",
        )
        .unwrap();
        let settings = unbound_project::Settings::read(&dir).unwrap();

        // Default iOS (Low) lightmap encoding on 6000.0 must select DoubleLDR to match
        // `build_ios_assets.rs` `encode_lighting` output, and must not inherit macOS Standalone's
        // `UNITY_NEEDS_RENDERPASS_FBFETCH_FALLBACK`.
        for tag in ["ios", "iOS", "iPhone"] {
            let defines = settings.shader_defines(shader_define_group(tag), GraphicsDevice::Metal);
            assert!(
                defines.contains(&"UNITY_LIGHTMAP_DLDR_ENCODING"),
                "{tag}: {defines:?}"
            );
            assert!(
                !defines.contains(&"UNITY_LIGHTMAP_FULL_HDR"),
                "{tag}: {defines:?}"
            );
            assert!(
                defines.contains(&"UNITY_FRAMEBUFFER_FETCH_AVAILABLE"),
                "{tag}: {defines:?}"
            );
            assert!(
                !defines.contains(&"UNITY_NEEDS_RENDERPASS_FBFETCH_FALLBACK"),
                "{tag}: {defines:?}"
            );
        }

        // Normal quality (1) on iOS selects RGBM.
        fs::write(
            dir.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: Demo\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - serializedVersion: 2\n    m_BuildTarget: iPhone\n    m_EncodingQuality: 1\n",
        )
        .unwrap();
        let normal_settings = unbound_project::Settings::read(&dir).unwrap();
        let normal_defines =
            normal_settings.shader_defines(shader_define_group("ios"), GraphicsDevice::Metal);
        assert!(
            normal_defines.contains(&"UNITY_LIGHTMAP_RGBM_ENCODING"),
            "{normal_defines:?}"
        );
        assert!(!normal_defines.contains(&"UNITY_LIGHTMAP_DLDR_ENCODING"));
        assert!(!normal_defines.contains(&"UNITY_LIGHTMAP_FULL_HDR"));

        // Control: High quality (2) on iOS selects UNITY_LIGHTMAP_FULL_HDR.
        fs::write(
            dir.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: Demo\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - serializedVersion: 2\n    m_BuildTarget: iPhone\n    m_EncodingQuality: 2\n",
        )
        .unwrap();
        let high_settings = unbound_project::Settings::read(&dir).unwrap();
        let high_defines =
            high_settings.shader_defines(shader_define_group("ios"), GraphicsDevice::Metal);
        assert!(
            high_defines.contains(&"UNITY_LIGHTMAP_FULL_HDR"),
            "{high_defines:?}"
        );
        assert!(!high_defines.contains(&"UNITY_LIGHTMAP_DLDR_ENCODING"));
        assert!(!high_defines.contains(&"UNITY_LIGHTMAP_RGBM_ENCODING"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn urp_precompile_profile_adds_grd_forward_plus_apv_and_instancing_variants() {
        let mut profile = UrpPrecompileProfile::default();
        profile.scan_yaml_text(
            "  m_GPUResidentDrawerMode: 1\n  m_RenderingMode: 2\n  m_LightProbeSystem: 1\n  m_ProbeVolumeSHBands: 1\n  m_ReflectionProbeBlending: 1\n  m_SoftShadowsSupported: 1\n  m_SoftShadowQuality: 3\n  m_Name: ScreenSpaceAmbientOcclusion\n",
        );
        assert!(profile.gpu_resident_drawer);
        assert!(profile.forward_plus);
        assert!(profile.probe_volumes_l1);
        assert!(!profile.probe_volumes_l2);
        assert!(profile.reflection_probe_blending);
        assert!(profile.soft_shadows_high);
        assert!(profile.ssao);

        let lit_fwd = build_candidate_keyword_sets_with_profile(
            "Universal Render Pipeline/Lit",
            Some("UniversalForward"),
            &[vec!["_NORMALMAP".to_string()]],
            true,
            profile,
            true,
        );
        // Active Desktop URP Forward+ + APV + SSAO + SoftHigh + GRD + LegacyLightmaps combo.
        assert!(lit_fwd.contains(&vec![
            "DOTS_INSTANCING_ON".to_string(),
            "PROBE_VOLUMES_L1".to_string(),
            "USE_LEGACY_LIGHTMAPS".to_string(),
            "_FORWARD_PLUS".to_string(),
            "_MAIN_LIGHT_SHADOWS_CASCADE".to_string(),
            "_NORMALMAP".to_string(),
            "_REFLECTION_PROBE_BLENDING".to_string(),
            "_SCREEN_SPACE_OCCLUSION".to_string(),
            "_SHADOWS_SOFT_HIGH".to_string(),
        ]));
        // ShadowCaster gets DOTS_INSTANCING_ON without USE_LEGACY_LIGHTMAPS.
        let lit_shadow = build_candidate_keyword_sets_with_profile(
            "Universal Render Pipeline/Lit",
            Some("ShadowCaster"),
            &[],
            true,
            profile,
            false,
        );
        assert!(lit_shadow.contains(&vec!["DOTS_INSTANCING_ON".to_string()]));
        assert!(
            !lit_shadow
                .iter()
                .any(|set| set.iter().any(|k| k == "USE_LEGACY_LIGHTMAPS"))
        );
        // Material with m_EnableInstancingVariants: 1 gets hardware GPU instancing batch keywords.
        assert!(lit_fwd.contains(&vec![
            "INSTANCING_ON".to_string(),
            unbound_shaders::GPU_INSTANCING_BATCH.to_string(),
            "_NORMALMAP".to_string(),
        ]));

        // Deferred UniversalGBuffer with reflection probe blending includes `_RENDER_PASS_ENABLED`
        // and baked directional lightmap keywords so GBuffer stays in sync with `StencilDeferred`.
        let mut deferred_profile = UrpPrecompileProfile::default();
        deferred_profile.reflection_probe_blending = true;
        let lit_gbuf = build_candidate_keyword_sets_with_profile(
            "Universal Render Pipeline/Lit",
            Some("UniversalGBuffer"),
            &[vec!["_NORMALMAP".to_string()]],
            true,
            deferred_profile,
            false,
        );
        assert!(lit_gbuf.contains(&vec![
            "DIRLIGHTMAP_COMBINED".to_string(),
            "LIGHTMAP_ON".to_string(),
            "_MAIN_LIGHT_SHADOWS".to_string(),
            "_NORMALMAP".to_string(),
            "_REFLECTION_PROBE_BLENDING".to_string(),
            "_RENDER_PASS_ENABLED".to_string(),
            "_SHADOWS_SOFT".to_string(),
        ]));

        // URP 2D Universal2D includes all 4 Light2D blend-style channel combinations, and
        // Hidden/Light2D includes non-normal-map additive/shadow combinations.
        let sprite_2d = build_candidate_keyword_sets_with_profile(
            "Universal Render Pipeline/2D/Sprite-Lit-Default",
            Some("Universal2D"),
            &[vec![]],
            true,
            UrpPrecompileProfile::default(),
            false,
        );
        assert!(sprite_2d.contains(&vec![
            "USE_SHAPE_LIGHT_TYPE_0".to_string(),
            "USE_SHAPE_LIGHT_TYPE_2".to_string(),
            "USE_SHAPE_LIGHT_TYPE_3".to_string(),
        ]));
        let light_2d = build_candidate_keyword_sets_with_profile(
            "Hidden/Light2D",
            None,
            &[vec![]],
            true,
            UrpPrecompileProfile::default(),
            false,
        );
        assert!(light_2d.contains(&vec![
            "USE_ADDITIVE_BLENDING".to_string(),
            "USE_SHAPE_LIGHT_TYPE_2".to_string(),
        ]));

        // Control: default profile without GRD/APV/instancing does not emit DOTS or APV variants.
        let plain_fwd = build_candidate_keyword_sets_with_profile(
            "Universal Render Pipeline/Lit",
            Some("UniversalForward"),
            &[vec!["_NORMALMAP".to_string()]],
            true,
            UrpPrecompileProfile::default(),
            false,
        );
        assert!(
            !plain_fwd
                .iter()
                .any(|set| set.iter().any(|k| k == "DOTS_INSTANCING_ON"
                    || k == "PROBE_VOLUMES_L1"
                    || k == "INSTANCING_ON"))
        );
    }

    #[test]
    fn active_urp_pipeline_guid_and_profile_scope_to_active_quality_tier() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_precompile_urp_quality_tier_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("ProjectSettings")).unwrap();
        fs::create_dir_all(dir.join("Assets/Settings")).unwrap();
        fs::create_dir_all(dir.join("Packages")).unwrap();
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
            dir.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: TierTest\n",
        )
        .unwrap();

        let pipe_mobile_guid = "11111111111111111111111111111111";
        let pipe_desktop_guid = "22222222222222222222222222222222";
        let pipe_fallback_guid = "33333333333333333333333333333333";
        let renderer_desktop_guid = "44444444444444444444444444444444";
        let renderer_mobile_guid = "55555555555555555555555555555555";

        // Tier 0 (Android default): GRD + APV L2 + soft shadows low, Forward renderer.
        fs::write(
            dir.join("Assets/Settings/URP_Mobile.asset"),
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_GPUResidentDrawerMode: 1\n  m_LightProbeSystem: 1\n  m_ProbeVolumeSHBands: 2\n  m_SoftShadowsSupported: 1\n  m_SoftShadowQuality: 1\n  m_RendererDataList:\n  - {{fileID: 11400000, guid: {renderer_mobile_guid}, type: 2}}\n"
            ),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Settings/URP_Mobile.asset.meta"),
            format!("fileFormatVersion: 2\nguid: {pipe_mobile_guid}\n"),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Settings/Renderer_Mobile.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_RenderingMode: 0\n",
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Settings/Renderer_Mobile.asset.meta"),
            format!("fileFormatVersion: 2\nguid: {renderer_mobile_guid}\n"),
        )
        .unwrap();

        // Tier 1 (Standalone default): NO GRD, NO APV, Forward+ + SSAO renderer.
        fs::write(
            dir.join("Assets/Settings/URP_Desktop.asset"),
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_GPUResidentDrawerMode: 0\n  m_ReflectionProbeBlending: 1\n  m_SoftShadowsSupported: 1\n  m_SoftShadowQuality: 3\n  m_RendererDataList:\n  - {{fileID: 11400000, guid: {renderer_desktop_guid}, type: 2}}\n"
            ),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Settings/URP_Desktop.asset.meta"),
            format!("fileFormatVersion: 2\nguid: {pipe_desktop_guid}\n"),
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Settings/Renderer_Desktop.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_RenderingMode: 2\n--- !u!114 &2\nMonoBehaviour:\n  m_Name: ScreenSpaceAmbientOcclusion\n",
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Settings/Renderer_Desktop.asset.meta"),
            format!("fileFormatVersion: 2\nguid: {renderer_desktop_guid}\n"),
        )
        .unwrap();

        // Fallback pipeline referenced only by GraphicsSettings.asset.
        fs::write(
            dir.join("Assets/Settings/URP_Fallback.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_ReflectionProbeBoxProjection: 1\n",
        )
        .unwrap();
        fs::write(
            dir.join("Assets/Settings/URP_Fallback.asset.meta"),
            format!("fileFormatVersion: 2\nguid: {pipe_fallback_guid}\n"),
        )
        .unwrap();

        fs::write(
            dir.join("ProjectSettings/GraphicsSettings.asset"),
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!30 &1\nGraphicsSettings:\n  m_CustomRenderPipeline: {{fileID: 11400000, guid: {pipe_fallback_guid}, type: 2}}\n"
            ),
        )
        .unwrap();
        fs::write(
            dir.join("ProjectSettings/QualitySettings.asset"),
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!47 &1\nQualitySettings:\n  m_CurrentQuality: 1\n  m_QualitySettings:\n  - serializedVersion: 4\n    name: Mobile\n    customRenderPipeline: {{fileID: 11400000, guid: {pipe_mobile_guid}, type: 2}}\n  - serializedVersion: 4\n    name: Desktop\n    customRenderPipeline: {{fileID: 11400000, guid: {pipe_desktop_guid}, type: 2}}\n  - serializedVersion: 4\n    name: FallbackTier\n    customRenderPipeline: {{fileID: 0}}\n  m_PerPlatformDefaultQuality:\n    Android: 0\n    Standalone: 1\n    WebGL: 2\n"
            ),
        )
        .unwrap();

        let project = Project::open(&dir).expect("open temp project");
        let scan = ProjectShaderScan::scan(&project, &[], &[], None, &[], true);

        // Active Standalone tier picks Desktop pipeline + renderer and excludes inactive Mobile GRD/APV.
        assert_eq!(
            active_urp_pipeline_guid(&dir, "desktop").as_deref(),
            Some(pipe_desktop_guid)
        );
        let desktop_profile = detect_urp_precompile_profile_from_assets(
            &project,
            "desktop",
            true,
            &scan.urp_asset_guids,
            &scan.urp_fallback_assets,
        );
        assert!(desktop_profile.forward_plus);
        assert!(desktop_profile.ssao);
        assert!(desktop_profile.reflection_probe_blending);
        assert!(desktop_profile.soft_shadows_high);
        assert!(
            !desktop_profile.gpu_resident_drawer,
            "inactive quality tier GRD must not leak into active Standalone profile"
        );
        assert!(
            !desktop_profile.probe_volumes_l2,
            "inactive quality tier APV L2 must not leak into active Standalone profile"
        );
        assert!(!desktop_profile.reflection_probe_box_projection);

        // Control 1: Android target selects tier 0 (GRD + APV L2 + low soft shadows, no Forward+/SSAO).
        assert_eq!(
            active_urp_pipeline_guid(&dir, "android").as_deref(),
            Some(pipe_mobile_guid)
        );
        let android_profile = detect_urp_precompile_profile_from_assets(
            &project,
            "android",
            true,
            &scan.urp_asset_guids,
            &scan.urp_fallback_assets,
        );
        assert!(android_profile.gpu_resident_drawer);
        assert!(android_profile.probe_volumes_l2);
        assert!(android_profile.soft_shadows_low);
        assert!(!android_profile.forward_plus);
        assert!(!android_profile.ssao);

        // Control 2: Tier with `{fileID: 0}` falls back to GraphicsSettings `m_CustomRenderPipeline`.
        assert_eq!(
            active_urp_pipeline_guid(&dir, "webgl").as_deref(),
            Some(pipe_fallback_guid)
        );
        let webgl_profile = detect_urp_precompile_profile_from_assets(
            &project,
            "webgl",
            true,
            &scan.urp_asset_guids,
            &scan.urp_fallback_assets,
        );
        assert!(webgl_profile.reflection_probe_box_projection);
        assert!(!webgl_profile.gpu_resident_drawer);
        assert!(!webgl_profile.forward_plus);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn urp_2d_light2d_and_universal2d_precompile_variants() {
        let sprite_2d = build_candidate_keyword_sets(
            "Universal Render Pipeline/2D/Sprite-Lit-Default",
            Some("Universal2D"),
            &[vec![]],
            true,
        );
        assert!(sprite_2d.contains(&vec![
            "USE_SHAPE_LIGHT_TYPE_1".to_string(),
            "USE_SHAPE_LIGHT_TYPE_2".to_string(),
            "USE_SHAPE_LIGHT_TYPE_3".to_string(),
        ]));
        assert!(sprite_2d.contains(&vec![
            "USE_SHAPE_LIGHT_TYPE_0".to_string(),
            "USE_SHAPE_LIGHT_TYPE_1".to_string(),
            "USE_SHAPE_LIGHT_TYPE_2".to_string(),
            "USE_SHAPE_LIGHT_TYPE_3".to_string(),
        ]));

        let light_2d = build_candidate_keyword_sets("Hidden/Light2D", None, &[vec![]], true);
        assert!(light_2d.contains(&vec![
            "USE_ADDITIVE_BLENDING".to_string(),
            "USE_SHAPE_LIGHT_TYPE_1".to_string(),
        ]));
        assert!(light_2d.contains(&vec![
            "USE_ADDITIVE_BLENDING".to_string(),
            "USE_SHADOW_MAP".to_string(),
            "USE_SHAPE_LIGHT_TYPE_2".to_string(),
        ]));
        assert!(light_2d.contains(&vec!["USE_VOLUMETRIC".to_string()]));
        assert!(light_2d.contains(&vec![
            "USE_SHADOW_MAP".to_string(),
            "USE_VOLUMETRIC".to_string(),
        ]));
        assert!(light_2d.contains(&vec![
            "USE_NORMAL_MAP".to_string(),
            "USE_SHADOW_MAP".to_string(),
            "USE_VOLUMETRIC".to_string(),
        ]));

        // Control: 3D UniversalForward pass does not receive Universal2D shape-light variants.
        let lit_3d = build_candidate_keyword_sets(
            "Universal Render Pipeline/Lit",
            Some("UniversalForward"),
            &[vec![]],
            true,
        );
        assert!(!lit_3d.contains(&vec!["USE_SHAPE_LIGHT_TYPE_0".to_string()]));
    }

    #[test]
    fn collect_compute_shader_files_includes_generated_shaders_compute() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_precompile_gen_compute_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let assets = dir.join("Assets");
        let gen_dir = dir.join("Library/Unbound/GeneratedShaders");
        fs::create_dir_all(&assets).unwrap();
        fs::create_dir_all(&gen_dir).unwrap();
        fs::create_dir_all(dir.join("Packages")).unwrap();
        fs::write(dir.join("Packages/manifest.json"), "{}\n").unwrap();
        fs::write(
            dir.join("ProjectSettings/ProjectVersion.txt")
                .parent()
                .map(|p| {
                    fs::create_dir_all(p).unwrap();
                    dir.join("ProjectSettings/ProjectVersion.txt")
                })
                .unwrap(),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();

        let comp_path = gen_dir.join("vfx_sim_01.compute");
        let shader_path = gen_dir.join("vfx_out_01.shader");
        fs::write(
            &comp_path,
            "#pragma kernel CSMain\n[numthreads(64,1,1)] void CSMain() {}\n",
        )
        .unwrap();
        fs::write(&shader_path, "Shader \"Hidden/VFX/Test\" {}\n").unwrap();

        let project = Project::open(&dir).expect("open temp project");

        let scan = ProjectShaderScan::scan(&project, &[gen_dir], &[], None, &[], false);
        assert_eq!(scan.compute_files.len(), 1);
        assert_eq!(
            scan.compute_files[0].0,
            "GeneratedShaders/vfx_sim_01.compute"
        );
        assert_eq!(scan.compute_files[0].1, comp_path);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn terrain_shaders_precompile_instanced_variants_and_follow_dependencies() {
        let terrain_fwd = build_candidate_keyword_sets(
            "Universal Render Pipeline/Terrain/Lit",
            Some("UniversalForward"),
            &[],
            true,
        );
        assert!(terrain_fwd.contains(&vec![
            "INSTANCING_ON".to_string(),
            unbound_shaders::GPU_INSTANCING_BATCH.to_string(),
            "_FORWARD_PLUS".to_string(),
            "_MAIN_LIGHT_SHADOWS".to_string(),
            "_MASKMAP".to_string(),
            "_NORMALMAP".to_string(),
            "_REFLECTION_PROBE_BLENDING".to_string(),
            "_SHADOWS_SOFT".to_string(),
            "_TERRAIN_INSTANCED_PERPIXEL_NORMAL".to_string(),
        ]));
        assert!(terrain_fwd.contains(&vec![
            "INSTANCING_ON".to_string(),
            unbound_shaders::MESH_INSTANCE_REPLAY.to_string(),
            "_NORMALMAP".to_string(),
            "_TERRAIN_INSTANCED_PERPIXEL_NORMAL".to_string(),
        ]));
        assert!(terrain_fwd.contains(&vec![
            "INSTANCING_ON".to_string(),
            unbound_shaders::GPU_INSTANCING_BATCH.to_string(),
            "_ALPHATEST_ON".to_string(),
        ]));
        assert!(terrain_fwd.contains(&vec![
            "INSTANCING_ON".to_string(),
            unbound_shaders::GPU_INSTANCING_BATCH.to_string(),
            "_ALPHATEST_ON".to_string(),
            "_TERRAIN_INSTANCED_PERPIXEL_NORMAL".to_string(),
        ]));
        let terrain_shadow = build_candidate_keyword_sets(
            "Universal Render Pipeline/Terrain/Lit",
            Some("ShadowCaster"),
            &[],
            true,
        );
        assert!(terrain_shadow.contains(&vec![
            "INSTANCING_ON".to_string(),
            unbound_shaders::GPU_INSTANCING_BATCH.to_string(),
        ]));
        assert!(terrain_shadow.contains(&vec![
            "INSTANCING_ON".to_string(),
            unbound_shaders::MESH_INSTANCE_REPLAY.to_string(),
        ]));

        // Negative control: non-terrain shaders do not receive terrain feature bases or instanced
        // terrain keyword cross-products.
        let unlit = build_candidate_keyword_sets(
            "Universal Render Pipeline/Unlit",
            Some("UniversalForward"),
            &[],
            true,
        );
        assert!(!unlit.iter().any(|s| {
            s.iter()
                .any(|k| k == "_TERRAIN_INSTANCED_PERPIXEL_NORMAL" || k == "INSTANCING_ON")
        }));

        // Dependency closure follows AddPassShader / BaseMapShader / BaseMapGenShader.
        let dir = std::env::temp_dir().join(format!(
            "unbound_terrain_dep_closure_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("Main.shader"),
            r#"Shader "Test/TerrainMain" {
                SubShader { Pass { } }
                Dependency "AddPassShader" = "Hidden/Test/TerrainAdd"
                Dependency "BaseMapShader" = "Hidden/Test/TerrainBase"
            }"#,
        )
        .unwrap();
        fs::write(
            dir.join("Add.shader"),
            r#"Shader "Hidden/Test/TerrainAdd" { SubShader { Pass { } } }"#,
        )
        .unwrap();
        fs::write(
            dir.join("Base.shader"),
            r#"Shader "Hidden/Test/TerrainBase" { SubShader { Pass { } } }"#,
        )
        .unwrap();

        let mut index = ShaderIndex::scan_for(&[dir.clone()], Some(SelectionRules::Unity6000_0));
        let seed: BTreeSet<String> = ["Test/TerrainMain".to_string()].into_iter().collect();
        let closed = expand_shader_closure(
            &mut index,
            &seed,
            "",
            GraphicsDevice::Vulkan,
            Some(SelectionRules::Unity6000_0),
        );
        assert!(closed.contains("Test/TerrainMain"));
        assert!(closed.contains("Hidden/Test/TerrainAdd"));
        assert!(closed.contains("Hidden/Test/TerrainBase"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn urp_forward_transparent_precompiles_additional_lights_lightmaps_and_renamed_ssao() {
        // Detect per-pixel additional lights, additional light shadows, and renamed SSAO features
        // (both by feature name substring and by URP's SSAO script GUID / AOMethod settings).
        let mut profile = UrpPrecompileProfile::default();
        profile.scan_yaml_text(
            "m_AdditionalLightsRenderingMode: 1\n\
             m_AdditionalLightShadowsSupported: 1\n\
             m_ReflectionProbeBlending: 1\n\
             m_SoftShadowsSupported: 1\n\
             m_SoftShadowQuality: 3\n\
             m_RenderingMode: 1\n\
             m_Name: NewScreenSpaceAmbientOcclusion\n",
        );
        assert!(profile.additional_lights);
        assert!(profile.additional_light_shadows);
        assert!(profile.deferred);
        assert!(profile.reflection_probe_blending);
        assert!(profile.soft_shadows_high);
        assert!(profile.ssao);
        assert!(!profile.forward_plus);

        // Control: renamed feature without "ScreenSpaceAmbientOcclusion" in m_Name is still
        // detected via Unity or Unbound URP's ScreenSpaceAmbientOcclusion script GUID.
        for guid in [UNITY_URP_SSAO_SCRIPT_GUID, UNBOUND_URP_SSAO_SCRIPT_GUID] {
            let mut guid_profile = UrpPrecompileProfile::default();
            guid_profile.scan_yaml_text(&format!(
                "m_Script: {{fileID: 11500000, guid: {guid}, type: 3}}\n\
                 m_Name: CustomAmbientOcclusion\n"
            ));
            assert!(guid_profile.ssao, "expected SSAO detection for guid {guid}");
        }

        // Negative control: disabled additional lights & unrelated renderer feature stay false.
        let mut disabled_profile = UrpPrecompileProfile::default();
        disabled_profile.scan_yaml_text(
            "m_AdditionalLightsRenderingMode: 0\n\
             m_AdditionalLightShadowsSupported: 0\n\
             m_Name: RenderObjectsFeature\n",
        );
        assert!(!disabled_profile.additional_lights);
        assert!(!disabled_profile.additional_light_shadows);
        assert!(!disabled_profile.ssao);

        // Transparent URP/Lit rendered in UniversalForward on a Deferred + SSAO + ReflectionProbe
        // pipeline must precompile the exact combination including LIGHTMAP_ON,
        // DIRLIGHTMAP_COMBINED, _ADDITIONAL_LIGHTS, _ADDITIONAL_LIGHT_SHADOWS, and
        // _SCREEN_SPACE_OCCLUSION so punctual lights & emissive/lit transparent halos are never
        // dropped by variant fallback.
        let transparent_glass = vec![
            "_ALPHAPREMULTIPLY_ON".to_string(),
            "_METALLICSPECGLOSSMAP".to_string(),
            "_NORMALMAP".to_string(),
            "_OCCLUSIONMAP".to_string(),
            "_SURFACE_TYPE_TRANSPARENT".to_string(),
        ];
        let candidates = build_candidate_keyword_sets_with_profile(
            "Universal Render Pipeline/Lit",
            Some("UniversalForward"),
            std::slice::from_ref(&transparent_glass),
            true,
            profile,
            false,
        );
        let mut expected = vec![
            "DIRLIGHTMAP_COMBINED".to_string(),
            "LIGHTMAP_ON".to_string(),
            "_ADDITIONAL_LIGHTS".to_string(),
            "_ADDITIONAL_LIGHT_SHADOWS".to_string(),
            "_ALPHAPREMULTIPLY_ON".to_string(),
            "_MAIN_LIGHT_SHADOWS".to_string(),
            "_METALLICSPECGLOSSMAP".to_string(),
            "_NORMALMAP".to_string(),
            "_OCCLUSIONMAP".to_string(),
            "_REFLECTION_PROBE_BLENDING".to_string(),
            "_SCREEN_SPACE_OCCLUSION".to_string(),
            "_SHADOWS_SOFT".to_string(),
            "_SURFACE_TYPE_TRANSPARENT".to_string(),
        ];
        expected.sort();
        assert!(
            candidates.contains(&expected),
            "expected exact UniversalForward transparent additional-light + lightmap + SSAO variant"
        );

        // SSAO-off control: when SSAO is present in the asset but inactive at runtime,
        // transparent UniversalForward must still match additional lights + lightmaps without
        // `_SCREEN_SPACE_OCCLUSION`.
        let mut expected_no_ssao: Vec<String> = expected
            .iter()
            .filter(|k| k.as_str() != "_SCREEN_SPACE_OCCLUSION")
            .cloned()
            .collect();
        expected_no_ssao.sort();
        assert!(
            candidates.contains(&expected_no_ssao),
            "expected SSAO-off UniversalForward transparent additional-light + lightmap variant"
        );

        // GBuffer SSAO control: UniversalGBuffer retains `_SCREEN_SPACE_OCCLUSION` candidates for
        // shaders whose GBuffer pass samples SSAO directly.
        let opaque_lit = vec!["_NORMALMAP".to_string()];
        let gbuffer_candidates = build_candidate_keyword_sets_with_profile(
            "Universal Render Pipeline/Lit",
            Some("UniversalGBuffer"),
            std::slice::from_ref(&opaque_lit),
            true,
            profile,
            false,
        );
        assert!(
            gbuffer_candidates
                .iter()
                .any(|set| set.iter().any(|k| k == "_SCREEN_SPACE_OCCLUSION")),
            "UniversalGBuffer must retain _SCREEN_SPACE_OCCLUSION candidates when profile.ssao is true"
        );

        // Control: Opaque URP/Lit in a deferred-only profile renders via UniversalGBuffer rather
        // than UniversalForward, so opaque UniversalForward does not get the profile-driven
        // directional-lightmap + SSAO + additional-light-shadow cross-product.
        let opaque_candidates = build_candidate_keyword_sets_with_profile(
            "Universal Render Pipeline/Lit",
            Some("UniversalForward"),
            std::slice::from_ref(&opaque_lit),
            true,
            profile,
            false,
        );
        assert!(
            !opaque_candidates.iter().any(|set| {
                set.iter().any(|k| k == "DIRLIGHTMAP_COMBINED")
                    && set.iter().any(|k| k == "_ADDITIONAL_LIGHT_SHADOWS")
                    && set.iter().any(|k| k == "_SCREEN_SPACE_OCCLUSION")
            }),
            "Deferred-only opaque UniversalForward must not emit DIRLIGHTMAP_COMBINED + SSAO + _ADDITIONAL_LIGHT_SHADOWS bloat"
        );

        // Mixed renderer control: a pipeline with both Deferred and Forward renderers must retain
        // opaque UniversalForward SSAO + additional-light + lightmap variants.
        let mut mixed_profile = profile;
        mixed_profile.scan_yaml_text("m_RenderingMode: 0\n");
        assert!(mixed_profile.forward && mixed_profile.deferred);
        let mixed_opaque = build_candidate_keyword_sets_with_profile(
            "Universal Render Pipeline/Lit",
            Some("UniversalForward"),
            std::slice::from_ref(&opaque_lit),
            true,
            mixed_profile,
            false,
        );
        assert!(
            mixed_opaque.iter().any(|set| {
                set.iter().any(|k| k == "DIRLIGHTMAP_COMBINED")
                    && set.iter().any(|k| k == "_ADDITIONAL_LIGHT_SHADOWS")
                    && set.iter().any(|k| k == "_SCREEN_SPACE_OCCLUSION")
            }),
            "Mixed Deferred+Forward profile must retain opaque UniversalForward SSAO + additional-light + lightmap variants"
        );

        // Control: Forward+ pipelines evaluate punctual lights via `_FORWARD_PLUS` rather than
        // `_ADDITIONAL_LIGHTS`, so active_profile_extras must not emit `_FORWARD_PLUS` +
        // `_ADDITIONAL_LIGHT_SHADOWS` bloat.
        let mut fplus_profile = profile;
        fplus_profile.deferred = false;
        fplus_profile.forward_plus = true;
        let fplus_candidates = build_candidate_keyword_sets_with_profile(
            "Universal Render Pipeline/Lit",
            Some("UniversalForward"),
            std::slice::from_ref(&transparent_glass),
            true,
            fplus_profile,
            false,
        );
        assert!(
            !fplus_candidates.iter().any(|set| {
                set.iter().any(|k| k == "_FORWARD_PLUS")
                    && set.iter().any(|k| k == "_ADDITIONAL_LIGHT_SHADOWS")
            }),
            "Forward+ profile must not cross-product _FORWARD_PLUS with _ADDITIONAL_LIGHT_SHADOWS"
        );
    }

    #[test]
    fn player_release_profile_optimizes_runtime_shader_translation_crates() {
        // Standalone `unbound-player` translates precompiled WGSL and VFX compute kernels to
        // native GPU shaders at runtime via wgpu + naga. Leaving those crates on global
        // `opt-level = "z"` causes 15x-50x shader creation stalls across consecutive frames,
        // stalling time-bounded startup fades and transitions.
        let manifest_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("workspace root")
            .join("Cargo.toml");
        let text = fs::read_to_string(&manifest_path).expect("read workspace Cargo.toml");

        let mut sections: HashMap<String, String> = HashMap::new();
        let mut current: Option<String> = None;
        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.starts_with('[') && line.ends_with(']') {
                current = Some(line[1..line.len() - 1].trim().to_string());
            } else if let Some(sec) = &current
                && let Some((k, v)) = line.split_once('=')
                && k.trim() == "opt-level"
            {
                let value = v.split('#').next().unwrap_or(v).trim().trim_matches('"');
                sections.insert(sec.clone(), value.to_string());
            }
        }

        for pkg in [
            "naga",
            "naga-types",
            "wgpu",
            "wgpu-core",
            "wgpu-hal",
            "wgpu-naga-bridge",
            "unbound-shaders",
        ] {
            let section = format!("profile.player-release.package.{pkg}");
            let opt = sections.get(&section).map(String::as_str);
            assert!(
                matches!(opt, Some("2" | "3")),
                "[{section}] must set opt-level = 2 or 3 (got {opt:?}) so standalone runtime shader/compute compilation does not stall frame loops"
            );
        }
    }

    #[derive(Clone, Default)]
    struct CapturedTracingEvents(std::sync::Arc<std::sync::Mutex<Vec<(tracing::Level, String)>>>);

    impl CapturedTracingEvents {
        fn at_level(&self, level: tracing::Level) -> Vec<String> {
            self.0
                .lock()
                .unwrap()
                .iter()
                .filter(|(lvl, _)| *lvl == level)
                .map(|(_, msg)| msg.clone())
                .collect()
        }
    }

    struct TracingMessageVisitor(String);

    impl tracing::field::Visit for TracingMessageVisitor {
        fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
            if field.name() == "message" {
                self.0 = value.to_string();
            }
        }

        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            if field.name() == "message" {
                self.0 = format!("{value:?}");
            }
        }
    }

    impl tracing::Subscriber for CapturedTracingEvents {
        fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

        fn event(&self, event: &tracing::Event<'_>) {
            let mut visitor = TracingMessageVisitor(String::new());
            event.record(&mut visitor);
            self.0
                .lock()
                .unwrap()
                .push((*event.metadata().level(), visitor.0));
        }

        fn enter(&self, _span: &tracing::span::Id) {}

        fn exit(&self, _span: &tracing::span::Id) {}
    }

    #[test]
    fn is_project_or_generated_shader_matches_assets_and_generated_shaders_only() {
        let tmp = std::env::temp_dir().join(format!(
            "unbound_precompile_classify_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let project_root = tmp.join("Project");
        let assets_root = project_root.join("Assets");
        let default_unbound_dir = unbound_project::unbound_dir_at(&project_root, None);
        let default_generated_root =
            unbound_shaders::shaderlab::generated_shaders_in(&default_unbound_dir);

        assert!(is_project_or_generated_shader(
            &assets_root.join("Shaders/Custom.shader"),
            &assets_root,
            &default_generated_root,
        ));
        assert!(is_project_or_generated_shader(
            &default_generated_root.join("Graph_01.shader"),
            &assets_root,
            &default_generated_root,
        ));
        assert!(is_project_or_generated_shader(
            &default_generated_root.join("Sub/Graph_02.shader"),
            &assets_root,
            &default_generated_root,
        ));
        assert!(!is_project_or_generated_shader(
            &project_root.join("Packages/com.unity.render-pipelines.universal/Shaders/Lit.shader"),
            &assets_root,
            &default_generated_root,
        ));
        assert!(!is_project_or_generated_shader(
            &project_root
                .join("Packages/com.unbound.render-pipelines.universal/Shaders/Lit.shader"),
            &assets_root,
            &default_generated_root,
        ));
        assert!(!is_project_or_generated_shader(
            &default_unbound_dir.join("Imports/Other.shader"),
            &assets_root,
            &default_generated_root,
        ));
        assert!(!is_project_or_generated_shader(
            &project_root.join("AssetsExtra/Custom.shader"),
            &assets_root,
            &default_generated_root,
        ));
        assert!(!is_project_or_generated_shader(
            &default_unbound_dir.join("GeneratedShadersExtra/Graph.shader"),
            &assets_root,
            &default_generated_root,
        ));
        assert!(!is_project_or_generated_shader(
            &assets_root.join("Shaders/Custom.shader"),
            Path::new(""),
            Path::new(""),
        ));

        // Custom relative `--project-data` path.
        let rel_unbound_dir =
            unbound_project::unbound_dir_at(&project_root, Some(Path::new("CustomProjectData")));
        let rel_generated_root = unbound_shaders::shaderlab::generated_shaders_in(&rel_unbound_dir);
        assert!(is_project_or_generated_shader(
            &rel_generated_root.join("CustomGraph.shader"),
            &assets_root,
            &rel_generated_root,
        ));
        assert!(!is_project_or_generated_shader(
            &default_generated_root.join("CustomGraph.shader"),
            &assets_root,
            &rel_generated_root,
        ));
        assert!(!is_project_or_generated_shader(
            &project_root.join("Packages/com.unity.test/Pkg.shader"),
            &assets_root,
            &rel_generated_root,
        ));

        // Custom absolute `--project-data` path.
        let abs_data = tmp.join("ExternalProjectData");
        let abs_unbound_dir =
            unbound_project::unbound_dir_at(&project_root, Some(abs_data.as_path()));
        let abs_generated_root = unbound_shaders::shaderlab::generated_shaders_in(&abs_unbound_dir);
        assert!(is_project_or_generated_shader(
            &abs_generated_root.join("ExternalGraph.shader"),
            &assets_root,
            &abs_generated_root,
        ));
        assert!(!is_project_or_generated_shader(
            &default_generated_root.join("ExternalGraph.shader"),
            &assets_root,
            &abs_generated_root,
        ));
        assert!(!is_project_or_generated_shader(
            &project_root.join("Packages/com.unity.test/Pkg.shader"),
            &assets_root,
            &abs_generated_root,
        ));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn compile_job_variants_warns_for_generated_shaders_and_zero_variant_failures_but_not_packages()
    {
        let tmp = std::env::temp_dir().join(format!(
            "unbound_precompile_warn_diag_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let project_root = tmp.join("Project");
        let assets_root = project_root.join("Assets");
        let pkg_root = project_root.join("Packages/com.unity.test");
        let custom_unbound_dir =
            unbound_project::unbound_dir_at(&project_root, Some(Path::new("CustomData")));
        let generated_root = unbound_shaders::shaderlab::generated_shaders_in(&custom_unbound_dir);
        fs::create_dir_all(&assets_root).unwrap();
        fs::create_dir_all(&pkg_root).unwrap();
        fs::create_dir_all(&generated_root).unwrap();

        let settings = Settings {
            unity_version: 6000071,
            device: GraphicsDevice::Metal,
            ..Default::default()
        };
        let mut compiler = ShaderCompiler::new(settings).unwrap();

        let make_job = |name: &str, file: PathBuf, source: &str, candidates: Vec<Vec<String>>| {
            PassCompileJob {
                shader_name: name.to_string(),
                program_key: program_key(false, source),
                program: Program {
                    file,
                    source: source.to_string(),
                    cg: false,
                    light_mode: None,
                },
                linear: true,
                candidate_keyword_sets: candidates,
            }
        };

        // 1. Pragma read failure (missing #include): WARN for GeneratedShaders, no WARN for Packages.
        let pragma_fail_src = r#"
            #pragma vertex vert
            #pragma fragment frag
            #include "DefinitelyMissingInclude_ShaderPrecompileTest.hlsl"
            float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
            float4 frag() : SV_Target { return float4(1, 0, 1, 1); }
        "#;
        let gen_pragma_path = generated_root.join("BrokenPragma.shader");
        let gen_pragma_job = make_job(
            "Shader Graphs/BrokenPragma",
            gen_pragma_path.clone(),
            pragma_fail_src,
            vec![Vec::new()],
        );
        let gen_pragma_events = CapturedTracingEvents::default();
        let gen_pragma_variants =
            tracing::subscriber::with_default(gen_pragma_events.clone(), || {
                compile_job_variants(
                    &mut compiler,
                    &gen_pragma_job,
                    &assets_root,
                    &generated_root,
                )
            });
        assert!(gen_pragma_variants.is_empty());
        let gen_pragma_warns = gen_pragma_events.at_level(tracing::Level::WARN);
        assert!(
            gen_pragma_warns.iter().any(|w| {
                w.contains("failed reading pragmas for project shader")
                    && w.contains("Shader Graphs/BrokenPragma")
                    && w.contains(&gen_pragma_path.display().to_string())
            }),
            "expected pragma WARN for GeneratedShaders shader, got: {gen_pragma_warns:?}"
        );

        let pkg_pragma_job = make_job(
            "Hidden/Pkg/BrokenPragma",
            pkg_root.join("BrokenPragma.shader"),
            pragma_fail_src,
            vec![Vec::new()],
        );
        let pkg_pragma_events = CapturedTracingEvents::default();
        let pkg_pragma_variants =
            tracing::subscriber::with_default(pkg_pragma_events.clone(), || {
                compile_job_variants(
                    &mut compiler,
                    &pkg_pragma_job,
                    &assets_root,
                    &generated_root,
                )
            });
        assert!(pkg_pragma_variants.is_empty());
        assert!(
            pkg_pragma_events.at_level(tracing::Level::WARN).is_empty(),
            "package shader pragma failure must not emit WARN, got: {:?}",
            pkg_pragma_events.at_level(tracing::Level::WARN)
        );
        assert!(
            pkg_pragma_events
                .at_level(tracing::Level::DEBUG)
                .iter()
                .any(|d| d.contains("failed reading pragmas")
                    && d.contains("Hidden/Pkg/BrokenPragma")),
            "expected package shader pragma failure at DEBUG"
        );

        // 2. Unsupported pragma (#pragma raytracing): WARN for GeneratedShaders, no WARN for Packages.
        let unsupported_src = r#"
            #pragma vertex vert
            #pragma raytracing test
            #pragma fragment frag
            float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
            float4 frag() : SV_Target { return float4(1, 1, 1, 1); }
        "#;
        let gen_unsup_path = generated_root.join("UnsupportedRaytracing.shader");
        let gen_unsup_job = make_job(
            "Shader Graphs/UnsupportedRaytracing",
            gen_unsup_path.clone(),
            unsupported_src,
            vec![Vec::new()],
        );
        let gen_unsup_events = CapturedTracingEvents::default();
        let gen_unsup_variants =
            tracing::subscriber::with_default(gen_unsup_events.clone(), || {
                compile_job_variants(&mut compiler, &gen_unsup_job, &assets_root, &generated_root)
            });
        assert!(gen_unsup_variants.is_empty());
        let gen_unsup_warns = gen_unsup_events.at_level(tracing::Level::WARN);
        assert!(
            gen_unsup_warns.iter().any(|w| {
                w.contains("skipping unsupported project shader")
                    && w.contains("Shader Graphs/UnsupportedRaytracing")
                    && w.contains(&gen_unsup_path.display().to_string())
                    && w.contains("#pragma raytracing")
            }),
            "expected unsupported WARN for GeneratedShaders shader, got: {gen_unsup_warns:?}"
        );

        let pkg_unsup_job = make_job(
            "Hidden/Pkg/UnsupportedRaytracing",
            pkg_root.join("UnsupportedRaytracing.shader"),
            unsupported_src,
            vec![Vec::new()],
        );
        let pkg_unsup_events = CapturedTracingEvents::default();
        let pkg_unsup_variants =
            tracing::subscriber::with_default(pkg_unsup_events.clone(), || {
                compile_job_variants(&mut compiler, &pkg_unsup_job, &assets_root, &generated_root)
            });
        assert!(pkg_unsup_variants.is_empty());
        assert!(
            pkg_unsup_events.at_level(tracing::Level::WARN).is_empty(),
            "package shader unsupported pragma must not emit WARN, got: {:?}",
            pkg_unsup_events.at_level(tracing::Level::WARN)
        );
        assert!(
            pkg_unsup_events
                .at_level(tracing::Level::DEBUG)
                .iter()
                .any(|d| d.contains("skipping unsupported shader")
                    && d.contains("Hidden/Pkg/UnsupportedRaytracing")),
            "expected package shader unsupported pragma at DEBUG"
        );

        // 3. Base variant compile failure (selected.is_empty()) in GeneratedShaders vs Packages.
        let broken_base_src = r#"
            #pragma vertex vert
            #pragma fragment frag
            struct appdata { float4 vertex : POSITION; };
            struct v2f { float4 pos : SV_POSITION; };
            v2f vert(appdata v) { v2f o; o.pos = v.vertex; return o; }
            float4 frag(v2f i) : SV_Target { return undefined_base_compile_symbol; }
        "#;
        let gen_base_path = generated_root.join("BrokenBase.shader");
        let gen_base_job = make_job(
            "Shader Graphs/BrokenBase",
            gen_base_path.clone(),
            broken_base_src,
            vec![Vec::new()],
        );
        let gen_base_events = CapturedTracingEvents::default();
        let gen_base_variants = tracing::subscriber::with_default(gen_base_events.clone(), || {
            compile_job_variants(&mut compiler, &gen_base_job, &assets_root, &generated_root)
        });
        assert!(gen_base_variants.is_empty());
        let gen_base_warns = gen_base_events.at_level(tracing::Level::WARN);
        assert!(
            gen_base_warns.iter().any(|w| {
                w.contains("base variant")
                    && w.contains("Shader Graphs/BrokenBase")
                    && w.contains(&gen_base_path.display().to_string())
            }),
            "expected base-variant WARN for GeneratedShaders shader, got: {gen_base_warns:?}"
        );
        assert!(
            gen_base_warns.iter().any(|w| {
                w.contains("produced 0 compiled variants")
                    && w.contains("1 attempted")
                    && w.contains("Shader Graphs/BrokenBase")
                    && w.contains(&gen_base_path.display().to_string())
            }),
            "expected zero-variant WARN for GeneratedShaders base failure, got: {gen_base_warns:?}"
        );

        let pkg_base_job = make_job(
            "Hidden/Pkg/BrokenBase",
            pkg_root.join("BrokenBase.shader"),
            broken_base_src,
            vec![Vec::new()],
        );
        let pkg_base_events = CapturedTracingEvents::default();
        let pkg_base_variants = tracing::subscriber::with_default(pkg_base_events.clone(), || {
            compile_job_variants(&mut compiler, &pkg_base_job, &assets_root, &generated_root)
        });
        assert!(pkg_base_variants.is_empty());
        assert!(
            pkg_base_events.at_level(tracing::Level::WARN).is_empty(),
            "package shader compile failure must not emit WARN, got: {:?}",
            pkg_base_events.at_level(tracing::Level::WARN)
        );
        assert!(
            pkg_base_events
                .at_level(tracing::Level::DEBUG)
                .iter()
                .any(|d| d.contains("precompile skip") && d.contains("Hidden/Pkg/BrokenBase")),
            "expected package shader compile failure at DEBUG"
        );

        // 4. Mandatory non-empty keyword variants all fail (selected is never empty -> 0 variants).
        let broken_mandatory_kw_src = r#"
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile MODE_ALPHA MODE_BETA
            struct appdata { float4 vertex : POSITION; };
            struct v2f { float4 pos : SV_POSITION; };
            v2f vert(appdata v) { v2f o; o.pos = v.vertex; return o; }
            float4 frag(v2f i) : SV_Target { return undefined_mandatory_kw_symbol; }
        "#;
        let gen_kw_path = generated_root.join("BrokenMandatoryKw.shader");
        let gen_kw_job = make_job(
            "Shader Graphs/BrokenMandatoryKw",
            gen_kw_path.clone(),
            broken_mandatory_kw_src,
            vec![Vec::new(), vec!["MODE_BETA".to_string()]],
        );
        let gen_kw_events = CapturedTracingEvents::default();
        let gen_kw_variants = tracing::subscriber::with_default(gen_kw_events.clone(), || {
            compile_job_variants(&mut compiler, &gen_kw_job, &assets_root, &generated_root)
        });
        assert!(gen_kw_variants.is_empty());
        let gen_kw_warns = gen_kw_events.at_level(tracing::Level::WARN);
        assert!(
            gen_kw_warns.iter().any(|w| {
                w.contains("produced 0 compiled variants")
                    && w.contains("2 attempted")
                    && w.contains("Shader Graphs/BrokenMandatoryKw")
                    && w.contains(&gen_kw_path.display().to_string())
                    && w.contains("MODE_ALPHA")
            }),
            "expected zero-variant WARN for mandatory-keyword GeneratedShaders failure, got: {gen_kw_warns:?}"
        );
        assert!(
            !gen_kw_warns.iter().any(|w| w.contains("base variant")),
            "mandatory-keyword shader has no empty keyword variant, should not emit base-variant WARN: {gen_kw_warns:?}"
        );

        // Same mandatory-keyword zero-variant failure under Assets/ must also emit WARN.
        let asset_kw_path = assets_root.join("Shaders/BrokenMandatoryKw.shader");
        let asset_kw_job = make_job(
            "Custom/BrokenMandatoryKw",
            asset_kw_path.clone(),
            broken_mandatory_kw_src,
            vec![Vec::new(), vec!["MODE_BETA".to_string()]],
        );
        let asset_kw_events = CapturedTracingEvents::default();
        let asset_kw_variants = tracing::subscriber::with_default(asset_kw_events.clone(), || {
            compile_job_variants(&mut compiler, &asset_kw_job, &assets_root, &generated_root)
        });
        assert!(asset_kw_variants.is_empty());
        let asset_kw_warns = asset_kw_events.at_level(tracing::Level::WARN);
        assert!(
            asset_kw_warns.iter().any(|w| {
                w.contains("produced 0 compiled variants")
                    && w.contains("2 attempted")
                    && w.contains("Custom/BrokenMandatoryKw")
                    && w.contains(&asset_kw_path.display().to_string())
            }),
            "expected zero-variant WARN for Assets mandatory-keyword failure, got: {asset_kw_warns:?}"
        );

        // Control: same mandatory-keyword failure under Packages/ must stay silent at WARN.
        let pkg_kw_job = make_job(
            "Hidden/Pkg/BrokenMandatoryKw",
            pkg_root.join("BrokenMandatoryKw.shader"),
            broken_mandatory_kw_src,
            vec![Vec::new(), vec!["MODE_BETA".to_string()]],
        );
        let pkg_kw_events = CapturedTracingEvents::default();
        let pkg_kw_variants = tracing::subscriber::with_default(pkg_kw_events.clone(), || {
            compile_job_variants(&mut compiler, &pkg_kw_job, &assets_root, &generated_root)
        });
        assert!(pkg_kw_variants.is_empty());
        assert!(
            pkg_kw_events.at_level(tracing::Level::WARN).is_empty(),
            "package shader zero-variant failure must not emit WARN, got: {:?}",
            pkg_kw_events.at_level(tracing::Level::WARN)
        );

        // 5. Control: partial success on mandatory non-empty keywords compiles 1 variant with no WARN.
        let partial_ok_src = r#"
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile MODE_OK MODE_BROKEN
            struct appdata { float4 vertex : POSITION; };
            struct v2f { float4 pos : SV_POSITION; };
            v2f vert(appdata v) { v2f o; o.pos = v.vertex; return o; }
            float4 frag(v2f i) : SV_Target {
                #ifdef MODE_BROKEN
                return undefined_broken_branch_symbol;
                #else
                return float4(0.25, 0.5, 0.75, 1.0);
                #endif
            }
        "#;
        let partial_job = make_job(
            "Shader Graphs/PartialOk",
            generated_root.join("PartialOk.shader"),
            partial_ok_src,
            vec![Vec::new(), vec!["MODE_BROKEN".to_string()]],
        );
        let partial_events = CapturedTracingEvents::default();
        let partial_variants = tracing::subscriber::with_default(partial_events.clone(), || {
            compile_job_variants(&mut compiler, &partial_job, &assets_root, &generated_root)
        });
        assert_eq!(
            partial_variants.len(),
            1,
            "expected MODE_OK variant to compile"
        );
        assert!(
            partial_events.at_level(tracing::Level::WARN).is_empty(),
            "partial success with non-empty keywords must not emit WARN, got: {:?}",
            partial_events.at_level(tracing::Level::WARN)
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn unity_version_macro_and_selection_rules_match_compat_family() {
        use unbound_compat::UnityVersion;

        assert_eq!(
            unbound_runtime::shader_declarations::unity_version_macro(UnityVersion::new(
                2022, 3, 40
            )),
            202_239
        );
        assert_eq!(
            unbound_runtime::shader_declarations::unity_version_macro(UnityVersion::new(
                6000, 0, 5
            )),
            60_000_005
        );
        assert_eq!(
            unbound_runtime::shader_declarations::unity_version_macro(UnityVersion::new(
                6000, 0, 71
            )),
            60_000_071
        );
        assert_eq!(
            unbound_runtime::shader_declarations::unity_version_macro(UnityVersion::new(
                6000, 1, 0
            )),
            60_010_000
        );

        assert_eq!(
            selection_rules_for_release(UnityVersion::new(6000, 0, 71)),
            Some(SelectionRules::Unity6000_0)
        );
        assert_eq!(
            selection_rules_for_release(UnityVersion::new(6000, 0, 5)),
            Some(SelectionRules::Unity6000_0)
        );
        assert_eq!(
            selection_rules_for_release(UnityVersion::new(6000, 3, 0)),
            None
        );
    }

    #[test]
    fn single_walk_project_shader_scan_matches_individual_collectors() {
        let tmp = std::env::temp_dir().join(format!(
            "unbound_single_walk_shader_scan_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("Assets/Shaders")).unwrap();
        fs::create_dir_all(tmp.join("Assets/Editor")).unwrap();
        fs::create_dir_all(tmp.join("Assets/Materials")).unwrap();
        fs::create_dir_all(tmp.join("Packages/com.example.pkg/Resources")).unwrap();
        fs::create_dir_all(tmp.join("Packages/com.example.pkg/Editor/Resources")).unwrap();
        fs::create_dir_all(tmp.join("Modules")).unwrap();
        fs::create_dir_all(tmp.join("ProjectSettings")).unwrap();
        fs::write(
            tmp.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            tmp.join("Packages/com.example.pkg/package.json"),
            r#"{"name":"com.example.pkg","version":"1.0.0"}"#,
        )
        .unwrap();
        fs::write(
            tmp.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.example.pkg":"file:com.example.pkg"}}"#,
        )
        .unwrap();

        fs::write(
            tmp.join("Assets/Shaders/Custom.shader"),
            r#"Shader "Custom/TestOne" { SubShader { Pass {} } }"#,
        )
        .unwrap();
        fs::write(
            tmp.join("Assets/Shaders/Custom.shader.meta"),
            "fileFormatVersion: 2\nguid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n",
        )
        .unwrap();
        fs::write(tmp.join("Assets/Shaders/Common.hlsl"), "// include\n").unwrap();
        fs::write(tmp.join("Modules/Extra.cginc"), "// project root include\n").unwrap();
        fs::write(
            tmp.join("Assets/Shaders/Sim.compute"),
            "#pragma kernel CSMain\n[numthreads(1,1,1)] void CSMain() {}\n",
        )
        .unwrap();
        fs::write(
            tmp.join("Assets/Editor/Ignored.compute"),
            "#pragma kernel CSMain\n",
        )
        .unwrap();
        fs::write(
            tmp.join("Packages/com.example.pkg/Resources/PkgRes.shader"),
            r#"Shader "Pkg/RuntimeRes" { SubShader { Pass {} } }"#,
        )
        .unwrap();
        fs::write(
            tmp.join("Packages/com.example.pkg/Resources/PkgRes.shader.meta"),
            "fileFormatVersion: 2\nguid: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\n",
        )
        .unwrap();
        fs::write(
            tmp.join("Packages/com.example.pkg/Editor/Resources/EdOnly.shader"),
            r#"Shader "Pkg/EditorOnly" { SubShader { Pass {} } }"#,
        )
        .unwrap();
        fs::write(
            tmp.join("Assets/Materials/M.mat"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!21 &2100000\nMaterial:\n  m_Name: M\n  m_Shader: {fileID: 4800000, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}\n  m_ValidKeywords: [_FOO]\n  m_EnableInstancingVariants: 1\n",
        )
        .unwrap();

        let project = Project::open_with_options(
            &tmp,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();
        let gen_dir = tmp.join("Library/Unbound/GeneratedShaders");
        fs::create_dir_all(&gen_dir).unwrap();
        fs::write(gen_dir.join("Gen.compute"), "#pragma kernel CSGen\n").unwrap();

        let scan = ProjectShaderScan::scan(
            &project,
            std::slice::from_ref(&gen_dir),
            &[],
            None,
            &[],
            false,
        );

        assert_eq!(
            scan.guid_to_shader_name
                .get("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
                .map(String::as_str),
            Some("Custom/TestOne")
        );
        assert_eq!(
            scan.guid_to_shader_name
                .get("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
                .map(String::as_str),
            Some("Pkg/RuntimeRes")
        );
        assert!(scan.wanted_shader_names.contains("Custom/TestOne"));
        assert!(scan.wanted_shader_names.contains("Pkg/RuntimeRes"));
        assert!(!scan.wanted_shader_names.contains("Pkg/EditorOnly"));

        let expected_common = fs::canonicalize(tmp.join("Assets/Shaders/Common.hlsl"))
            .unwrap_or_else(|_| tmp.join("Assets/Shaders/Common.hlsl"));
        let expected_extra = fs::canonicalize(tmp.join("Modules/Extra.cginc"))
            .unwrap_or_else(|_| tmp.join("Modules/Extra.cginc"));
        assert!(scan.include_files.values().any(|p| p == &expected_common));
        assert!(scan.include_files.values().any(|p| p == &expected_extra));

        let compute_keys: Vec<&str> = scan
            .compute_files
            .iter()
            .map(|(k, _, _)| k.as_str())
            .collect();
        assert_eq!(
            compute_keys,
            vec!["Assets/Shaders/Sim.compute", "GeneratedShaders/Gen.compute"],
            "Editor/Ignored.compute must be excluded while Assets and GeneratedShaders compute files are kept"
        );

        let (mat_usage, instanced) = harvest_material_keywords_from_paths(
            &scan.material_files,
            &scan.guid_to_shader_name,
            &HashMap::new(),
        );
        assert!(mat_usage.contains_key("Custom/TestOne"));
        assert!(instanced.contains("Custom/TestOne"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn project_shader_scan_direct_unbound_virtual_alias_and_controls() {
        let tmp = std::env::temp_dir().join(format!(
            "unbound-shader-scan-direct-alias-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let root = tmp.join("Project");
        let unbound_core = tmp.join("store/com.unbound.render-pipelines.core");
        let unity_core = tmp.join("cache/com.unity.render-pipelines.core");
        fs::create_dir_all(root.join("Assets")).unwrap();
        fs::create_dir_all(unbound_core.join("Shaders")).unwrap();
        fs::create_dir_all(unity_core.join("Shaders")).unwrap();
        fs::write(
            unbound_core.join("Shaders/CoreHelper.compute"),
            "// unbound\n#pragma kernel CSMain\n",
        )
        .unwrap();
        fs::write(
            unbound_core.join("Shaders/OnlyInUnbound.compute"),
            "// only-unbound\n#pragma kernel CSMain\n",
        )
        .unwrap();
        fs::write(
            unity_core.join("Shaders/CoreHelper.compute"),
            "// unity\n#pragma kernel CSMain\n",
        )
        .unwrap();

        let version = unbound_compat::UnityVersion::new(6000, 0, 71);
        let make_project = |packages: Vec<unbound_project::Package>| Project {
            root: root.clone(),
            assets: root.join("Assets"),
            packages_root: root.clone(),
            library_redirect: None,
            open_options: unbound_project::OpenOptions::default(),
            version,
            profile: unbound_compat::Profile::for_version(version).unwrap(),
            install: unbound_project::UnityInstall {
                data: tmp.join("install/Data"),
                version,
            },
            settings: unbound_project::Settings::default(),
            packages,
            missing_packages: Vec::new(),
            inexact_packages: Vec::new(),
            package_policy: unbound_project::PackagePolicy::default(),
            unreplaced_unity_packages: Vec::new(),
            package_version_upgrades: Vec::new(),
            replaced_package_aliases: BTreeMap::new(),
            package_feature_lock: Default::default(),
        };

        let direct_unbound = unbound_project::Package {
            name: "com.unbound.render-pipelines.core".into(),
            version: "17.0.3".into(),
            source: unbound_project::PackageSource::Unbound,
            root: unbound_core.clone(),
            testable: false,
            replaces: None,
            replaced_requested_version: None,
            compat_version: Some("17.0.3".into()),
            compat: Some(unbound_project::UnboundCompat {
                schema_version: 1,
                replaces: "com.unity.render-pipelines.core".into(),
                compat_version: "17.0.3".into(),
                supported_versions: ">=17.0.0 <18.0.0".into(),
                virtual_path_alias: true,
                asmdef_guid_map: BTreeMap::new(),
                guid_map: BTreeMap::new(),
            }),
        };

        // Main case: direct com.unbound.* dep registers compute shader virtual alias.
        let scan = ProjectShaderScan::scan(
            &make_project(vec![direct_unbound.clone()]),
            &[],
            &[],
            None,
            &[],
            false,
        );
        let aliased = scan
            .compute_files
            .iter()
            .find(|(k, _, _)| {
                k == "Packages/com.unity.render-pipelines.core/Shaders/CoreHelper.compute"
            })
            .expect("compute shader virtual alias must be registered for direct com.unbound.* dep");
        assert_eq!(aliased.1, unbound_core.join("Shaders/CoreHelper.compute"));

        // Control 1: actual com.unity.* package wins even when listed AFTER direct com.unbound.*.
        let actual_unity = unbound_project::Package {
            name: "com.unity.render-pipelines.core".into(),
            version: "17.0.1".into(),
            source: unbound_project::PackageSource::Registry,
            root: unity_core.clone(),
            testable: false,
            replaces: None,
            replaced_requested_version: None,
            compat_version: None,
            compat: None,
        };
        let scan_col = ProjectShaderScan::scan(
            &make_project(vec![direct_unbound.clone(), actual_unity]),
            &[],
            &[],
            None,
            &[],
            false,
        );
        let unity_entry = scan_col
            .compute_files
            .iter()
            .find(|(k, _, _)| {
                k == "Packages/com.unity.render-pipelines.core/Shaders/CoreHelper.compute"
            })
            .expect("actual unity package compute shader must exist");
        assert_eq!(unity_entry.1, unity_core.join("Shaders/CoreHelper.compute"));
        assert!(
            !scan_col.compute_files.iter().any(|(k, _, _)| {
                k == "Packages/com.unity.render-pipelines.core/Shaders/OnlyInUnbound.compute"
            }),
            "direct com.unbound.* package must not emit compute aliases when actual com.unity.* package is present"
        );

        // Control 2: virtualPathAlias: false does not register compute shader virtual alias.
        let mut no_alias = direct_unbound;
        no_alias.compat.as_mut().unwrap().virtual_path_alias = false;
        let scan_no_alias =
            ProjectShaderScan::scan(&make_project(vec![no_alias]), &[], &[], None, &[], false);
        assert!(scan_no_alias.compute_files.iter().any(|(k, _, _)| {
            k == "Packages/com.unbound.render-pipelines.core/Shaders/CoreHelper.compute"
        }));
        assert!(
            !scan_no_alias.compute_files.iter().any(|(k, _, _)| {
                k == "Packages/com.unity.render-pipelines.core/Shaders/CoreHelper.compute"
            }),
            "virtualPathAlias: false must not register compute shader virtual alias"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn forward_base_precompiles_non_directional_shadows_and_fog_variants() {
        let mat_sets = vec![vec!["_STYLIZED_RIM".to_string()]];
        let cands = build_candidate_keyword_sets_with_profile(
            "Custom/StylizedLit",
            Some("ForwardBase"),
            &mat_sets,
            false,
            UrpPrecompileProfile::default(),
            true,
        );

        assert!(
            cands.contains(&Vec::new()),
            "base empty variant must be precompiled"
        );
        assert!(
            cands.contains(&vec!["SHADOWS_SCREEN".to_string()]),
            "SHADOWS_SCREEN without DIRECTIONAL or FOG_LINEAR must be precompiled"
        );
        assert!(
            cands.contains(&vec![
                "SHADOWS_SCREEN".to_string(),
                "_STYLIZED_RIM".to_string(),
            ]),
            "material keywords + SHADOWS_SCREEN without DIRECTIONAL must be precompiled"
        );
        assert!(
            cands.contains(&vec!["FOG_EXP2".to_string(), "SHADOWS_SCREEN".to_string()]),
            "FOG_EXP2 + SHADOWS_SCREEN without DIRECTIONAL must be precompiled"
        );
        assert!(
            cands.contains(&vec!["LIGHTMAP_ON".to_string()]),
            "LIGHTMAP_ON without DIRECTIONAL must be precompiled"
        );
        assert!(
            cands.contains(&vec![
                "INSTANCING_ON".to_string(),
                "SHADOWS_SCREEN".to_string(),
                unbound_shaders::GPU_INSTANCING_BATCH.to_string(),
            ]),
            "instanced SHADOWS_SCREEN without DIRECTIONAL must be precompiled"
        );

        // End-to-end pragma selection check: a ForwardBase pass with optional DIRECTIONAL,
        // optional LIGHTPROBE_SH, optional SHADOWS_SCREEN, and multi_compile_fog must yield
        // exact `[]` and `["SHADOWS_SCREEN"]` variants rather than only `DIRECTIONAL` / `FOG_LINEAR`.
        let shader_src = r#"Shader "Custom/OptionalForward" {
            SubShader {
                Pass {
                    Tags { "LightMode"="ForwardBase" }
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma multi_compile _ DIRECTIONAL
                    #pragma multi_compile _ LIGHTPROBE_SH
                    #pragma multi_compile _ SHADOWS_SCREEN
                    #pragma multi_compile_fog
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 1; }
                    ENDHLSL
                }
            }
        }"#;
        let sources = vec![(
            "Custom/OptionalForward".to_string(),
            PathBuf::from("Assets/Shaders/OptionalForward.shader"),
            None,
            shader_src.to_string(),
        )];
        let (_entries, jobs) = build_compile_jobs(
            &sources,
            &BTreeMap::new(),
            &BTreeSet::new(),
            "",
            GraphicsDevice::Vulkan,
            false,
            false,
            UrpPrecompileProfile::default(),
            Some(SelectionRules::Unity6000_0),
        );
        let job = jobs.first().expect("ForwardBase compile job");
        let mut compiler = ShaderCompiler::new(Settings {
            includes: unbound_shaders::Includes::default(),
            unity_version: 6000071,
            cache_dir: None,
            platform_defines: Vec::new(),
            device: GraphicsDevice::Vulkan,
            opengl_shading_language: false,
        })
        .expect("shader compiler");
        let pragmas = compiler
            .pragmas(&job.program, false)
            .expect("parse pragmas");
        let selected: HashSet<Vec<String>> = job
            .candidate_keyword_sets
            .iter()
            .map(|c| pragmas.select(c))
            .collect();
        assert!(
            selected.contains(&Vec::new()),
            "base `[]` variant must be selected without DIRECTIONAL or LIGHTPROBE_SH"
        );
        assert!(
            selected.contains(&vec!["SHADOWS_SCREEN".to_string()]),
            "exact `[\"SHADOWS_SCREEN\"]` variant must be selected without injecting DIRECTIONAL/LIGHTPROBE_SH/FOG_LINEAR"
        );
    }

    #[test]
    fn parallel_precompile_deduplicates_unused_keywords_preserves_include_control_and_is_deterministic()
     {
        let tmp = std::env::temp_dir().join(format!(
            "unbound_precompile_parallel_dedup_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let assets = tmp.join("Assets");
        let shaders_dir = assets.join("Shaders");
        fs::create_dir_all(&shaders_dir).unwrap();

        // Keyword `_INC_BRANCH` is referenced ONLY inside an `#include`d header so any
        // optimization MUST still produce distinct WGSL when `_INC_BRANCH` is toggled.
        fs::write(
            shaders_dir.join("BranchHelper.hlsl"),
            "#ifdef _INC_BRANCH\n\
             float4 EvalBranch(float4 c) { return c * float4(0.2, 0.8, 0.4, 1.0); }\n\
             #else\n\
             float4 EvalBranch(float4 c) { return c * float4(0.9, 0.1, 0.2, 1.0); }\n\
             #endif\n",
        )
        .unwrap();

        let shader_path = shaders_dir.join("MultiVariant.shader");
        let shader_src = r#"Shader "Custom/MultiVariant" {
            SubShader {
                Pass {
                    Tags { "LightMode"="ForwardBase" }
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma multi_compile _ _INC_BRANCH
                    #pragma multi_compile _ _FRAG_TINT
                    #pragma multi_compile _ _UNUSED_A _UNUSED_B _UNUSED_C
                    #pragma multi_compile _ _UNUSED_X _UNUSED_Y
                    #include "BranchHelper.hlsl"
                    struct appdata { float4 pos : POSITION; float2 uv : TEXCOORD0; };
                    struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
                    v2f vert(appdata v) {
                        v2f o;
                        o.pos = v.pos;
                        o.uv = v.uv;
                        return o;
                    }
                    float4 frag(v2f i) : SV_Target {
                        float4 base = float4(i.uv.x, i.uv.y, 0.5, 1.0);
                    #if defined(SHADER_STAGE_FRAGMENT) && defined(_FRAG_TINT)
                        base *= float4(0.5, 0.5, 1.0, 1.0);
                    #endif
                        return EvalBranch(base);
                    }
                    ENDHLSL
                }
            }
        }"#;
        fs::write(&shader_path, shader_src).unwrap();

        // Build 48 keyword combinations = 2 (_INC_BRANCH) * 2 (_FRAG_TINT) * 4 (_UNUSED_A/B/C) * 3 (_UNUSED_X/Y),
        // which have only 4 distinct effective compiled programs!
        let mut candidates = Vec::new();
        for inc in ["", "_INC_BRANCH"] {
            for tint in ["", "_FRAG_TINT"] {
                for ua in ["", "_UNUSED_A", "_UNUSED_B", "_UNUSED_C"] {
                    for ux in ["", "_UNUSED_X", "_UNUSED_Y"] {
                        let mut kws = Vec::new();
                        for k in [inc, tint, ua, ux] {
                            if !k.is_empty() {
                                kws.push(k.to_string());
                            }
                        }
                        candidates.push(kws);
                    }
                }
            }
        }
        let parsed = ShaderLab::parse_file(shader_src, &shader_path).expect("parse shader");
        let pass_prog = parsed.passes[0].program.as_ref().expect("pass program");
        let job = PassCompileJob {
            shader_name: "Custom/MultiVariant".into(),
            program_key: qualify_program_key(
                &program_key(pass_prog.cg, &pass_prog.code),
                Some("ForwardBase"),
            ),
            program: Program {
                file: shader_path.clone(),
                source: pass_prog.code.clone(),
                cg: pass_prog.cg,
                light_mode: Some("ForwardBase".into()),
            },
            linear: true,
            candidate_keyword_sets: candidates,
        };

        let settings = Settings {
            includes: unbound_shaders::Includes {
                project: tmp.clone(),
                packages: Vec::new(),
                cg_includes: None,
            },
            unity_version: 6000071,
            cache_dir: None,
            platform_defines: Vec::new(),
            device: GraphicsDevice::Vulkan,
            opengl_shading_language: false,
        };

        // Verify exact content-addressed deduplication (48 keyword variants -> 4 effective
        // programs) deterministically on a 1-thread pool so the assertion is core-count invariant.
        let exact_cache = SharedShaderCache::new();
        let seq_pool = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap();
        let exact_variants = seq_pool.install(|| {
            compile_jobs_parallel(
                std::slice::from_ref(&job),
                &settings,
                &exact_cache,
                &assets,
                &tmp,
            )
        });
        assert_eq!(exact_variants.len(), 48);
        assert_eq!(
            exact_cache.fit_runs(),
            4,
            "expected 48 variants with only 2 referenced keywords to fit exactly 4 effective programs"
        );

        let cache1 = SharedShaderCache::new();
        let variants1 = compile_jobs_parallel(
            std::slice::from_ref(&job),
            &settings,
            &cache1,
            &assets,
            &tmp,
        );
        assert_eq!(
            variants1.len(),
            48,
            "all 48 keyword variants must be emitted"
        );
        let fits_before_repeat = cache1.fit_runs();
        let variants1_cached = compile_jobs_parallel(
            std::slice::from_ref(&job),
            &settings,
            &cache1,
            &assets,
            &tmp,
        );
        assert_eq!(variants1_cached.len(), 48);
        assert_eq!(
            cache1.fit_runs(),
            fits_before_repeat,
            "expected warmed SharedShaderCache to execute 0 additional graphics fits"
        );

        let bundle1 = PrecompiledShaderBundle {
            device: "Vulkan".into(),
            unity_version: "6000.0.71f1".into(),
            shaders: vec![PackedShaderEntry {
                name: "Custom/MultiVariant".into(),
                guid: None,
                virtual_path: "precompiled/MultiVariant.shader".into(),
                stripped_shaderlab: strip_shaderlab_for_bundle(shader_src),
            }],
            variants: variants1,
            compute_kernels: Vec::new(),
        };
        let encoded1 = bundle1.encode().expect("encode bundle 1");

        // Second independent parallel run must produce byte-identical `shaders.ushader`.
        let cache2 = SharedShaderCache::new();
        let variants2 = compile_jobs_parallel(
            std::slice::from_ref(&job),
            &settings,
            &cache2,
            &assets,
            &tmp,
        );
        let bundle2 = PrecompiledShaderBundle {
            variants: variants2,
            ..bundle1.clone()
        };
        let encoded2 = bundle2.encode().expect("encode bundle 2");
        assert_eq!(
            encoded1, encoded2,
            "parallel shader precompile must produce deterministic byte-identical .ushader output"
        );

        let decoded = PrecompiledShaderBundle::decode(&encoded1).expect("decode bundle");
        assert_eq!(decoded.variants.len(), 48);
        let find_var = |kws: &[&str]| {
            let mut want: Vec<String> = kws.iter().map(|s| (*s).to_string()).collect();
            want.sort();
            decoded
                .variants
                .iter()
                .find(|v| v.keywords == want)
                .unwrap_or_else(|| panic!("missing variant {want:?}"))
        };
        let v_base = find_var(&[]);
        let v_unused = find_var(&["_UNUSED_A", "_UNUSED_X"]);
        let v_inc = find_var(&["_INC_BRANCH"]);
        let v_tint = find_var(&["_FRAG_TINT"]);
        assert_eq!(v_base.compiled.keywords, Vec::<String>::new());
        assert_eq!(v_unused.compiled.keywords, vec!["_UNUSED_A", "_UNUSED_X"]);
        assert_eq!(v_base.compiled.fragment, v_unused.compiled.fragment);
        assert_ne!(
            v_base.compiled.fragment, v_inc.compiled.fragment,
            "keyword referenced only inside #include must produce distinct compiled fragment WGSL"
        );
        assert_ne!(
            v_base.compiled.fragment, v_tint.compiled.fragment,
            "referenced fragment keyword must produce distinct compiled fragment WGSL"
        );

        // Verify v6 bundle size is much smaller than the raw sum of variant WGSL strings.
        let raw_wgsl_bytes: usize = decoded
            .variants
            .iter()
            .map(|v| v.compiled.vertex.len() + v.compiled.fragment.len())
            .sum();
        assert!(
            encoded1.len() * 4 < raw_wgsl_bytes,
            "expected v6 bundle ({} bytes) to be >4x smaller than raw WGSL ({} bytes)",
            encoded1.len(),
            raw_wgsl_bytes
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parallel_compute_precompile_compiles_atomic_vector_kernel_without_naga_panic() {
        let tmp = std::env::temp_dir().join(format!(
            "unbound_precompile_compute_atomic_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let compute_src = br#"
#pragma kernel KWaveformGather
#pragma multi_compile _ GAMMA_MODE
#pragma multi_compile _ UNUSED_CK_A UNUSED_CK_B

RWStructuredBuffer<uint4> _WaveformBuffer;
groupshared uint4 gs_waveform[16];

[numthreads(16, 1, 1)]
void KWaveformGather(uint3 dispatchThreadId : SV_DispatchThreadID, uint groupIndex : SV_GroupIndex)
{
    gs_waveform[groupIndex] = uint4(0, 0, 0, 0);
    GroupMemoryBarrierWithGroupSync();
    uint c = dispatchThreadId.x & 3u;
#ifdef GAMMA_MODE
    InterlockedAdd(gs_waveform[groupIndex].x, 2u);
#else
    InterlockedAdd(gs_waveform[groupIndex].x, 1u);
#endif
    InterlockedAdd(gs_waveform[groupIndex][c], 1u);
    GroupMemoryBarrierWithGroupSync();
    uint4 v = gs_waveform[groupIndex];
    InterlockedAdd(_WaveformBuffer[dispatchThreadId.x].x, v.x);
    InterlockedAdd(_WaveformBuffer[dispatchThreadId.x][c], v.y);
}
"#;
        let compute_path = tmp.join("Waveform.compute");
        fs::write(&compute_path, compute_src).unwrap();

        let settings = Settings {
            includes: unbound_shaders::Includes {
                project: tmp.clone(),
                packages: Vec::new(),
                cg_includes: None,
            },
            unity_version: 6000071,
            cache_dir: None,
            platform_defines: Vec::new(),
            device: GraphicsDevice::Vulkan,
            opengl_shading_language: false,
        };
        let compute_files = vec![(
            "assets/shaders/waveform.compute".to_string(),
            compute_path.clone(),
            compute_src.to_vec(),
        )];

        // 1. Sequential pass with SharedShaderCache proves exact content-addressed deduplication
        //    (6 keyword combinations -> exactly 2 effective programs, independent of core count).
        let seq_cache = SharedShaderCache::new();
        let mut seq_compiler =
            ShaderCompiler::with_shared_cache(settings.clone(), seq_cache.clone()).unwrap();
        let seq_kernels = compile_compute_file_kernels(
            &mut seq_compiler,
            "assets/shaders/waveform.compute",
            &compute_path,
            compute_src,
        );
        assert_eq!(seq_kernels.len(), 6);
        assert_eq!(
            seq_cache.fit_runs(),
            2,
            "expected 6 compute keyword combinations with only GAMMA_MODE referenced to fit exactly 2 programs"
        );

        // 2. Parallel pass compiles all 6 variants without Naga panic and matches sequential
        //    output deterministically; a second parallel pass sharing the cache hits 100% (0 new fits).
        let par_cache = SharedShaderCache::new();
        let kernels = compile_compute_files_parallel(&compute_files, &settings, &par_cache);
        assert_eq!(
            kernels.len(),
            6,
            "expected all 6 keyword combinations of KWaveformGather to compile cleanly without panic"
        );
        assert_eq!(kernels, seq_kernels);
        let fits_after_first = par_cache.fit_runs();
        let kernels_cached = compile_compute_files_parallel(&compute_files, &settings, &par_cache);
        assert_eq!(kernels_cached, kernels);
        assert_eq!(
            par_cache.fit_runs(),
            fits_after_first,
            "expected warmed SharedShaderCache to execute 0 additional compute fits"
        );
        for k in &kernels {
            assert!(k.compiled.wgsl.contains("atomicAdd"));
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn precompile_preserves_custom_keywords_across_many_material_sets_invalid_keywords_variants_collections_and_multi_compile()
     {
        let tmp = std::env::temp_dir().join(format!(
            "unbound_precompile_custom_kw_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        // 1. Regression: >24 distinct material keyword sets must NOT drop set #25+ (`CUSTOM_SPEC`)
        //    from `base_sets`, so `["CUSTOM_SPEC", "SHADOWS_SCREEN"]` is generated.
        let mut many_sets: Vec<Vec<String>> =
            (0..30).map(|i| vec![format!("AAA_FEAT_{i:02}")]).collect();
        many_sets.push(vec!["CUSTOM_SPEC".to_string()]);
        let cands = build_candidate_keyword_sets(
            "Hidden/Stylized/Variants/Mobile Specular",
            Some("ForwardBase"),
            &many_sets,
            false,
        );
        assert!(
            cands.contains(&vec![
                "CUSTOM_SPEC".to_string(),
                "SHADOWS_SCREEN".to_string()
            ]),
            "expected material keyword set past index 24 to be crossed with SHADOWS_SCREEN"
        );

        // 2. Regression: `harvest_material_keywords_from_paths` reads `m_InvalidKeywords` (matching
        //    runtime `Material.ReadSerialized`) and resolves `m_Parent` Material Variant chains.
        let shader_guid = "11111111111111111111111111111111";
        let parent_mat_guid = "22222222222222222222222222222222";
        let parent_mat = tmp.join("Parent.mat");
        let child_mat = tmp.join("ChildVariant.mat");
        let invalid_kw_mat = tmp.join("InvalidKw.mat");
        fs::write(
            &parent_mat,
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!21 &2100000\nMaterial:\n  m_Name: Parent\n  m_Shader: {{fileID: 4800000, guid: {shader_guid}, type: 3}}\n  m_ValidKeywords: [PARENT_KW]\n  m_EnableInstancingVariants: 1\n"
            ),
        )
        .unwrap();
        fs::write(
            tmp.join("Parent.mat.meta"),
            format!("fileFormatVersion: 2\nguid: {parent_mat_guid}\n"),
        )
        .unwrap();
        fs::write(
            &child_mat,
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!21 &2100000\nMaterial:\n  m_Name: ChildVariant\n  m_Shader: {{fileID: 0}}\n  m_Parent: {{fileID: 2100000, guid: {parent_mat_guid}, type: 2}}\n  m_ValidKeywords: [VARIANT_SPEC]\n"
            ),
        )
        .unwrap();
        fs::write(
            &invalid_kw_mat,
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!21 &2100000\nMaterial:\n  m_Name: InvalidKw\n  m_Shader: {{fileID: 4800000, guid: {shader_guid}, type: 3}}\n  m_ValidKeywords: []\n  m_InvalidKeywords: [CUSTOM_SPEC]\n"
            ),
        )
        .unwrap();

        let mut guid_to_name = HashMap::new();
        guid_to_name.insert(
            shader_guid.to_string(),
            "Hidden/Stylized/Variants/Mobile Specular".to_string(),
        );
        let (mut mat_usage, instanced) = harvest_material_keywords_from_paths(
            &[parent_mat, child_mat, invalid_kw_mat],
            &guid_to_name,
            &HashMap::new(),
        );
        let harvested = mat_usage
            .get("Hidden/Stylized/Variants/Mobile Specular")
            .expect("harvested material sets");
        assert!(harvested.contains(&vec!["PARENT_KW".to_string()]));
        assert!(
            harvested.contains(&vec!["VARIANT_SPEC".to_string()]),
            "Material Variant inheriting m_Shader via m_Parent must keep its keywords"
        );
        assert!(
            harvested.contains(&vec!["CUSTOM_SPEC".to_string()]),
            "m_InvalidKeywords must be harvested to match runtime Material.ReadSerialized"
        );
        assert!(instanced.contains("Hidden/Stylized/Variants/Mobile Specular"));

        // 3. Regression: `.shadervariants` (`ShaderVariantCollection`) keywords are harvested.
        let svc_path = tmp.join("Warmup.shadervariants");
        fs::write(
            &svc_path,
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!200 &20000000\nShaderVariantCollection:\n  m_Name: Warmup\n  m_Shaders:\n  - first: {{fileID: 4800000, guid: {shader_guid}, type: 3}}\n    second:\n      variants:\n      - keywords: SVC_RIM_ON\n        passType: 4\n"
            ),
        )
        .unwrap();
        harvest_shader_variant_collection_keywords(
            &[svc_path],
            &guid_to_name,
            &HashMap::new(),
            &mut mat_usage,
        );
        assert!(
            mat_usage["Hidden/Stylized/Variants/Mobile Specular"]
                .contains(&vec!["SVC_RIM_ON".to_string()])
        );

        // 4. Regression: project `Hidden/` shader declaring custom `#pragma multi_compile` and
        //    `#pragma dynamic_branch` compiles and resolves `[SHADOWS_SCREEN, CUSTOM_SPEC]` and
        //    `[SHADOWS_SCREEN, _USE_OFFSET_ON]` in the precompiled bundle even with empty `.mat`
        //    keyword usage (runtime script toggles).
        let assets_dir = tmp.join("Assets");
        fs::create_dir_all(&assets_dir).unwrap();
        let shader_path = assets_dir.join("MobileSpecular.shader");
        let shader_src = r#"Shader "Hidden/Stylized/Variants/Mobile Specular" {
            SubShader {
                Pass {
                    Tags { "LightMode" = "ForwardBase" }
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma multi_compile_fwdbase
                    #pragma multi_compile _ CUSTOM_SPEC
                    #pragma dynamic_branch _USE_OFFSET_ON
                    float4 vert(float4 p : POSITION) : SV_POSITION {
                        if (_USE_OFFSET_ON) {
                            p.y += 0.25;
                        }
                        return p;
                    }
                    float4 frag() : SV_Target {
                        float4 c = float4(0.2, 0.2, 0.2, 1.0);
                        #ifdef CUSTOM_SPEC
                        c.rgb += float3(0.5, 0.5, 0.5);
                        #endif
                        #ifdef SHADOWS_SCREEN
                        c.rgb *= 0.8;
                        #endif
                        return c;
                    }
                    ENDHLSL
                }
            }
        }"#;
        fs::write(&shader_path, shader_src).unwrap();

        let sources = vec![(
            "Hidden/Stylized/Variants/Mobile Specular".to_string(),
            shader_path.clone(),
            Some(shader_guid.to_string()),
            shader_src.to_string(),
        )];
        let (entries, jobs) = build_compile_jobs(
            &sources,
            &BTreeMap::new(),
            &BTreeSet::new(),
            "",
            GraphicsDevice::Vulkan,
            false,
            false,
            UrpPrecompileProfile::default(),
            None,
        );
        let settings = Settings {
            includes: unbound_shaders::Includes {
                project: tmp.clone(),
                packages: Vec::new(),
                cg_includes: None,
            },
            unity_version: 6000071,
            cache_dir: None,
            platform_defines: Vec::new(),
            device: GraphicsDevice::Vulkan,
            opengl_shading_language: false,
        };
        let shared = SharedShaderCache::new();
        let variants = compile_jobs_parallel(&jobs, &settings, &shared, &assets_dir, Path::new(""));
        let bundle = PrecompiledShaderBundle {
            device: "Vulkan".to_string(),
            unity_version: "6000.0.71f1".to_string(),
            shaders: entries,
            variants,
            compute_kernels: Vec::new(),
        };
        let index = unbound_shaders::bundle::PrecompiledShaderIndex::from_bundle(bundle);
        let prog = &jobs[0].program;

        let spec_hit = index
            .lookup_graphics(
                "Hidden/Stylized/Variants/Mobile Specular",
                prog,
                &["SHADOWS_SCREEN".into(), "CUSTOM_SPEC".into()],
                false,
                &[],
            )
            .expect("specular variant must resolve");
        assert!(
            spec_hit.keywords.contains(&"CUSTOM_SPEC".to_string())
                && spec_hit.keywords.contains(&"SHADOWS_SCREEN".to_string()),
            "expected bundle to resolve CUSTOM_SPEC + SHADOWS_SCREEN without dropping CUSTOM_SPEC, got {:?}",
            spec_hit.keywords
        );

        let dyn_hit = index
            .lookup_graphics(
                "Hidden/Stylized/Variants/Mobile Specular",
                prog,
                &["SHADOWS_SCREEN".into(), "_USE_OFFSET_ON".into()],
                false,
                &[],
            )
            .expect("dynamic_branch variant must resolve");
        assert!(
            dyn_hit.keywords.contains(&"_USE_OFFSET_ON".to_string())
                && dyn_hit.keywords.contains(&"SHADOWS_SCREEN".to_string()),
            "expected bundle to resolve _USE_OFFSET_ON + SHADOWS_SCREEN, got {:?}",
            dyn_hit.keywords
        );

        // 5. Regression (P1 #1 + P2 #2): non-default keywords in multi-keyword sets without `_`
        //    (`#pragma multi_compile MODE_A MODE_B`, `#pragma dynamic_branch ALT_X ALT_Y`) must
        //    NOT be shadowed by the default first keyword (`MODE_A` / `ALT_X`), AND when
        //    `existing_snapshot` exceeds `MAX_ADDED_VARIANTS` (64), every custom keyword must
        //    still compile on the primary base without starvation.
        let multi_kw_path = assets_dir.join("MultiModeAndBudget.shader");
        let multi_kw_src = r#"Shader "Hidden/Stylized/MultiMode" {
            SubShader {
                Pass {
                    Tags { "LightMode" = "ForwardBase" }
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma multi_compile MODE_A MODE_B
                    #pragma dynamic_branch ALT_X ALT_Y
                    #pragma shader_feature _ S0
                    #pragma shader_feature _ S1
                    #pragma shader_feature _ S2
                    #pragma shader_feature _ S3
                    #pragma shader_feature _ S4
                    #pragma shader_feature _ S5
                    #pragma shader_feature _ S6
                    float4 vert(float4 p : POSITION) : SV_POSITION {
                        if (ALT_Y) { p.x += 1.0; }
                        return p;
                    }
                    float4 frag() : SV_Target {
                        #ifdef MODE_B
                        return float4(0, 1, 0, 1);
                        #else
                        return float4(1, 0, 0, 1);
                        #endif
                    }
                    ENDHLSL
                }
            }
        }"#;
        fs::write(&multi_kw_path, multi_kw_src).unwrap();

        // Generate 80 distinct material combinations (> 64 budget) across S0..S6.
        let mut many_mat_usage = BTreeMap::new();
        let mut mat_set = BTreeSet::new();
        for mask in 0u32..80 {
            let mut kws = Vec::new();
            for bit in 0..7 {
                if (mask & (1 << bit)) != 0 {
                    kws.push(format!("S{bit}"));
                }
            }
            mat_set.insert(kws);
        }
        many_mat_usage.insert("Hidden/Stylized/MultiMode".to_string(), mat_set);

        let multi_sources = vec![(
            "Hidden/Stylized/MultiMode".to_string(),
            multi_kw_path.clone(),
            Some("33333333333333333333333333333333".to_string()),
            multi_kw_src.to_string(),
        )];
        let (multi_entries, multi_jobs) = build_compile_jobs(
            &multi_sources,
            &many_mat_usage,
            &BTreeSet::new(),
            "",
            GraphicsDevice::Vulkan,
            false,
            false,
            UrpPrecompileProfile::default(),
            None,
        );
        let multi_variants =
            compile_jobs_parallel(&multi_jobs, &settings, &shared, &assets_dir, Path::new(""));
        let multi_bundle = PrecompiledShaderBundle {
            device: "Vulkan".to_string(),
            unity_version: "6000.0.71f1".to_string(),
            shaders: multi_entries,
            variants: multi_variants,
            compute_kernels: Vec::new(),
        };
        let multi_index =
            unbound_shaders::bundle::PrecompiledShaderIndex::from_bundle(multi_bundle);
        let multi_prog = &multi_jobs[0].program;

        let mode_b_hit = multi_index
            .lookup_graphics(
                "Hidden/Stylized/MultiMode",
                multi_prog,
                &["MODE_B".into(), "ALT_X".into()],
                false,
                &[],
            )
            .expect("MODE_B + ALT_X must resolve");
        assert_eq!(
            mode_b_hit.keywords,
            vec!["ALT_X".to_string(), "MODE_B".to_string()],
            "non-first multi_compile keyword MODE_B must not be shadowed by MODE_A"
        );

        let alt_y_hit = multi_index
            .lookup_graphics(
                "Hidden/Stylized/MultiMode",
                multi_prog,
                &["MODE_A".into(), "ALT_Y".into()],
                false,
                &[],
            )
            .expect("MODE_A + ALT_Y must resolve");
        assert_eq!(
            alt_y_hit.keywords,
            vec!["ALT_Y".to_string(), "MODE_A".to_string()],
            "non-first dynamic_branch keyword ALT_Y must not be shadowed or starved"
        );

        let both_non_default = multi_index
            .lookup_graphics(
                "Hidden/Stylized/MultiMode",
                multi_prog,
                &["MODE_B".into(), "ALT_Y".into()],
                false,
                &[],
            )
            .expect("MODE_B + ALT_Y must resolve");
        assert_eq!(
            both_non_default.keywords,
            vec!["ALT_Y".to_string(), "MODE_B".to_string()],
            "combined non-default MODE_B + ALT_Y must compile on primary base even with >64 material sets"
        );

        let _ = fs::remove_dir_all(&tmp);
    }
}
