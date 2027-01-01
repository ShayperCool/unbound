//! Discover reachable ShaderLab, compute, include and material inputs in deterministic order.

use super::{PrecompileTarget, profile::UrpPrecompileProfile};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};
use unbound_graphics::GraphicsDevice;
use unbound_project::Project;
use unbound_shaders::shaderlab::{SelectionRules, ShaderIndex, ShaderLab};
use walkdir::WalkDir;

/// Only resolved inputs cross the discovery boundary. The scan's indexes and reachability
/// scratch data can be dropped before selecting or compiling variants.
pub(super) struct ShaderDependencies {
    pub(super) shaders: Vec<ShaderSource>,
    pub(super) compute_files: Vec<ComputeSource>,
    pub(super) include_files: BTreeMap<String, PathBuf>,
    pub(super) cg_includes: PathBuf,
    pub(super) generated: PathBuf,
    pub(super) profile: BuildProfile,
    pub(super) has_postprocessing: bool,
    pub(super) reachability_scoped: bool,
}

pub(super) struct BuildProfile {
    pub(super) device: GraphicsDevice,
    pub(super) linear: bool,
    pub(super) active_pipeline: String,
    pub(super) has_urp: bool,
    pub(super) urp_profile: UrpPrecompileProfile,
    pub(super) rules: Option<SelectionRules>,
}

pub(super) struct ComputeSource {
    pub(super) rel_key: String,
    pub(super) path: PathBuf,
    pub(super) bytes: Vec<u8>,
}

pub(super) struct ShaderSource {
    pub(super) name: String,
    pub(super) path: PathBuf,
    pub(super) guid: Option<String>,
    pub(super) text: String,
    pub(super) content_hash: blake3::Hash,
    pub(super) material_sets: Vec<Vec<String>>,
    pub(super) material_instancing: bool,
}

impl ShaderSource {
    pub(super) fn new(
        name: String,
        path: PathBuf,
        guid: Option<String>,
        bytes: &[u8],
        material_usage: &BTreeMap<String, BTreeSet<Vec<String>>>,
        instanced_shaders: &BTreeSet<String>,
    ) -> Self {
        // Content-qualified shaders inherit the base material when no exact entry exists.
        // Resolve this once so selection and the cache key use the same material inputs.
        let base = unbound_shaders::bundle::strip_content_key_suffix(&name);
        let material_sets = material_usage
            .get(&name)
            .or_else(|| base.and_then(|base| material_usage.get(base)))
            .map(|sets| sets.iter().cloned().collect())
            .unwrap_or_default();
        let material_instancing = instanced_shaders.contains(&name)
            || base.is_some_and(|base| instanced_shaders.contains(base));
        Self {
            name,
            path,
            guid,
            text: String::from_utf8_lossy(bytes).into_owned(),
            // The cache hashes the original bytes, including any invalid UTF-8.
            content_hash: blake3::hash(bytes),
            material_sets,
            material_instancing,
        }
    }
}

pub(super) fn discover(project: &Project, target: &PrecompileTarget) -> ShaderDependencies {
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
    let builtin_material_shaders =
        collect_builtin_material_shaders(&project.install.data, &builtin_file_ids);
    // 2b. Resolve Addressables reachability (groups, catalogs, prebuilt bundles) when the caller
    //     supplied build-scene reachability. If an Addressables group/catalog/bundle cannot be
    //     parsed cleanly, fall back conservatively to unfiltered scanning so Addressables assets
    //     never lose a shader.
    let mut addressables_shader_names: BTreeSet<String> = BTreeSet::new();
    let effective_reachable: Option<HashSet<PathBuf>> = if let Some(reachable) =
        target.reachable_files.as_ref()
    {
        match collect_addressables_reachability(project) {
            AddressablesReachability::Resolved {
                extra_files,
                extra_shader_names,
            } => {
                addressables_shader_names = extra_shader_names;
                let mut set = HashSet::with_capacity((reachable.len() + extra_files.len()) * 2);
                for p in reachable.iter().chain(extra_files.iter()) {
                    insert_normalized_path(&mut set, p);
                }
                Some(set)
            }
            AddressablesReachability::ConservativeFallback => {
                tracing::debug!(
                    "precompile_project_shaders: Addressables fallback active; preserving all project shaders/materials"
                );
                None
            }
        }
    } else {
        None
    };

    let active_material_files: Vec<PathBuf> = match effective_reachable.as_ref() {
        Some(reachable_set) => scan
            .material_files
            .iter()
            .filter(|p| path_in_normalized_set(reachable_set, p))
            .cloned()
            .collect(),
        None => scan.material_files.clone(),
    };
    let (mut material_usage, instanced_shaders) = harvest_material_keywords_from_paths(
        &active_material_files,
        &scan.guid_to_shader_name,
        &builtin_file_ids,
    );

    // 2c. Detect URP pipeline/renderer features, scan C# `Shader.Find` literals + dynamic runtime
    //     signals, scan reachable scenes/prefabs/assets for fog/lightmaps/terrain/post-processing
    //     + direct shader GUID references, and parse `m_PreloadedShaders` `.shadervariants`.
    let mut urp_profile = detect_urp_precompile_profile_from_assets(
        project,
        target.target_name,
        has_urp,
        &scan.urp_asset_guids,
        &scan.urp_fallback_assets,
    );
    let cs_scan = scan_cs_shader_find_and_runtime_signals(project, &scan.assets_shader_names);
    if cs_scan.has_fog {
        urp_profile.has_fog = true;
    }
    if cs_scan.has_post_processing {
        urp_profile.has_post_processing = true;
    }
    if cs_scan.has_fxaa {
        urp_profile.has_fxaa = true;
    }
    if cs_scan.has_smaa {
        urp_profile.has_smaa = true;
    }
    if cs_scan.has_taa {
        urp_profile.has_taa = true;
    }
    if cs_scan.has_lens_flare {
        urp_profile.has_lens_flare = true;
    }
    if cs_scan.render_scale_non_one {
        urp_profile.render_scale_non_one = true;
    }
    if cs_scan.upscaling_point {
        urp_profile.upscaling_point = true;
    }
    if cs_scan.upscaling_fsr {
        urp_profile.upscaling_fsr = true;
    }
    if cs_scan.upscaling_stp {
        urp_profile.upscaling_stp = true;
    }

    let mut direct_asset_shader_names: BTreeSet<String> = BTreeSet::new();
    let mut shadervariants_to_parse: BTreeSet<PathBuf> = BTreeSet::new();
    if let Some(reachable_set) = effective_reachable.as_ref() {
        // Deduplicate raw paths before scanning (effective_reachable may contain both raw and
        // canonicalized aliases for symlinks like `/var` vs `/private/var`).
        let mut unique_files: Vec<PathBuf> = target
            .reachable_files
            .as_ref()
            .into_iter()
            .flat_map(|s| s.iter().cloned())
            .collect();
        // Also include any Addressables-discovered files that were added to `reachable_set`.
        let mut seen_canon: HashSet<PathBuf> = unique_files
            .iter()
            .map(|p| fs::canonicalize(p).unwrap_or_else(|_| p.clone()))
            .collect();
        for p in reachable_set {
            let canon = fs::canonicalize(p).unwrap_or_else(|_| p.clone());
            if seen_canon.insert(canon) {
                unique_files.push(p.clone());
            }
        }
        scan_reachable_scene_and_asset_signals(
            &unique_files,
            &scan.guid_to_shader_name,
            &builtin_file_ids,
            &builtin_material_shaders,
            &mut urp_profile,
            &mut direct_asset_shader_names,
            &mut material_usage,
            &mut shadervariants_to_parse,
        );
    } else {
        // Unfiltered fallback: scan project scenes and prefabs for built-in material/shader
        // references; only update `urp_profile` when Addressables did not force a conservative
        // bypass (so `scene_signals_scanned` remains false on conservative fallback).
        if !scan.scene_files.is_empty() || !scan.prefab_files.is_empty() {
            let mut all_files =
                Vec::with_capacity(scan.scene_files.len() + scan.prefab_files.len());
            all_files.extend(scan.scene_files.iter().cloned());
            all_files.extend(scan.prefab_files.iter().cloned());
            let mut discarded_profile = UrpPrecompileProfile::default();
            let profile_out = if target.reachable_files.is_none() {
                &mut urp_profile
            } else {
                &mut discarded_profile
            };
            scan_reachable_scene_and_asset_signals(
                &all_files,
                &scan.guid_to_shader_name,
                &builtin_file_ids,
                &builtin_material_shaders,
                profile_out,
                &mut direct_asset_shader_names,
                &mut material_usage,
                &mut shadervariants_to_parse,
            );
        }
    }

    // Parse `GraphicsSettings.asset` `m_PreloadedShaders` and any reachable (or all, when
    // unfiltered) `.shadervariants` collections, merging both shader names and their preloaded
    // keyword combinations.
    if effective_reachable.is_none() {
        for path in &scan.shader_variant_files {
            shadervariants_to_parse.insert(path.clone());
        }
    }
    for path in
        collect_preloaded_shadervariants_paths(&project.root, &scan.guid_to_shadervariants_path)
    {
        shadervariants_to_parse.insert(path);
    }
    let preloaded_sv_shaders = harvest_shader_variant_collections(
        &shadervariants_to_parse,
        &scan.guid_to_shader_name,
        &builtin_file_ids,
        &mut material_usage,
    );

    // Material-driven URP subsystem signals ensure that an explicit Terrain or 2D material keeps
    // its corresponding URP feature flags enabled even if a scene scan missed a component.
    for mat_shader in material_usage.keys() {
        if mat_shader.contains("Terrain") || mat_shader.contains("terrain") {
            urp_profile.has_terrain = true;
        }
        if mat_shader.contains("2D/Sprite-")
            || mat_shader == "Hidden/Light2D"
            || mat_shader.starts_with("Hidden/Shadow2D")
        {
            urp_profile.is_2d_renderer = true;
        }
    }

    // 3. Build the closed set of shader names to pack and precompile.
    let mut wanted: BTreeSet<String> = BTreeSet::new();
    for name in
        collect_essential_shaders(&active_pipeline, has_urp, has_postprocessing, urp_profile)
    {
        if index.path_of(name).is_some() {
            wanted.insert(name.to_string());
        }
    }
    if effective_reachable.is_some() {
        // Reachability-scoped mode: include `Resources/` shaders, explicitly requested extra
        // shaders, non-ShaderGraph generated shaders (e.g. VFX outputs for reachable `.vfx`
        // assets), Addressables shader names, direct asset GUID shader refs, and `Shader.Find`
        // string literals from C# / plugin DLLs.
        wanted.extend(scan.resources_shader_names);
        wanted.extend(scan.extra_shader_names);
        for gen_name in scan.generated_shader_names {
            if !scan.shadergraph_names.contains(&gen_name) {
                wanted.insert(gen_name);
            }
        }
        for name in addressables_shader_names {
            if index.path_of(&name).is_some() {
                wanted.insert(name);
            }
        }
    } else {
        // Unfiltered fallback: include every `.shader` authored under Assets/, under any resolved
        // package's `Resources/` directory (excluding Editor/Tests/hidden `~` folders), generated
        // from ShaderGraph, or explicitly discovered.
        wanted.extend(scan.wanted_shader_names);
    }
    // Always include direct shader and built-in material shader references discovered in scenes,
    // prefabs, and assets (including built-in materials like `Default-Particle` in URP projects).
    for name in direct_asset_shader_names {
        if index.path_of(&name).is_some() {
            wanted.insert(name);
        }
    }
    // Always include static `Shader.Find("...")` literals discovered in C# / plugin DLLs.
    for name in cs_scan.shader_find_names {
        if index.path_of(&name).is_some() {
            wanted.insert(name);
        }
    }
    // Include every shader listed in ProjectSettings/GraphicsSettings.asset `m_AlwaysIncludedShaders`
    // and `m_PreloadedShaders` (`.shadervariants` collections).
    for name in
        collect_always_included_shaders(&project.root, &scan.guid_to_shader_name, &builtin_file_ids)
    {
        if index.path_of(&name).is_some() {
            wanted.insert(name);
        }
    }
    for name in preloaded_sv_shaders {
        if index.path_of(&name).is_some() {
            wanted.insert(name);
        }
    }
    // Include every shader referenced by a harvested material.
    for name in material_usage.keys() {
        if index.path_of(name).is_some() {
            wanted.insert(name.clone());
        }
    }
    // Expand transitive `Fallback`, `Dependency`, and `UsePass` dependencies under the active RP.
    let closed_shaders =
        expand_shader_closure(&mut index, &wanted, &active_pipeline, target.device, rules);

    // Resolve each selected source in closure order, preferring the lowest GUID for aliases.
    let mut shaders = Vec::with_capacity(closed_shaders.len());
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

    for name in &closed_shaders {
        let Some(path) = index.path_of(name).cloned() else {
            continue;
        };
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let guid = name_to_guid
            .get(name)
            .or_else(|| {
                unbound_shaders::bundle::strip_content_key_suffix(name)
                    .and_then(|base| name_to_guid.get(base))
            })
            .cloned();
        shaders.push(ShaderSource::new(
            name.clone(),
            path,
            guid,
            &bytes,
            &material_usage,
            &instanced_shaders,
        ));
    }
    ShaderDependencies {
        shaders,
        compute_files: scan.compute_files,
        include_files: scan.include_files,
        cg_includes,
        generated,
        profile: BuildProfile {
            device: target.device,
            linear,
            active_pipeline,
            has_urp,
            urp_profile,
            rules,
        },
        has_postprocessing,
        reachability_scoped: effective_reachable.is_some(),
    }
}

/// Engine, UI, Sprite, TMP, Blit, and Skybox shaders needed across both Built-in RP and URP.
const ESSENTIAL_COMMON_SHADERS: &[&str] = &[
    "Hidden/InternalErrorShader",
    "Hidden/InternalClear",
    "Hidden/Internal-Colored",
    "Hidden/Internal-StencilWrite",
    "Hidden/BlitCopy",
    "Hidden/BlitCopyDepth",
    "Hidden/BlitCopyWithDepth",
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
    "Unlit/Texture",
    "Unlit/Color",
    "Sprites/Default",
    "Sprites/Mask",
    "UI/Default",
    "UI/DefaultETC1",
    "UI/Default Font",
    "Skybox/Procedural",
    "Skybox/6 Sided",
    "Skybox/Cubemap",
    "Skybox/Panoramic",
    "TextMeshPro/Distance Field",
    "TextMeshPro/Mobile/Distance Field",
    "TextMeshPro/Bitmap",
    "TextMeshPro/Mobile/Bitmap",
    "TextMeshPro/Sprite",
];

/// Built-in RP shaders injected only when Built-in RP is active (`active_pipeline != "UniversalPipeline"`),
/// or when explicitly referenced by a reachable material, asset, `GraphicsSettings`, Addressables,
/// or `Shader.Find`.
pub(super) const ESSENTIAL_BUILTIN_ONLY_SHADERS: &[&str] = &[
    "Hidden/Internal-ScreenSpaceShadows",
    "Hidden/Internal-DepthNormalsTexture",
    "Hidden/Internal-DeferredShading",
    "Hidden/Internal-DeferredReflections",
    "Standard",
    "Standard (Specular setup)",
    "Unlit/Transparent",
    "Unlit/Transparent Cutout",
    "Sprites/Diffuse",
    "UI/Lit/Transparent",
    "Particles/Standard Unlit",
    "Particles/Standard Surface",
    "Mobile/Particles/Additive",
    "Mobile/Particles/Alpha Blended",
    "Legacy Shaders/Particles/Additive",
    "Legacy Shaders/Particles/Alpha Blended",
    "Legacy Shaders/Particles/Alpha Blended Premultiply",
    "Mobile/Diffuse",
    "Mobile/Bumped Diffuse",
    "Legacy Shaders/Diffuse",
    "Legacy Shaders/Specular",
    "Legacy Shaders/Bumped Diffuse",
    "Legacy Shaders/VertexLit",
];

/// Core URP runtime shaders always required when URP is the active render pipeline.
const ESSENTIAL_URP_CORE_SHADERS: &[&str] = &[
    "Universal Render Pipeline/Lit",
    "Universal Render Pipeline/Simple Lit",
    "Universal Render Pipeline/Unlit",
    "Universal Render Pipeline/Particles/Unlit",
    "Hidden/CoreSRP/CoreCopy",
    "Hidden/Core/FallbackError",
    "Hidden/Core/Blit",
    "Hidden/Universal/CoreBlit",
    "Hidden/Universal/CoreBlitColorAndDepth",
    "Hidden/Universal/FallbackError",
    "Hidden/Universal Render Pipeline/Blit",
    "Hidden/Universal Render Pipeline/CopyColor",
    "Hidden/Universal Render Pipeline/CopyDepth",
    "Hidden/Universal Render Pipeline/Sampling",
    "Hidden/Universal Render Pipeline/Scaling Setup",
    "Hidden/Universal Render Pipeline/UberPost",
    "Hidden/Universal Render Pipeline/FinalPost",
    "Hidden/Universal Render Pipeline/FallbackError",
    "Hidden/Universal Render Pipeline/MaterialError",
];

/// Feature-gated URP Deferred rendering shaders.
const ESSENTIAL_URP_DEFERRED_SHADERS: &[&str] =
    &["Hidden/Universal Render Pipeline/StencilDeferred"];

/// Feature-gated URP SSAO shaders.
const ESSENTIAL_URP_SSAO_SHADERS: &[&str] =
    &["Hidden/Universal Render Pipeline/ScreenSpaceAmbientOcclusion"];

/// Feature-gated URP screen-space shadow collector shader.
const ESSENTIAL_URP_SCREEN_SPACE_SHADOWS_SHADERS: &[&str] =
    &["Hidden/Universal Render Pipeline/ScreenSpaceShadows"];

/// Feature-gated URP 2D Renderer shaders.
const ESSENTIAL_URP_2D_SHADERS: &[&str] = &[
    "Universal Render Pipeline/2D/Sprite-Lit-Default",
    "Universal Render Pipeline/2D/Sprite-Unlit-Default",
    "Universal Render Pipeline/2D/Sprite-Mask",
    "Hidden/Light2D",
    "Hidden/ShadowProjected2D",
    "Hidden/Shadow2DShadowGeometry",
    "Hidden/Shadow2DShadowSprite",
    "Hidden/Shadow2DUnshadowGeometry",
    "Hidden/Shadow2DUnshadowSprite",
];

/// Feature-gated URP Terrain shader (dependencies pull in AddPass/BaseMap shaders automatically).
const ESSENTIAL_URP_TERRAIN_SHADERS: &[&str] = &["Universal Render Pipeline/Terrain/Lit"];

/// Feature-gated URP HDR overlay blit shader.
const ESSENTIAL_URP_HDR_SHADERS: &[&str] = &["Hidden/Universal/BlitHDROverlay"];

/// Feature-gated URP HDR color grading LUT builder shader.
const ESSENTIAL_URP_HDR_POST_SHADERS: &[&str] = &["Hidden/Universal Render Pipeline/LutBuilderHdr"];

/// Feature-gated URP Post-Processing stack shaders.
const ESSENTIAL_URP_POST_SHADERS: &[&str] = &[
    "Hidden/Universal Render Pipeline/Bloom",
    "Hidden/Universal Render Pipeline/GaussianDepthOfField",
    "Hidden/Universal Render Pipeline/BokehDepthOfField",
    "Hidden/Universal Render Pipeline/PaniniProjection",
    "Hidden/Universal Render Pipeline/CameraMotionBlur",
    "Hidden/Universal Render Pipeline/LutBuilderLdr",
    "Hidden/Universal Render Pipeline/Stop NaN",
];

/// Feature-gated URP SMAA anti-aliasing shader.
const ESSENTIAL_URP_SMAA_SHADERS: &[&str] =
    &["Hidden/Universal Render Pipeline/SubpixelMorphologicalAntialiasing"];

/// Feature-gated URP Temporal AA shader.
const ESSENTIAL_URP_TAA_SHADERS: &[&str] = &["Hidden/Universal Render Pipeline/TemporalAA"];

/// Feature-gated URP camera motion vectors shader (used by TAA, STP upscaling, and motion blur).
const ESSENTIAL_URP_MOTION_VECTORS_SHADERS: &[&str] =
    &["Hidden/Universal Render Pipeline/CameraMotionVectors"];

/// Feature-gated URP FSR/EASU upscaling shader.
const ESSENTIAL_URP_EASU_SHADERS: &[&str] =
    &["Hidden/Universal Render Pipeline/Edge Adaptive Spatial Upsampling"];

/// Feature-gated URP screen-space lens flare shader.
const ESSENTIAL_URP_LENS_FLARE_SS_SHADERS: &[&str] =
    &["Hidden/Universal Render Pipeline/LensFlareScreenSpace"];

/// Feature-gated URP data-driven lens flare shader.
const ESSENTIAL_URP_LENS_FLARE_DD_SHADERS: &[&str] =
    &["Hidden/Universal Render Pipeline/LensFlareDataDriven"];

/// Post-Processing Stack v2 shaders included automatically whenever `com.unity.postprocessing`
/// is installed (referenced from `PostProcessResources.asset` outside any `Resources/` folder).
pub(super) const ESSENTIAL_POSTPROCESSING_SHADERS: &[&str] = &[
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

/// Collects the essential shaders for the active render pipeline and detected URP feature profile.
pub(super) fn collect_essential_shaders(
    active_pipeline: &str,
    has_urp: bool,
    has_postprocessing: bool,
    urp_profile: UrpPrecompileProfile,
) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::with_capacity(64);
    out.extend_from_slice(ESSENTIAL_COMMON_SHADERS);
    if active_pipeline != "UniversalPipeline" {
        out.extend_from_slice(ESSENTIAL_BUILTIN_ONLY_SHADERS);
    }
    if has_urp && active_pipeline == "UniversalPipeline" {
        out.extend_from_slice(ESSENTIAL_URP_CORE_SHADERS);
        if urp_profile.effective_deferred() {
            out.extend_from_slice(ESSENTIAL_URP_DEFERRED_SHADERS);
        }
        if urp_profile.effective_ssao() {
            out.extend_from_slice(ESSENTIAL_URP_SSAO_SHADERS);
        }
        if urp_profile.effective_main_light_shadows() || urp_profile.screen_space_shadows {
            out.extend_from_slice(ESSENTIAL_URP_SCREEN_SPACE_SHADOWS_SHADERS);
        }
        if urp_profile.effective_is_2d_renderer() {
            out.extend_from_slice(ESSENTIAL_URP_2D_SHADERS);
        }
        if urp_profile.effective_has_terrain() {
            out.extend_from_slice(ESSENTIAL_URP_TERRAIN_SHADERS);
        }
        if urp_profile.effective_supports_hdr() {
            out.extend_from_slice(ESSENTIAL_URP_HDR_SHADERS);
        }
        if urp_profile.effective_has_post_processing() {
            out.extend_from_slice(ESSENTIAL_URP_POST_SHADERS);
            if urp_profile.effective_supports_hdr() {
                out.extend_from_slice(ESSENTIAL_URP_HDR_POST_SHADERS);
            }
            if urp_profile.effective_lens_flare_screen_space() {
                out.extend_from_slice(ESSENTIAL_URP_LENS_FLARE_SS_SHADERS);
            }
        }
        if urp_profile.effective_has_smaa() {
            out.extend_from_slice(ESSENTIAL_URP_SMAA_SHADERS);
        }
        if urp_profile.effective_has_taa() {
            out.extend_from_slice(ESSENTIAL_URP_TAA_SHADERS);
        }
        if urp_profile.effective_has_taa()
            || urp_profile.effective_upscaling_stp()
            || urp_profile.effective_has_post_processing()
        {
            out.extend_from_slice(ESSENTIAL_URP_MOTION_VECTORS_SHADERS);
        }
        if urp_profile.effective_upscaling_fsr() {
            out.extend_from_slice(ESSENTIAL_URP_EASU_SHADERS);
        }
        if urp_profile.effective_lens_flare_data_driven() {
            out.extend_from_slice(ESSENTIAL_URP_LENS_FLARE_DD_SHADERS);
        }
    }
    if has_postprocessing {
        out.extend_from_slice(ESSENTIAL_POSTPROCESSING_SHADERS);
    }
    out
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

/// Resolves the initial `m_QualitySettings` level index for a standalone build target (`Android`,
/// `iPhone`, `WebGL`, `Standalone`).
///
/// Mirrors Unity standalone player startup: honors `m_PerPlatformDefaultQuality[platform_key]`
/// when present and offered for that platform; if the platform key is absent or points to a level
/// excluded from `platform_key`, falls back to the first non-excluded level (or index `0` when
/// all levels exclude the platform), rather than Editor-only `m_CurrentQuality`.
pub(crate) fn resolve_platform_default_quality_index(
    body: &unbound_yaml::Value,
    platform_key: &str,
) -> Option<usize> {
    let levels = body.get("m_QualitySettings")?.as_seq()?;
    if levels.is_empty() {
        return None;
    }
    let is_offered = |level: &unbound_yaml::Value| {
        !level
            .get("excludedTargetPlatforms")
            .and_then(|v| v.as_seq())
            .is_some_and(|excluded| excluded.iter().any(|p| p.as_str() == Some(platform_key)))
    };
    let offered_indices: Vec<usize> = levels
        .iter()
        .enumerate()
        .filter_map(|(i, l)| is_offered(l).then_some(i))
        .collect();
    let effective_offered: Vec<usize> = if offered_indices.is_empty() {
        (0..levels.len()).collect()
    } else {
        offered_indices
    };
    let platform_default = body
        .get("m_PerPlatformDefaultQuality")
        .and_then(|m| m.get(platform_key))
        .and_then(|v| v.as_i64());
    match platform_default {
        Some(raw) if raw >= 0 => {
            let idx = raw as usize;
            if idx >= levels.len() {
                effective_offered.last().copied()
            } else if effective_offered.contains(&idx) {
                Some(idx)
            } else {
                effective_offered.first().copied()
            }
        }
        _ => effective_offered.first().copied(),
    }
}

/// Resolves the active URP pipeline asset GUID for `target_name` from `QualitySettings.asset`
/// (platform default quality level's `customRenderPipeline`) falling back to `GraphicsSettings.asset`
/// (`m_CustomRenderPipeline`).
pub(super) fn active_urp_pipeline_guid(project_root: &Path, target_name: &str) -> Option<String> {
    let qs_path = project_root.join("ProjectSettings/QualitySettings.asset");
    if let Ok(text) = fs::read_to_string(&qs_path)
        && let Ok(docs) = unbound_yaml::parse_documents(&text)
    {
        for doc in docs {
            if doc.type_name != "QualitySettings" {
                continue;
            }
            let platform_key = quality_platform_key(target_name);
            let Some(level) = resolve_platform_default_quality_index(&doc.body, platform_key)
            else {
                continue;
            };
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

pub(super) fn detect_urp_precompile_profile_from_assets(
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
pub(super) fn selection_rules_for_release(
    version: unbound_compat::UnityVersion,
) -> Option<SelectionRules> {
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
pub(super) struct ProjectShaderScan {
    pub(super) guid_to_shader_name: HashMap<String, String>,
    guid_to_shadervariants_path: HashMap<String, PathBuf>,
    pub(super) material_files: Vec<PathBuf>,
    shader_variant_files: Vec<PathBuf>,
    scene_files: Vec<PathBuf>,
    prefab_files: Vec<PathBuf>,
    pub(super) urp_asset_guids: HashMap<String, PathBuf>,
    pub(super) urp_fallback_assets: Vec<PathBuf>,
    pub(super) wanted_shader_names: BTreeSet<String>,
    resources_shader_names: BTreeSet<String>,
    assets_shader_names: BTreeSet<String>,
    shadergraph_names: BTreeSet<String>,
    generated_shader_names: BTreeSet<String>,
    extra_shader_names: BTreeSet<String>,
    pub(super) include_files: BTreeMap<String, PathBuf>,
    pub(super) compute_files: Vec<ComputeSource>,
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
    pub(super) fn scan(
        project: &Project,
        generated_dirs: &[PathBuf],
        builtin_roots: &[PathBuf],
        cg_includes: Option<&Path>,
        extra_shader_files: &[PathBuf],
        has_urp: bool,
    ) -> Self {
        let mut guid_to_shader_name = HashMap::new();
        let mut guid_to_shadervariants_path = HashMap::new();
        let mut material_files = Vec::new();
        let mut shader_variant_files = Vec::new();
        let mut scene_files = Vec::new();
        let mut prefab_files = Vec::new();
        let mut urp_asset_guids = HashMap::new();
        let mut urp_fallback_assets = Vec::new();
        let mut wanted_shader_names = BTreeSet::new();
        let mut resources_shader_names = BTreeSet::new();
        let mut assets_shader_names = BTreeSet::new();
        let mut shadergraph_names = BTreeSet::new();
        let mut generated_shader_names = BTreeSet::new();
        let mut extra_shader_names = BTreeSet::new();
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
                        let is_resources_shader = match kind {
                            ScanRootKind::Assets | ScanRootKind::Package(_) => path
                                .strip_prefix(root)
                                .is_ok_and(is_package_resources_shader_rel),
                            _ => false,
                        };
                        let wants_name = match kind {
                            ScanRootKind::Assets | ScanRootKind::Generated => true,
                            ScanRootKind::Package(_) => is_resources_shader,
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
                                    if is_resources_shader {
                                        resources_shader_names.insert(name.to_string());
                                    }
                                    if matches!(kind, ScanRootKind::Assets) {
                                        assets_shader_names.insert(name.to_string());
                                    } else if matches!(kind, ScanRootKind::Generated) {
                                        generated_shader_names.insert(name.to_string());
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
                        let is_resources_sg = match kind {
                            ScanRootKind::Assets | ScanRootKind::Package(_) => path
                                .strip_prefix(root)
                                .is_ok_and(is_package_resources_shader_rel),
                            _ => false,
                        };
                        if let Some(name) = declared_shadergraph_name(path) {
                            shadergraph_names.insert(name.clone());
                            if is_resources_sg {
                                resources_shader_names.insert(name.clone());
                            }
                            if matches!(kind, ScanRootKind::Assets) {
                                assets_shader_names.insert(name.clone());
                            }
                            if let Ok(meta_text) = fs::read_to_string(&meta_path)
                                && let Some(guid) = extract_meta_guid(&meta_text)
                            {
                                guid_to_shader_name.insert(guid.to_ascii_lowercase(), name);
                            }
                        }
                    }
                    continue;
                }
                if ext.eq_ignore_ascii_case("shadervariants") {
                    if matches!(kind, ScanRootKind::Assets | ScanRootKind::Package(_)) {
                        shader_variant_files.push(path.to_path_buf());
                        let meta_path = PathBuf::from(format!("{}.meta", path.display()));
                        if let Ok(meta_text) = fs::read_to_string(&meta_path)
                            && let Some(guid) = extract_meta_guid(&meta_text)
                        {
                            guid_to_shadervariants_path
                                .insert(guid.to_ascii_lowercase(), path.to_path_buf());
                        }
                    }
                    continue;
                }
                if ext.eq_ignore_ascii_case("unity") {
                    if matches!(kind, ScanRootKind::Assets)
                        && path
                            .strip_prefix(root)
                            .is_ok_and(|rel| !is_compute_excluded_rel(rel))
                    {
                        scene_files.push(path.to_path_buf());
                    }
                    continue;
                }
                if ext.eq_ignore_ascii_case("prefab") {
                    if matches!(kind, ScanRootKind::Assets)
                        && path
                            .strip_prefix(root)
                            .is_ok_and(|rel| !is_compute_excluded_rel(rel))
                    {
                        prefab_files.push(path.to_path_buf());
                    }
                    continue;
                }
                if ext.eq_ignore_ascii_case("mat") {
                    if matches!(kind, ScanRootKind::Assets | ScanRootKind::Package(_)) {
                        material_files.push(path.to_path_buf());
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
                if has_urp && matches!(kind, ScanRootKind::Assets | ScanRootKind::Package(_)) {
                    if ext.eq_ignore_ascii_case("meta") {
                        maybe_record_urp_asset_guid(path, &mut urp_asset_guids);
                    } else if matches!(kind, ScanRootKind::Assets)
                        && ext.eq_ignore_ascii_case("asset")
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
                    extra_shader_names.insert(name.to_string());
                }
            }
        }

        Self {
            guid_to_shader_name,
            guid_to_shadervariants_path,
            material_files,
            shader_variant_files,
            scene_files,
            prefab_files,
            urp_asset_guids,
            urp_fallback_assets,
            wanted_shader_names,
            resources_shader_names,
            assets_shader_names,
            shadergraph_names,
            generated_shader_names,
            extra_shader_names,
            include_files,
            compute_files: compute_by_key
                .into_iter()
                .map(|(rel_key, (path, bytes))| ComputeSource {
                    rel_key,
                    path,
                    bytes,
                })
                .collect(),
        }
    }
}

fn is_builtin_only_fallback_shader(name: &str) -> bool {
    ESSENTIAL_BUILTIN_ONLY_SHADERS.contains(&name)
        || name.starts_with("Legacy Shaders/")
        || name.starts_with("Mobile/")
        || matches!(
            name,
            "Diffuse"
                | "Specular"
                | "Bumped Diffuse"
                | "Bumped Specular"
                | "VertexLit"
                | "Parallax Diffuse"
                | "Parallax Specular"
                | "Self-Illumin/Diffuse"
                | "Reflective/Diffuse"
                | "Transparent/Diffuse"
                | "Transparent/Cutout/Diffuse"
        )
}

pub(super) fn expand_shader_closure(
    index: &mut ShaderIndex,
    seed: &BTreeSet<String>,
    active_pipeline: &str,
    device: GraphicsDevice,
    rules: Option<SelectionRules>,
) -> BTreeSet<String> {
    let mut closed = BTreeSet::new();
    let mut seen_raw: HashSet<String> = HashSet::new();
    let mut queue: Vec<String> = seed.iter().cloned().collect();
    let renderer_name = device.pragma_renderer();

    while let Some(name) = queue.pop() {
        if !seen_raw.insert(name.clone()) {
            continue;
        }
        let Some(path) = index.path_of(&name).cloned() else {
            closed.insert(name);
            continue;
        };
        let Ok(bytes) = fs::read(&path) else {
            closed.insert(name);
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        // Canonicalize legacy short fallback/dependency/UsePass aliases (e.g. `Fallback "Diffuse"`
        // -> `"Legacy Shaders/Diffuse"`, `Fallback "VertexLit"` -> `"Legacy Shaders/VertexLit"`)
        // so standalone bundles register the shader under its declared canonical name that
        // `Shader.Find("Legacy Shaders/...")` looks up at runtime.
        let canonical = unbound_shaders::shader_tags::declared_shader_name(&text)
            .filter(|decl| {
                *decl == name || decl.strip_prefix("Legacy Shaders/") == Some(name.as_str())
            })
            .map(str::to_string)
            .unwrap_or_else(|| name.clone());
        if !closed.insert(canonical) {
            continue;
        }
        let Some(mut lab) = ShaderLab::parse_file_for_rules(&text, &path, renderer_name, rules)
        else {
            continue;
        };
        lab.select(active_pipeline);
        let matched_active = lab.has_subshader && !lab.passes.is_empty();
        if let Some(fb) = &lab.fallback
            && !fb.eq_ignore_ascii_case("off")
            && index.path_of(fb).is_some()
            && !closed.contains(fb)
        {
            // When URP is active and a SubShader already matched under `active_pipeline`, do not
            // pull in Built-in RP fallback chains (`Fallback "Diffuse"`, `Fallback "VertexLit"`,
            // `Fallback "Standard"`, `Legacy Shaders/*`, `Mobile/*`) that never run under URP.
            let skip_builtin_fb = active_pipeline == "UniversalPipeline"
                && matched_active
                && is_builtin_only_fallback_shader(fb);
            if !skip_builtin_fb {
                queue.push(fb.clone());
            }
        }
        for (_, dep) in &lab.dependencies {
            if index.path_of(dep).is_some() && !closed.contains(dep) {
                queue.push(dep.clone());
            }
        }
        let mut pipes = vec![active_pipeline];
        if !active_pipeline.is_empty() && !matched_active {
            pipes.push("");
        }
        for pipe in pipes {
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

fn insert_normalized_path(set: &mut HashSet<PathBuf>, path: &Path) {
    set.insert(path.to_path_buf());
    if let Ok(canon) = fs::canonicalize(path) {
        set.insert(canon);
    }
}

fn path_in_normalized_set(set: &HashSet<PathBuf>, path: &Path) -> bool {
    if set.contains(path) {
        return true;
    }
    fs::canonicalize(path).is_ok_and(|canon| set.contains(&canon))
}

fn is_urp_internal_shader_name(name: &str) -> bool {
    name.starts_with("Universal Render Pipeline/")
        || name.starts_with("Hidden/Universal Render Pipeline/")
        || name.starts_with("Hidden/Universal/")
        || name.starts_with("Hidden/Core/")
        || name.starts_with("Hidden/CoreSRP/")
        || name == "Hidden/Light2D"
        || name.starts_with("Hidden/Shadow")
}

fn is_urp_config_asset(path: &Path, text: &str) -> bool {
    let path_str = path.to_string_lossy().replace('\\', "/");
    if path_str.contains("/com.unity.render-pipelines.")
        || path_str.contains("/com.unbound.render-pipelines.")
        || path_str.ends_with("/ProjectSettings/GraphicsSettings.asset")
        || path_str.ends_with("/ProjectSettings/QualitySettings.asset")
    {
        return true;
    }
    let is_svc = text.contains("ShaderVariantCollection:");
    if is_svc {
        return false;
    }
    text.contains("m_RendererDataList:")
        || text.contains("m_RenderingMode:")
        || text.contains("m_LightBlendStyles:")
        || text.contains("m_RendererFeatures:")
        || text.contains("debugShaders:")
        || text.contains("m_PostProcessData:")
        || text.contains("postProcessData:")
        || text.contains("m_RenderPipelineResources:")
        || text.contains("m_SettingsList:")
        || text.contains("m_ShaderVariantLogLevel:")
        || text.contains("m_StripDebugVariants:")
        || text.contains("UniversalRenderPipelineGlobalSettings")
}

fn yaml_ref_has_non_zero_file_id(line_value: &str) -> bool {
    let Some(pos) = line_value.find("fileID:") else {
        return false;
    };
    let rest = line_value[pos + "fileID:".len()..].trim_start();
    let mut chars = rest.chars().peekable();
    let mut len = 0usize;
    if matches!(chars.peek(), Some('-' | '+')) {
        len += 1;
        chars.next();
    }
    let digits_start = len;
    while let Some(&c) = chars.peek() {
        if c.is_ascii_digit() {
            len += 1;
            chars.next();
        } else {
            break;
        }
    }
    if len == digits_start {
        return false;
    }
    let Ok(id) = rest[..len].parse::<i64>() else {
        return false;
    };
    if id == 0 {
        return false;
    }
    if let Some(gpos) = line_value.find("guid:") {
        let grest = line_value[gpos + "guid:".len()..].trim_start();
        let guid_token = grest
            .split(|c: char| !c.is_ascii_hexdigit())
            .next()
            .unwrap_or("");
        if guid_token.is_empty() || guid_token.bytes().all(|b| b == b'0') {
            return false;
        }
    }
    true
}

fn yaml_ref_has_non_zero_guid(line_value: &str) -> bool {
    line_value.contains("guid:") && yaml_ref_has_non_zero_file_id(line_value)
}

fn strip_yaml_scalar(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('\'') && trimmed.ends_with('\''))
            || (trimmed.starts_with('"') && trimmed.ends_with('"')))
    {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    }
}

#[derive(Clone, Copy)]
enum PendingModProp {
    RenderPostProcessing,
    Antialiasing,
    Fog,
    SharedProfile,
    VolumeProfile,
    LensFlareData,
    TerrainData,
}

/// Scans reachable scenes, prefabs, ScriptableObjects, and terrain layers to detect scene-level
/// URP signals (`has_fog`, `has_lightmaps`, `has_terrain`, `has_post_processing`, AA, lens flare),
/// direct shader GUID references, and reachable `.shadervariants` collections.
pub(super) fn scan_reachable_scene_and_asset_signals(
    files: &[PathBuf],
    guid_to_shader_name: &HashMap<String, String>,
    builtin_shader_file_ids: &HashMap<(String, i64), String>,
    builtin_material_shaders: &HashMap<(&'static str, i64), BuiltinMaterialShaderInfo>,
    urp_profile: &mut UrpPrecompileProfile,
    direct_shader_names: &mut BTreeSet<String>,
    material_usage: &mut BTreeMap<String, BTreeSet<Vec<String>>>,
    shadervariants_paths: &mut BTreeSet<PathBuf>,
) {
    let mut found_any_scene = false;
    let mut guid_buf: Vec<unbound_yaml::Guid> = Vec::new();
    for path in files {
        if !path.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext == "terrainlayer" {
            urp_profile.has_terrain = true;
            continue;
        }
        if ext == "shadervariants" {
            shadervariants_paths.insert(path.clone());
            continue;
        }
        let is_scene = ext == "unity";
        let is_prefab_or_asset = matches!(
            ext.as_str(),
            "prefab"
                | "asset"
                | "controller"
                | "overridecontroller"
                | "playable"
                | "anim"
                | "guiskin"
                | "fontsettings"
        );
        if !is_scene && !is_prefab_or_asset {
            continue;
        }
        if is_scene {
            found_any_scene = true;
        }
        let Ok(bytes) = fs::read(path) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        let urp_config = ext == "asset" && is_urp_config_asset(path, &text);

        if !urp_config {
            let mut prev_was_lightmaps_key = false;
            let mut pending_mod_prop: Option<PendingModProp> = None;
            for line in text.lines() {
                let trimmed = line.trim();
                if prev_was_lightmaps_key {
                    prev_was_lightmaps_key = false;
                    if trimmed.starts_with('-') {
                        urp_profile.has_lightmaps = true;
                    }
                }
                // Track PrefabInstance `m_Modifications` overrides (`propertyPath:` -> `value:` /
                // `objectReference:`). Reset on new YAML documents or sequence entries.
                let entry_line = if let Some(rest) = trimmed.strip_prefix("- ") {
                    pending_mod_prop = None;
                    rest.trim_start()
                } else {
                    if trimmed.starts_with("--- ") || trimmed == "---" {
                        pending_mod_prop = None;
                    }
                    trimmed
                };
                if let Some(raw_prop) = entry_line.strip_prefix("propertyPath:") {
                    let prop = strip_yaml_scalar(raw_prop);
                    let leaf = prop.rsplit('.').next().unwrap_or(prop);
                    pending_mod_prop = match leaf {
                        "m_RenderPostProcessing" => Some(PendingModProp::RenderPostProcessing),
                        "m_Antialiasing" => Some(PendingModProp::Antialiasing),
                        "m_Fog" => Some(PendingModProp::Fog),
                        "sharedProfile" => Some(PendingModProp::SharedProfile),
                        "m_VolumeProfile" => Some(PendingModProp::VolumeProfile),
                        "m_LensFlareData" => Some(PendingModProp::LensFlareData),
                        "m_TerrainData" => Some(PendingModProp::TerrainData),
                        _ => None,
                    };
                } else if let Some(prop) = pending_mod_prop {
                    if let Some(raw_val) = entry_line.strip_prefix("value:") {
                        let val = strip_yaml_scalar(raw_val);
                        match prop {
                            PendingModProp::RenderPostProcessing => {
                                if val == "1" || val.eq_ignore_ascii_case("true") {
                                    urp_profile.has_post_processing = true;
                                }
                                pending_mod_prop = None;
                            }
                            PendingModProp::Antialiasing => {
                                match val {
                                    "1" => urp_profile.has_fxaa = true,
                                    "2" => urp_profile.has_smaa = true,
                                    "3" => urp_profile.has_taa = true,
                                    _ => {}
                                }
                                pending_mod_prop = None;
                            }
                            PendingModProp::Fog => {
                                if val == "1" || val.eq_ignore_ascii_case("true") {
                                    urp_profile.has_fog = true;
                                }
                                pending_mod_prop = None;
                            }
                            PendingModProp::SharedProfile
                            | PendingModProp::VolumeProfile
                            | PendingModProp::LensFlareData
                            | PendingModProp::TerrainData => {}
                        }
                    } else if let Some(raw_ref) = entry_line.strip_prefix("objectReference:") {
                        match prop {
                            PendingModProp::SharedProfile | PendingModProp::VolumeProfile => {
                                if yaml_ref_has_non_zero_guid(raw_ref) {
                                    urp_profile.has_post_processing = true;
                                }
                                pending_mod_prop = None;
                            }
                            PendingModProp::LensFlareData => {
                                if yaml_ref_has_non_zero_guid(raw_ref) {
                                    urp_profile.has_lens_flare = true;
                                }
                                pending_mod_prop = None;
                            }
                            PendingModProp::TerrainData => {
                                if yaml_ref_has_non_zero_file_id(raw_ref) {
                                    urp_profile.has_terrain = true;
                                }
                                pending_mod_prop = None;
                            }
                            PendingModProp::RenderPostProcessing
                            | PendingModProp::Antialiasing
                            | PendingModProp::Fog => {}
                        }
                    } else if !entry_line.starts_with("target:") {
                        pending_mod_prop = None;
                    }
                }
                if is_scene {
                    if let Some(val) = trimmed.strip_prefix("m_Fog:") {
                        if val.trim() == "1" {
                            urp_profile.has_fog = true;
                        }
                    } else if let Some(val) = trimmed.strip_prefix("m_LightingDataAsset:") {
                        if yaml_ref_has_non_zero_guid(val) {
                            urp_profile.has_lightmaps = true;
                        }
                    } else if trimmed == "m_Lightmaps:" {
                        prev_was_lightmaps_key = true;
                    }
                }
                if let Some(val) = trimmed.strip_prefix("m_TerrainData:") {
                    if yaml_ref_has_non_zero_file_id(val) {
                        urp_profile.has_terrain = true;
                    }
                } else if trimmed == "TerrainData:" || trimmed == "Terrain:" {
                    urp_profile.has_terrain = true;
                } else if let Some(val) = trimmed.strip_prefix("m_RenderPostProcessing:") {
                    if val.trim() == "1" {
                        urp_profile.has_post_processing = true;
                    }
                } else if let Some(val) = trimmed.strip_prefix("m_Antialiasing:") {
                    match val.trim() {
                        "1" => urp_profile.has_fxaa = true,
                        "2" => urp_profile.has_smaa = true,
                        "3" => urp_profile.has_taa = true,
                        _ => {}
                    }
                } else if let Some(val) = trimmed.strip_prefix("sharedProfile:") {
                    if yaml_ref_has_non_zero_guid(val) {
                        urp_profile.has_post_processing = true;
                    }
                } else if let Some(val) = trimmed.strip_prefix("m_VolumeProfile:") {
                    if yaml_ref_has_non_zero_guid(val) {
                        urp_profile.has_post_processing = true;
                    }
                } else if trimmed.starts_with("m_EditorClassIdentifier:")
                    && (trimmed.contains("VolumeProfile")
                        || trimmed.contains("UnityEngine.Rendering.Volume"))
                {
                    urp_profile.has_post_processing = true;
                } else if let Some(val) = trimmed.strip_prefix("m_LensFlareData:") {
                    if yaml_ref_has_non_zero_guid(val) {
                        urp_profile.has_lens_flare = true;
                    }
                } else if trimmed.starts_with("m_EditorClassIdentifier:")
                    && (trimmed.contains("LensFlareComponentSRP")
                        || trimmed.contains("LensFlareDataSRP"))
                {
                    urp_profile.has_lens_flare = true;
                }
            }
        }

        // Harvest direct shader GUID references (e.g. `[SerializeField] Shader` fields or custom
        // `ScriptableRendererFeature` shader references). For URP-internal config assets
        // (`UniversalRendererData`, `PostProcessData`, `UniversalRenderPipelineAsset`), keep only
        // non-URP custom shader references so debug/disabled URP subsystem shaders stay governed
        // by `UrpPrecompileProfile`.
        guid_buf.clear();
        crate::asset_discovery::scan_guid_references(&bytes, &mut guid_buf);
        for g in &guid_buf {
            let key = g.to_string();
            if let Some(shader_name) = guid_to_shader_name.get(&key) {
                if !urp_config || !is_urp_internal_shader_name(shader_name) {
                    direct_shader_names.insert(shader_name.clone());
                }
            }
        }

        // Harvest built-in material (`Default-Particle`, `Default-ParticleSystem`, `Default-Skybox`,
        // `Default-Line`, `Default-Material`, etc.) and built-in shader references
        // (`{fileID: <id>, guid: 0000000000000000[fe]00000000000000}`) from non-URP-config scenes,
        // prefabs, and assets so URP projects that place built-in materials on renderers still
        // bundle and precompile those built-in shaders and their keywords.
        if !urp_config {
            scan_builtin_object_refs(&bytes, |guid, file_id| {
                if let Some((shader_name, keywords)) =
                    resolve_builtin_material_shader(guid, file_id, builtin_material_shaders)
                {
                    direct_shader_names.insert(shader_name.clone());
                    if !keywords.is_empty() {
                        material_usage
                            .entry(shader_name)
                            .or_default()
                            .insert(keywords);
                    }
                } else if let Some(shader_name) =
                    resolve_builtin_shader_by_file_id(guid, file_id, builtin_shader_file_ids)
                {
                    direct_shader_names.insert(shader_name);
                }
            });
        }
    }
    if found_any_scene {
        urp_profile.scene_signals_scanned = true;
    }
}

/// Finds the first occurrence of `needle` in `haystack` (byte-level, never slices `&str`).
fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    let first = needle[0];
    let mut offset = 0usize;
    while offset + needle.len() <= haystack.len() {
        let rel = haystack[offset..haystack.len() - needle.len() + 1]
            .iter()
            .position(|&b| b == first)?;
        let pos = offset + rel;
        if &haystack[pos..pos + needle.len()] == needle {
            return Some(pos);
        }
        offset = pos + 1;
    }
    None
}

/// Scans raw YAML bytes for Unity built-in object references
/// (`{fileID: <id>, guid: 0000000000000000[fe]00000000000000}`) by jumping directly to the
/// 16-zero prefix common to both built-in archive GUIDs. Operates strictly on `&[u8]` so
/// multi-byte UTF-8 text anywhere in the file can never trigger char-boundary panics.
fn scan_builtin_object_refs(bytes: &[u8], mut on_ref: impl FnMut(&'static str, i64)) {
    const PREFIX: &[u8] = b"0000000000000000";
    let mut cursor = 0usize;
    while let Some(rel) = find_subslice(&bytes[cursor..], PREFIX) {
        let start = cursor + rel;
        cursor = start + PREFIX.len();
        if start + 32 > bytes.len() {
            break;
        }
        let candidate = &bytes[start..start + 32];
        let guid = if candidate.eq_ignore_ascii_case(BUILTIN_EXTRA_GUID.as_bytes()) {
            BUILTIN_EXTRA_GUID
        } else if candidate.eq_ignore_ascii_case(BUILTIN_DEFAULT_GUID.as_bytes()) {
            BUILTIN_DEFAULT_GUID
        } else {
            continue;
        };
        // Reject longer hex runs (not a 32-hex GUID token).
        if start > 0 && bytes[start - 1].is_ascii_hexdigit() {
            continue;
        }
        if start + 32 < bytes.len() && bytes[start + 32].is_ascii_hexdigit() {
            continue;
        }
        // Look backwards on the same line for the enclosing `{fileID: <id>, guid: ...`.
        let search_start = start.saturating_sub(96);
        let before = &bytes[search_start..start];
        let Some(brace_rel) = before.iter().rposition(|&b| b == b'{') else {
            continue;
        };
        let slice = &before[brace_rel + 1..];
        if slice.contains(&b'}') || slice.contains(&b'\n') {
            continue;
        }
        let Some(fid_pos) = find_subslice(slice, b"fileID:") else {
            continue;
        };
        let after_fid = &slice[fid_pos + b"fileID:".len()..];
        // Require a `guid:` field after `fileID:` inside the same `{...}` flow mapping.
        if find_subslice(after_fid, b"guid:").is_none() {
            continue;
        }
        let fid_end = after_fid
            .iter()
            .position(|&b| b == b',')
            .unwrap_or(after_fid.len());
        let Ok(fid_str) = std::str::from_utf8(&after_fid[..fid_end]) else {
            continue;
        };
        if let Ok(file_id) = fid_str.trim().parse::<i64>()
            && file_id > 0
        {
            on_ref(guid, file_id);
        }
    }
}

/// Resolves `.shadervariants` paths referenced in `ProjectSettings/GraphicsSettings.asset`
/// under `m_PreloadedShaders:`.
fn collect_preloaded_shadervariants_paths(
    project_root: &Path,
    guid_to_shadervariants_path: &HashMap<String, PathBuf>,
) -> Vec<PathBuf> {
    let gs = project_root
        .join("ProjectSettings")
        .join("GraphicsSettings.asset");
    let Ok(text) = fs::read_to_string(gs) else {
        return Vec::new();
    };
    let Ok(docs) = unbound_yaml::parse_documents(&text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for doc in docs {
        let Some(entries) = doc.body.get("m_PreloadedShaders").and_then(|v| v.as_seq()) else {
            continue;
        };
        for entry in entries {
            if let Some(guid) = entry.get("guid").and_then(|v| v.as_str())
                && let Some(path) = guid_to_shadervariants_path.get(&guid.to_ascii_lowercase())
            {
                out.push(path.clone());
            }
        }
    }
    out
}

/// Parses `.shadervariants` (`ShaderVariantCollection`) YAML files, returning referenced shader
/// names and merging each collection's keyword sets into `material_usage`.
pub(super) fn harvest_shader_variant_collections(
    paths: &BTreeSet<PathBuf>,
    guid_to_shader_name: &HashMap<String, String>,
    builtin_file_ids: &HashMap<(String, i64), String>,
    material_usage: &mut BTreeMap<String, BTreeSet<Vec<String>>>,
) -> BTreeSet<String> {
    let mut shaders = BTreeSet::new();
    for path in paths {
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        let Ok(docs) = unbound_yaml::parse_documents(&text) else {
            continue;
        };
        for doc in docs {
            let Some(entries) = doc.body.get("m_Shaders").and_then(|v| v.as_seq()) else {
                continue;
            };
            for entry in entries {
                let Some(first) = entry.get("first") else {
                    continue;
                };
                let Some(shader_name) =
                    resolve_material_shader_name(first, guid_to_shader_name, builtin_file_ids)
                else {
                    continue;
                };
                shaders.insert(shader_name.clone());
                let kw_entry = material_usage.entry(shader_name).or_default();
                if let Some(variants) = entry
                    .get("second")
                    .and_then(|s| s.get("variants"))
                    .and_then(|v| v.as_seq())
                {
                    for variant in variants {
                        let mut kws: Vec<String> = variant
                            .get("keywords")
                            .and_then(|k| k.as_str())
                            .map(|s| {
                                s.split_whitespace()
                                    .filter(|w| !w.is_empty())
                                    .map(String::from)
                                    .collect()
                            })
                            .unwrap_or_default();
                        kws.sort();
                        kws.dedup();
                        kw_entry.insert(kws);
                    }
                }
            }
        }
    }
    shaders
}

enum AddressablesReachability {
    Resolved {
        extra_files: BTreeSet<PathBuf>,
        extra_shader_names: BTreeSet<String>,
    },
    ConservativeFallback,
}

fn is_hex_32(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn collect_addressables_reachability(project: &Project) -> AddressablesReachability {
    let aa_data_dir = project.assets.join("AddressableAssetsData");
    let prebuilt_aa_roots = [
        project
            .unbound_dir()
            .join("Library/com.unity.addressables/aa"),
        project.root.join("Library/com.unity.addressables/aa"),
        project.assets.join("StreamingAssets/aa"),
    ];

    let has_aa_data = aa_data_dir.is_dir();
    let existing_aa_roots: Vec<&Path> = prebuilt_aa_roots
        .iter()
        .map(PathBuf::as_path)
        .filter(|p| p.is_dir())
        .collect();
    if !has_aa_data && existing_aa_roots.is_empty() {
        return AddressablesReachability::Resolved {
            extra_files: BTreeSet::new(),
            extra_shader_names: BTreeSet::new(),
        };
    }

    let mut seed_guids: BTreeSet<String> = BTreeSet::new();
    let mut seed_files: BTreeSet<PathBuf> = BTreeSet::new();
    let mut extra_shader_names: BTreeSet<String> = BTreeSet::new();
    let mut found_authoring_entries = false;

    // 1. Parse authoring Addressables groups/settings under `Assets/AddressableAssetsData/`.
    if has_aa_data {
        let mut guid_buf = Vec::new();
        for entry in WalkDir::new(&aa_data_dir)
            .into_iter()
            .filter_entry(|e| !unbound_project::is_unbound_dir(e.path()))
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            if path
                .strip_prefix(&aa_data_dir)
                .is_ok_and(is_compute_excluded_rel)
            {
                continue;
            }
            if !path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("asset"))
            {
                continue;
            }
            let Ok(bytes) = fs::read(path) else {
                return AddressablesReachability::ConservativeFallback;
            };
            let text = String::from_utf8_lossy(&bytes);
            for line in text.lines() {
                let trimmed = line.trim();
                let candidate = trimmed
                    .strip_prefix("- m_GUID:")
                    .or_else(|| trimmed.strip_prefix("m_GUID:"))
                    .or_else(|| trimmed.strip_prefix("m_AssetGUID:"));
                if let Some(raw) = candidate {
                    let g = raw.trim().trim_matches('"').trim_matches('\'');
                    if is_hex_32(g) {
                        seed_guids.insert(g.to_ascii_lowercase());
                        found_authoring_entries = true;
                    }
                }
            }
            guid_buf.clear();
            crate::asset_discovery::scan_guid_references(&bytes, &mut guid_buf);
            for g in &guid_buf {
                seed_guids.insert(g.to_string());
            }
        }
    }

    // 2. Inspect prebuilt Addressables catalogs (`catalog*.json`) and bundles (`*.bundle`).
    let mut bundle_files: Vec<PathBuf> = Vec::new();
    for aa_root in existing_aa_roots {
        for entry in WalkDir::new(aa_root).into_iter().filter_map(|e| e.ok()) {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let fname = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if fname.starts_with("catalog") && fname.ends_with(".json") {
                let Ok(text) = fs::read_to_string(path) else {
                    return AddressablesReachability::ConservativeFallback;
                };
                let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else {
                    return AddressablesReachability::ConservativeFallback;
                };
                if let Some(ids) = val.get("m_InternalIds").and_then(|v| v.as_array()) {
                    for id_val in ids {
                        let Some(id_str) = id_val.as_str() else {
                            continue;
                        };
                        let norm = id_str.replace('\\', "/");
                        if norm.starts_with("Assets/") {
                            let p = project.root.join(&norm);
                            if p.is_file() {
                                seed_files.insert(p);
                            }
                        } else if let Some(rest) = norm.strip_prefix("Packages/")
                            && let Some((pkg_name, rel)) = rest.split_once('/')
                        {
                            for pkg in &project.packages {
                                if pkg.matches_name(pkg_name) {
                                    let p = pkg.root.join(rel);
                                    if p.is_file() {
                                        seed_files.insert(p);
                                    }
                                    break;
                                }
                            }
                        }
                    }
                }
            } else if fname.ends_with(".bundle") {
                bundle_files.push(path.to_path_buf());
            }
        }
    }

    // If prebuilt `.bundle` files exist without authoring `AddressableAssetsData` entries, try
    // inspecting them directly; if any bundle fails to parse or contains materials referencing
    // external shaders we cannot resolve, fall back conservatively.
    if !bundle_files.is_empty() && !found_authoring_entries {
        for bundle_path in &bundle_files {
            let Ok(bytes) = fs::read(bundle_path) else {
                return AddressablesReachability::ConservativeFallback;
            };
            let Ok(bundle) = unbound_bundle::bundle::Bundle::parse(&bytes) else {
                return AddressablesReachability::ConservativeFallback;
            };
            for bf in &bundle.files {
                if (bf.flags & unbound_bundle::bundle::NODE_SERIALIZED) == 0 {
                    continue;
                }
                let Ok(file) = unbound_bundle::serialized::SerializedFile::parse(&bf.data) else {
                    return AddressablesReachability::ConservativeFallback;
                };
                let mut local_shaders: HashSet<i64> = HashSet::new();
                for obj in file.objects.iter().filter(|o| o.class_id == 48) {
                    if let Ok(shader) = file.read(obj.path_id) {
                        let name = shader
                            .get("m_ParsedForm")
                            .and_then(|p| p.get("m_Name"))
                            .and_then(|v| v.as_str())
                            .or_else(|| shader.get("m_Name").and_then(|v| v.as_str()))
                            .unwrap_or("");
                        if !name.is_empty() {
                            extra_shader_names.insert(name.to_string());
                            local_shaders.insert(obj.path_id);
                        }
                    }
                }
                for obj in file.objects.iter().filter(|o| o.class_id == 21) {
                    let Ok(mat) = file.read(obj.path_id) else {
                        return AddressablesReachability::ConservativeFallback;
                    };
                    let shader_pptr = mat.get("m_Shader");
                    let file_id = shader_pptr
                        .and_then(|p| p.get("m_FileID"))
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0);
                    let path_id = shader_pptr
                        .and_then(|p| p.get("m_PathID"))
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0);
                    if file_id != 0 || (path_id != 0 && !local_shaders.contains(&path_id)) {
                        return AddressablesReachability::ConservativeFallback;
                    }
                }
            }
        }
    }

    if seed_guids.is_empty() && seed_files.is_empty() {
        return AddressablesReachability::Resolved {
            extra_files: BTreeSet::new(),
            extra_shader_names,
        };
    }

    // 3. Build a GUID -> file/folder map across Assets/ and Packages/ (including folder `.meta`
    //    files so folder-level Addressables entries expand completely) and run a transitive GUID BFS.
    let mut guid_to_path: HashMap<String, PathBuf> = HashMap::new();
    let mut roots: Vec<&Path> = vec![project.assets.as_path()];
    for pkg in &project.packages {
        roots.push(pkg.root.as_path());
    }
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        for entry in WalkDir::new(root)
            .into_iter()
            .filter_entry(|e| !unbound_project::is_unbound_dir(e.path()))
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            if !path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("meta"))
            {
                continue;
            }
            if let Ok(meta_text) = fs::read_to_string(path)
                && let Some(guid) = extract_meta_guid(&meta_text)
            {
                let asset_path = path.with_extension("");
                if asset_path.exists() {
                    guid_to_path.insert(guid.to_ascii_lowercase(), asset_path);
                }
            }
        }
    }

    let mut visited: BTreeSet<PathBuf> = BTreeSet::new();
    let mut frontier: Vec<PathBuf> = Vec::new();
    let push_seed = |p: PathBuf, visited: &mut BTreeSet<PathBuf>, frontier: &mut Vec<PathBuf>| {
        if p.is_dir() {
            for entry in WalkDir::new(&p)
                .into_iter()
                .filter_entry(|e| !unbound_project::is_unbound_dir(e.path()))
                .filter_map(|e| e.ok())
            {
                if !entry.file_type().is_file() {
                    continue;
                }
                let fp = entry.path();
                if fp
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("meta"))
                {
                    continue;
                }
                if fp.strip_prefix(&p).is_ok_and(is_compute_excluded_rel) {
                    continue;
                }
                if visited.insert(fp.to_path_buf()) {
                    frontier.push(fp.to_path_buf());
                }
            }
        } else if p.is_file() && visited.insert(p.clone()) {
            frontier.push(p);
        }
    };

    for f in seed_files {
        push_seed(f, &mut visited, &mut frontier);
    }
    for g in seed_guids {
        if let Some(p) = guid_to_path.get(&g).cloned() {
            push_seed(p, &mut visited, &mut frontier);
        }
    }

    let mut guid_buf = Vec::new();
    while let Some(path) = frontier.pop() {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !matches!(
            ext.as_str(),
            "unity"
                | "prefab"
                | "mat"
                | "asset"
                | "shadervariants"
                | "controller"
                | "overridecontroller"
                | "playable"
                | "anim"
                | "terrainlayer"
                | "guiskin"
                | "fontsettings"
        ) {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        guid_buf.clear();
        crate::asset_discovery::scan_guid_references(&bytes, &mut guid_buf);
        for g in &guid_buf {
            let key = g.to_string();
            if let Some(target_path) = guid_to_path.get(&key).cloned()
                && target_path.is_file()
                && visited.insert(target_path.clone())
            {
                frontier.push(target_path);
            }
        }
    }

    AddressablesReachability::Resolved {
        extra_files: visited,
        extra_shader_names,
    }
}

#[derive(Default)]
struct CsShaderScan {
    shader_find_names: BTreeSet<String>,
    has_fog: bool,
    has_post_processing: bool,
    has_fxaa: bool,
    has_smaa: bool,
    has_taa: bool,
    has_lens_flare: bool,
    render_scale_non_one: bool,
    upscaling_point: bool,
    upscaling_fsr: bool,
    upscaling_stp: bool,
}

fn is_unity_rp_or_module_package(pkg: &unbound_project::Package) -> bool {
    let n = pkg.name.as_str();
    n.starts_with("com.unity.render-pipelines.")
        || n.starts_with("com.unbound.render-pipelines.")
        || n == "com.unity.postprocessing"
        || n.starts_with("com.unity.modules.")
}

fn is_cs_excluded_dir(name: &std::ffi::OsStr) -> bool {
    name.to_str().is_some_and(|s| {
        s.starts_with('.')
            || s.ends_with('~')
            || s.eq_ignore_ascii_case("Editor")
            || s.eq_ignore_ascii_case("Tests")
            || s.eq_ignore_ascii_case("Test")
    })
}

/// Strips C# `//` line comments and `/* ... */` block comments while preserving string literals.
fn strip_cs_comments(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = String::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'/' && i + 1 < b.len() && b[i + 1] == b'/' {
            i += 2;
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b[i] == b'/' && i + 1 < b.len() && b[i + 1] == b'*' {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(b.len());
            out.push(' ');
            continue;
        }
        if b[i] == b'@' && i + 1 < b.len() && b[i + 1] == b'"' {
            out.push('@');
            out.push('"');
            i += 2;
            while i < b.len() {
                if b[i] == b'"' {
                    out.push('"');
                    i += 1;
                    if i < b.len() && b[i] == b'"' {
                        out.push('"');
                        i += 1;
                        continue;
                    }
                    break;
                }
                let ch = src[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
            continue;
        }
        if b[i] == b'"' {
            out.push('"');
            i += 1;
            while i < b.len() {
                let ch = src[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
                if ch == '\\' && i < b.len() {
                    let esc = src[i..].chars().next().unwrap();
                    out.push(esc);
                    i += esc.len_utf8();
                    continue;
                }
                if ch == '"' {
                    break;
                }
            }
            continue;
        }
        let ch = src[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn parse_cs_string_literal(s: &str) -> Option<(String, usize)> {
    let bytes = s.as_bytes();
    if let Some(rest) = s.strip_prefix("@\"") {
        let mut out = String::new();
        let mut i = 0;
        let rb = rest.as_bytes();
        while i < rb.len() {
            if rb[i] == b'"' {
                if i + 1 < rb.len() && rb[i + 1] == b'"' {
                    out.push('"');
                    i += 2;
                    continue;
                }
                return Some((out, 2 + i + 1));
            }
            let ch = rest[i..].chars().next()?;
            out.push(ch);
            i += ch.len_utf8();
        }
        return None;
    }
    if bytes.first() == Some(&b'"') {
        let mut out = String::new();
        let mut i = 1;
        while i < bytes.len() {
            let ch = s[i..].chars().next()?;
            i += ch.len_utf8();
            if ch == '\\' && i < bytes.len() {
                let esc = s[i..].chars().next()?;
                i += esc.len_utf8();
                match esc {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    other => out.push(other),
                }
                continue;
            }
            if ch == '"' {
                return Some((out, i));
            }
            out.push(ch);
        }
    }
    None
}

fn extract_cs_shader_find_from_source(src: &str, out: &mut CsShaderScan) {
    let cleaned = strip_cs_comments(src);
    if cleaned.contains("RenderSettings.fog") {
        out.has_fog = true;
    }
    if cleaned.contains("renderPostProcessing") {
        out.has_post_processing = true;
    }
    if cleaned.contains("SubpixelMorphologicalAntiAliasing") {
        out.has_smaa = true;
    }
    if cleaned.contains("TemporalAntiAliasing") {
        out.has_taa = true;
    }
    if cleaned.contains("FastApproximateAntialiasing") {
        out.has_fxaa = true;
    }
    if cleaned.contains("LensFlareComponentSRP") {
        out.has_lens_flare = true;
    }
    if cleaned.contains("renderScale") {
        out.render_scale_non_one = true;
    }
    if cleaned.contains("UpscalingFilterSelection.Point") {
        out.upscaling_point = true;
    }
    if cleaned.contains("UpscalingFilterSelection.FSR") {
        out.upscaling_fsr = true;
    }
    if cleaned.contains("UpscalingFilterSelection.STP") {
        out.upscaling_stp = true;
    }
    if !cleaned.contains("Shader") || !cleaned.contains("Find") {
        return;
    }

    let bytes = cleaned.as_bytes();
    let mut pending_idents: BTreeSet<String> = BTreeSet::new();
    let mut search_pos = 0;
    while let Some(rel) = cleaned[search_pos..].find("Shader") {
        let start = search_pos + rel;
        search_pos = start + "Shader".len();
        // Ensure `Shader` is not part of a longer identifier like `MyShader`.
        if start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
            continue;
        }
        let mut p = search_pos;
        while p < bytes.len() && bytes[p].is_ascii_whitespace() {
            p += 1;
        }
        if bytes.get(p) != Some(&b'.') {
            continue;
        }
        p += 1;
        while p < bytes.len() && bytes[p].is_ascii_whitespace() {
            p += 1;
        }
        if !cleaned[p..].starts_with("Find") {
            continue;
        }
        p += "Find".len();
        if p < bytes.len() && (bytes[p].is_ascii_alphanumeric() || bytes[p] == b'_') {
            continue;
        }
        while p < bytes.len() && bytes[p].is_ascii_whitespace() {
            p += 1;
        }
        if bytes.get(p) != Some(&b'(') {
            continue;
        }
        p += 1;
        while p < bytes.len() && bytes[p].is_ascii_whitespace() {
            p += 1;
        }
        if let Some((lit, _)) = parse_cs_string_literal(&cleaned[p..]) {
            if !lit.is_empty() {
                out.shader_find_names.insert(lit);
            }
        } else if p < bytes.len() && (bytes[p].is_ascii_alphabetic() || bytes[p] == b'_') {
            let ident_start = p;
            while p < bytes.len() && (bytes[p].is_ascii_alphanumeric() || bytes[p] == b'_') {
                p += 1;
            }
            let ident = &cleaned[ident_start..p];
            while p < bytes.len() && bytes[p].is_ascii_whitespace() {
                p += 1;
            }
            if bytes.get(p) == Some(&b')') {
                pending_idents.insert(ident.to_string());
            }
        }
    }

    // Resolve same-file `const`/`readonly`/local string assignments for `Shader.Find(IDENT)`.
    for ident in pending_idents {
        let mut pos = 0;
        while let Some(rel) = cleaned[pos..].find(&ident) {
            let start = pos + rel;
            let end = start + ident.len();
            pos = end;
            if start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
                continue;
            }
            if end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                continue;
            }
            let mut p = end;
            while p < bytes.len() && bytes[p].is_ascii_whitespace() {
                p += 1;
            }
            if bytes.get(p) != Some(&b'=') || bytes.get(p + 1) == Some(&b'=') {
                continue;
            }
            p += 1;
            while p < bytes.len() && bytes[p].is_ascii_whitespace() {
                p += 1;
            }
            if let Some((lit, _)) = parse_cs_string_literal(&cleaned[p..])
                && !lit.is_empty()
            {
                out.shader_find_names.insert(lit);
            }
        }
    }
}

/// Scans a precompiled `.dll` plugin's UTF-16LE bytes for any custom project-authored shader name
/// (so third-party managed DLL plugins under `Assets/` that call `Shader.Find(...)` retain their
/// shaders).
fn scan_dll_for_project_shader_names(
    bytes: &[u8],
    project_shader_utf16: &[(String, Vec<u8>)],
    out: &mut BTreeSet<String>,
) {
    if bytes.len() < 64 || &bytes[..2] != b"MZ" || project_shader_utf16.is_empty() {
        return;
    }
    for (name, needle) in project_shader_utf16 {
        if out.contains(name) || needle.is_empty() || needle.len() > bytes.len() {
            continue;
        }
        if bytes.windows(needle.len()).any(|w| w == needle.as_slice()) {
            out.insert(name.clone());
        }
    }
}

fn scan_cs_shader_find_and_runtime_signals(
    project: &Project,
    assets_shader_names: &BTreeSet<String>,
) -> CsShaderScan {
    let mut out = CsShaderScan::default();
    let project_shader_utf16: Vec<(String, Vec<u8>)> = assets_shader_names
        .iter()
        .filter(|n| n.len() >= 4)
        .map(|n| {
            let utf16_bytes: Vec<u8> = n.encode_utf16().flat_map(u16::to_le_bytes).collect();
            (n.clone(), utf16_bytes)
        })
        .collect();

    let mut roots: Vec<(&Path, bool)> = vec![(project.assets.as_path(), true)];
    for pkg in &project.packages {
        if !is_unity_rp_or_module_package(pkg) {
            roots.push((pkg.root.as_path(), false));
        }
    }

    for (root, scan_dlls) in roots {
        if !root.is_dir() {
            continue;
        }
        for entry in WalkDir::new(root)
            .into_iter()
            .filter_entry(|e| {
                !unbound_project::is_unbound_dir(e.path())
                    && !(e.depth() > 0
                        && e.file_type().is_dir()
                        && is_cs_excluded_dir(e.file_name()))
            })
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if ext.eq_ignore_ascii_case("cs") {
                if let Ok(text) = fs::read_to_string(path) {
                    extract_cs_shader_find_from_source(&text, &mut out);
                }
            } else if scan_dlls
                && ext.eq_ignore_ascii_case("dll")
                && !project_shader_utf16.is_empty()
                && entry.metadata().is_ok_and(|m| m.len() <= 16 * 1024 * 1024)
                && let Ok(bytes) = fs::read(path)
            {
                scan_dll_for_project_shader_names(
                    &bytes,
                    &project_shader_utf16,
                    &mut out.shader_find_names,
                );
            }
        }
    }
    out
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
pub(super) fn collect_always_included_shaders(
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

pub(super) const BUILTIN_EXTRA_GUID: &str = "0000000000000000f000000000000000";
pub(super) const BUILTIN_DEFAULT_GUID: &str = "0000000000000000e000000000000000";

/// Reads built-in `Shader` (`class_id == 48`) `(guid, fileID) -> shader_name` entries directly
/// from the selected Unity installation's `Resources/unity_builtin_extra` and
/// `Resources/unity default resources` serialized archives so every built-in shader referenced by
/// `.mat` or `GraphicsSettings.asset` is discovered accurately for that Unity release.
pub(super) fn collect_builtin_shader_file_ids(unity_data: &Path) -> HashMap<(String, i64), String> {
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BuiltinMaterialShaderInfo {
    pub(super) shader_name: String,
    pub(super) keywords: Vec<String>,
}

/// Reads built-in `Material` (`class_id == 21`) `(guid, fileID) -> (shader_name, keywords)`
/// entries directly from the selected Unity installation's `Resources/unity_builtin_extra` and
/// `Resources/unity default resources` serialized archives so scenes/prefabs referencing built-in
/// materials (such as `Default-Particle`, `Default-ParticleSystem`, `Default-Line`,
/// `Default-Skybox`) pull in the exact shader and enabled keywords for that Unity release.
pub(super) fn collect_builtin_material_shaders(
    unity_data: &Path,
    builtin_shader_file_ids: &HashMap<(String, i64), String>,
) -> HashMap<(&'static str, i64), BuiltinMaterialShaderInfo> {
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
        for object in file.objects.iter().filter(|o| o.class_id == 21) {
            let Ok(mat) = file.read(object.path_id) else {
                continue;
            };
            let Some(shader_pptr) = mat.get("m_Shader") else {
                continue;
            };
            let ext_idx = shader_pptr
                .get("m_FileID")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let shader_path_id = shader_pptr
                .get("m_PathID")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            if shader_path_id == 0 {
                continue;
            }
            let shader_guid = if ext_idx == 0 {
                guid
            } else if ext_idx > 0
                && let Some(ext) = file.externals.get((ext_idx - 1) as usize)
            {
                let lower = ext.path.to_ascii_lowercase();
                if lower.contains("unity_builtin_extra") {
                    BUILTIN_EXTRA_GUID
                } else if lower.contains("unity default resources") {
                    BUILTIN_DEFAULT_GUID
                } else {
                    continue;
                }
            } else {
                continue;
            };
            let Some(shader_name) = resolve_builtin_shader_by_file_id(
                shader_guid,
                shader_path_id,
                builtin_shader_file_ids,
            ) else {
                continue;
            };
            let mut kws: BTreeSet<String> = BTreeSet::new();
            for list_name in ["m_ValidKeywords", "m_InvalidKeywords"] {
                if let Some(arr) = mat.get(list_name).and_then(|v| v.as_seq()) {
                    for item in arr {
                        if let Some(s) = item.as_str() {
                            let t = s.trim();
                            if !t.is_empty() {
                                kws.insert(t.to_string());
                            }
                        }
                    }
                }
            }
            if kws.is_empty()
                && let Some(raw) = mat.get("m_ShaderKeywords").and_then(|v| v.as_str())
            {
                for tok in raw.split_whitespace() {
                    if !tok.is_empty() {
                        kws.insert(tok.to_string());
                    }
                }
            }
            map.insert(
                (guid, object.path_id),
                BuiltinMaterialShaderInfo {
                    shader_name,
                    keywords: kws.into_iter().collect(),
                },
            );
        }
    }
    map
}

pub(super) fn resolve_builtin_shader_by_file_id(
    guid: &'static str,
    file_id: i64,
    builtin_file_ids: &HashMap<(String, i64), String>,
) -> Option<String> {
    if !builtin_file_ids.is_empty() {
        return builtin_file_ids.get(&(guid.to_string(), file_id)).cloned();
    }
    builtin_shader_name_for_file_id(guid, file_id).map(String::from)
}

pub(super) fn resolve_builtin_material_shader(
    guid: &'static str,
    file_id: i64,
    builtin_materials: &HashMap<(&'static str, i64), BuiltinMaterialShaderInfo>,
) -> Option<(String, Vec<String>)> {
    if !builtin_materials.is_empty() {
        return builtin_materials
            .get(&(guid, file_id))
            .map(|info| (info.shader_name.clone(), info.keywords.clone()));
    }
    builtin_material_shader_fallback(guid, file_id).map(|(name, kws)| {
        (
            name.to_string(),
            kws.iter().map(|s| (*s).to_string()).collect(),
        )
    })
}

/// Fallback built-in `Material` `(guid, fileID) -> (shader_name, keywords)` mapping for Unity
/// 6000.0 (`unity_builtin_extra` / `unity default resources`) used only when the Unity install's
/// serialized archives are unavailable (e.g. unit tests).
fn builtin_material_shader_fallback(
    guid: &str,
    file_id: i64,
) -> Option<(&'static str, &'static [&'static str])> {
    if guid == BUILTIN_DEFAULT_GUID {
        return match file_id {
            10100 => Some(("GUI/Text Shader", &[])),
            10756 => Some(("Hidden/FrameDebuggerRenderTargetDisplay", &[])),
            _ => None,
        };
    }
    if guid != BUILTIN_EXTRA_GUID {
        return None;
    }
    match file_id {
        10301 => Some(("Legacy Shaders/Particles/Alpha Blended Premultiply", &[])),
        10302 => Some(("Legacy Shaders/Diffuse", &[])),
        10303 => Some(("Standard", &[])),
        10304 => Some(("Skybox/Procedural", &["_SUNDISK_SIMPLE"])),
        10306 => Some(("Legacy Shaders/Particles/Alpha Blended Premultiply", &[])),
        10308 => Some(("Particles/Standard Unlit", &["_ALPHABLEND_ON"])),
        10754 => Some(("Sprites/Default", &[])),
        10758 => Some(("Sprites/Mask", &[])),
        _ => None,
    }
}

struct ParsedMaterialRecord {
    shader_name: Option<String>,
    parent_guid: Option<String>,
    own_kws: Vec<String>,
    has_own_kws: bool,
    instancing: bool,
}

pub(super) fn harvest_material_keywords_from_paths(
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

pub(super) fn resolve_material_shader_name(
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
    const BUILTIN_ZERO_GUID: &str = "00000000000000000000000000000000";
    let is_builtin_guid = guid.is_empty()
        || guid == BUILTIN_ZERO_GUID
        || guid == BUILTIN_EXTRA_GUID
        || guid == BUILTIN_DEFAULT_GUID;
    if !is_builtin_guid {
        return guid_to_shader_name.get(&guid).cloned();
    }
    let lookup_guid = if guid.is_empty() || guid == BUILTIN_ZERO_GUID {
        BUILTIN_EXTRA_GUID
    } else {
        guid.as_str()
    };
    if let Some(name) = builtin_file_ids.get(&(lookup_guid.to_string(), file_id)) {
        return Some(name.clone());
    }
    builtin_shader_name_for_file_id(lookup_guid, file_id).map(String::from)
}

/// Fallback built-in shader `(guid, fileID) -> name` mapping for Unity 6000.0 (`values.jsonl`)
/// used only when Unity's `Resources/unity_builtin_extra` / `Resources/unity default resources`
/// serialized archives are unavailable.
pub(super) fn builtin_shader_name_for_file_id(guid: &str, file_id: i64) -> Option<&'static str> {
    if guid == BUILTIN_DEFAULT_GUID {
        return match file_id {
            17 => Some("Hidden/InternalErrorShader"),
            68 => Some("Hidden/InternalClear"),
            69 => Some("Hidden/Internal-Colored"),
            70 => Some("Hidden/Internal-Loading"),
            10101 => Some("GUI/Text Shader"),
            10755 => Some("Hidden/FrameDebuggerRenderTargetDisplay"),
            _ => None,
        };
    }
    match file_id {
        1 => Some("Legacy Shaders/Diffuse Fast"),
        2 => Some("Legacy Shaders/Bumped Diffuse"),
        3 => Some("Legacy Shaders/Specular"),
        4 => Some("Legacy Shaders/Bumped Specular"),
        5 => Some("Legacy Shaders/Diffuse Detail"),
        6 => Some("Legacy Shaders/VertexLit"),
        7 => Some("Legacy Shaders/Diffuse"),
        8 => Some("Legacy Shaders/Parallax Diffuse"),
        9 => Some("Legacy Shaders/Parallax Specular"),
        10 => Some("Legacy Shaders/Self-Illumin/Diffuse"),
        11 => Some("Legacy Shaders/Self-Illumin/Bumped Diffuse"),
        12 => Some("Legacy Shaders/Self-Illumin/Specular"),
        13 => Some("Legacy Shaders/Self-Illumin/Bumped Specular"),
        14 => Some("Legacy Shaders/Self-Illumin/VertexLit"),
        15 => Some("Legacy Shaders/Self-Illumin/Parallax Diffuse"),
        16 => Some("Legacy Shaders/Self-Illumin/Parallax Specular"),
        20 => Some("Legacy Shaders/Reflective/Diffuse"),
        21 => Some("Legacy Shaders/Reflective/Bumped Diffuse"),
        22 => Some("Legacy Shaders/Reflective/Specular"),
        23 => Some("Legacy Shaders/Reflective/Bumped Specular"),
        24 => Some("Legacy Shaders/Reflective/VertexLit"),
        25 => Some("Legacy Shaders/Reflective/Bumped Unlit"),
        26 => Some("Legacy Shaders/Reflective/Bumped VertexLit"),
        27 => Some("Legacy Shaders/Reflective/Parallax Diffuse"),
        28 => Some("Legacy Shaders/Reflective/Parallax Specular"),
        30 => Some("Legacy Shaders/Transparent/Diffuse"),
        31 => Some("Legacy Shaders/Transparent/Bumped Diffuse"),
        32 => Some("Legacy Shaders/Transparent/Specular"),
        33 => Some("Legacy Shaders/Transparent/Bumped Specular"),
        34 => Some("Legacy Shaders/Transparent/VertexLit"),
        35 => Some("Legacy Shaders/Transparent/Parallax Diffuse"),
        36 => Some("Legacy Shaders/Transparent/Parallax Specular"),
        40 => Some("Legacy Shaders/Lightmapped/VertexLit"),
        41 => Some("Legacy Shaders/Lightmapped/Diffuse"),
        42 => Some("Legacy Shaders/Lightmapped/Bumped Diffuse"),
        43 => Some("Legacy Shaders/Lightmapped/Specular"),
        44 => Some("Legacy Shaders/Lightmapped/Bumped Specular"),
        45 => Some("Standard (Specular setup)"),
        46 => Some("Standard"),
        47 => Some("Autodesk Interactive"),
        50 => Some("Legacy Shaders/Transparent/Cutout/VertexLit"),
        51 => Some("Legacy Shaders/Transparent/Cutout/Diffuse"),
        52 => Some("Legacy Shaders/Transparent/Cutout/Bumped Diffuse"),
        53 => Some("Legacy Shaders/Transparent/Cutout/Specular"),
        54 => Some("Legacy Shaders/Transparent/Cutout/Bumped Specular"),
        100 => Some("Legacy Shaders/Decal"),
        101 => Some("FX/Flare"),
        103 => Some("Skybox/Cubemap"),
        104 => Some("Skybox/6 Sided"),
        105 => Some("Hidden/Internal-Halo"),
        106 => Some("Skybox/Procedural"),
        108 => Some("Skybox/Panoramic"),
        200 => Some("Legacy Shaders/Particles/Additive"),
        201 => Some("Legacy Shaders/Particles/~Additive-Multiply"),
        202 => Some("Legacy Shaders/Particles/Additive (Soft)"),
        203 => Some("Legacy Shaders/Particles/Alpha Blended"),
        205 => Some("Legacy Shaders/Particles/Multiply"),
        206 => Some("Legacy Shaders/Particles/Multiply (Double)"),
        207 => Some("Legacy Shaders/Particles/Alpha Blended Premultiply"),
        208 => Some("Legacy Shaders/Particles/VertexLit Blended"),
        209 => Some("Legacy Shaders/Particles/Anim Alpha Blended"),
        210 => Some("Particles/Standard Surface"),
        211 => Some("Particles/Standard Unlit"),
        10500 => Some("Hidden/TerrainEngine/Details/Vertexlit"),
        10700 => Some("Mobile/Skybox"),
        10701 => Some("Mobile/VertexLit"),
        10703 => Some("Mobile/Diffuse"),
        10704 => Some("Mobile/Bumped Diffuse"),
        10705 => Some("Mobile/Bumped Specular"),
        10706 => Some("Mobile/Bumped Specular (1 Directional Realtime Light)"),
        10707 => Some("Mobile/VertexLit (Only Directional Lights)"),
        10708 => Some("Mobile/Unlit (Supports Lightmap)"),
        10720 => Some("Mobile/Particles/Additive"),
        10721 => Some("Mobile/Particles/Alpha Blended"),
        10722 => Some("Mobile/Particles/VertexLit Blended"),
        10723 => Some("Mobile/Particles/Multiply"),
        10750 => Some("Unlit/Transparent"),
        10751 => Some("Unlit/Transparent Cutout"),
        10752 => Some("Unlit/Texture"),
        10753 => Some("Sprites/Default"),
        10755 => Some("Unlit/Color"),
        10757 => Some("Sprites/Mask"),
        10760 => Some("UI/Unlit/Transparent"),
        10761 => Some("UI/Unlit/Detail"),
        10762 => Some("UI/Unlit/Text"),
        10763 => Some("UI/Unlit/Text Detail"),
        10764 => Some("UI/Lit/Transparent"),
        10765 => Some("UI/Lit/Bumped"),
        10766 => Some("UI/Lit/Detail"),
        10767 => Some("UI/Lit/Refraction"),
        10768 => Some("UI/Lit/Refraction Detail"),
        10770 => Some("UI/Default"),
        10782 => Some("UI/Default Font"),
        10783 => Some("UI/DefaultETC1"),
        10800 => Some("Sprites/Diffuse"),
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

pub(super) fn detect_active_pipeline_in_root(project_root: &Path, has_urp: bool) -> String {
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
