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
    /// Optional reachable project/package asset files computed by asset discovery (enabled build
    /// scenes, `Resources/`, `StreamingAssets/`, `ProjectSettings/`, transitive refs). When `Some`,
    /// shader and material selection is restricted to reachable assets plus `GraphicsSettings`
    /// (`m_AlwaysIncludedShaders` / `m_PreloadedShaders`), Addressables groups/catalogs,
    /// `Resources/` shaders, static `Shader.Find` literals, and active-pipeline essentials. When
    /// `None`, falls back to unfiltered scanning of all project shaders and materials.
    pub reachable_files: Option<BTreeSet<PathBuf>>,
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
const ESSENTIAL_BUILTIN_ONLY_SHADERS: &[&str] = &[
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

/// Collects the essential shaders for the active render pipeline and detected URP feature profile.
fn collect_essential_shaders(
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

/// Cache version for host-side mobile/standalone shader precompilation selection, compute kernels & UAV rules.
const PRECOMPILE_CACHE_VERSION: u32 = 45;

/// Script GUID of `ScreenSpaceAmbientOcclusion.cs` in Unity's `com.unity.render-pipelines.universal` package.
const UNITY_URP_SSAO_SCRIPT_GUID: &str = "f62c9c65cf3354c93be831c8bc075510";
/// Script GUID of `ScreenSpaceAmbientOcclusion.cs` in Unbound's `com.unbound.render-pipelines.universal` package.
const UNBOUND_URP_SSAO_SCRIPT_GUID: &str = "424d9f4c96b84b3d988183c8413bb640";
/// Script GUID of `Renderer2DData.cs` in Unity's `com.unity.render-pipelines.universal` package.
const UNITY_URP_RENDERER2D_SCRIPT_GUID: &str = "11145981673336645838492a2d98e247";
/// Script GUID of `ScreenSpaceShadows.cs` in Unity's `com.unity.render-pipelines.universal` package.
const UNITY_URP_SCREEN_SPACE_SHADOWS_SCRIPT_GUID: &str = "f710d853a60e49e46958e52d85a98b13";

/// URP render-pipeline, renderer-asset, and scene/material features detected in the project so
/// standalone precompilation includes the exact runtime shaders & keyword combinations (GPU
/// Resident Drawer, Forward/Deferred/Forward+, 2D vs 3D renderer, shadows, HDR, MSAA, Adaptive
/// Probe Volumes, soft-shadow quality tiers, reflection probe blending, SSAO, additional lights,
/// fog, lightmaps, terrain, post-processing) without variant explosion for disabled subsystems.
///
/// When `parsed == false` (no active URP pipeline/renderer asset could be parsed) or
/// `scene_signals_scanned == false`, all corresponding `effective_*` queries conservatively
/// return `true` so no required shader or variant is stripped.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct UrpPrecompileProfile {
    parsed: bool,
    gpu_resident_drawer: bool,
    forward: bool,
    deferred: bool,
    forward_plus: bool,
    is_2d_renderer: bool,
    renderer_seen: bool,
    main_light_shadows: bool,
    main_light_shadows_seen: bool,
    soft_shadows: bool,
    soft_shadows_seen: bool,
    soft_shadows_low: bool,
    soft_shadows_medium: bool,
    soft_shadows_high: bool,
    supports_hdr: bool,
    supports_hdr_seen: bool,
    msaa_samples: u8,
    render_scale_non_one: bool,
    probe_volumes_l1: bool,
    probe_volumes_l2: bool,
    reflection_probe_blending: bool,
    reflection_probe_blending_seen: bool,
    reflection_probe_box_projection: bool,
    reflection_probe_box_projection_seen: bool,
    ssao: bool,
    screen_space_shadows: bool,
    additional_lights: bool,
    additional_lights_vertex: bool,
    additional_lights_seen: bool,
    additional_light_shadows: bool,
    additional_light_shadows_seen: bool,
    upscaling_point: bool,
    upscaling_fsr: bool,
    upscaling_stp: bool,
    upscaling_seen: bool,
    lens_flare_screen_space: bool,
    lens_flare_data_driven: bool,
    lens_flare_seen: bool,
    scene_signals_scanned: bool,
    has_fog: bool,
    has_lightmaps: bool,
    has_terrain: bool,
    has_post_processing: bool,
    has_fxaa: bool,
    has_smaa: bool,
    has_taa: bool,
    has_lens_flare: bool,
}

impl UrpPrecompileProfile {
    fn effective_main_light_shadows(&self) -> bool {
        !self.parsed || !self.main_light_shadows_seen || self.main_light_shadows
    }

    fn effective_soft_shadows(&self) -> bool {
        !self.parsed
            || !self.soft_shadows_seen
            || self.soft_shadows
            || self.soft_shadows_low
            || self.soft_shadows_medium
            || self.soft_shadows_high
    }

    fn effective_additional_lights(&self) -> bool {
        !self.parsed || !self.additional_lights_seen || self.additional_lights
    }

    fn effective_additional_light_shadows(&self) -> bool {
        !self.parsed || !self.additional_light_shadows_seen || self.additional_light_shadows
    }

    fn effective_deferred(&self) -> bool {
        !self.parsed || !self.renderer_seen || self.deferred
    }

    fn effective_forward_plus(&self) -> bool {
        !self.parsed || !self.renderer_seen || self.forward_plus
    }

    fn effective_is_2d_renderer(&self) -> bool {
        !self.parsed || !self.renderer_seen || self.is_2d_renderer
    }

    fn effective_ssao(&self) -> bool {
        !self.parsed || !self.renderer_seen || self.ssao
    }

    fn effective_supports_hdr(&self) -> bool {
        !self.parsed || !self.supports_hdr_seen || self.supports_hdr
    }

    fn effective_reflection_probe_blending(&self) -> bool {
        !self.parsed || !self.reflection_probe_blending_seen || self.reflection_probe_blending
    }

    fn effective_reflection_probe_box_projection(&self) -> bool {
        !self.parsed
            || !self.reflection_probe_box_projection_seen
            || self.reflection_probe_box_projection
    }

    fn effective_has_fog(&self) -> bool {
        !self.scene_signals_scanned || self.has_fog
    }

    fn effective_has_lightmaps(&self) -> bool {
        !self.scene_signals_scanned || self.has_lightmaps
    }

    fn effective_has_terrain(&self) -> bool {
        !self.scene_signals_scanned || self.has_terrain
    }

    fn effective_has_post_processing(&self) -> bool {
        !self.scene_signals_scanned || self.has_post_processing
    }

    fn effective_has_fxaa(&self) -> bool {
        !self.scene_signals_scanned || self.has_fxaa
    }

    fn effective_has_smaa(&self) -> bool {
        !self.scene_signals_scanned || self.has_smaa
    }

    fn effective_has_taa(&self) -> bool {
        !self.scene_signals_scanned || self.has_taa
    }

    fn effective_upscaling_point(&self) -> bool {
        !self.parsed || !self.upscaling_seen || self.upscaling_point || self.render_scale_non_one
    }

    fn effective_upscaling_fsr(&self) -> bool {
        !self.parsed || !self.upscaling_seen || self.upscaling_fsr
    }

    fn effective_upscaling_stp(&self) -> bool {
        !self.parsed || !self.upscaling_seen || self.upscaling_stp
    }

    fn effective_lens_flare_screen_space(&self) -> bool {
        (!self.parsed || !self.lens_flare_seen || self.lens_flare_screen_space)
            && self.effective_has_post_processing()
    }

    fn effective_lens_flare_data_driven(&self) -> bool {
        (!self.parsed || !self.lens_flare_seen || self.lens_flare_data_driven)
            && (!self.scene_signals_scanned || self.has_lens_flare)
    }

    fn fold_into(&self, hasher: &mut blake3::Hasher) {
        hasher.update(&[
            u8::from(self.parsed),
            u8::from(self.gpu_resident_drawer),
            u8::from(self.forward),
            u8::from(self.deferred),
            u8::from(self.forward_plus),
            u8::from(self.is_2d_renderer),
            u8::from(self.renderer_seen),
            u8::from(self.main_light_shadows),
            u8::from(self.main_light_shadows_seen),
            u8::from(self.soft_shadows),
            u8::from(self.soft_shadows_seen),
            u8::from(self.soft_shadows_low),
            u8::from(self.soft_shadows_medium),
            u8::from(self.soft_shadows_high),
            u8::from(self.supports_hdr),
            u8::from(self.supports_hdr_seen),
            self.msaa_samples,
            u8::from(self.render_scale_non_one),
            u8::from(self.probe_volumes_l1),
            u8::from(self.probe_volumes_l2),
            u8::from(self.reflection_probe_blending),
            u8::from(self.reflection_probe_blending_seen),
            u8::from(self.reflection_probe_box_projection),
            u8::from(self.reflection_probe_box_projection_seen),
            u8::from(self.ssao),
            u8::from(self.screen_space_shadows),
            u8::from(self.additional_lights),
            u8::from(self.additional_lights_vertex),
            u8::from(self.additional_lights_seen),
            u8::from(self.additional_light_shadows),
            u8::from(self.additional_light_shadows_seen),
            u8::from(self.upscaling_point),
            u8::from(self.upscaling_fsr),
            u8::from(self.upscaling_stp),
            u8::from(self.upscaling_seen),
            u8::from(self.lens_flare_screen_space),
            u8::from(self.lens_flare_data_driven),
            u8::from(self.lens_flare_seen),
            u8::from(self.scene_signals_scanned),
            u8::from(self.has_fog),
            u8::from(self.has_lightmaps),
            u8::from(self.has_terrain),
            u8::from(self.has_post_processing),
            u8::from(self.has_fxaa),
            u8::from(self.has_smaa),
            u8::from(self.has_taa),
            u8::from(self.has_lens_flare),
        ]);
    }

    fn scan_yaml_text(&mut self, text: &str) {
        let mut has_probe_volumes = false;
        let mut sh_bands: Option<i32> = None;
        let mut soft_shadows_supported = false;
        let mut soft_shadow_quality: Option<i32> = None;
        let mut matched_urp_field = false;
        for line in text.lines() {
            let trimmed = line.trim();
            if let Some(val) = trimmed.strip_prefix("m_GPUResidentDrawerMode:") {
                matched_urp_field = true;
                if matches!(val.trim(), "1" | "2") {
                    self.gpu_resident_drawer = true;
                }
            } else if let Some(val) = trimmed.strip_prefix("m_RenderingMode:") {
                matched_urp_field = true;
                self.renderer_seen = true;
                match val.trim() {
                    "0" => self.forward = true,
                    "1" => self.deferred = true,
                    "2" => self.forward_plus = true,
                    _ => {}
                }
            } else if let Some(val) = trimmed.strip_prefix("m_RendererType:") {
                matched_urp_field = true;
                if val.trim() == "2" {
                    self.is_2d_renderer = true;
                    self.renderer_seen = true;
                }
            } else if trimmed.starts_with("m_LightBlendStyles:")
                || trimmed.starts_with("m_MaxLightRenderTextureCount:")
                || trimmed.starts_with("m_LightRenderTextureScale:")
                || trimmed.contains(UNITY_URP_RENDERER2D_SCRIPT_GUID)
            {
                matched_urp_field = true;
                self.is_2d_renderer = true;
                self.renderer_seen = true;
            } else if trimmed.starts_with("m_RendererFeatures:") {
                matched_urp_field = true;
                self.renderer_seen = true;
            } else if let Some(val) = trimmed.strip_prefix("m_MainLightShadowsSupported:") {
                matched_urp_field = true;
                self.main_light_shadows_seen = true;
                if val.trim() == "1" {
                    self.main_light_shadows = true;
                }
            } else if let Some(val) = trimmed.strip_prefix("m_SupportsHDR:") {
                matched_urp_field = true;
                self.supports_hdr_seen = true;
                if val.trim() == "1" {
                    self.supports_hdr = true;
                }
            } else if let Some(val) = trimmed.strip_prefix("m_MSAA:") {
                matched_urp_field = true;
                if let Ok(samples) = val.trim().parse::<u8>() {
                    let normalized = if samples == 0 { 1 } else { samples };
                    self.msaa_samples = self.msaa_samples.max(normalized);
                }
            } else if let Some(val) = trimmed.strip_prefix("m_RenderScale:") {
                matched_urp_field = true;
                if let Ok(scale) = val.trim().parse::<f32>()
                    && (scale - 1.0).abs() > 1e-4
                {
                    self.render_scale_non_one = true;
                }
            } else if let Some(val) = trimmed.strip_prefix("m_UpscalingFilter:") {
                matched_urp_field = true;
                self.upscaling_seen = true;
                match val.trim() {
                    "2" => self.upscaling_point = true,
                    "3" => self.upscaling_fsr = true,
                    "4" => self.upscaling_stp = true,
                    _ => {}
                }
            } else if let Some(val) = trimmed.strip_prefix("m_SupportScreenSpaceLensFlare:") {
                matched_urp_field = true;
                self.lens_flare_seen = true;
                if val.trim() == "1" {
                    self.lens_flare_screen_space = true;
                }
            } else if let Some(val) = trimmed.strip_prefix("m_SupportDataDrivenLensFlare:") {
                matched_urp_field = true;
                self.lens_flare_seen = true;
                if val.trim() == "1" {
                    self.lens_flare_data_driven = true;
                }
            } else if let Some(val) = trimmed.strip_prefix("m_LightProbeSystem:") {
                matched_urp_field = true;
                if val.trim() == "1" {
                    has_probe_volumes = true;
                }
            } else if let Some(val) = trimmed.strip_prefix("m_ProbeVolumeSHBands:") {
                matched_urp_field = true;
                sh_bands = val.trim().parse::<i32>().ok();
            } else if let Some(val) = trimmed.strip_prefix("m_ReflectionProbeBlending:") {
                matched_urp_field = true;
                self.reflection_probe_blending_seen = true;
                if val.trim() == "1" {
                    self.reflection_probe_blending = true;
                }
            } else if let Some(val) = trimmed.strip_prefix("m_ReflectionProbeBoxProjection:") {
                matched_urp_field = true;
                self.reflection_probe_box_projection_seen = true;
                if val.trim() == "1" {
                    self.reflection_probe_box_projection = true;
                }
            } else if let Some(val) = trimmed.strip_prefix("m_SoftShadowsSupported:") {
                matched_urp_field = true;
                self.soft_shadows_seen = true;
                if val.trim() == "1" {
                    soft_shadows_supported = true;
                    self.soft_shadows = true;
                }
            } else if let Some(val) = trimmed.strip_prefix("m_SoftShadowQuality:") {
                matched_urp_field = true;
                soft_shadow_quality = val.trim().parse::<i32>().ok();
            } else if let Some(val) = trimmed.strip_prefix("m_AdditionalLightsRenderingMode:") {
                matched_urp_field = true;
                self.additional_lights_seen = true;
                match val.trim() {
                    "1" => self.additional_lights = true,
                    "2" => self.additional_lights_vertex = true,
                    _ => {}
                }
            } else if let Some(val) = trimmed.strip_prefix("m_AdditionalLightShadowsSupported:") {
                matched_urp_field = true;
                self.additional_light_shadows_seen = true;
                if val.trim() == "1" {
                    self.additional_light_shadows = true;
                }
            } else if (trimmed.starts_with("m_Name:")
                && trimmed.contains("ScreenSpaceAmbientOcclusion"))
                || trimmed.contains(UNITY_URP_SSAO_SCRIPT_GUID)
                || trimmed.contains(UNBOUND_URP_SSAO_SCRIPT_GUID)
                || trimmed.starts_with("AOMethod:")
            {
                matched_urp_field = true;
                self.ssao = true;
            } else if (trimmed.starts_with("m_Name:") && trimmed.contains("ScreenSpaceShadows"))
                || trimmed.contains(UNITY_URP_SCREEN_SPACE_SHADOWS_SCRIPT_GUID)
            {
                matched_urp_field = true;
                self.screen_space_shadows = true;
            }
        }
        if matched_urp_field {
            self.parsed = true;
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
    guid_to_shadervariants_path: HashMap<String, PathBuf>,
    material_files: Vec<PathBuf>,
    shader_variant_files: Vec<PathBuf>,
    scene_files: Vec<PathBuf>,
    prefab_files: Vec<PathBuf>,
    urp_asset_guids: HashMap<String, PathBuf>,
    urp_fallback_assets: Vec<PathBuf>,
    wanted_shader_names: BTreeSet<String>,
    resources_shader_names: BTreeSet<String>,
    assets_shader_names: BTreeSet<String>,
    shadergraph_names: BTreeSet<String>,
    generated_shader_names: BTreeSet<String>,
    extra_shader_names: BTreeSet<String>,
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
        u8::from(effective_reachable.is_some()),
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

    let mut bundle = PrecompiledShaderBundle {
        device: format!("{:?}", target.device),
        unity_version: project.version.to_string(),
        shaders: packed_entries,
        variants: compiled_variants,
        compute_kernels: compiled_compute_kernels,
    };
    if target.target_name.eq_ignore_ascii_case("Android") {
        bundle.populate_gles_pretranslated();
    }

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

        // Select passes under the active pipeline. `ShaderLab::select("UniversalPipeline")`
        // already matches untagged SubShaders (UI/Sprites/Blit/Skybox), so only fall back to
        // `""` when the active pipeline matched no passes at all — never compile Built-in
        // fallback SubShaders when a `UniversalPipeline` SubShader already matched.
        lab.select(active_pipeline);
        let mut pipelines_to_scan = vec![active_pipeline];
        if !active_pipeline.is_empty() && lab.passes.is_empty() {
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
                if has_urp && active_pipeline == "UniversalPipeline" && urp_profile.parsed {
                    let lm_lower = raw_light_mode.as_deref().unwrap_or("").to_ascii_lowercase();
                    if (lm_lower == "universalgbuffer" && !urp_profile.effective_deferred())
                        || ((lm_lower == "universal2d" || lm_lower == "normalsrendering")
                            && !urp_profile.effective_is_2d_renderer())
                        || (lm_lower == "shadowcaster"
                            && !urp_profile.effective_main_light_shadows()
                            && !urp_profile.effective_additional_light_shadows())
                        || matches!(lm_lower.as_str(), "meta" | "sceneselectionpass" | "picking")
                    {
                        continue;
                    }
                }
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

    // Always include base variant (`[]`) and every exact material keyword set (including
    // `ShaderVariantCollection` entries merged into `material_sets`). Do NOT synthesize
    // unreferenced single-keyword removal subsets here: per Unity 6000.0 shader variant stripping
    // rules, `#pragma shader_feature` combinations absent from all included materials and
    // `ShaderVariantCollection`s are stripped from player builds so runtime `DisableKeyword` on a
    // `shader_feature` falls back to the closest compiled subset (e.g. `[]`). Runtime-toggleable
    // `#pragma multi_compile` / `#pragma dynamic_branch` combinations are expanded separately in
    // `resolve_job_selected_variants`.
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
    for m in material_sets {
        let mut norm = m.clone();
        norm.sort();
        norm.dedup();
        if !norm.is_empty() && base_seen.insert(norm.clone()) {
            base_sets.push(norm);
        }
    }

    let mut dynamic_extras: Vec<&[&str]> = Vec::new();
    let include_ui_fog = !has_urp || urp_profile.effective_has_fog();
    if is_ui {
        if include_ui_fog {
            dynamic_extras.push(&["FOG_LINEAR"]);
        }
        dynamic_extras.push(&["PIXELSNAP_ON"]);
        dynamic_extras.push(&["UNITY_UI_CLIP_RECT"]);
        dynamic_extras.push(&["UNITY_UI_ALPHACLIP"]);
        dynamic_extras.push(&["UNITY_UI_CLIP_RECT", "UNITY_UI_ALPHACLIP"]);
        if include_ui_fog {
            dynamic_extras.push(&["UNITY_UI_CLIP_RECT", "FOG_LINEAR"]);
            dynamic_extras.push(&["UNITY_UI_ALPHACLIP", "FOG_LINEAR"]);
            dynamic_extras.push(&["UNITY_UI_CLIP_RECT", "UNITY_UI_ALPHACLIP", "FOG_LINEAR"]);
        }
    }
    if shader_name.starts_with("TextMeshPro/") {
        dynamic_extras.push(&["OUTLINE_ON"]);
        dynamic_extras.push(&["UNDERLAY_ON"]);
        dynamic_extras.push(&["OUTLINE_ON", "UNDERLAY_ON"]);
        if include_ui_fog {
            dynamic_extras.push(&["FOG_LINEAR", "OUTLINE_ON"]);
            dynamic_extras.push(&["FOG_LINEAR", "UNDERLAY_ON"]);
            dynamic_extras.push(&["FOG_LINEAR", "OUTLINE_ON", "UNDERLAY_ON"]);
        }
    }
    if mode_lower == "forwardbase" || (mode_lower.is_empty() && !(has_urp && urp_profile.parsed)) {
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
        // Built-in Shadowmask mode (`QualitySettings.shadowmaskMode == Shadowmask`) enables
        // `LIGHTMAP_SHADOW_MIXING` on dynamic (non-lightmapped) renderers too, and
        // `SHADOWS_SHADOWMASK` (plus `LIGHTMAP_SHADOW_MIXING` in Shadowmask mode, or alone in
        // DistanceShadowmask mode) on lightmapped renderers (`Lightmapping.ApplyShadowmask`).
        dynamic_extras.push(&["LIGHTMAP_SHADOW_MIXING"]);
        dynamic_extras.push(&["LIGHTMAP_SHADOW_MIXING", "SHADOWS_SCREEN"]);
        dynamic_extras.push(&["DIRECTIONAL", "LIGHTMAP_SHADOW_MIXING"]);
        dynamic_extras.push(&["DIRECTIONAL", "LIGHTMAP_SHADOW_MIXING", "SHADOWS_SCREEN"]);
        dynamic_extras.push(&["DIRECTIONAL", "LIGHTMAP_SHADOW_MIXING", "FOG_LINEAR"]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_SHADOW_MIXING",
            "SHADOWS_SCREEN",
            "FOG_LINEAR",
        ]);
        dynamic_extras.push(&["DIRECTIONAL", "LIGHTMAP_SHADOW_MIXING", "FOG_EXP2"]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_SHADOW_MIXING",
            "SHADOWS_SCREEN",
            "FOG_EXP2",
        ]);
        dynamic_extras.push(&["DIRECTIONAL", "LIGHTMAP_ON", "SHADOWS_SHADOWMASK"]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_ON",
            "SHADOWS_SHADOWMASK",
            "SHADOWS_SCREEN",
        ]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_ON",
            "SHADOWS_SHADOWMASK",
            "FOG_LINEAR",
        ]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_ON",
            "SHADOWS_SHADOWMASK",
            "SHADOWS_SCREEN",
            "FOG_LINEAR",
        ]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_ON",
            "DIRLIGHTMAP_COMBINED",
            "SHADOWS_SHADOWMASK",
        ]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_ON",
            "DIRLIGHTMAP_COMBINED",
            "SHADOWS_SHADOWMASK",
            "SHADOWS_SCREEN",
        ]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_ON",
            "LIGHTMAP_SHADOW_MIXING",
            "SHADOWS_SHADOWMASK",
        ]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_ON",
            "LIGHTMAP_SHADOW_MIXING",
            "SHADOWS_SHADOWMASK",
            "SHADOWS_SCREEN",
        ]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_ON",
            "LIGHTMAP_SHADOW_MIXING",
            "SHADOWS_SHADOWMASK",
            "FOG_LINEAR",
        ]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_ON",
            "LIGHTMAP_SHADOW_MIXING",
            "SHADOWS_SHADOWMASK",
            "SHADOWS_SCREEN",
            "FOG_LINEAR",
        ]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_ON",
            "DIRLIGHTMAP_COMBINED",
            "LIGHTMAP_SHADOW_MIXING",
            "SHADOWS_SHADOWMASK",
            "SHADOWS_SCREEN",
        ]);
        dynamic_extras.push(&["DIRECTIONAL", "SHADOWS_SCREEN", "FOG_LINEAR"]);
        dynamic_extras.push(&["DIRECTIONAL", "SHADOWS_SCREEN", "FOG_EXP2"]);
        dynamic_extras.push(&["DIRECTIONAL", "FOG_LINEAR"]);
        dynamic_extras.push(&["DIRECTIONAL", "FOG_EXP2"]);
        // Built-in ForwardBase vertex-lit point/spot lights (`Shade4PointLights` via
        // `VERTEXLIGHT_ON` when lights overflow `QualitySettings.pixelLightCount` or are marked
        // NotImportant; matches Unity 6000.0.71f1 ForwardBase `multi_compile_fwdbase`).
        dynamic_extras.push(&["VERTEXLIGHT_ON"]);
        dynamic_extras.push(&["SHADOWS_SCREEN", "VERTEXLIGHT_ON"]);
        dynamic_extras.push(&["FOG_LINEAR", "VERTEXLIGHT_ON"]);
        dynamic_extras.push(&["FOG_LINEAR", "SHADOWS_SCREEN", "VERTEXLIGHT_ON"]);
        dynamic_extras.push(&["FOG_EXP", "VERTEXLIGHT_ON"]);
        dynamic_extras.push(&["FOG_EXP", "SHADOWS_SCREEN", "VERTEXLIGHT_ON"]);
        dynamic_extras.push(&["FOG_EXP2", "VERTEXLIGHT_ON"]);
        dynamic_extras.push(&["FOG_EXP2", "SHADOWS_SCREEN", "VERTEXLIGHT_ON"]);
        dynamic_extras.push(&["DIRECTIONAL", "VERTEXLIGHT_ON"]);
        dynamic_extras.push(&["DIRECTIONAL", "SHADOWS_SCREEN", "VERTEXLIGHT_ON"]);
        dynamic_extras.push(&["DIRECTIONAL", "FOG_LINEAR", "VERTEXLIGHT_ON"]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "SHADOWS_SCREEN",
            "FOG_LINEAR",
            "VERTEXLIGHT_ON",
        ]);
        dynamic_extras.push(&["DIRECTIONAL", "FOG_EXP", "VERTEXLIGHT_ON"]);
        dynamic_extras.push(&["DIRECTIONAL", "SHADOWS_SCREEN", "FOG_EXP", "VERTEXLIGHT_ON"]);
        dynamic_extras.push(&["DIRECTIONAL", "FOG_EXP2", "VERTEXLIGHT_ON"]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "SHADOWS_SCREEN",
            "FOG_EXP2",
            "VERTEXLIGHT_ON",
        ]);
        dynamic_extras.push(&["DIRECTIONAL", "LIGHTMAP_SHADOW_MIXING", "VERTEXLIGHT_ON"]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_SHADOW_MIXING",
            "SHADOWS_SCREEN",
            "VERTEXLIGHT_ON",
        ]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_SHADOW_MIXING",
            "FOG_LINEAR",
            "VERTEXLIGHT_ON",
        ]);
        dynamic_extras.push(&[
            "DIRECTIONAL",
            "LIGHTMAP_SHADOW_MIXING",
            "SHADOWS_SCREEN",
            "FOG_LINEAR",
            "VERTEXLIGHT_ON",
        ]);
    } else if mode_lower.is_empty() && has_urp && urp_profile.parsed {
        // Untagged passes under a parsed URP profile (UI/Sprites/Blit/Skybox/Unlit) never run
        // Built-in ForwardBase `DIRECTIONAL`/`SHADOWS_SCREEN`/`LIGHTMAP_SHADOW_MIXING` matrices.
        if !shader_name.starts_with("Hidden/") && !shader_name.starts_with("Skybox/") {
            dynamic_extras.push(&["PIXELSNAP_ON"]);
        }
        if urp_profile.effective_has_fog() {
            dynamic_extras.push(&["FOG_LINEAR"]);
            dynamic_extras.push(&["FOG_EXP"]);
            dynamic_extras.push(&["FOG_EXP2"]);
        }
        if urp_profile.effective_has_lightmaps() {
            dynamic_extras.push(&["LIGHTMAP_ON"]);
            dynamic_extras.push(&["LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED"]);
        }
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
        if !(has_urp && urp_profile.parsed) {
            dynamic_extras.push(&["SHADOWS_DEPTH"]);
            dynamic_extras.push(&["SHADOWS_CUBE"]);
            dynamic_extras.push(&["FOG_LINEAR", "SHADOWS_DEPTH"]);
            dynamic_extras.push(&["FOG_LINEAR", "SHADOWS_CUBE"]);
            if has_urp {
                dynamic_extras.push(&["_CASTING_PUNCTUAL_LIGHT_SHADOW"]);
            }
        } else if urp_profile.effective_additional_light_shadows() {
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
        let main_sh = urp_profile.effective_main_light_shadows();
        let soft_sh = main_sh && urp_profile.effective_soft_shadows();
        let add_lights = urp_profile.effective_additional_lights();
        let add_sh = add_lights && urp_profile.effective_additional_light_shadows();
        let fplus = urp_profile.effective_forward_plus();
        let ssao = urp_profile.effective_ssao();
        let refl_blend = urp_profile.effective_reflection_probe_blending();
        let refl_box = urp_profile.effective_reflection_probe_box_projection();
        let fog = urp_profile.effective_has_fog();
        let lm = urp_profile.effective_has_lightmaps();
        let hdr = urp_profile.effective_supports_hdr();

        if shader_name.contains("Blit")
            || shader_name == "Hidden/Universal Render Pipeline/FinalPost"
        {
            dynamic_extras.push(&["_LINEAR_TO_SRGB_CONVERSION"]);
            if hdr {
                dynamic_extras.push(&["BLIT_DECODE_HDR"]);
                dynamic_extras.push(&["_LINEAR_TO_SRGB_CONVERSION", "BLIT_DECODE_HDR"]);
            }
        }
        if shader_name == "Hidden/Universal Render Pipeline/StencilDeferred" {
            if urp_profile.effective_deferred() {
                let ssao_opts: &[bool] = if ssao { &[false, true] } else { &[false] };
                for render_pass in [false, true] {
                    for &with_ssao in ssao_opts {
                        let mut append = |kws: &[&str]| {
                            let mut v: Vec<String> = kws.iter().map(|s| (*s).to_string()).collect();
                            if with_ssao {
                                v.push("_SCREEN_SPACE_OCCLUSION".to_string());
                            }
                            if render_pass {
                                v.push("_RENDER_PASS_ENABLED".to_string());
                            }
                            push(v);
                        };
                        // Punctual point & spot deferred lighting passes.
                        if add_lights {
                            for kind in ["_POINT", "_SPOT"] {
                                append(&[kind]);
                                if add_sh {
                                    append(&[kind, "_ADDITIONAL_LIGHT_SHADOWS"]);
                                    if urp_profile.effective_soft_shadows() {
                                        append(&[
                                            kind,
                                            "_ADDITIONAL_LIGHT_SHADOWS",
                                            "_SHADOWS_SOFT",
                                        ]);
                                    }
                                }
                                if urp_profile.effective_soft_shadows() {
                                    append(&[kind, "_SHADOWS_SOFT"]);
                                }
                            }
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
                            if main_sh {
                                for shadow_flags in [
                                    &["_MAIN_LIGHT_SHADOWS"][..],
                                    &["_MAIN_LIGHT_SHADOWS_CASCADE"],
                                ] {
                                    let mut combined: Vec<&str> = dir_flags.to_vec();
                                    combined.extend_from_slice(shadow_flags);
                                    append(&combined);
                                    if soft_sh {
                                        combined.push("_SHADOWS_SOFT");
                                        append(&combined);
                                    }
                                }
                            }
                        }
                        // ClearStencil / SSAO & Fog passes.
                        append(&[]);
                        if fog {
                            append(&["FOG_LINEAR"]);
                            append(&["FOG_EXP"]);
                            append(&["FOG_EXP2"]);
                        }
                    }
                }
            }
        } else if shader_name == "Hidden/Universal Render Pipeline/ScreenSpaceAmbientOcclusion" {
            if ssao {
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
            }
        } else if shader_name == "Hidden/Universal Render Pipeline/LutBuilderHdr"
            || shader_name == "Hidden/Universal Render Pipeline/LutBuilderLdr"
        {
            dynamic_extras.push(&["_TONEMAP_ACES"]);
            dynamic_extras.push(&["_TONEMAP_NEUTRAL"]);
        } else if shader_name == "Hidden/Light2D" {
            if urp_profile.effective_is_2d_renderer() {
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
            }
        } else if shader_name == "Hidden/Universal Render Pipeline/Bloom" {
            dynamic_extras.push(&["_BLOOM_HQ"]);
            dynamic_extras.push(&["_ENABLE_ALPHA_OUTPUT"]);
            dynamic_extras.push(&["_BLOOM_HQ", "_ENABLE_ALPHA_OUTPUT"]);
        } else if shader_name == "Hidden/Universal Render Pipeline/CopyDepth" {
            dynamic_extras.push(&["_OUTPUT_DEPTH"]);
            let msaa = urp_profile.msaa_samples;
            if !urp_profile.parsed || msaa == 0 {
                dynamic_extras.push(&["_DEPTH_MSAA_2"]);
                dynamic_extras.push(&["_DEPTH_MSAA_4"]);
                dynamic_extras.push(&["_DEPTH_MSAA_8"]);
                dynamic_extras.push(&["_DEPTH_MSAA_2", "_OUTPUT_DEPTH"]);
                dynamic_extras.push(&["_DEPTH_MSAA_4", "_OUTPUT_DEPTH"]);
                dynamic_extras.push(&["_DEPTH_MSAA_8", "_OUTPUT_DEPTH"]);
            } else {
                if msaa == 2 {
                    dynamic_extras.push(&["_DEPTH_MSAA_2"]);
                    dynamic_extras.push(&["_DEPTH_MSAA_2", "_OUTPUT_DEPTH"]);
                } else if msaa == 4 {
                    dynamic_extras.push(&["_DEPTH_MSAA_4"]);
                    dynamic_extras.push(&["_DEPTH_MSAA_4", "_OUTPUT_DEPTH"]);
                } else if msaa >= 8 {
                    dynamic_extras.push(&["_DEPTH_MSAA_8"]);
                    dynamic_extras.push(&["_DEPTH_MSAA_8", "_OUTPUT_DEPTH"]);
                }
            }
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
        } else if shader_name == "Hidden/Universal Render Pipeline/FinalPost" {
            let mut filter_opts: Vec<&str> = vec![""];
            if urp_profile.effective_upscaling_point() {
                filter_opts.push("_POINT_SAMPLING");
            }
            if urp_profile.effective_upscaling_fsr() {
                filter_opts.push("_RCAS");
                if hdr {
                    filter_opts.push("_EASU_RCAS_AND_HDR_INPUT");
                }
            }
            let fxaa_opts: &[&str] = if urp_profile.effective_has_fxaa() {
                &["", "_FXAA"]
            } else {
                &[""]
            };
            let grain_opts: &[&str] = if urp_profile.effective_has_post_processing() {
                &["", "_FILM_GRAIN"]
            } else {
                &[""]
            };
            for &filter in &filter_opts {
                for &fxaa in fxaa_opts {
                    for &grain in grain_opts {
                        for dither in ["", "_DITHERING"] {
                            for alpha in ["", "_ENABLE_ALPHA_OUTPUT"] {
                                for srgb in ["", "_LINEAR_TO_SRGB_CONVERSION"] {
                                    let mut v = Vec::new();
                                    for k in [filter, fxaa, grain, dither, alpha, srgb] {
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
            }
        } else if shader_name == "Hidden/Universal Render Pipeline/UberPost" {
            // Minimal passthrough/no-stack UberPost variants are always required whenever an
            // intermediate RT blits to the final target even when `m_RenderPostProcessing == 0`.
            const SRGB_COMBOS: &[&[&str]] = &[
                &[],
                &["_LINEAR_TO_SRGB_CONVERSION"],
                &["_USE_FAST_SRGB_LINEAR_CONVERSION"],
                &[
                    "_LINEAR_TO_SRGB_CONVERSION",
                    "_USE_FAST_SRGB_LINEAR_CONVERSION",
                ],
            ];
            for dither in ["", "_DITHERING"] {
                for &srgb in SRGB_COMBOS {
                    let mut v: Vec<String> = srgb.iter().map(|s| (*s).to_string()).collect();
                    if !dither.is_empty() {
                        v.push(dither.to_string());
                    }
                    push(v);
                }
            }
            if urp_profile.effective_has_post_processing() {
                let grade_opts: &[&str] = if hdr {
                    &["", "_HDR_GRADING", "_TONEMAP_ACES", "_TONEMAP_NEUTRAL"]
                } else {
                    &["", "_TONEMAP_ACES", "_TONEMAP_NEUTRAL"]
                };
                for bloom in ["", "_BLOOM_LQ", "_BLOOM_HQ"] {
                    for &grade in grade_opts {
                        for distort in ["", "_DISTORTION"] {
                            for &srgb in SRGB_COMBOS {
                                let mut v: Vec<String> =
                                    srgb.iter().map(|s| (*s).to_string()).collect();
                                for k in [bloom, grade, distort] {
                                    if !k.is_empty() {
                                        v.push(k.to_string());
                                    }
                                }
                                push(v);
                            }
                        }
                        for extra in ["_DITHERING", "_CHROMATIC_ABERRATION", "_FILM_GRAIN"] {
                            let mut v = vec![extra.to_string()];
                            for k in [bloom, grade] {
                                if !k.is_empty() {
                                    v.push(k.to_string());
                                }
                            }
                            push(v.clone());
                            let mut v_fast = v;
                            v_fast.push("_USE_FAST_SRGB_LINEAR_CONVERSION".to_string());
                            push(v_fast);
                        }
                    }
                }
                for dirt_bloom in ["_BLOOM_LQ_DIRT", "_BLOOM_HQ_DIRT"] {
                    for &grade in grade_opts {
                        for &srgb in SRGB_COMBOS {
                            let mut v: Vec<String> =
                                srgb.iter().map(|s| (*s).to_string()).collect();
                            v.push(dirt_bloom.to_string());
                            if !grade.is_empty() {
                                v.push(grade.to_string());
                            }
                            push(v);
                        }
                    }
                }
            }
        }
        let urp_combo_allowed = |combo: &[&str]| -> bool {
            for &kw in combo {
                let ok = match kw {
                    "_MAIN_LIGHT_SHADOWS" | "_MAIN_LIGHT_SHADOWS_CASCADE" => main_sh,
                    "_SHADOWS_SOFT" => soft_sh,
                    "_ADDITIONAL_LIGHTS" => add_lights,
                    "_ADDITIONAL_LIGHTS_VERTEX" => urp_profile.additional_lights_vertex,
                    "_ADDITIONAL_LIGHT_SHADOWS" => add_sh,
                    "_FORWARD_PLUS" => fplus,
                    "_SCREEN_SPACE_OCCLUSION" => ssao,
                    "_REFLECTION_PROBE_BLENDING" => refl_blend,
                    "_REFLECTION_PROBE_BOX_PROJECTION" => refl_box,
                    "FOG_LINEAR" | "FOG_EXP" | "FOG_EXP2" => fog,
                    "LIGHTMAP_ON"
                    | "DIRLIGHTMAP_COMBINED"
                    | "SHADOWS_SHADOWMASK"
                    | "LIGHTMAP_SHADOW_MIXING"
                    | "DYNAMICLIGHTMAP_ON" => lm,
                    _ => true,
                };
                if !ok {
                    return false;
                }
            }
            true
        };
        if mode_lower == "universalgbuffer" && urp_profile.effective_deferred() {
            for combo in [
                &["_RENDER_PASS_ENABLED"][..],
                &["_REFLECTION_PROBE_BLENDING"],
                &["_RENDER_PASS_ENABLED", "_REFLECTION_PROBE_BLENDING"],
                &[
                    "_MAIN_LIGHT_SHADOWS",
                    "_SHADOWS_SOFT",
                    "_REFLECTION_PROBE_BLENDING",
                    "_RENDER_PASS_ENABLED",
                ],
                &[
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_SHADOWS_SOFT",
                    "_REFLECTION_PROBE_BLENDING",
                    "_RENDER_PASS_ENABLED",
                ],
                &["LIGHTMAP_ON"],
                &["LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED"],
                &["LIGHTMAP_ON", "_RENDER_PASS_ENABLED"],
                &[
                    "LIGHTMAP_ON",
                    "DIRLIGHTMAP_COMBINED",
                    "_RENDER_PASS_ENABLED",
                ],
                &[
                    "LIGHTMAP_ON",
                    "DIRLIGHTMAP_COMBINED",
                    "_MAIN_LIGHT_SHADOWS",
                    "_SHADOWS_SOFT",
                    "_REFLECTION_PROBE_BLENDING",
                    "_RENDER_PASS_ENABLED",
                ],
                &[
                    "LIGHTMAP_ON",
                    "DIRLIGHTMAP_COMBINED",
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_SHADOWS_SOFT",
                    "_REFLECTION_PROBE_BLENDING",
                    "_RENDER_PASS_ENABLED",
                ],
                &[
                    "LIGHTMAP_ON",
                    "DIRLIGHTMAP_COMBINED",
                    "SHADOWS_SHADOWMASK",
                    "_RENDER_PASS_ENABLED",
                ],
            ] {
                if urp_combo_allowed(combo) {
                    dynamic_extras.push(combo);
                }
            }
        }
        if mode_lower == "srpdefaultunlit" && fog {
            dynamic_extras.push(&["FOG_LINEAR"]);
            dynamic_extras.push(&["FOG_EXP2"]);
        }
        if mode_lower == "universalforward"
            || mode_lower == "universalforwardonly"
            || (mode_lower == "universal2d" && urp_profile.effective_is_2d_renderer())
        {
            for combo in [
                &["_MAIN_LIGHT_SHADOWS"][..],
                &["_MAIN_LIGHT_SHADOWS", "_SHADOWS_SOFT"],
                &["_MAIN_LIGHT_SHADOWS_CASCADE"],
                &["_MAIN_LIGHT_SHADOWS_CASCADE", "_SHADOWS_SOFT"],
                &["_MAIN_LIGHT_SHADOWS", "_ADDITIONAL_LIGHTS"],
                &["_MAIN_LIGHT_SHADOWS_CASCADE", "_ADDITIONAL_LIGHTS"],
                &[
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_ADDITIONAL_LIGHTS",
                    "_SHADOWS_SOFT",
                ],
                &[
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_ADDITIONAL_LIGHTS",
                    "_ADDITIONAL_LIGHT_SHADOWS",
                    "_SHADOWS_SOFT",
                    "_SCREEN_SPACE_OCCLUSION",
                    "_REFLECTION_PROBE_BLENDING",
                ],
                &["_ADDITIONAL_LIGHTS"],
                &["_ADDITIONAL_LIGHTS_VERTEX"],
                &["_MAIN_LIGHT_SHADOWS", "_ADDITIONAL_LIGHTS_VERTEX"],
                &["_MAIN_LIGHT_SHADOWS_CASCADE", "_ADDITIONAL_LIGHTS_VERTEX"],
                &["_FORWARD_PLUS"],
                &["_MAIN_LIGHT_SHADOWS_CASCADE", "_FORWARD_PLUS"],
                &[
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_SHADOWS_SOFT",
                    "_FORWARD_PLUS",
                ],
                // URP forward fog variants (scenes using RenderSettings.fog enable FOG_LINEAR /
                // FOG_EXP / FOG_EXP2 globally alongside main/additional light & Forward+ keywords).
                &["FOG_LINEAR"],
                &["FOG_LINEAR", "_FORWARD_PLUS"],
                &["FOG_LINEAR", "_MAIN_LIGHT_SHADOWS"],
                &["FOG_LINEAR", "_MAIN_LIGHT_SHADOWS", "_FORWARD_PLUS"],
                &["FOG_LINEAR", "_MAIN_LIGHT_SHADOWS_CASCADE"],
                &["FOG_LINEAR", "_MAIN_LIGHT_SHADOWS_CASCADE", "_SHADOWS_SOFT"],
                &["FOG_LINEAR", "_MAIN_LIGHT_SHADOWS_CASCADE", "_FORWARD_PLUS"],
                &["FOG_LINEAR", "_ADDITIONAL_LIGHTS"],
                &["FOG_LINEAR", "_ADDITIONAL_LIGHTS_VERTEX"],
                &["FOG_LINEAR", "_MAIN_LIGHT_SHADOWS", "_ADDITIONAL_LIGHTS"],
                &[
                    "FOG_LINEAR",
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_ADDITIONAL_LIGHTS",
                ],
                &[
                    "FOG_LINEAR",
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_ADDITIONAL_LIGHTS",
                    "_SHADOWS_SOFT",
                ],
                &[
                    "FOG_LINEAR",
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_SHADOWS_SOFT",
                    "_FORWARD_PLUS",
                ],
                &["FOG_EXP"],
                &["FOG_EXP", "_FORWARD_PLUS"],
                &["FOG_EXP2"],
                &["FOG_EXP2", "_FORWARD_PLUS"],
                &["FOG_EXP2", "_MAIN_LIGHT_SHADOWS_CASCADE"],
                &["FOG_EXP2", "_MAIN_LIGHT_SHADOWS_CASCADE", "_FORWARD_PLUS"],
                &[
                    "FOG_EXP2",
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_ADDITIONAL_LIGHTS",
                ],
                // URP baked & directional lightmap variants (scenes with baked LightingData enable
                // LIGHTMAP_ON and optionally DIRLIGHTMAP_COMBINED / SHADOWS_SHADOWMASK /
                // LIGHTMAP_SHADOW_MIXING / DYNAMICLIGHTMAP_ON alongside fog, shadows, and Forward+).
                &["LIGHTMAP_ON"],
                &["LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED"],
                &["LIGHTMAP_ON", "_FORWARD_PLUS"],
                &["LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED", "_FORWARD_PLUS"],
                &["LIGHTMAP_ON", "FOG_LINEAR"],
                &["LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED", "FOG_LINEAR"],
                &["LIGHTMAP_ON", "FOG_LINEAR", "_FORWARD_PLUS"],
                &[
                    "LIGHTMAP_ON",
                    "DIRLIGHTMAP_COMBINED",
                    "FOG_LINEAR",
                    "_FORWARD_PLUS",
                ],
                &["LIGHTMAP_ON", "FOG_EXP"],
                &["LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED", "FOG_EXP"],
                &["LIGHTMAP_ON", "FOG_EXP2"],
                &["LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED", "FOG_EXP2"],
                &[
                    "LIGHTMAP_ON",
                    "DIRLIGHTMAP_COMBINED",
                    "FOG_EXP2",
                    "_FORWARD_PLUS",
                ],
                &["LIGHTMAP_ON", "SHADOWS_SHADOWMASK"],
                &["LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED", "SHADOWS_SHADOWMASK"],
                &[
                    "LIGHTMAP_ON",
                    "LIGHTMAP_SHADOW_MIXING",
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                ],
                &[
                    "LIGHTMAP_ON",
                    "DIRLIGHTMAP_COMBINED",
                    "LIGHTMAP_SHADOW_MIXING",
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "FOG_LINEAR",
                ],
                &[
                    "LIGHTMAP_ON",
                    "DIRLIGHTMAP_COMBINED",
                    "SHADOWS_SHADOWMASK",
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "FOG_LINEAR",
                ],
                &[
                    "LIGHTMAP_ON",
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_SHADOWS_SOFT",
                ],
                &[
                    "LIGHTMAP_ON",
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_ADDITIONAL_LIGHTS",
                    "_SHADOWS_SOFT",
                ],
                &[
                    "LIGHTMAP_ON",
                    "DIRLIGHTMAP_COMBINED",
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_ADDITIONAL_LIGHTS",
                    "_SHADOWS_SOFT",
                ],
                &[
                    "LIGHTMAP_ON",
                    "DIRLIGHTMAP_COMBINED",
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_ADDITIONAL_LIGHTS",
                    "_SHADOWS_SOFT",
                    "_REFLECTION_PROBE_BLENDING",
                    "_REFLECTION_PROBE_BOX_PROJECTION",
                ],
                &[
                    "LIGHTMAP_ON",
                    "DIRLIGHTMAP_COMBINED",
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_SHADOWS_SOFT",
                    "_FORWARD_PLUS",
                ],
                &[
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_ADDITIONAL_LIGHTS",
                    "_SHADOWS_SOFT",
                    "_REFLECTION_PROBE_BLENDING",
                    "_REFLECTION_PROBE_BOX_PROJECTION",
                ],
                &[
                    "LIGHTMAP_ON",
                    "DIRLIGHTMAP_COMBINED",
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_ADDITIONAL_LIGHTS",
                    "_SHADOWS_SOFT",
                    "FOG_LINEAR",
                ],
                &[
                    "LIGHTMAP_ON",
                    "DIRLIGHTMAP_COMBINED",
                    "_MAIN_LIGHT_SHADOWS_CASCADE",
                    "_SHADOWS_SOFT",
                    "_FORWARD_PLUS",
                    "FOG_LINEAR",
                ],
                &["LIGHTMAP_ON", "DYNAMICLIGHTMAP_ON"],
                &[
                    "LIGHTMAP_ON",
                    "DIRLIGHTMAP_COMBINED",
                    "DYNAMICLIGHTMAP_ON",
                    "FOG_LINEAR",
                ],
            ] {
                if urp_combo_allowed(combo) {
                    dynamic_extras.push(combo);
                }
            }
            if mode_lower == "universal2d" && urp_profile.effective_is_2d_renderer() {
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
            // `_MAIN_LIGHT_SHADOWS` + `_SHADOWS_SOFT` + shadowless combinations when main-light
            // shadows are enabled so URP 6000.0 Forward+/APV scenes hit exact variants across
            // shadow and pre-shadow passes.
            let mut shadow_pairs: Vec<(Option<&str>, Option<&str>)> = vec![(None, None)];
            if urp_profile.effective_main_light_shadows() {
                if urp_profile.effective_soft_shadows() {
                    shadow_pairs.push((Some("_MAIN_LIGHT_SHADOWS"), Some("_SHADOWS_SOFT")));
                    shadow_pairs.push((Some("_MAIN_LIGHT_SHADOWS_CASCADE"), Some("_SHADOWS_SOFT")));
                    for &soft in &soft_tiers {
                        if soft != "_SHADOWS_SOFT" {
                            shadow_pairs.push((Some("_MAIN_LIGHT_SHADOWS_CASCADE"), Some(soft)));
                        }
                    }
                } else {
                    shadow_pairs.push((Some("_MAIN_LIGHT_SHADOWS"), None));
                    shadow_pairs.push((Some("_MAIN_LIGHT_SHADOWS_CASCADE"), None));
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
                            if probe.is_none()
                                && sh.is_some()
                                && urp_profile.effective_has_lightmaps()
                            {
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
                        if !with_ssao
                            && sh == Some("_MAIN_LIGHT_SHADOWS_CASCADE")
                            && urp_profile.effective_has_fog()
                        {
                            let mut with_fog = kws.clone();
                            with_fog.push("FOG_LINEAR");
                            active_profile_extras.push(with_fog);
                        }
                        if probe.is_none()
                            && sh == Some("_MAIN_LIGHT_SHADOWS_CASCADE")
                            && urp_profile.effective_has_lightmaps()
                        {
                            let mut with_lm = kws.clone();
                            with_lm.push("LIGHTMAP_ON");
                            active_profile_extras.push(with_lm);
                        }
                        // Forward & Deferred-transparent (`UniversalForward` / `UniversalForwardOnly`)
                        // passes evaluate per-pixel punctual lights and their shadows directly when
                        // Forward+ is not active. Precompile those combinations (including directional
                        // lightmaps) for the primary shadow pairs so `pick_best_variant` never drops
                        // `_ADDITIONAL_LIGHTS` or `LIGHTMAP_ON` on transparent/forward surfaces while
                        // keeping variant counts compact.
                        let is_primary_add_light_pair = (sh.is_some()
                            && soft == Some("_SHADOWS_SOFT"))
                            || (sh.is_some() && !urp_profile.effective_soft_shadows())
                            || (sh.is_none() && !urp_profile.effective_main_light_shadows());
                        if (mode_lower == "universalforward"
                            || mode_lower == "universalforwardonly")
                            && urp_profile.additional_lights
                            && !urp_profile.forward_plus
                            && is_primary_add_light_pair
                        {
                            let mut with_add = kws;
                            with_add.push("_ADDITIONAL_LIGHTS");
                            if urp_profile.additional_light_shadows {
                                with_add.push("_ADDITIONAL_LIGHT_SHADOWS");
                            }
                            forward_add_light_extras.push(with_add.clone());
                            if probe.is_none() && urp_profile.effective_has_lightmaps() {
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
        if mode_lower == "forwardbase"
            || (mode_lower.is_empty() && !(has_urp && urp_profile.parsed))
        {
            inst_extras.push(vec!["SHADOWS_SCREEN"]);
            inst_extras.push(vec!["DIRECTIONAL"]);
            inst_extras.push(vec!["DIRECTIONAL", "SHADOWS_SCREEN"]);
            inst_extras.push(vec!["VERTEXLIGHT_ON"]);
            inst_extras.push(vec!["SHADOWS_SCREEN", "VERTEXLIGHT_ON"]);
            inst_extras.push(vec!["DIRECTIONAL", "VERTEXLIGHT_ON"]);
            inst_extras.push(vec!["DIRECTIONAL", "SHADOWS_SCREEN", "VERTEXLIGHT_ON"]);
        } else if mode_lower == "shadowcaster" {
            if !(has_urp && urp_profile.parsed) {
                inst_extras.push(vec!["SHADOWS_DEPTH"]);
                if has_urp {
                    inst_extras.push(vec!["_CASTING_PUNCTUAL_LIGHT_SHADOW"]);
                }
            } else if urp_profile.effective_additional_light_shadows() {
                inst_extras.push(vec!["_CASTING_PUNCTUAL_LIGHT_SHADOW"]);
            }
        } else if !active_profile_extras.is_empty() {
            inst_extras.extend(active_profile_extras.iter().cloned());
        } else if has_urp && urp_profile.effective_main_light_shadows() {
            if urp_profile.effective_soft_shadows() {
                inst_extras.push(vec!["_MAIN_LIGHT_SHADOWS_CASCADE", "_SHADOWS_SOFT"]);
                if urp_profile.effective_forward_plus() {
                    inst_extras.push(vec![
                        "_MAIN_LIGHT_SHADOWS_CASCADE",
                        "_SHADOWS_SOFT",
                        "_FORWARD_PLUS",
                    ]);
                }
            } else {
                inst_extras.push(vec!["_MAIN_LIGHT_SHADOWS_CASCADE"]);
                if urp_profile.effective_forward_plus() {
                    inst_extras.push(vec!["_MAIN_LIGHT_SHADOWS_CASCADE", "_FORWARD_PLUS"]);
                }
            }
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

    let is_terrain = (shader_name.contains("Terrain") || shader_name.contains("terrain"))
        && (!has_urp || urp_profile.effective_has_terrain());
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

    // Preserve runtime `DisableKeyword` coverage for `#pragma multi_compile*` /
    // `#pragma dynamic_branch*` keywords serialized on materials even when `!is_project_shader`
    // (package / built-in shaders) or when the keyword is a material-toggleable engine
    // `multi_compile` toggle (e.g., `PIXELSNAP_ON`, `UNITY_UI_CLIP_RECT`, `SOFTPARTICLES_ON`).
    // Unlike `#pragma shader_feature`, Unity never strips `multi_compile` keywords, so stripping
    // only active `multi_compile` sets from existing bases preserves `DisableKeyword` without
    // synthesizing stripped `shader_feature` subsets or adding invalid URP pipeline variants.
    if !pragmas.custom_multi_compile_sets.is_empty() {
        const MAX_STRIP_ADDED: usize = 64;
        let strip_sets: Vec<&[String]> = pragmas
            .custom_multi_compile_sets
            .iter()
            .filter_map(|(set, _)| {
                let qualifies = set.iter().any(|k| {
                    !pragmas.skipped_keywords.contains(k)
                        && ((!is_project_shader && !is_engine_managed_keyword(k))
                            || is_material_toggleable_engine_multi_compile_keyword(k))
                });
                qualifies.then_some(set.as_slice())
            })
            .collect();
        if !strip_sets.is_empty() {
            let existing_snapshot = unique_selected.clone();
            let before = unique_selected.len();
            'strip_outer: for base in &existing_snapshot {
                for &orig_set in &strip_sets {
                    if unique_selected.len().saturating_sub(before) >= MAX_STRIP_ADDED {
                        break 'strip_outer;
                    }
                    if !base.iter().any(|k| orig_set.contains(k)) {
                        continue;
                    }
                    let stripped: Vec<String> = base
                        .iter()
                        .filter(|k| !orig_set.contains(k))
                        .cloned()
                        .collect();
                    select_and_push(&stripped, &mut unique_selected, &mut seen);
                }
            }
        }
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
                // multi-keyword set strips only its own group from `base`, and for `allow_none`
                // sets also emit the stripped (`None`) variant so runtime `DisableKeyword` on a
                // `multi_compile _ KW` keyword remains covered.
                let singles: Vec<(&[String], Option<&String>)> = custom_sets
                    .iter()
                    .flat_map(|(orig, filtered, allow_none)| {
                        let none_opt = allow_none.then_some((*orig, None));
                        none_opt
                            .into_iter()
                            .chain(filtered.iter().map(move |k| (*orig, Some(k))))
                    })
                    .collect();
                let allow_none_orig: HashSet<&str> = custom_sets
                    .iter()
                    .filter(|(_, _, allow_none)| *allow_none)
                    .flat_map(|(orig, _, _)| orig.iter().map(String::as_str))
                    .collect();
                'outer: for base in &existing_snapshot {
                    // When a base enables >= 2 distinct optional (`allow_none`) custom
                    // `multi_compile` keywords, also emit the all-disabled base once so disabling
                    // all of them simultaneously still matches without losing `shader_feature`s.
                    if base
                        .iter()
                        .filter(|k| allow_none_orig.contains(k.as_str()))
                        .count()
                        >= 2
                    {
                        if unique_selected.len().saturating_sub(before) >= MAX_ADDED_VARIANTS {
                            break 'outer;
                        }
                        let all_stripped: Vec<String> = base
                            .iter()
                            .filter(|k| !allow_none_orig.contains(k.as_str()))
                            .cloned()
                            .collect();
                        select_and_push(&all_stripped, &mut unique_selected, &mut seen);
                    }
                    for &(orig_set, kw_opt) in &singles {
                        if unique_selected.len().saturating_sub(before) >= MAX_ADDED_VARIANTS {
                            break 'outer;
                        }
                        if kw_opt.is_none() && !base.iter().any(|k| orig_set.contains(k)) {
                            continue;
                        }
                        let mut combined: Vec<String> = base
                            .iter()
                            .filter(|k| !orig_set.contains(k))
                            .cloned()
                            .collect();
                        if let Some(kw) = kw_opt {
                            combined.push(kw.clone());
                        }
                        select_and_push(&combined, &mut unique_selected, &mut seen);
                    }
                }
            }
        }
    }

    unique_selected
}

/// Returns `true` for engine-managed `multi_compile` keywords that are commonly serialized onto
/// materials (`[MaterialToggle]`, UI/Sprite/Particle toggles) and toggled off at runtime via
/// `Material.DisableKeyword`.
fn is_material_toggleable_engine_multi_compile_keyword(kw: &str) -> bool {
    matches!(
        kw,
        "PIXELSNAP_ON"
            | "UNITY_UI_CLIP_RECT"
            | "UNITY_UI_ALPHACLIP"
            | "ETC1_EXTERNAL_ALPHA"
            | "SOFTPARTICLES_ON"
            | "OUTLINE_ON"
            | "UNDERLAY_ON"
    )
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
            | "_TERRAIN_INSTANCED_PERPIXEL_NORMAL"
            | "USE_SHAPE_LIGHT_TYPE_0"
            | "USE_SHAPE_LIGHT_TYPE_1"
            | "USE_SHAPE_LIGHT_TYPE_2"
            | "USE_SHAPE_LIGHT_TYPE_3"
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

fn expand_shader_closure(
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
fn scan_reachable_scene_and_asset_signals(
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
fn harvest_shader_variant_collections(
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct BuiltinMaterialShaderInfo {
    shader_name: String,
    keywords: Vec<String>,
}

/// Reads built-in `Material` (`class_id == 21`) `(guid, fileID) -> (shader_name, keywords)`
/// entries directly from the selected Unity installation's `Resources/unity_builtin_extra` and
/// `Resources/unity default resources` serialized archives so scenes/prefabs referencing built-in
/// materials (such as `Default-Particle`, `Default-ParticleSystem`, `Default-Line`,
/// `Default-Skybox`) pull in the exact shader and enabled keywords for that Unity release.
fn collect_builtin_material_shaders(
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

fn resolve_builtin_shader_by_file_id(
    guid: &'static str,
    file_id: i64,
    builtin_file_ids: &HashMap<(String, i64), String>,
) -> Option<String> {
    if !builtin_file_ids.is_empty() {
        return builtin_file_ids.get(&(guid.to_string(), file_id)).cloned();
    }
    builtin_shader_name_for_file_id(guid, file_id).map(String::from)
}

fn resolve_builtin_material_shader(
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
fn builtin_shader_name_for_file_id(guid: &str, file_id: i64) -> Option<&'static str> {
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
            base_job.candidate_keyword_sets.contains(&vec![
                "DIRECTIONAL".to_string(),
                "LIGHTMAP_SHADOW_MIXING".to_string(),
            ]),
            "ForwardBase must precompile dynamic Shadowmask LIGHTMAP_SHADOW_MIXING variant without LIGHTMAP_ON"
        );
        assert!(
            base_job.candidate_keyword_sets.contains(&vec![
                "DIRECTIONAL".to_string(),
                "LIGHTMAP_SHADOW_MIXING".to_string(),
                "SHADOWS_SCREEN".to_string(),
            ]),
            "ForwardBase must precompile dynamic Shadowmask LIGHTMAP_SHADOW_MIXING + SHADOWS_SCREEN variant"
        );
        assert!(
            base_job.candidate_keyword_sets.contains(&vec![
                "DIRECTIONAL".to_string(),
                "LIGHTMAP_ON".to_string(),
                "SHADOWS_SHADOWMASK".to_string(),
            ]),
            "ForwardBase must precompile lightmapped DistanceShadowmask SHADOWS_SHADOWMASK variant"
        );
        assert!(
            base_job.candidate_keyword_sets.contains(&vec![
                "DIRECTIONAL".to_string(),
                "LIGHTMAP_ON".to_string(),
                "LIGHTMAP_SHADOW_MIXING".to_string(),
                "SHADOWS_SCREEN".to_string(),
                "SHADOWS_SHADOWMASK".to_string(),
            ]),
            "ForwardBase must precompile lightmapped Shadowmask LIGHTMAP_SHADOW_MIXING + SHADOWS_SHADOWMASK variant"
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
        let urp_default_essentials = collect_essential_shaders(
            "UniversalPipeline",
            true,
            false,
            UrpPrecompileProfile::default(),
        );
        for required in [
            "Hidden/Universal Render Pipeline/UberPost",
            "Hidden/Universal Render Pipeline/FinalPost",
            "Hidden/Universal Render Pipeline/CameraMotionVectors",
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
                urp_default_essentials.contains(&required),
                "missing essential URP post-processing shader in conservative default profile: {required}"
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
        let builtin_essentials =
            collect_essential_shaders("", false, true, UrpPrecompileProfile::default());
        assert!(builtin_essentials.contains(&"Hidden/Internal-DeferredShading"));
        assert!(builtin_essentials.contains(&"Hidden/Internal-DeferredReflections"));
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
    fn candidate_keyword_sets_do_not_synthesize_unused_shader_feature_subsets() {
        let mat_sets = vec![vec!["FEATURE_A".to_string(), "FEATURE_B".to_string()]];
        let cands = build_candidate_keyword_sets(
            "Custom/TestShader",
            Some("ForwardBase"),
            &mat_sets,
            false,
        );
        assert!(cands.contains(&vec![]), "base variant `[]` must be present");
        assert!(
            cands.contains(&vec!["FEATURE_A".to_string(), "FEATURE_B".to_string()]),
            "exact material keyword set must be present"
        );
        assert!(
            !cands.contains(&vec!["FEATURE_A".to_string()]),
            "unreferenced single-keyword subset [FEATURE_A] must not be synthesized"
        );
        assert!(
            !cands.contains(&vec!["FEATURE_B".to_string()]),
            "unreferenced single-keyword subset [FEATURE_B] must not be synthesized"
        );
        assert!(
            !cands.contains(&vec![
                "DIRECTIONAL".to_string(),
                "FEATURE_B".to_string(),
                "SHADOWS_SCREEN".to_string(),
            ]),
            "unreferenced single-keyword subset must not be crossed with ForwardBase dynamic keywords"
        );

        // Unsorted / duplicate input keywords are normalized without synthesizing subsets.
        let dup_mat_sets = vec![vec![
            "KW_B".to_string(),
            "KW_A".to_string(),
            "KW_B".to_string(),
        ]];
        let dup_cands =
            build_candidate_keyword_sets("Custom/TestShader", Some("Always"), &dup_mat_sets, false);
        assert_eq!(dup_cands.len(), 2);
        assert!(dup_cands.contains(&vec![]));
        assert!(dup_cands.contains(&vec!["KW_A".to_string(), "KW_B".to_string()]));

        // Explicit second material / ShaderVariantCollection entry [FEATURE_B] is preserved.
        let with_svc = vec![
            vec!["FEATURE_A".to_string(), "FEATURE_B".to_string()],
            vec!["FEATURE_B".to_string()],
        ];
        let svc_cands =
            build_candidate_keyword_sets("Custom/TestShader", Some("Always"), &with_svc, false);
        assert_eq!(svc_cands.len(), 3);
        assert!(svc_cands.contains(&vec![]));
        assert!(svc_cands.contains(&vec!["FEATURE_A".to_string(), "FEATURE_B".to_string()]));
        assert!(svc_cands.contains(&vec!["FEATURE_B".to_string()]));
    }

    #[test]
    fn shader_feature_stripping_omits_unreferenced_subsets_while_preserving_multi_compile_and_svc()
    {
        use unbound_shaders::bundle::{
            PackedShaderEntry, PrecompiledShaderBundle, PrecompiledShaderIndex, PrecompiledVariant,
            lookup_key_for_program, strip_shaderlab_for_bundle,
        };

        let sf_shader = r#"Shader "Custom/TwoShaderFeatures" {
            SubShader {
                Pass {
                    Tags { "LightMode"="ForwardBase" }
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma shader_feature RIM_ON
                    #pragma shader_feature RTT_ON
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target {
                        #ifdef RIM_ON
                            return float4(0.8, 0.8, 0.8, 1.0);
                        #else
                            return float4(0.25, 0.23, 0.22, 1.0);
                        #endif
                    }
                    ENDHLSL
                }
            }
        }"#;
        let mc_shader = r#"Shader "Custom/FeaturePlusMultiCompile" {
            SubShader {
                Pass {
                    Tags { "LightMode"="ForwardBase" }
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma shader_feature RIM_ON
                    #pragma multi_compile _ RTT_ON
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target {
                        #ifdef RIM_ON
                            return float4(0.8, 0.8, 0.8, 1.0);
                        #else
                            return float4(0.25, 0.23, 0.22, 1.0);
                        #endif
                    }
                    ENDHLSL
                }
            }
        }"#;
        let big_mc_shader = r#"Shader "Custom/LargeMultiCompileBudget" {
            SubShader {
                Pass {
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma shader_feature FEAT_A
                    #pragma multi_compile _ M1
                    #pragma multi_compile _ M2
                    #pragma multi_compile _ M3
                    #pragma multi_compile _ M4
                    #pragma multi_compile _ M5
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 1; }
                    ENDHLSL
                }
            }
        }"#;

        let sources = vec![
            (
                "Custom/TwoShaderFeatures".to_string(),
                PathBuf::from("Assets/Shaders/TwoShaderFeatures.shader"),
                None,
                sf_shader.to_string(),
            ),
            (
                "Custom/FeaturePlusMultiCompile".to_string(),
                PathBuf::from("Assets/Shaders/FeaturePlusMultiCompile.shader"),
                None,
                mc_shader.to_string(),
            ),
            (
                "Custom/LargeMultiCompileBudget".to_string(),
                PathBuf::from("Assets/Shaders/LargeMultiCompileBudget.shader"),
                None,
                big_mc_shader.to_string(),
            ),
        ];
        let mut material_keywords = BTreeMap::new();
        material_keywords.insert(
            "Custom/TwoShaderFeatures".to_string(),
            BTreeSet::from([vec!["RIM_ON".to_string(), "RTT_ON".to_string()]]),
        );
        material_keywords.insert(
            "Custom/FeaturePlusMultiCompile".to_string(),
            BTreeSet::from([vec!["RIM_ON".to_string(), "RTT_ON".to_string()]]),
        );
        material_keywords.insert(
            "Custom/LargeMultiCompileBudget".to_string(),
            BTreeSet::from([vec![
                "FEAT_A".to_string(),
                "M1".to_string(),
                "M2".to_string(),
            ]]),
        );

        let (_entries, jobs) = build_compile_jobs(
            &sources,
            &material_keywords,
            &BTreeSet::new(),
            "",
            GraphicsDevice::Vulkan,
            false,
            false,
            UrpPrecompileProfile::default(),
            Some(SelectionRules::Unity6000_0),
        );
        let mut compiler = ShaderCompiler::new(Settings {
            includes: unbound_shaders::Includes::default(),
            unity_version: 6000071,
            cache_dir: None,
            platform_defines: Vec::new(),
            device: GraphicsDevice::Vulkan,
            opengl_shading_language: false,
        })
        .expect("shader compiler");

        let sf_job = jobs
            .iter()
            .find(|j| j.shader_name == "Custom/TwoShaderFeatures")
            .expect("TwoShaderFeatures job");
        let sf_selected = resolve_job_selected_variants(&mut compiler, sf_job, true);
        assert!(sf_selected.contains(&vec![]));
        assert!(sf_selected.contains(&vec!["RIM_ON".to_string(), "RTT_ON".to_string()]));
        assert!(
            !sf_selected.contains(&vec!["RIM_ON".to_string()]),
            "unreferenced #pragma shader_feature subset [RIM_ON] must be stripped; got {sf_selected:?}"
        );
        assert!(
            !sf_selected.contains(&vec!["RTT_ON".to_string()]),
            "unreferenced #pragma shader_feature subset [RTT_ON] must be stripped; got {sf_selected:?}"
        );

        // Compile the selected variants into a real PrecompiledShaderIndex and verify runtime
        // lookup after DisableKeyword("RTT_ON") falls back to `[]` (not `[RIM_ON, RTT_ON]`).
        let mut variants = Vec::new();
        for kw in &sf_selected {
            let compiled = compiler
                .compile(&sf_job.program, kw, sf_job.linear)
                .expect("compile TwoShaderFeatures variant");
            variants.push(PrecompiledVariant {
                shader_name: sf_job.shader_name.clone(),
                program_key: lookup_key_for_program(&sf_job.program),
                keywords: kw.clone(),
                linear: sf_job.linear,
                uav_formats: Vec::new(),
                compiled: (*compiled).clone(),
            });
        }
        let bundle = PrecompiledShaderBundle {
            device: "vulkan".to_string(),
            unity_version: "6000.0.71f1".to_string(),
            shaders: vec![PackedShaderEntry {
                name: sf_job.shader_name.clone(),
                guid: None,
                virtual_path: "Assets/Shaders/TwoShaderFeatures.shader".to_string(),
                stripped_shaderlab: strip_shaderlab_for_bundle(sf_shader),
            }],
            variants,
            compute_kernels: Vec::new(),
        };
        let index = PrecompiledShaderIndex::from_bundle(bundle);
        let live = index
            .lookup_graphics(
                &sf_job.shader_name,
                &sf_job.program,
                &["RIM_ON".to_string(), "RTT_ON".to_string()],
                false,
                &[],
            )
            .expect("live [RIM_ON, RTT_ON] variant");
        assert_eq!(live.keywords, vec!["RIM_ON", "RTT_ON"]);
        let disabled_rtt = index
            .lookup_graphics(
                &sf_job.shader_name,
                &sf_job.program,
                &["RIM_ON".to_string()],
                false,
                &[],
            )
            .expect("fallback variant when RTT_ON is disabled");
        assert!(
            disabled_rtt.keywords.is_empty(),
            "disabling RTT_ON when [RIM_ON] is stripped must fall back to base `[]`, got {:?}",
            disabled_rtt.keywords
        );

        // Control 1: `#pragma multi_compile _ RTT_ON` DOES preserve `[RIM_ON]`.
        let mc_job = jobs
            .iter()
            .find(|j| j.shader_name == "Custom/FeaturePlusMultiCompile")
            .expect("FeaturePlusMultiCompile job");
        let mc_selected = resolve_job_selected_variants(&mut compiler, mc_job, true);
        assert!(
            mc_selected.contains(&vec!["RIM_ON".to_string()]),
            "#pragma multi_compile _ RTT_ON must keep [RIM_ON] when RTT_ON is disabled; got {mc_selected:?}"
        );
        assert!(mc_selected.contains(&vec!["RIM_ON".to_string(), "RTT_ON".to_string()]));

        // Control 2: Large multi_compile product (> MAX_CUSTOM_PRODUCT=16) fallback still emits
        // both single-disabled (`[FEAT_A, M2]`) and all-disabled (`[FEAT_A]`) variants.
        let big_job = jobs
            .iter()
            .find(|j| j.shader_name == "Custom/LargeMultiCompileBudget")
            .expect("LargeMultiCompileBudget job");
        let big_selected = resolve_job_selected_variants(&mut compiler, big_job, true);
        assert!(
            big_selected.contains(&vec!["FEAT_A".to_string(), "M2".to_string()]),
            "large multi_compile fallback must emit [FEAT_A, M2] for DisableKeyword(M1); got {big_selected:?}"
        );
        assert!(
            big_selected.contains(&vec!["FEAT_A".to_string()]),
            "large multi_compile fallback must emit [FEAT_A] when all optional multi_compile keywords are disabled; got {big_selected:?}"
        );

        // Control 3: Explicit ShaderVariantCollection / second material referencing `[RIM_ON]`
        // causes `[RIM_ON]` to be compiled even for `#pragma shader_feature`.
        let mut svc_keywords = BTreeMap::new();
        svc_keywords.insert(
            "Custom/TwoShaderFeatures".to_string(),
            BTreeSet::from([
                vec!["RIM_ON".to_string(), "RTT_ON".to_string()],
                vec!["RIM_ON".to_string()],
            ]),
        );
        let (_e2, svc_jobs) = build_compile_jobs(
            &sources[..1],
            &svc_keywords,
            &BTreeSet::new(),
            "",
            GraphicsDevice::Vulkan,
            false,
            false,
            UrpPrecompileProfile::default(),
            Some(SelectionRules::Unity6000_0),
        );
        let svc_selected = resolve_job_selected_variants(&mut compiler, &svc_jobs[0], true);
        assert!(
            svc_selected.contains(&vec!["RIM_ON".to_string()]),
            "explicit SVC/material [RIM_ON] entry must be compiled; got {svc_selected:?}"
        );

        // Control 4: Non-project (package/built-in) shader with `#pragma shader_feature` +
        // `#pragma multi_compile _ MC_B` + `#pragma multi_compile MC_DEFAULT MC_ALT`, plus a
        // material-toggleable engine keyword (`PIXELSNAP_ON`) serialized on a `.mat`: disabling
        // any `multi_compile` keyword still preserves `FEAT_A`, while an unreferenced
        // `shader_feature` subset remains stripped.
        let pkg_shader = r#"Shader "Package/MultiCompileControls" {
            SubShader {
                Pass {
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma shader_feature FEAT_A
                    #pragma shader_feature FEAT_B
                    #pragma multi_compile _ MC_B
                    #pragma multi_compile MC_DEFAULT MC_ALT
                    #pragma multi_compile _ PIXELSNAP_ON
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 1; }
                    ENDHLSL
                }
            }
        }"#;
        let pkg_sources = vec![(
            "Package/MultiCompileControls".to_string(),
            PathBuf::from("Packages/com.example.pkg/Shaders/MultiCompileControls.shader"),
            None,
            pkg_shader.to_string(),
        )];
        let mut pkg_keywords = BTreeMap::new();
        pkg_keywords.insert(
            "Package/MultiCompileControls".to_string(),
            BTreeSet::from([vec![
                "FEAT_A".to_string(),
                "FEAT_B".to_string(),
                "MC_B".to_string(),
                "MC_ALT".to_string(),
                "PIXELSNAP_ON".to_string(),
            ]]),
        );
        let (_e3, pkg_jobs) = build_compile_jobs(
            &pkg_sources,
            &pkg_keywords,
            &BTreeSet::new(),
            "",
            GraphicsDevice::Vulkan,
            false,
            false,
            UrpPrecompileProfile::default(),
            Some(SelectionRules::Unity6000_0),
        );
        let pkg_selected = resolve_job_selected_variants(&mut compiler, &pkg_jobs[0], false);
        assert!(
            pkg_selected.contains(&vec![
                "FEAT_A".to_string(),
                "FEAT_B".to_string(),
                "MC_ALT".to_string(),
                "PIXELSNAP_ON".to_string(),
            ]),
            "non-project shader must keep variant when optional multi_compile MC_B is disabled; got {pkg_selected:?}"
        );
        assert!(
            pkg_selected.contains(&vec![
                "FEAT_A".to_string(),
                "FEAT_B".to_string(),
                "MC_B".to_string(),
                "MC_DEFAULT".to_string(),
                "PIXELSNAP_ON".to_string(),
            ]),
            "non-project shader must fall back to MC_DEFAULT when MC_ALT is disabled; got {pkg_selected:?}"
        );
        assert!(
            pkg_selected.contains(&vec![
                "FEAT_A".to_string(),
                "FEAT_B".to_string(),
                "MC_ALT".to_string(),
                "MC_B".to_string(),
            ]),
            "material-toggleable engine multi_compile PIXELSNAP_ON must keep variant when disabled; got {pkg_selected:?}"
        );
        assert!(
            !pkg_selected
                .iter()
                .any(|v| v.contains(&"FEAT_A".to_string()) && !v.contains(&"FEAT_B".to_string())),
            "unreferenced #pragma shader_feature subset (FEAT_A without FEAT_B) must remain stripped on non-project shader; got {pkg_selected:?}"
        );

        // Regression test: URP Terrain / 2D Light engine-managed multi_compile keywords must NOT
        // be treated as user material toggles by package-shader strip expansion.
        let urp_pkg_shader = r#"Shader "Package/UrpEngineKeywords" {
            SubShader {
                Pass {
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma multi_compile _ _TERRAIN_INSTANCED_PERPIXEL_NORMAL
                    #pragma multi_compile _ USE_SHAPE_LIGHT_TYPE_0 USE_SHAPE_LIGHT_TYPE_1
                    #pragma multi_compile _ USER_PACKAGE_TOGGLE
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 1; }
                    ENDHLSL
                }
            }
        }"#;
        let urp_pkg_sources = vec![(
            "Package/UrpEngineKeywords".to_string(),
            PathBuf::from(
                "Packages/com.unity.render-pipelines.universal/Shaders/UrpEngineKeywords.shader",
            ),
            None,
            urp_pkg_shader.to_string(),
        )];
        let mut urp_pkg_keywords = BTreeMap::new();
        urp_pkg_keywords.insert(
            "Package/UrpEngineKeywords".to_string(),
            BTreeSet::from([vec![
                "USER_PACKAGE_TOGGLE".to_string(),
                "USE_SHAPE_LIGHT_TYPE_0".to_string(),
                "_TERRAIN_INSTANCED_PERPIXEL_NORMAL".to_string(),
            ]]),
        );
        let (_e4, urp_pkg_jobs) = build_compile_jobs(
            &urp_pkg_sources,
            &urp_pkg_keywords,
            &BTreeSet::new(),
            "",
            GraphicsDevice::Vulkan,
            false,
            false,
            UrpPrecompileProfile::default(),
            Some(SelectionRules::Unity6000_0),
        );
        let urp_pkg_selected =
            resolve_job_selected_variants(&mut compiler, &urp_pkg_jobs[0], false);
        // Control: optional non-engine toggle `USER_PACKAGE_TOGGLE` IS stripped.
        assert!(
            urp_pkg_selected.contains(&vec![
                "USE_SHAPE_LIGHT_TYPE_0".to_string(),
                "_TERRAIN_INSTANCED_PERPIXEL_NORMAL".to_string(),
            ]),
            "non-engine package multi_compile USER_PACKAGE_TOGGLE must still preserve stripped variant; got {urp_pkg_selected:?}"
        );
        // Engine-managed URP Terrain & 2D shape-light keywords must NOT spawn stripped variants.
        assert!(
            !urp_pkg_selected.contains(&vec![
                "USER_PACKAGE_TOGGLE".to_string(),
                "USE_SHAPE_LIGHT_TYPE_0".to_string(),
            ]),
            "engine-managed _TERRAIN_INSTANCED_PERPIXEL_NORMAL must not spawn stripped variants; got {urp_pkg_selected:?}"
        );
        assert!(
            !urp_pkg_selected.contains(&vec![
                "USER_PACKAGE_TOGGLE".to_string(),
                "_TERRAIN_INSTANCED_PERPIXEL_NORMAL".to_string(),
            ]),
            "engine-managed USE_SHAPE_LIGHT_TYPE_0 must not spawn stripped variants; got {urp_pkg_selected:?}"
        );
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

    /// Global fallback subscriber for unit tests that capture thread-local tracing events:
    /// returning `Interest::sometimes()` prevents parallel test threads running without a
    /// subscriber from caching `Interest::never()` on newly registered callsites.
    struct AlwaysSometimesNoop;

    impl tracing::Subscriber for AlwaysSometimesNoop {
        fn register_callsite(
            &self,
            _metadata: &'static tracing::Metadata<'static>,
        ) -> tracing::subscriber::Interest {
            tracing::subscriber::Interest::sometimes()
        }

        fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
            false
        }

        fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

        fn event(&self, _event: &tracing::Event<'_>) {}

        fn enter(&self, _span: &tracing::span::Id) {}

        fn exit(&self, _span: &tracing::span::Id) {}
    }

    #[derive(Clone, Default)]
    struct CapturedTracingEvents(std::sync::Arc<std::sync::Mutex<Vec<(tracing::Level, String)>>>);

    impl CapturedTracingEvents {
        fn capture<R>(f: impl FnOnce() -> R) -> (Self, R) {
            static INIT_GLOBAL: std::sync::Once = std::sync::Once::new();
            INIT_GLOBAL.call_once(|| {
                let _ = tracing::subscriber::set_global_default(AlwaysSometimesNoop);
            });
            let events = Self::default();
            let result = tracing::subscriber::with_default(events.clone(), || {
                tracing::callsite::rebuild_interest_cache();
                f()
            });
            (events, result)
        }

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
        let (gen_pragma_events, gen_pragma_variants) = CapturedTracingEvents::capture(|| {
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
        let (pkg_pragma_events, pkg_pragma_variants) = CapturedTracingEvents::capture(|| {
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
        let (gen_unsup_events, gen_unsup_variants) = CapturedTracingEvents::capture(|| {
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
        let (pkg_unsup_events, pkg_unsup_variants) = CapturedTracingEvents::capture(|| {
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
        let (gen_base_events, gen_base_variants) = CapturedTracingEvents::capture(|| {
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
        let (pkg_base_events, pkg_base_variants) = CapturedTracingEvents::capture(|| {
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
        let (gen_kw_events, gen_kw_variants) = CapturedTracingEvents::capture(|| {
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
        let (asset_kw_events, asset_kw_variants) = CapturedTracingEvents::capture(|| {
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
        let (pkg_kw_events, pkg_kw_variants) = CapturedTracingEvents::capture(|| {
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
        let (partial_events, partial_variants) = CapturedTracingEvents::capture(|| {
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
        harvest_shader_variant_collections(
            &BTreeSet::from([svc_path]),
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

    /// Writes a `.shader` file and its `.meta` with `guid` under `path`.
    fn write_test_shader(path: &Path, guid: &str, source: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, source).unwrap();
        fs::write(
            PathBuf::from(format!("{}.meta", path.display())),
            format!("fileFormatVersion: 2\nguid: {guid}\n"),
        )
        .unwrap();
    }

    fn minimal_hlsl_pass(light_mode: Option<&str>, pragmas: &str, body_extra: &str) -> String {
        let tag_line = match light_mode {
            Some(lm) => format!(r#"Tags {{ "LightMode"="{lm}" }}"#),
            None => String::new(),
        };
        format!(
            r#"Pass {{
                {tag_line}
                HLSLPROGRAM
                #pragma vertex vert
                #pragma fragment frag
                {pragmas}
                float4 vert(float4 p : POSITION) : SV_POSITION {{ return p; }}
                float4 frag() : SV_Target {{
                    float4 c = float4(1.0, 1.0, 1.0, 1.0);
                    {body_extra}
                    return c;
                }}
                ENDHLSL
            }}"#
        )
    }

    fn minimal_shader(
        name: &str,
        pipeline_tag: Option<&str>,
        passes: &[String],
        fallback: Option<&str>,
    ) -> String {
        let sub_tag = match pipeline_tag {
            Some(p) => format!(r#"Tags {{ "RenderPipeline"="{p}" }}"#),
            None => String::new(),
        };
        let fb = match fallback {
            Some(f) => format!(r#"Fallback "{f}""#),
            None => String::new(),
        };
        format!(
            "Shader \"{name}\" {{\n  SubShader {{\n    {sub_tag}\n    {}\n  }}\n  {fb}\n}}\n",
            passes.join("\n")
        )
    }

    /// Builds a mock Unity 6000.0 URP project on disk with real compilable HLSL shaders for core
    /// URP, URP optional subsystems, Built-in RP shaders, a dual-RP shader, and an unreferenced
    /// demo shader.
    fn create_mock_urp_project(
        tmp: &Path,
        urp_asset_yaml: &str,
        renderer_asset_yaml: &str,
        include_urp_package: bool,
    ) -> (Project, BTreeSet<PathBuf>) {
        let root = tmp.join("Project");
        let assets = root.join("Assets");
        let ps = root.join("ProjectSettings");
        let urp_pkg_root = root.join("Packages/com.unity.render-pipelines.universal");
        fs::create_dir_all(assets.join("Settings")).unwrap();
        fs::create_dir_all(assets.join("Scenes")).unwrap();
        fs::create_dir_all(assets.join("Materials")).unwrap();
        fs::create_dir_all(assets.join("Shaders")).unwrap();
        fs::create_dir_all(assets.join("UnusedDemo")).unwrap();
        fs::create_dir_all(&ps).unwrap();
        if include_urp_package {
            fs::create_dir_all(urp_pkg_root.join("Shaders")).unwrap();
        }

        // Mock URP package shaders (each with real `#pragma multi_compile` keywords referenced in
        // fragment code so variants are genuinely distinct).
        let urp_lit_fwd = minimal_hlsl_pass(
            Some("UniversalForward"),
            concat!(
                "#pragma multi_compile _ _MAIN_LIGHT_SHADOWS _MAIN_LIGHT_SHADOWS_CASCADE\n",
                "#pragma multi_compile _ _ADDITIONAL_LIGHTS _ADDITIONAL_LIGHTS_VERTEX\n",
                "#pragma multi_compile _ _SHADOWS_SOFT\n",
                "#pragma multi_compile _ _FORWARD_PLUS\n",
                "#pragma multi_compile _ _SCREEN_SPACE_OCCLUSION\n",
                "#pragma multi_compile _ _REFLECTION_PROBE_BLENDING\n",
                "#pragma multi_compile_fog\n",
                "#pragma multi_compile _ LIGHTMAP_ON\n",
            ),
            concat!(
                "#ifdef _MAIN_LIGHT_SHADOWS\n c.r *= 0.9;\n #endif\n",
                "#ifdef _MAIN_LIGHT_SHADOWS_CASCADE\n c.r *= 0.8;\n #endif\n",
                "#ifdef _ADDITIONAL_LIGHTS\n c.g *= 0.7;\n #endif\n",
                "#ifdef _SHADOWS_SOFT\n c.b *= 0.6;\n #endif\n",
                "#ifdef _FORWARD_PLUS\n c.r += 0.1;\n #endif\n",
                "#ifdef _SCREEN_SPACE_OCCLUSION\n c.g += 0.1;\n #endif\n",
                "#ifdef _REFLECTION_PROBE_BLENDING\n c.b += 0.1;\n #endif\n",
                "#ifdef FOG_LINEAR\n c.rgb *= 0.5;\n #endif\n",
                "#ifdef LIGHTMAP_ON\n c.rgb += 0.2;\n #endif\n",
            ),
        );
        let urp_lit_shadow = minimal_hlsl_pass(
            Some("ShadowCaster"),
            "#pragma multi_compile_vertex _ _CASTING_PUNCTUAL_LIGHT_SHADOW\n",
            "#ifdef _CASTING_PUNCTUAL_LIGHT_SHADOW\n c.r = 0.25;\n #endif\n",
        );
        let urp_lit_gbuffer = minimal_hlsl_pass(
            Some("UniversalGBuffer"),
            "#pragma multi_compile _ _RENDER_PASS_ENABLED\n#pragma multi_compile _ LIGHTMAP_ON\n",
            "#ifdef _RENDER_PASS_ENABLED\n c.g = 0.5;\n #endif\n",
        );
        let urp_lit_meta = minimal_hlsl_pass(Some("Meta"), "", "");
        let urp_lit_src = minimal_shader(
            "Universal Render Pipeline/Lit",
            Some("UniversalPipeline"),
            &[urp_lit_fwd, urp_lit_shadow, urp_lit_gbuffer, urp_lit_meta],
            Some("Hidden/Universal Render Pipeline/FallbackError"),
        );

        let urp_simple_src = minimal_shader(
            "Universal Render Pipeline/Simple Lit",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(
                Some("UniversalForward"),
                "#pragma multi_compile _ _MAIN_LIGHT_SHADOWS\n#pragma multi_compile_fog\n",
                "#ifdef _MAIN_LIGHT_SHADOWS\n c.r = 0.5;\n #endif\n",
            )],
            None,
        );
        let urp_unlit_src = minimal_shader(
            "Universal Render Pipeline/Unlit",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(
                Some("UniversalForward"),
                "#pragma multi_compile_fog\n",
                "",
            )],
            None,
        );
        let urp_blit_src = minimal_shader(
            "Hidden/Universal Render Pipeline/Blit",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(
                None,
                "#pragma multi_compile _ _LINEAR_TO_SRGB_CONVERSION\n#pragma multi_compile _ BLIT_DECODE_HDR\n",
                "#ifdef BLIT_DECODE_HDR\n c.r = 0.3;\n #endif\n",
            )],
            None,
        );
        let urp_copy_depth_src = minimal_shader(
            "Hidden/Universal Render Pipeline/CopyDepth",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(
                None,
                "#pragma multi_compile _ _DEPTH_MSAA_2 _DEPTH_MSAA_4 _DEPTH_MSAA_8\n#pragma multi_compile _ _OUTPUT_DEPTH\n",
                "#ifdef _DEPTH_MSAA_2\n c.r = 0.2;\n #endif\n#ifdef _DEPTH_MSAA_4\n c.r = 0.4;\n #endif\n#ifdef _DEPTH_MSAA_8\n c.r = 0.8;\n #endif\n",
            )],
            None,
        );
        let urp_fallback_err_src = minimal_shader(
            "Hidden/Universal Render Pipeline/FallbackError",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(None, "", "")],
            None,
        );
        let urp_stencil_deferred_src = minimal_shader(
            "Hidden/Universal Render Pipeline/StencilDeferred",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(
                None,
                concat!(
                    "#pragma multi_compile _ _POINT _SPOT _DIRECTIONAL\n",
                    "#pragma multi_compile _ _DEFERRED_MAIN_LIGHT\n",
                    "#pragma multi_compile _ _MAIN_LIGHT_SHADOWS _MAIN_LIGHT_SHADOWS_CASCADE\n",
                    "#pragma multi_compile _ _SHADOWS_SOFT\n",
                    "#pragma multi_compile _ _SCREEN_SPACE_OCCLUSION\n",
                    "#pragma multi_compile _ _RENDER_PASS_ENABLED\n",
                ),
                "#ifdef _DIRECTIONAL\n c.r = 0.4;\n #endif\n#ifdef _POINT\n c.g = 0.4;\n #endif\n#ifdef _SCREEN_SPACE_OCCLUSION\n c.b = 0.4;\n #endif\n",
            )],
            None,
        );
        let urp_ssao_src = minimal_shader(
            "Hidden/Universal Render Pipeline/ScreenSpaceAmbientOcclusion",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(
                None,
                "#pragma multi_compile _INTERLEAVED_GRADIENT _BLUE_NOISE\n#pragma multi_compile _SAMPLE_COUNT_LOW _SAMPLE_COUNT_MEDIUM\n#pragma multi_compile _SOURCE_DEPTH_LOW _SOURCE_DEPTH_MEDIUM _SOURCE_DEPTH_HIGH _SOURCE_DEPTH_NORMALS\n",
                "#ifdef _BLUE_NOISE\n c.r = 0.5;\n #endif\n",
            )],
            None,
        );
        let urp_ss_shadows_src = minimal_shader(
            "Hidden/Universal Render Pipeline/ScreenSpaceShadows",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(None, "", "")],
            None,
        );
        let urp_uber_post_src = minimal_shader(
            "Hidden/Universal Render Pipeline/UberPost",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(
                None,
                concat!(
                    "#pragma multi_compile_local _ _BLOOM_LQ _BLOOM_HQ _BLOOM_LQ_DIRT _BLOOM_HQ_DIRT\n",
                    "#pragma multi_compile_local _ _HDR_GRADING _TONEMAP_ACES _TONEMAP_NEUTRAL\n",
                    "#pragma multi_compile_local _ _DISTORTION\n",
                    "#pragma multi_compile_local _ _CHROMATIC_ABERRATION\n",
                    "#pragma multi_compile_local _ _FILM_GRAIN\n",
                    "#pragma multi_compile_local _ _DITHERING\n",
                    "#pragma multi_compile_local _ _LINEAR_TO_SRGB_CONVERSION\n",
                    "#pragma multi_compile_local _ _USE_FAST_SRGB_LINEAR_CONVERSION\n",
                ),
                "#ifdef _BLOOM_HQ\n c.r = 0.7;\n #endif\n#ifdef _DITHERING\n c.g = 0.2;\n #endif\n",
            )],
            None,
        );
        let urp_final_post_src = minimal_shader(
            "Hidden/Universal Render Pipeline/FinalPost",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(
                None,
                concat!(
                    "#pragma multi_compile_local _ _POINT_SAMPLING _RCAS _EASU_RCAS_AND_HDR_INPUT\n",
                    "#pragma multi_compile_local _ _FXAA\n",
                    "#pragma multi_compile_local _ _FILM_GRAIN\n",
                    "#pragma multi_compile_local _ _DITHERING\n",
                    "#pragma multi_compile_local _ _LINEAR_TO_SRGB_CONVERSION\n",
                    "#pragma multi_compile_local _ _ENABLE_ALPHA_OUTPUT\n",
                ),
                "#ifdef _FXAA\n c.r = 0.3;\n #endif\n#ifdef _RCAS\n c.g = 0.3;\n #endif\n",
            )],
            None,
        );
        let urp_bloom_src = minimal_shader(
            "Hidden/Universal Render Pipeline/Bloom",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(
                None,
                "#pragma multi_compile _ _BLOOM_HQ\n#pragma multi_compile _ _ENABLE_ALPHA_OUTPUT\n",
                "#ifdef _BLOOM_HQ\n c.r = 0.8;\n #endif\n",
            )],
            None,
        );
        let urp_gaussian_dof_src = minimal_shader(
            "Hidden/Universal Render Pipeline/GaussianDepthOfField",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(
                None,
                "#pragma multi_compile _ _HIGH_QUALITY_SAMPLING\n",
                "",
            )],
            None,
        );
        let urp_bokeh_dof_src = minimal_shader(
            "Hidden/Universal Render Pipeline/BokehDepthOfField",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(
                None,
                "#pragma multi_compile _ _ENABLE_ALPHA_OUTPUT\n",
                "",
            )],
            None,
        );
        let urp_camera_motion_vectors_src = minimal_shader(
            "Hidden/Universal Render Pipeline/CameraMotionVectors",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(None, "", "")],
            None,
        );
        let urp_taa_src = minimal_shader(
            "Hidden/Universal Render Pipeline/TemporalAA",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(
                None,
                "#pragma multi_compile _ _ENABLE_ALPHA_OUTPUT\n",
                "",
            )],
            None,
        );
        let urp_terrain_src = minimal_shader(
            "Universal Render Pipeline/Terrain/Lit",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(
                Some("UniversalForward"),
                "#pragma multi_compile _ _NORMALMAP\n#pragma multi_compile _ _ALPHATEST_ON\n#pragma multi_compile _ _MAIN_LIGHT_SHADOWS\n",
                "#ifdef _NORMALMAP\n c.g = 0.6;\n #endif\n",
            )],
            None,
        );
        let urp_sprite2d_src = minimal_shader(
            "Universal Render Pipeline/2D/Sprite-Lit-Default",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(
                Some("Universal2D"),
                "#pragma multi_compile _ USE_SHAPE_LIGHT_TYPE_0\n#pragma multi_compile _ USE_SHAPE_LIGHT_TYPE_1\n",
                "#ifdef USE_SHAPE_LIGHT_TYPE_0\n c.r = 0.6;\n #endif\n",
            )],
            None,
        );
        let urp_light2d_src = minimal_shader(
            "Hidden/Light2D",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(
                None,
                "#pragma multi_compile _ USE_SHAPE_LIGHT_TYPE_0 USE_SHAPE_LIGHT_TYPE_1 USE_SHAPE_LIGHT_TYPE_2 USE_SHAPE_LIGHT_TYPE_3\n#pragma multi_compile _ USE_ADDITIVE_BLENDING\n#pragma multi_compile _ USE_SHADOW_MAP\n#pragma multi_compile _ USE_NORMAL_MAP\n",
                "#ifdef USE_SHADOW_MAP\n c.b = 0.6;\n #endif\n",
            )],
            None,
        );

        if include_urp_package {
            write_test_shader(
                &urp_pkg_root.join("Shaders/Lit.shader"),
                "11111111111111111111111111111101",
                &urp_lit_src,
            );
            write_test_shader(
                &urp_pkg_root.join("Shaders/SimpleLit.shader"),
                "11111111111111111111111111111102",
                &urp_simple_src,
            );
            write_test_shader(
                &urp_pkg_root.join("Shaders/Unlit.shader"),
                "11111111111111111111111111111103",
                &urp_unlit_src,
            );
            write_test_shader(
                &urp_pkg_root.join("Shaders/Blit.shader"),
                "11111111111111111111111111111104",
                &urp_blit_src,
            );
            write_test_shader(
                &urp_pkg_root.join("Shaders/CopyDepth.shader"),
                "11111111111111111111111111111105",
                &urp_copy_depth_src,
            );
            write_test_shader(
                &urp_pkg_root.join("Shaders/FallbackError.shader"),
                "11111111111111111111111111111106",
                &urp_fallback_err_src,
            );
            write_test_shader(
                &urp_pkg_root.join("Shaders/StencilDeferred.shader"),
                "11111111111111111111111111111107",
                &urp_stencil_deferred_src,
            );
            write_test_shader(
                &urp_pkg_root.join("Shaders/SSAO.shader"),
                "11111111111111111111111111111108",
                &urp_ssao_src,
            );
            write_test_shader(
                &urp_pkg_root.join("Shaders/ScreenSpaceShadows.shader"),
                "11111111111111111111111111111109",
                &urp_ss_shadows_src,
            );
            write_test_shader(
                &urp_pkg_root.join("Shaders/UberPost.shader"),
                "11111111111111111111111111111110",
                &urp_uber_post_src,
            );
            write_test_shader(
                &urp_pkg_root.join("Shaders/FinalPost.shader"),
                "11111111111111111111111111111115",
                &urp_final_post_src,
            );
            write_test_shader(
                &urp_pkg_root.join("Shaders/Bloom.shader"),
                "11111111111111111111111111111116",
                &urp_bloom_src,
            );
            write_test_shader(
                &urp_pkg_root.join("Shaders/GaussianDOF.shader"),
                "11111111111111111111111111111117",
                &urp_gaussian_dof_src,
            );
            write_test_shader(
                &urp_pkg_root.join("Shaders/BokehDOF.shader"),
                "11111111111111111111111111111111",
                &urp_bokeh_dof_src,
            );
            write_test_shader(
                &urp_pkg_root.join("Shaders/CameraMotionVectors.shader"),
                "11111111111111111111111111111118",
                &urp_camera_motion_vectors_src,
            );
            write_test_shader(
                &urp_pkg_root.join("Shaders/TemporalAA.shader"),
                "11111111111111111111111111111119",
                &urp_taa_src,
            );
            write_test_shader(
                &urp_pkg_root.join("Shaders/TerrainLit.shader"),
                "11111111111111111111111111111112",
                &urp_terrain_src,
            );
            write_test_shader(
                &urp_pkg_root.join("Shaders/Sprite2DLit.shader"),
                "11111111111111111111111111111113",
                &urp_sprite2d_src,
            );
            write_test_shader(
                &urp_pkg_root.join("Shaders/Light2D.shader"),
                "11111111111111111111111111111114",
                &urp_light2d_src,
            );
        }

        // Mock Built-in RP shaders in a sibling package (so they're in `ShaderIndex` like Unity's
        // built-in shader roots, without being in `Assets/`).
        let builtin_pkg_root = root.join("Packages/com.mock.builtin-shaders");
        fs::create_dir_all(builtin_pkg_root.join("Shaders")).unwrap();
        write_test_shader(
            &builtin_pkg_root.join("Shaders/Standard.shader"),
            "22222222222222222222222222222201",
            &minimal_shader(
                "Standard",
                None,
                &[minimal_hlsl_pass(
                    Some("ForwardBase"),
                    "#pragma multi_compile _ DIRECTIONAL\n#pragma multi_compile _ SHADOWS_SCREEN\n#pragma multi_compile_fog\n",
                    "#ifdef DIRECTIONAL\n c.r = 0.5;\n #endif\n",
                )],
                Some("Legacy Shaders/Diffuse"),
            ),
        );
        write_test_shader(
            &builtin_pkg_root.join("Shaders/InternalDeferred.shader"),
            "22222222222222222222222222222202",
            &minimal_shader(
                "Hidden/Internal-DeferredShading",
                None,
                &[minimal_hlsl_pass(
                    None,
                    "#pragma multi_compile _ UNITY_HDR_ON\n#pragma multi_compile _ DIRECTIONAL POINT SPOT\n",
                    "#ifdef UNITY_HDR_ON\n c.g = 0.5;\n #endif\n",
                )],
                None,
            ),
        );
        write_test_shader(
            &builtin_pkg_root.join("Shaders/LegacyDiffuse.shader"),
            "22222222222222222222222222222203",
            &minimal_shader(
                "Legacy Shaders/Diffuse",
                None,
                &[minimal_hlsl_pass(
                    Some("ForwardBase"),
                    "#pragma multi_compile _ DIRECTIONAL\n",
                    "",
                )],
                None,
            ),
        );
        write_test_shader(
            &builtin_pkg_root.join("Shaders/UIDefault.shader"),
            "22222222222222222222222222222204",
            &minimal_shader(
                "UI/Default",
                None,
                &[minimal_hlsl_pass(
                    None,
                    "#pragma multi_compile _ UNITY_UI_CLIP_RECT\n#pragma multi_compile _ UNITY_UI_ALPHACLIP\n#pragma multi_compile_fog\n",
                    "#ifdef UNITY_UI_CLIP_RECT\n c.a *= 0.5;\n #endif\n",
                )],
                None,
            ),
        );
        write_test_shader(
            &builtin_pkg_root.join("Shaders/BlitCopy.shader"),
            "22222222222222222222222222222205",
            &minimal_shader(
                "Hidden/BlitCopy",
                None,
                &[minimal_hlsl_pass(None, "", "")],
                None,
            ),
        );

        // Dual-RP project shader: has BOTH a URP SubShader AND an untagged Built-in fallback
        // SubShader + `Fallback "Legacy Shaders/Diffuse"`.
        let dual_rp_src = format!(
            "Shader \"Custom/DualRP\" {{\n\
             SubShader {{\n  Tags {{ \"RenderPipeline\"=\"UniversalPipeline\" }}\n  {}\n}}\n\
             SubShader {{\n  {}\n}}\n\
             Fallback \"Legacy Shaders/Diffuse\"\n}}\n",
            minimal_hlsl_pass(
                Some("UniversalForward"),
                "#pragma multi_compile _ _MAIN_LIGHT_SHADOWS\n#pragma multi_compile _ _CUSTOM_TINT\n",
                "#ifdef _CUSTOM_TINT\n c.r = 0.2;\n #endif\n",
            ),
            minimal_hlsl_pass(
                Some("ForwardBase"),
                "#pragma multi_compile _ DIRECTIONAL\n#pragma multi_compile _ SHADOWS_SCREEN\n",
                "#ifdef DIRECTIONAL\n c.b = 0.2;\n #endif\n",
            ),
        );
        let dual_rp_path = assets.join("Shaders/DualRP.shader");
        write_test_shader(
            &dual_rp_path,
            "33333333333333333333333333333301",
            &dual_rp_src,
        );

        // Unreferenced AssetStore/demo shader + material (NOT in `reachable_files`).
        let demo_shader_path = assets.join("UnusedDemo/Demo.shader");
        write_test_shader(
            &demo_shader_path,
            "33333333333333333333333333333302",
            &minimal_shader(
                "Custom/UnusedDemo",
                Some("UniversalPipeline"),
                &[minimal_hlsl_pass(Some("UniversalForward"), "", "")],
                None,
            ),
        );
        let demo_mat_path = assets.join("UnusedDemo/Demo.mat");
        fs::write(
            &demo_mat_path,
            "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: Demo\n  m_Shader: {fileID: 4800000, guid: 33333333333333333333333333333302, type: 3}\n",
        )
        .unwrap();

        // Reachable materials (`Hero.mat` -> `Custom/DualRP`, `UrpLit.mat` -> `URP/Lit`).
        let hero_mat_path = assets.join("Materials/Hero.mat");
        fs::write(
            &hero_mat_path,
            "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: Hero\n  m_Shader: {fileID: 4800000, guid: 33333333333333333333333333333301, type: 3}\n  m_ValidKeywords: [_CUSTOM_TINT]\n",
        )
        .unwrap();
        let urp_lit_mat_path = assets.join("Materials/UrpLit.mat");
        fs::write(
            &urp_lit_mat_path,
            "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: UrpLit\n  m_Shader: {fileID: 4800000, guid: 11111111111111111111111111111101, type: 3}\n",
        )
        .unwrap();

        // Reachable scene with fog=0, post-processing=0, no lightmaps, no terrain.
        let scene_path = assets.join("Scenes/Main.unity");
        fs::write(
            &scene_path,
            "%YAML 1.1\n--- !u!104 &2\nRenderSettings:\n  m_Fog: 0\n  m_LightingDataAsset: {fileID: 0}\n--- !u!114 &10\nMonoBehaviour:\n  m_RenderPostProcessing: 0\n  m_Antialiasing: 0\n",
        )
        .unwrap();

        // URP pipeline + renderer assets + GlobalSettings (referencing StencilDeferred &
        // DefaultVolumeProfile to verify config-asset filtering).
        let urp_asset_path = assets.join("Settings/TestURP.asset");
        fs::write(&urp_asset_path, urp_asset_yaml).unwrap();
        fs::write(
            assets.join("Settings/TestURP.asset.meta"),
            "fileFormatVersion: 2\nguid: 44444444444444444444444444444401\n",
        )
        .unwrap();
        let renderer_asset_path = assets.join("Settings/TestRenderer.asset");
        fs::write(&renderer_asset_path, renderer_asset_yaml).unwrap();
        fs::write(
            assets.join("Settings/TestRenderer.asset.meta"),
            "fileFormatVersion: 2\nguid: 44444444444444444444444444444402\n",
        )
        .unwrap();
        let global_settings_path =
            assets.join("Settings/UniversalRenderPipelineGlobalSettings.asset");
        fs::write(
            &global_settings_path,
            "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: UniversalRenderPipelineGlobalSettings\n  m_SettingsList:\n    - m_StencilDeferred: {fileID: 4800000, guid: 11111111111111111111111111111107, type: 3}\n    - m_VolumeProfile: {fileID: 11400000, guid: 99999999999999999999999999999999, type: 2}\n",
        )
        .unwrap();

        let gs_path = ps.join("GraphicsSettings.asset");
        let custom_rp = if include_urp_package {
            "{fileID: 11400000, guid: 44444444444444444444444444444401, type: 2}"
        } else {
            "{fileID: 0}"
        };
        fs::write(
            &gs_path,
            format!(
                "%YAML 1.1\n--- !u!30 &1\nGraphicsSettings:\n  m_AlwaysIncludedShaders: []\n  m_PreloadedShaders: []\n  m_CustomRenderPipeline: {custom_rp}\n"
            ),
        )
        .unwrap();
        let qs_path = ps.join("QualitySettings.asset");
        fs::write(
            &qs_path,
            format!(
                "%YAML 1.1\n--- !u!47 &1\nQualitySettings:\n  m_CurrentQuality: 0\n  m_PerPlatformDefaultQuality:\n    Android: 0\n  m_QualitySettings:\n  - name: Mobile\n    customRenderPipeline: {custom_rp}\n"
            ),
        )
        .unwrap();

        let version = unbound_compat::UnityVersion::new(6000, 0, 71);
        let mut packages = vec![unbound_project::Package {
            name: "com.mock.builtin-shaders".into(),
            version: "1.0.0".into(),
            source: unbound_project::PackageSource::Local,
            root: builtin_pkg_root,
            testable: false,
            replaces: None,
            replaced_requested_version: None,
            compat_version: None,
            compat: None,
        }];
        if include_urp_package {
            packages.push(unbound_project::Package {
                name: "com.unity.render-pipelines.universal".into(),
                version: "17.0.3".into(),
                source: unbound_project::PackageSource::Registry,
                root: urp_pkg_root,
                testable: false,
                replaces: None,
                replaced_requested_version: None,
                compat_version: None,
                compat: None,
            });
        }

        let project = Project {
            root: root.clone(),
            assets: assets.clone(),
            packages_root: root.clone(),
            library_redirect: None,
            open_options: unbound_project::OpenOptions::default(),
            version,
            profile: unbound_compat::Profile::for_version(version).unwrap(),
            install: unbound_project::UnityInstall {
                data: tmp.join("missing-install/Data"),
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

        let mut reachable = BTreeSet::new();
        reachable.insert(scene_path);
        reachable.insert(hero_mat_path);
        reachable.insert(urp_lit_mat_path);
        reachable.insert(urp_asset_path);
        reachable.insert(renderer_asset_path);
        reachable.insert(global_settings_path);
        reachable.insert(gs_path);
        reachable.insert(qs_path);
        // Simulate `build_android.rs` `seed_shaders: true` putting all `.shader` paths into
        // `reachable_files`: `Demo.shader` being in `reachable_files` must NOT force it into
        // the compiled bundle when no reachable material/asset references it.
        reachable.insert(dual_rp_path);
        reachable.insert(demo_shader_path);

        (project, reachable)
    }

    const FORWARD_ONLY_URP_YAML: &str = "\
%YAML 1.1
--- !u!114 &11400000
MonoBehaviour:
  m_Name: ForwardURP
  m_RendererDataList:
  - {fileID: 11400000, guid: 44444444444444444444444444444402, type: 2}
  m_RendererType: 1
  m_MainLightShadowsSupported: 0
  m_AdditionalLightsRenderingMode: 0
  m_AdditionalLightShadowsSupported: 0
  m_SoftShadowsSupported: 0
  m_SupportsHDR: 0
  m_MSAA: 1
  m_RenderScale: 1
  m_UpscalingFilter: 0
  m_ReflectionProbeBlending: 0
  m_ReflectionProbeBoxProjection: 0
  m_SupportScreenSpaceLensFlare: 0
  m_SupportDataDrivenLensFlare: 0
";

    const FORWARD_ONLY_RENDERER_YAML: &str = "\
%YAML 1.1
--- !u!114 &11400000
MonoBehaviour:
  m_Name: ForwardRenderer
  m_RenderingMode: 0
  m_RendererFeatures: []
  debugShaders:
    m_DebugStencil: {fileID: 4800000, guid: 11111111111111111111111111111107, type: 3}
";

    #[test]
    fn urp_forward_only_stripping_eliminates_unused_subsystems_builtin_and_unreachable_shaders() {
        let tmp = std::env::temp_dir().join(format!(
            "unbound_urp_forward_strip_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&tmp);

        let (project, reachable) = create_mock_urp_project(
            &tmp,
            FORWARD_ONLY_URP_YAML,
            FORWARD_ONLY_RENDERER_YAML,
            true,
        );

        let stripped_path = tmp.join("stripped.ushader");
        let stripped_summary = precompile_project_shaders(
            &project,
            &PrecompileTarget {
                target_name: "Android",
                device: GraphicsDevice::Vulkan,
                extra_shader_files: Vec::new(),
                reachable_files: Some(reachable),
            },
            &stripped_path,
        )
        .expect("stripped precompile");
        let stripped_bytes = fs::read(&stripped_path).unwrap();
        let stripped_bundle = PrecompiledShaderBundle::decode(&stripped_bytes).unwrap();
        let stripped_names: BTreeSet<&str> = stripped_bundle
            .shaders
            .iter()
            .map(|s| s.name.as_str())
            .collect();

        // 1. Disabled URP subsystems, Built-in-only shaders, and unreferenced Assets shaders must
        //    all be stripped.
        for must_strip in [
            "Hidden/Universal Render Pipeline/StencilDeferred",
            "Hidden/Universal Render Pipeline/ScreenSpaceAmbientOcclusion",
            "Hidden/Universal Render Pipeline/ScreenSpaceShadows",
            "Hidden/Universal Render Pipeline/Bloom",
            "Hidden/Universal Render Pipeline/GaussianDepthOfField",
            "Hidden/Universal Render Pipeline/BokehDepthOfField",
            "Hidden/Universal Render Pipeline/CameraMotionVectors",
            "Hidden/Universal Render Pipeline/TemporalAA",
            "Universal Render Pipeline/Terrain/Lit",
            "Universal Render Pipeline/2D/Sprite-Lit-Default",
            "Hidden/Light2D",
            "Standard",
            "Hidden/Internal-DeferredShading",
            "Legacy Shaders/Diffuse",
            "Custom/UnusedDemo",
        ] {
            assert!(
                !stripped_names.contains(must_strip),
                "expected `{must_strip}` to be stripped on Forward-only 3D URP fixture; got {stripped_names:?}"
            );
        }

        // 2. Reachable & core shaders (including `UberPost` and `FinalPost`, which URP always uses
        //    for intermediate-RT -> final-target blits even when `m_RenderPostProcessing == 0`)
        //    must remain present.
        for must_keep in [
            "Universal Render Pipeline/Lit",
            "Universal Render Pipeline/Simple Lit",
            "Universal Render Pipeline/Unlit",
            "Hidden/Universal Render Pipeline/Blit",
            "Hidden/Universal Render Pipeline/CopyDepth",
            "Hidden/Universal Render Pipeline/UberPost",
            "Hidden/Universal Render Pipeline/FinalPost",
            "Hidden/Universal Render Pipeline/FallbackError",
            "UI/Default",
            "Hidden/BlitCopy",
            "Custom/DualRP",
        ] {
            assert!(
                stripped_names.contains(must_keep),
                "expected `{must_keep}` to be kept; got {stripped_names:?}"
            );
        }

        // 2b. With `m_RenderPostProcessing == 0`, `UberPost` must retain its passthrough/no-stack
        //     variants (`[]`, `_DITHERING`, `_USE_FAST_SRGB_LINEAR_CONVERSION`,
        //     `_LINEAR_TO_SRGB_CONVERSION`) while stripping all heavy post-processing keyword
        //     variants (`_BLOOM_*`, `_TONEMAP_*`, `_HDR_GRADING`, `_DISTORTION`).
        let uber_variants: Vec<&PrecompiledVariant> = stripped_bundle
            .variants
            .iter()
            .filter(|v| v.shader_name == "Hidden/Universal Render Pipeline/UberPost")
            .collect();
        assert!(
            uber_variants.iter().any(|v| v.keywords.is_empty()),
            "UberPost must keep base passthrough variant when m_RenderPostProcessing == 0"
        );
        assert!(
            uber_variants
                .iter()
                .any(|v| v.keywords == vec!["_DITHERING".to_string()]),
            "UberPost must keep _DITHERING passthrough variant when m_RenderPostProcessing == 0"
        );
        assert!(
            uber_variants
                .iter()
                .any(|v| v.keywords == vec!["_USE_FAST_SRGB_LINEAR_CONVERSION".to_string()]),
            "UberPost must keep _USE_FAST_SRGB_LINEAR_CONVERSION passthrough variant"
        );
        assert!(
            uber_variants
                .iter()
                .any(|v| v.keywords == vec!["_LINEAR_TO_SRGB_CONVERSION".to_string()]),
            "UberPost must keep _LINEAR_TO_SRGB_CONVERSION passthrough variant"
        );
        assert!(
            uber_variants.iter().any(|v| {
                v.keywords
                    == vec![
                        "_LINEAR_TO_SRGB_CONVERSION".to_string(),
                        "_USE_FAST_SRGB_LINEAR_CONVERSION".to_string(),
                    ]
            }),
            "UberPost must keep combined _LINEAR_TO_SRGB_CONVERSION + _USE_FAST_SRGB_LINEAR_CONVERSION passthrough variant"
        );
        for heavy_kw in [
            "_BLOOM_LQ",
            "_BLOOM_HQ",
            "_BLOOM_LQ_DIRT",
            "_BLOOM_HQ_DIRT",
            "_CHROMATIC_ABERRATION",
            "_FILM_GRAIN",
            "_HDR_GRADING",
            "_TONEMAP_ACES",
            "_TONEMAP_NEUTRAL",
            "_DISTORTION",
        ] {
            assert!(
                uber_variants
                    .iter()
                    .all(|v| !v.keywords.iter().any(|k| k == heavy_kw)),
                "UberPost must strip heavy post-processing keyword `{heavy_kw}` when m_RenderPostProcessing == 0"
            );
        }

        // 2c. `FinalPost` must retain its base/dither/alpha/sRGB variants while stripping FXAA,
        //     RCAS, FilmGrain, and PointSampling when disabled.
        let final_variants: Vec<&PrecompiledVariant> = stripped_bundle
            .variants
            .iter()
            .filter(|v| v.shader_name == "Hidden/Universal Render Pipeline/FinalPost")
            .collect();
        assert!(
            final_variants.iter().any(|v| v.keywords.is_empty()),
            "FinalPost must keep base variant"
        );
        assert!(
            final_variants
                .iter()
                .any(|v| v.keywords == vec!["_ENABLE_ALPHA_OUTPUT".to_string()]),
            "FinalPost must keep _ENABLE_ALPHA_OUTPUT variant"
        );
        for disabled_kw in ["_FXAA", "_RCAS", "_FILM_GRAIN", "_POINT_SAMPLING"] {
            assert!(
                final_variants
                    .iter()
                    .all(|v| !v.keywords.iter().any(|k| k == disabled_kw)),
                "FinalPost must strip disabled keyword `{disabled_kw}` on Forward-only fixture"
            );
        }

        // 3. Dual-RP shader compiled ONLY its URP `UniversalForward` pass (never Built-in
        //    `ForwardBase`), with its material keyword `_CUSTOM_TINT` preserved.
        let dual_variants: Vec<&PrecompiledVariant> = stripped_bundle
            .variants
            .iter()
            .filter(|v| v.shader_name == "Custom/DualRP")
            .collect();
        assert!(!dual_variants.is_empty());
        assert!(
            dual_variants
                .iter()
                .all(|v| !v.program_key.ends_with(":forwardbase")
                    && !v
                        .keywords
                        .iter()
                        .any(|k| k == "DIRECTIONAL" || k == "SHADOWS_SCREEN")),
            "dual-RP shader must not compile Built-in ForwardBase SubShader under URP: {dual_variants:?}"
        );
        assert!(
            dual_variants
                .iter()
                .any(|v| v.keywords == vec!["_CUSTOM_TINT".to_string()]),
            "reachable Hero.mat `_CUSTOM_TINT` keyword must be preserved on Custom/DualRP"
        );

        // 4. `Universal Render Pipeline/Lit` must skip ShadowCaster, UniversalGBuffer, Meta,
        //    shadows, additional lights, soft shadows, fog, and lightmaps.
        let lit_variants: Vec<&PrecompiledVariant> = stripped_bundle
            .variants
            .iter()
            .filter(|v| v.shader_name == "Universal Render Pipeline/Lit")
            .collect();
        assert_eq!(
            lit_variants.len(),
            1,
            "Forward-only shadowless/fogless/lightmapless URP/Lit should compile only the base variant, got: {:?}",
            lit_variants
                .iter()
                .map(|v| (&v.program_key, &v.keywords))
                .collect::<Vec<_>>()
        );
        assert!(lit_variants[0].keywords.is_empty());

        // 5. `CopyDepth` must not emit `_DEPTH_MSAA_*` when `m_MSAA: 1`.
        let copy_depth_variants: Vec<&PrecompiledVariant> = stripped_bundle
            .variants
            .iter()
            .filter(|v| v.shader_name == "Hidden/Universal Render Pipeline/CopyDepth")
            .collect();
        assert!(
            copy_depth_variants
                .iter()
                .all(|v| !v.keywords.iter().any(|k| k.starts_with("_DEPTH_MSAA_"))),
            "CopyDepth must strip MSAA variants when m_MSAA == 1"
        );

        // 6. Compare against unparsed/unfiltered baseline on the exact same project (simulating
        //    unparsed URP profile + unfiltered project scan).
        let tmp_base = tmp.join("baseline");
        let (base_project, _) = create_mock_urp_project(
            &tmp_base,
            "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: Unparsed\n",
            "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: UnparsedRenderer\n",
            true,
        );
        let base_path = tmp.join("baseline.ushader");
        let base_summary = precompile_project_shaders(
            &base_project,
            &PrecompileTarget {
                target_name: "Android",
                device: GraphicsDevice::Vulkan,
                extra_shader_files: Vec::new(),
                reachable_files: None,
            },
            &base_path,
        )
        .expect("baseline precompile");

        let reduction_pct = 100.0
            * (1.0 - (stripped_summary.variant_count as f64 / base_summary.variant_count as f64));
        println!(
            "URP Forward-only fixture: shaders {} -> {}, variants {} -> {} ({:.1}% drop), bundle {} B -> {} B ({:.1}% drop)",
            base_summary.shader_count,
            stripped_summary.shader_count,
            base_summary.variant_count,
            stripped_summary.variant_count,
            reduction_pct,
            base_summary.bundle_bytes,
            stripped_summary.bundle_bytes,
            100.0
                * (1.0 - (stripped_summary.bundle_bytes as f64 / base_summary.bundle_bytes as f64)),
        );
        assert!(
            reduction_pct >= 65.0,
            "expected >= 65% variant reduction on Forward-only 3D URP fixture, got {:.1}% ({} -> {} variants, {} -> {} bytes, {} -> {} shaders)",
            reduction_pct,
            base_summary.variant_count,
            stripped_summary.variant_count,
            base_summary.bundle_bytes,
            stripped_summary.bundle_bytes,
            base_summary.shader_count,
            stripped_summary.shader_count,
        );
        assert!(
            stripped_summary.bundle_bytes < base_summary.bundle_bytes,
            "expected stripped bundle ({} B) to be smaller than baseline ({} B)",
            stripped_summary.bundle_bytes,
            base_summary.bundle_bytes
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn urp_feature_positive_controls_preserve_deferred_ssao_2d_shadows_and_unparsed_fallback() {
        let tmp = std::env::temp_dir().join(format!(
            "unbound_urp_pos_controls_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&tmp);

        // Control 1: Deferred (`m_RenderingMode: 1`) preserves `StencilDeferred` and GBuffer pass.
        {
            let dir = tmp.join("deferred");
            let renderer_yaml = "\
%YAML 1.1
--- !u!114 &11400000
MonoBehaviour:
  m_Name: DeferredRenderer
  m_RenderingMode: 1
  m_RendererFeatures: []
";
            let (proj, reach) =
                create_mock_urp_project(&dir, FORWARD_ONLY_URP_YAML, renderer_yaml, true);
            let out = dir.join("out.ushader");
            precompile_project_shaders(
                &proj,
                &PrecompileTarget {
                    target_name: "Android",
                    device: GraphicsDevice::Vulkan,
                    extra_shader_files: Vec::new(),
                    reachable_files: Some(reach),
                },
                &out,
            )
            .unwrap();
            let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
            assert!(
                bundle
                    .shaders
                    .iter()
                    .any(|s| s.name == "Hidden/Universal Render Pipeline/StencilDeferred"),
                "Deferred control must preserve StencilDeferred"
            );
            assert!(
                bundle
                    .variants
                    .iter()
                    .any(|v| v.shader_name == "Universal Render Pipeline/Lit"
                        && v.program_key.ends_with(":universalgbuffer")),
                "Deferred control must preserve UniversalGBuffer pass on URP/Lit"
            );
        }

        // Control 2: SSAO renderer feature preserves SSAO shader and `_SCREEN_SPACE_OCCLUSION`.
        {
            let dir = tmp.join("ssao");
            let renderer_yaml = format!(
                "\
%YAML 1.1
--- !u!114 &11400000
MonoBehaviour:
  m_Name: ForwardRenderer
  m_RenderingMode: 0
  m_RendererFeatures:
  - {{fileID: 11400000, guid: {UNITY_URP_SSAO_SCRIPT_GUID}, type: 3}}
"
            );
            let (proj, reach) =
                create_mock_urp_project(&dir, FORWARD_ONLY_URP_YAML, &renderer_yaml, true);
            let out = dir.join("out.ushader");
            precompile_project_shaders(
                &proj,
                &PrecompileTarget {
                    target_name: "Android",
                    device: GraphicsDevice::Vulkan,
                    extra_shader_files: Vec::new(),
                    reachable_files: Some(reach),
                },
                &out,
            )
            .unwrap();
            let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
            assert!(
                bundle
                    .shaders
                    .iter()
                    .any(|s| s.name
                        == "Hidden/Universal Render Pipeline/ScreenSpaceAmbientOcclusion"),
                "SSAO control must preserve ScreenSpaceAmbientOcclusion"
            );
            assert!(
                bundle.variants.iter().any(|v| {
                    v.shader_name == "Universal Render Pipeline/Lit"
                        && v.keywords.iter().any(|k| k == "_SCREEN_SPACE_OCCLUSION")
                }),
                "SSAO control must preserve _SCREEN_SPACE_OCCLUSION variant on URP/Lit"
            );
        }

        // Control 3: 2D Renderer via Unity 6000.0 `m_RendererType: 1` + `Renderer2DData`
        // (`m_LightBlendStyles:`) preserves `Hidden/Light2D`, `2D/Sprite-Lit-Default`, and
        // `Universal2D` variants.
        {
            let dir = tmp.join("urp2d");
            let renderer_2d_yaml = "\
%YAML 1.1
--- !u!114 &11400000
MonoBehaviour:
  m_Name: Renderer2D
  m_LightBlendStyles:
  - name: Multiply
";
            let (proj, reach) =
                create_mock_urp_project(&dir, FORWARD_ONLY_URP_YAML, renderer_2d_yaml, true);
            let out = dir.join("out.ushader");
            precompile_project_shaders(
                &proj,
                &PrecompileTarget {
                    target_name: "Android",
                    device: GraphicsDevice::Vulkan,
                    extra_shader_files: Vec::new(),
                    reachable_files: Some(reach),
                },
                &out,
            )
            .unwrap();
            let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
            assert!(
                bundle.shaders.iter().any(|s| s.name == "Hidden/Light2D"),
                "2D Renderer control must preserve Hidden/Light2D"
            );
            assert!(
                bundle
                    .shaders
                    .iter()
                    .any(|s| s.name == "Universal Render Pipeline/2D/Sprite-Lit-Default"),
                "2D Renderer control must preserve 2D/Sprite-Lit-Default"
            );
            assert!(
                bundle.variants.iter().any(|v| {
                    v.shader_name == "Universal Render Pipeline/2D/Sprite-Lit-Default"
                        && v.keywords.iter().any(|k| k == "USE_SHAPE_LIGHT_TYPE_0")
                }),
                "2D Renderer control must preserve Universal2D shape-light variants"
            );
        }

        // Control 4: Main-light shadows (`m_MainLightShadowsSupported: 1`, `m_SoftShadowsSupported: 1`)
        // preserves `ScreenSpaceShadows`, `ShadowCaster` pass, and shadow variants.
        {
            let dir = tmp.join("shadows");
            let shadows_urp_yaml = FORWARD_ONLY_URP_YAML
                .replace(
                    "m_MainLightShadowsSupported: 0",
                    "m_MainLightShadowsSupported: 1",
                )
                .replace("m_SoftShadowsSupported: 0", "m_SoftShadowsSupported: 1");
            let (proj, reach) =
                create_mock_urp_project(&dir, &shadows_urp_yaml, FORWARD_ONLY_RENDERER_YAML, true);
            let out = dir.join("out.ushader");
            precompile_project_shaders(
                &proj,
                &PrecompileTarget {
                    target_name: "Android",
                    device: GraphicsDevice::Vulkan,
                    extra_shader_files: Vec::new(),
                    reachable_files: Some(reach),
                },
                &out,
            )
            .unwrap();
            let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
            assert!(
                bundle
                    .shaders
                    .iter()
                    .any(|s| s.name == "Hidden/Universal Render Pipeline/ScreenSpaceShadows"),
                "Shadows control must preserve ScreenSpaceShadows"
            );
            assert!(
                bundle
                    .variants
                    .iter()
                    .any(|v| v.shader_name == "Universal Render Pipeline/Lit"
                        && v.program_key.ends_with(":shadowcaster")),
                "Shadows control must preserve ShadowCaster pass"
            );
            assert!(
                bundle.variants.iter().any(|v| {
                    v.shader_name == "Universal Render Pipeline/Lit"
                        && v.keywords
                            .iter()
                            .any(|k| k == "_MAIN_LIGHT_SHADOWS_CASCADE")
                        && v.keywords.iter().any(|k| k == "_SHADOWS_SOFT")
                }),
                "Shadows control must preserve _MAIN_LIGHT_SHADOWS_CASCADE + _SHADOWS_SOFT variants"
            );
        }

        // Control 5: Missing/unresolvable URP asset falls back conservatively (`parsed == false`),
        // and missing scene reachability (`scene_signals_scanned == false`) conservatively retains
        // scene-gated URP subsystems too.
        {
            let dir = tmp.join("unparsed_fallback");
            let (proj, mut reach) = create_mock_urp_project(
                &dir,
                "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: Empty\n",
                "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: EmptyR\n",
                true,
            );
            let out = dir.join("out.ushader");
            precompile_project_shaders(
                &proj,
                &PrecompileTarget {
                    target_name: "Android",
                    device: GraphicsDevice::Vulkan,
                    extra_shader_files: Vec::new(),
                    reachable_files: Some(reach.clone()),
                },
                &out,
            )
            .unwrap();
            let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
            for expected in [
                "Hidden/Universal Render Pipeline/StencilDeferred",
                "Hidden/Universal Render Pipeline/ScreenSpaceAmbientOcclusion",
                "Hidden/Universal Render Pipeline/ScreenSpaceShadows",
                "Hidden/Light2D",
                "Universal Render Pipeline/2D/Sprite-Lit-Default",
            ] {
                assert!(
                    bundle.shaders.iter().any(|s| s.name == expected),
                    "unparsed URP profile fallback must conservatively keep `{expected}`"
                );
            }

            // Without any scanned scene (`scene_signals_scanned == false`), scene-gated URP
            // subsystems (`Terrain/Lit`, `Bloom`, `BokehDepthOfField`, `CameraMotionVectors`, and
            // `UberPost` heavy post-processing variants) must also be conservatively retained.
            reach.retain(|p| p.extension().and_then(|e| e.to_str()) != Some("unity"));
            let out_no_scene = dir.join("out_no_scene.ushader");
            precompile_project_shaders(
                &proj,
                &PrecompileTarget {
                    target_name: "Android",
                    device: GraphicsDevice::Vulkan,
                    extra_shader_files: Vec::new(),
                    reachable_files: Some(reach),
                },
                &out_no_scene,
            )
            .unwrap();
            let bundle_no_scene =
                PrecompiledShaderBundle::decode(&fs::read(&out_no_scene).unwrap()).unwrap();
            for expected in [
                "Universal Render Pipeline/Terrain/Lit",
                "Hidden/Universal Render Pipeline/UberPost",
                "Hidden/Universal Render Pipeline/FinalPost",
                "Hidden/Universal Render Pipeline/Bloom",
                "Hidden/Universal Render Pipeline/BokehDepthOfField",
                "Hidden/Universal Render Pipeline/CameraMotionVectors",
            ] {
                assert!(
                    bundle_no_scene.shaders.iter().any(|s| s.name == expected),
                    "unscanned scene fallback must conservatively keep `{expected}`"
                );
            }
            assert!(
                bundle_no_scene.variants.iter().any(|v| {
                    v.shader_name == "Hidden/Universal Render Pipeline/UberPost"
                        && v.keywords.iter().any(|k| k == "_BLOOM_HQ")
                }),
                "unscanned scene fallback must conservatively keep UberPost heavy post-processing variants"
            );
        }

        // Control 6: STP upscaling (`m_UpscalingFilter: 4`) preserves `CameraMotionVectors` even
        // when `m_RenderPostProcessing == 0`, while FSR (`m_UpscalingFilter: 3`) preserves
        // `FinalPost` `_RCAS`.
        {
            let dir = tmp.join("stp_upscaling");
            let stp_urp_yaml =
                FORWARD_ONLY_URP_YAML.replace("m_UpscalingFilter: 0", "m_UpscalingFilter: 4");
            let (proj, reach) =
                create_mock_urp_project(&dir, &stp_urp_yaml, FORWARD_ONLY_RENDERER_YAML, true);
            let out = dir.join("out.ushader");
            precompile_project_shaders(
                &proj,
                &PrecompileTarget {
                    target_name: "Android",
                    device: GraphicsDevice::Vulkan,
                    extra_shader_files: Vec::new(),
                    reachable_files: Some(reach),
                },
                &out,
            )
            .unwrap();
            let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
            assert!(
                bundle
                    .shaders
                    .iter()
                    .any(|s| s.name == "Hidden/Universal Render Pipeline/CameraMotionVectors"),
                "STP upscaling (m_UpscalingFilter: 4) must preserve CameraMotionVectors"
            );
            assert!(
                !bundle
                    .shaders
                    .iter()
                    .any(|s| s.name == "Hidden/Universal Render Pipeline/Bloom"),
                "STP upscaling alone must still strip Bloom when m_RenderPostProcessing == 0"
            );
        }
        {
            let dir = tmp.join("fsr_upscaling");
            let fsr_urp_yaml = FORWARD_ONLY_URP_YAML
                .replace("m_UpscalingFilter: 0", "m_UpscalingFilter: 3")
                .replace("m_SupportsHDR: 0", "m_SupportsHDR: 1");
            let (proj, reach) =
                create_mock_urp_project(&dir, &fsr_urp_yaml, FORWARD_ONLY_RENDERER_YAML, true);
            let out = dir.join("out.ushader");
            precompile_project_shaders(
                &proj,
                &PrecompileTarget {
                    target_name: "Android",
                    device: GraphicsDevice::Vulkan,
                    extra_shader_files: Vec::new(),
                    reachable_files: Some(reach),
                },
                &out,
            )
            .unwrap();
            let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
            assert!(
                bundle.variants.iter().any(|v| {
                    v.shader_name == "Hidden/Universal Render Pipeline/FinalPost"
                        && v.keywords.iter().any(|k| k == "_RCAS")
                }),
                "FSR upscaling (m_UpscalingFilter: 3) must preserve FinalPost _RCAS variant"
            );
            assert!(
                bundle.variants.iter().any(|v| {
                    v.shader_name == "Hidden/Universal Render Pipeline/FinalPost"
                        && v.keywords.iter().any(|k| k == "_EASU_RCAS_AND_HDR_INPUT")
                }),
                "FSR + HDR must preserve FinalPost _EASU_RCAS_AND_HDR_INPUT variant"
            );
        }
        {
            let dir = tmp.join("point_fxaa");
            let point_urp_yaml =
                FORWARD_ONLY_URP_YAML.replace("m_RenderScale: 1", "m_RenderScale: 0.5");
            let (proj, reach) =
                create_mock_urp_project(&dir, &point_urp_yaml, FORWARD_ONLY_RENDERER_YAML, true);
            fs::write(
                proj.assets.join("Scenes/Main.unity"),
                "%YAML 1.1\n--- !u!104 &2\nRenderSettings:\n  m_Fog: 0\n--- !u!114 &10\nMonoBehaviour:\n  m_RenderPostProcessing: 0\n  m_Antialiasing: 1\n",
            )
            .unwrap();
            let out = dir.join("out.ushader");
            precompile_project_shaders(
                &proj,
                &PrecompileTarget {
                    target_name: "Android",
                    device: GraphicsDevice::Vulkan,
                    extra_shader_files: Vec::new(),
                    reachable_files: Some(reach),
                },
                &out,
            )
            .unwrap();
            let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
            assert!(
                bundle.variants.iter().any(|v| {
                    v.shader_name == "Hidden/Universal Render Pipeline/FinalPost"
                        && v.keywords.iter().any(|k| k == "_POINT_SAMPLING")
                        && v.keywords.iter().any(|k| k == "_FXAA")
                }),
                "renderScale != 1 + FXAA must preserve FinalPost _POINT_SAMPLING + _FXAA variants"
            );
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn urp_prefab_instance_modifications_override_scene_signals() {
        let tmp = std::env::temp_dir().join(format!(
            "unbound_urp_prefab_mod_overrides_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&tmp);

        // 1. Positive control: scene with `PrefabInstance` `m_Modifications` overriding
        //    `m_RenderPostProcessing` to `1` must flip `has_post_processing = true` and bundle
        //    full post-processing shaders and UberPost/FinalPost post-processing variants.
        {
            let dir = tmp.join("post_on");
            let (proj, reach) = create_mock_urp_project(
                &dir,
                FORWARD_ONLY_URP_YAML,
                FORWARD_ONLY_RENDERER_YAML,
                true,
            );
            fs::write(
                proj.assets.join("Scenes/Main.unity"),
                "\
%YAML 1.1
--- !u!104 &2
RenderSettings:
  m_Fog: 0
  m_LightingDataAsset: {fileID: 0}
--- !u!1001 &100
PrefabInstance:
  m_Modification:
    m_Modifications:
    - target: {fileID: 11400000, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_RenderPostProcessing
      value: 1
      objectReference: {fileID: 0}
",
            )
            .unwrap();
            let out = dir.join("out.ushader");
            precompile_project_shaders(
                &proj,
                &PrecompileTarget {
                    target_name: "Android",
                    device: GraphicsDevice::Vulkan,
                    extra_shader_files: Vec::new(),
                    reachable_files: Some(reach),
                },
                &out,
            )
            .unwrap();
            let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
            let names: BTreeSet<&str> = bundle.shaders.iter().map(|s| s.name.as_str()).collect();
            for expected in [
                "Hidden/Universal Render Pipeline/UberPost",
                "Hidden/Universal Render Pipeline/FinalPost",
                "Hidden/Universal Render Pipeline/Bloom",
                "Hidden/Universal Render Pipeline/GaussianDepthOfField",
                "Hidden/Universal Render Pipeline/BokehDepthOfField",
                "Hidden/Universal Render Pipeline/CameraMotionVectors",
            ] {
                assert!(
                    names.contains(expected),
                    "PrefabInstance m_RenderPostProcessing=1 override must bundle `{expected}`; got {names:?}"
                );
            }
            assert!(
                bundle.variants.iter().any(|v| {
                    v.shader_name == "Hidden/Universal Render Pipeline/UberPost"
                        && v.keywords.iter().any(|k| k == "_BLOOM_HQ")
                        && v.keywords.iter().any(|k| k == "_DITHERING")
                }),
                "PrefabInstance m_RenderPostProcessing=1 override must bundle UberPost _BLOOM_HQ + _DITHERING"
            );
            for expected_kw in [
                "_BLOOM_HQ_DIRT",
                "_CHROMATIC_ABERRATION",
                "_FILM_GRAIN",
                "_TONEMAP_ACES",
            ] {
                assert!(
                    bundle.variants.iter().any(|v| {
                        v.shader_name == "Hidden/Universal Render Pipeline/UberPost"
                            && v.keywords.iter().any(|k| k == expected_kw)
                    }),
                    "PrefabInstance m_RenderPostProcessing=1 override must bundle UberPost `{expected_kw}`"
                );
            }
            assert!(
                bundle.variants.iter().any(|v| {
                    v.shader_name == "Hidden/Universal Render Pipeline/FinalPost"
                        && v.keywords.iter().any(|k| k == "_FILM_GRAIN")
                }),
                "PrefabInstance m_RenderPostProcessing=1 override must bundle FinalPost _FILM_GRAIN"
            );
        }

        // 2. Negative control: `PrefabInstance` `m_Modifications` with `m_RenderPostProcessing`
        //    set to `0` keeps `has_post_processing = false` — still bundling `UberPost`/`FinalPost`
        //    passthrough variants while stripping `Bloom`, `GaussianDepthOfField`, `BokehDepthOfField`,
        //    and UberPost's heavy post-processing variants.
        {
            let dir = tmp.join("post_off");
            let (proj, reach) = create_mock_urp_project(
                &dir,
                FORWARD_ONLY_URP_YAML,
                FORWARD_ONLY_RENDERER_YAML,
                true,
            );
            fs::write(
                proj.assets.join("Scenes/Main.unity"),
                "\
%YAML 1.1
--- !u!104 &2
RenderSettings:
  m_Fog: 0
  m_LightingDataAsset: {fileID: 0}
--- !u!1001 &100
PrefabInstance:
  m_Modification:
    m_Modifications:
    - target: {fileID: 11400000, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_RenderPostProcessing
      value: 0
      objectReference: {fileID: 0}
",
            )
            .unwrap();
            let out = dir.join("out.ushader");
            precompile_project_shaders(
                &proj,
                &PrecompileTarget {
                    target_name: "Android",
                    device: GraphicsDevice::Vulkan,
                    extra_shader_files: Vec::new(),
                    reachable_files: Some(reach),
                },
                &out,
            )
            .unwrap();
            let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
            let names: BTreeSet<&str> = bundle.shaders.iter().map(|s| s.name.as_str()).collect();
            assert!(names.contains("Hidden/Universal Render Pipeline/UberPost"));
            assert!(names.contains("Hidden/Universal Render Pipeline/FinalPost"));
            for stripped in [
                "Hidden/Universal Render Pipeline/Bloom",
                "Hidden/Universal Render Pipeline/GaussianDepthOfField",
                "Hidden/Universal Render Pipeline/BokehDepthOfField",
            ] {
                assert!(
                    !names.contains(stripped),
                    "PrefabInstance m_RenderPostProcessing=0 negative control must strip `{stripped}`"
                );
            }
            assert!(
                bundle
                    .variants
                    .iter()
                    .filter(|v| v.shader_name == "Hidden/Universal Render Pipeline/UberPost")
                    .all(|v| !v.keywords.iter().any(|k| k == "_BLOOM_HQ")),
                "PrefabInstance m_RenderPostProcessing=0 negative control must strip UberPost heavy variants"
            );
        }

        // 3. Direct signal-scanner unit checks for all PrefabInstance `m_Modifications` properties
        //    (`m_Antialiasing`, `m_Fog`, `sharedProfile`, `m_VolumeProfile`, `m_LensFlareData`,
        //    `m_TerrainData`) plus zero/null negative controls.
        {
            let dir = tmp.join("all_mod_props");
            fs::create_dir_all(&dir).unwrap();
            let zero_scene = dir.join("Zero.unity");
            fs::write(
                &zero_scene,
                "\
%YAML 1.1
--- !u!1001 &1
PrefabInstance:
  m_Modification:
    m_Modifications:
    - target: {fileID: 1, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_RenderPostProcessing
      value: 0
      objectReference: {fileID: 0}
    - target: {fileID: 2, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_Antialiasing
      value: 0
      objectReference: {fileID: 0}
    - target: {fileID: 3, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_Fog
      value: 0
      objectReference: {fileID: 0}
    - target: {fileID: 4, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: sharedProfile
      value:
      objectReference: {fileID: 0}
    - target: {fileID: 5, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_VolumeProfile
      value:
      objectReference: {fileID: 11400000, guid: 00000000000000000000000000000000, type: 2}
    - target: {fileID: 6, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_LensFlareData
      value:
      objectReference: {fileID: 0}
    - target: {fileID: 7, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_TerrainData
      value:
      objectReference: {fileID: 0}
    - target: {fileID: 8, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_TerrainData
      value:
      objectReference: {fileID:0}
    - target: {fileID: 9, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_TerrainData
      value:
      objectReference: {fileID: 15600000, guid: 00000000000000000000000000000000, type: 2}
",
            )
            .unwrap();
            let mut zero_prof = UrpPrecompileProfile::default();
            let mut direct = BTreeSet::new();
            let mut mat_usage = BTreeMap::new();
            let mut svcs = BTreeSet::new();
            let empty_builtin_shaders = HashMap::new();
            let empty_builtin_mats = HashMap::new();
            scan_reachable_scene_and_asset_signals(
                &[zero_scene],
                &HashMap::new(),
                &empty_builtin_shaders,
                &empty_builtin_mats,
                &mut zero_prof,
                &mut direct,
                &mut mat_usage,
                &mut svcs,
            );
            assert!(zero_prof.scene_signals_scanned);
            assert!(!zero_prof.has_post_processing);
            assert!(!zero_prof.has_fxaa);
            assert!(!zero_prof.has_smaa);
            assert!(!zero_prof.has_taa);
            assert!(!zero_prof.has_fog);
            assert!(!zero_prof.has_lens_flare);
            assert!(!zero_prof.has_terrain);

            let pos_scene = dir.join("Positive.unity");
            fs::write(
                &pos_scene,
                "\
%YAML 1.1
--- !u!1001 &1
PrefabInstance:
  m_Modification:
    m_Modifications:
    - target: {fileID: 1, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_Antialiasing
      value: 1
      objectReference: {fileID: 0}
    - target: {fileID: 2, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_Antialiasing
      value: 2
      objectReference: {fileID: 0}
    - target: {fileID: 3, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_Antialiasing
      value: 3
      objectReference: {fileID: 0}
    - target: {fileID: 4, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_Fog
      value: 1
      objectReference: {fileID: 0}
    - target: {fileID: 5, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: sharedProfile
      value:
      objectReference: {fileID: 11400000, guid: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb, type: 2}
    - target: {fileID: 6, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_LensFlareData
      value:
      objectReference: {fileID: 11400000, guid: cccccccccccccccccccccccccccccccc, type: 2}
    - target: {fileID: 7, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_TerrainData
      value:
      objectReference: {fileID: 15600000, guid: dddddddddddddddddddddddddddddddd, type: 2}
",
            )
            .unwrap();
            let mut pos_prof = UrpPrecompileProfile::default();
            scan_reachable_scene_and_asset_signals(
                &[pos_scene],
                &HashMap::new(),
                &empty_builtin_shaders,
                &empty_builtin_mats,
                &mut pos_prof,
                &mut direct,
                &mut mat_usage,
                &mut svcs,
            );
            assert!(pos_prof.has_fxaa);
            assert!(pos_prof.has_smaa);
            assert!(pos_prof.has_taa);
            assert!(pos_prof.has_fog);
            assert!(pos_prof.has_post_processing);
            assert!(pos_prof.has_lens_flare);
            assert!(pos_prof.has_terrain);

            let vol_prefab = dir.join("VolumeOverride.prefab");
            fs::write(
                &vol_prefab,
                "\
%YAML 1.1
--- !u!1001 &2
PrefabInstance:
  m_Modification:
    m_Modifications:
    - target: {fileID: 8, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: 'm_VolumeProfile'
      value:
      objectReference: {fileID: 11400000, guid: eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee, type: 2}
",
            )
            .unwrap();
            let mut vol_prof = UrpPrecompileProfile::default();
            scan_reachable_scene_and_asset_signals(
                &[vol_prefab],
                &HashMap::new(),
                &empty_builtin_shaders,
                &empty_builtin_mats,
                &mut vol_prof,
                &mut direct,
                &mut mat_usage,
                &mut svcs,
            );
            assert!(
                vol_prof.has_post_processing,
                "m_VolumeProfile PrefabInstance override must set has_post_processing"
            );

            // Dotted propertyPath + quoted/boolean scalar values must also be recognized.
            let dotted_prefab = dir.join("DottedOverride.prefab");
            fs::write(
                &dotted_prefab,
                "\
%YAML 1.1
--- !u!1001 &3
PrefabInstance:
  m_Modification:
    m_Modifications:
    - target: {fileID: 9, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: \"m_Settings.m_RenderPostProcessing\"
      value: \"true\"
      objectReference: {fileID: 0}
",
            )
            .unwrap();
            let mut dotted_prof = UrpPrecompileProfile::default();
            scan_reachable_scene_and_asset_signals(
                &[dotted_prefab],
                &HashMap::new(),
                &empty_builtin_shaders,
                &empty_builtin_mats,
                &mut dotted_prof,
                &mut direct,
                &mut mat_usage,
                &mut svcs,
            );
            assert!(
                dotted_prof.has_post_processing,
                "dotted/quoted PrefabInstance override must set has_post_processing"
            );
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn reachability_controls_preserve_graphics_settings_resources_addressables_shader_find_and_renderer_features()
     {
        let tmp = std::env::temp_dir().join(format!(
            "unbound_reach_controls_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&tmp);

        let renderer_with_custom_fx = "\
%YAML 1.1
--- !u!114 &11400000
MonoBehaviour:
  m_Name: ForwardRenderer
  m_RenderingMode: 0
  m_RendererFeatures:
  - {fileID: 11400000, guid: 55555555555555555555555555555507, type: 3}
  debugShaders:
    m_DebugStencil: {fileID: 4800000, guid: 11111111111111111111111111111107, type: 3}
";
        let (proj, reachable) =
            create_mock_urp_project(&tmp, FORWARD_ONLY_URP_YAML, renderer_with_custom_fx, true);
        let assets = &proj.assets;

        // 1. `m_AlwaysIncludedShaders` target
        write_test_shader(
            &assets.join("Extra/AlwaysInc.shader"),
            "55555555555555555555555555555501",
            &minimal_shader(
                "Custom/AlwaysIncluded",
                Some("UniversalPipeline"),
                &[minimal_hlsl_pass(Some("UniversalForward"), "", "")],
                None,
            ),
        );
        // 2. `m_PreloadedShaders` `.shadervariants` target with custom keyword `_SVC_SPECIAL`
        write_test_shader(
            &assets.join("Extra/PreloadedSvc.shader"),
            "55555555555555555555555555555502",
            &minimal_shader(
                "Custom/PreloadedSvc",
                Some("UniversalPipeline"),
                &[minimal_hlsl_pass(
                    Some("UniversalForward"),
                    "#pragma multi_compile _ _SVC_SPECIAL\n",
                    "#ifdef _SVC_SPECIAL\n c.r = 0.33;\n #endif\n",
                )],
                None,
            ),
        );
        fs::write(
            assets.join("Extra/Preloaded.shadervariants"),
            "%YAML 1.1\n--- !u!200 &20000000\nShaderVariantCollection:\n  m_Name: Preloaded\n  m_Shaders:\n  - first: {fileID: 4800000, guid: 55555555555555555555555555555502, type: 3}\n    second:\n      variants:\n      - keywords: _SVC_SPECIAL\n        passType: 0\n",
        )
        .unwrap();
        fs::write(
            assets.join("Extra/Preloaded.shadervariants.meta"),
            "fileFormatVersion: 2\nguid: 66666666666666666666666666666601\n",
        )
        .unwrap();
        fs::write(
            proj.root.join("ProjectSettings/GraphicsSettings.asset"),
            "%YAML 1.1\n--- !u!30 &1\nGraphicsSettings:\n  m_AlwaysIncludedShaders:\n  - {fileID: 4800000, guid: 55555555555555555555555555555501, type: 3}\n  m_PreloadedShaders:\n  - {fileID: 20000000, guid: 66666666666666666666666666666601, type: 2}\n  m_CustomRenderPipeline: {fileID: 11400000, guid: 44444444444444444444444444444401, type: 2}\n",
        )
        .unwrap();

        // 3. `Resources/` shader
        write_test_shader(
            &assets.join("Resources/RuntimeRes.shader"),
            "55555555555555555555555555555503",
            &minimal_shader(
                "Custom/ResourcesOnly",
                Some("UniversalPipeline"),
                &[minimal_hlsl_pass(Some("UniversalForward"), "", "")],
                None,
            ),
        );

        // 4. Addressables group entries: direct material GUID + folder GUID containing prefab -> mat -> shader
        write_test_shader(
            &assets.join("Addr/AddrDirect.shader"),
            "55555555555555555555555555555504",
            &minimal_shader(
                "Custom/AddrDirect",
                Some("UniversalPipeline"),
                &[minimal_hlsl_pass(Some("UniversalForward"), "", "")],
                None,
            ),
        );
        fs::write(
            assets.join("Addr/AddrDirect.mat"),
            "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: AddrDirect\n  m_Shader: {fileID: 4800000, guid: 55555555555555555555555555555504, type: 3}\n",
        )
        .unwrap();
        fs::write(
            assets.join("Addr/AddrDirect.mat.meta"),
            "fileFormatVersion: 2\nguid: 66666666666666666666666666666602\n",
        )
        .unwrap();

        fs::create_dir_all(assets.join("AddrFolder")).unwrap();
        fs::write(
            assets.join("AddrFolder.meta"),
            "fileFormatVersion: 2\nguid: 66666666666666666666666666666603\nfolderAsset: yes\n",
        )
        .unwrap();
        write_test_shader(
            &assets.join("Addr/AddrFolderShader.shader"),
            "55555555555555555555555555555505",
            &minimal_shader(
                "Custom/AddrFolderShader",
                Some("UniversalPipeline"),
                &[minimal_hlsl_pass(Some("UniversalForward"), "", "")],
                None,
            ),
        );
        fs::write(
            assets.join("Addr/AddrFolderMat.mat"),
            "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: AddrFolderMat\n  m_Shader: {fileID: 4800000, guid: 55555555555555555555555555555505, type: 3}\n",
        )
        .unwrap();
        fs::write(
            assets.join("Addr/AddrFolderMat.mat.meta"),
            "fileFormatVersion: 2\nguid: 66666666666666666666666666666604\n",
        )
        .unwrap();
        fs::write(
            assets.join("AddrFolder/Enemy.prefab"),
            "%YAML 1.1\n--- !u!23 &2300000\nMeshRenderer:\n  m_Materials:\n  - {fileID: 2100000, guid: 66666666666666666666666666666604, type: 2}\n",
        )
        .unwrap();

        fs::create_dir_all(assets.join("AddressableAssetsData/AssetGroups")).unwrap();
        fs::write(
            assets.join("AddressableAssetsData/AssetGroups/DefaultGroup.asset"),
            "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_SerializeEntries:\n  - m_GUID: 66666666666666666666666666666602\n  - m_GUID: 66666666666666666666666666666603\n",
        )
        .unwrap();

        // 5. C# `Shader.Find` (literal + const + commented-out negative control + dynamic fog)
        write_test_shader(
            &assets.join("Extra/DynLiteral.shader"),
            "55555555555555555555555555555506",
            &minimal_shader(
                "Custom/DynLiteral",
                Some("UniversalPipeline"),
                &[minimal_hlsl_pass(Some("UniversalForward"), "", "")],
                None,
            ),
        );
        write_test_shader(
            &assets.join("Extra/CustomRendererFx.shader"),
            "55555555555555555555555555555507",
            &minimal_shader(
                "Custom/CustomRendererFx",
                Some("UniversalPipeline"),
                &[minimal_hlsl_pass(Some("UniversalForward"), "", "")],
                None,
            ),
        );
        write_test_shader(
            &assets.join("Extra/DynConst.shader"),
            "55555555555555555555555555555508",
            &minimal_shader(
                "Custom/DynConst",
                Some("UniversalPipeline"),
                &[minimal_hlsl_pass(Some("UniversalForward"), "", "")],
                None,
            ),
        );
        write_test_shader(
            &assets.join("Extra/CommentedOut.shader"),
            "55555555555555555555555555555509",
            &minimal_shader(
                "Custom/CommentedOut",
                Some("UniversalPipeline"),
                &[minimal_hlsl_pass(Some("UniversalForward"), "", "")],
                None,
            ),
        );
        write_test_shader(
            &assets.join("Extra/PluginShader.shader"),
            "55555555555555555555555555555510",
            &minimal_shader(
                "Custom/PluginShader",
                Some("UniversalPipeline"),
                &[minimal_hlsl_pass(Some("UniversalForward"), "", "")],
                None,
            ),
        );
        fs::create_dir_all(assets.join("Scripts")).unwrap();
        fs::write(
            assets.join("Scripts/ShaderLoader.cs"),
            r#"
using UnityEngine;
public class ShaderLoader : MonoBehaviour {
    private const string kDynConst = "Custom/DynConst";
    void Start() {
        var a = Shader.Find("Custom/DynLiteral");
        var b = Shader.Find(kDynConst);
        // var c = Shader.Find("Custom/CommentedOut");
        RenderSettings.fog = true;
    }
}
"#,
        )
        .unwrap();

        // 6. Managed plugin `.dll` containing UTF-16LE `"Custom/PluginShader"`
        fs::create_dir_all(assets.join("Plugins")).unwrap();
        let mut fake_dll = b"MZ".to_vec();
        fake_dll.resize(128, 0);
        fake_dll.extend(
            "Custom/PluginShader"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        fs::write(assets.join("Plugins/ThirdParty.dll"), &fake_dll).unwrap();

        let out = tmp.join("reach_controls.ushader");
        precompile_project_shaders(
            &proj,
            &PrecompileTarget {
                target_name: "Android",
                device: GraphicsDevice::Vulkan,
                extra_shader_files: Vec::new(),
                reachable_files: Some(reachable.clone()),
            },
            &out,
        )
        .unwrap();
        let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
        let names: BTreeSet<&str> = bundle.shaders.iter().map(|s| s.name.as_str()).collect();

        for must_keep in [
            "Custom/AlwaysIncluded",
            "Custom/PreloadedSvc",
            "Custom/ResourcesOnly",
            "Custom/AddrDirect",
            "Custom/AddrFolderShader",
            "Custom/DynLiteral",
            "Custom/DynConst",
            "Custom/PluginShader",
            "Custom/CustomRendererFx",
        ] {
            assert!(
                names.contains(must_keep),
                "reachability positive control failed: missing `{must_keep}` in {names:?}"
            );
        }
        assert!(
            !names.contains("Custom/CommentedOut"),
            "commented-out Shader.Find must not retain Custom/CommentedOut"
        );
        assert!(
            !names.contains("Custom/UnusedDemo"),
            "unreachable UnusedDemo must still be stripped when Addressables resolves cleanly"
        );
        assert!(
            !names.contains("Hidden/Universal Render Pipeline/StencilDeferred"),
            "URP-internal debugShaders ref on ForwardRenderer must not pull in StencilDeferred"
        );
        assert!(
            bundle.variants.iter().any(|v| {
                v.shader_name == "Custom/PreloadedSvc"
                    && v.keywords == vec!["_SVC_SPECIAL".to_string()]
            }),
            "m_PreloadedShaders .shadervariants keywords must be compiled"
        );
        assert!(
            bundle.variants.iter().any(|v| {
                v.shader_name == "Universal Render Pipeline/Lit"
                    && v.keywords.iter().any(|k| k == "FOG_LINEAR")
            }),
            "dynamic `RenderSettings.fog = true` in C# must retain FOG_LINEAR variants"
        );

        // 7. Malformed Addressables `catalog.json` must trigger `ConservativeFallback` and keep
        //    even `Custom/UnusedDemo`.
        fs::create_dir_all(assets.join("StreamingAssets/aa")).unwrap();
        fs::write(
            assets.join("StreamingAssets/aa/catalog_broken.json"),
            "{ invalid json",
        )
        .unwrap();
        let fallback_out = tmp.join("aa_fallback.ushader");
        precompile_project_shaders(
            &proj,
            &PrecompileTarget {
                target_name: "Android",
                device: GraphicsDevice::Vulkan,
                extra_shader_files: Vec::new(),
                reachable_files: Some(reachable),
            },
            &fallback_out,
        )
        .unwrap();
        let fallback_bundle =
            PrecompiledShaderBundle::decode(&fs::read(&fallback_out).unwrap()).unwrap();
        assert!(
            fallback_bundle
                .shaders
                .iter()
                .any(|s| s.name == "Custom/UnusedDemo"),
            "malformed Addressables catalog must conservatively keep all project shaders"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn builtin_rp_control_preserves_builtin_essentials_and_fallback_chains() {
        let tmp = std::env::temp_dir().join(format!(
            "unbound_builtin_rp_ctrl_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&tmp);

        let (proj, reachable) = create_mock_urp_project(
            &tmp,
            FORWARD_ONLY_URP_YAML,
            FORWARD_ONLY_RENDERER_YAML,
            false,
        );
        let out = tmp.join("builtin.ushader");
        precompile_project_shaders(
            &proj,
            &PrecompileTarget {
                target_name: "Android",
                device: GraphicsDevice::Vulkan,
                extra_shader_files: Vec::new(),
                reachable_files: Some(reachable),
            },
            &out,
        )
        .unwrap();
        let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
        let names: BTreeSet<&str> = bundle.shaders.iter().map(|s| s.name.as_str()).collect();

        for must_keep in [
            "Standard",
            "Hidden/Internal-DeferredShading",
            "Legacy Shaders/Diffuse",
            "UI/Default",
            "Hidden/BlitCopy",
            "Custom/DualRP",
        ] {
            assert!(
                names.contains(must_keep),
                "Built-in RP control must keep `{must_keep}`; got {names:?}"
            );
        }
        assert!(
            !names.contains("Custom/UnusedDemo"),
            "unreachable UnusedDemo should still be stripped under Built-in RP reachability"
        );
        assert!(
            bundle.variants.iter().any(
                |v| v.shader_name == "Custom/DualRP" && v.program_key.ends_with(":forwardbase")
            ),
            "Built-in RP must compile the untagged ForwardBase SubShader of Custom/DualRP"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn hardcoded_builtin_shader_file_id_table_matches_unity_6000_reference() {
        let ref_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/builtinresources/Reference/unity-6000.0.71f1/values.jsonl");
        let text = fs::read_to_string(&ref_path).expect("read builtinresources reference");
        let mut ref_extra: HashMap<i64, String> = HashMap::new();
        let mut ref_default: HashMap<i64, String> = HashMap::new();
        for line in text.lines() {
            let Ok(obj) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            let Some(v) = obj.get("v").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(rest) = v.strip_prefix("Shader ") else {
                continue;
            };
            let (table, after_kind) = if let Some(r) = rest.strip_prefix("extra ") {
                (&mut ref_extra, r)
            } else if let Some(r) = rest.strip_prefix("default ") {
                (&mut ref_default, r)
            } else {
                continue;
            };
            let Some((id_str, tail)) = after_kind.split_once(" '") else {
                continue;
            };
            let Ok(fid) = id_str.parse::<i64>() else {
                continue;
            };
            let Some((name, _)) = tail.split_once('\'') else {
                continue;
            };
            table.insert(fid, name.to_string());
        }
        assert!(
            ref_extra.len() >= 100 && ref_default.len() >= 6,
            "unexpected reference sizes: extra={} default={}",
            ref_extra.len(),
            ref_default.len()
        );

        let mut checked_extra = 0usize;
        let mut checked_default = 0usize;
        for fid in 0..=11000i64 {
            if let Some(mapped) = builtin_shader_name_for_file_id(BUILTIN_EXTRA_GUID, fid) {
                checked_extra += 1;
                let expected = ref_extra.get(&fid).map(String::as_str);
                assert_eq!(
                    Some(mapped),
                    expected,
                    "unity_builtin_extra fileID {fid} mismatch against Unity 6000.0.71f1 reference"
                );
            }
            if let Some(mapped) = builtin_shader_name_for_file_id(BUILTIN_DEFAULT_GUID, fid) {
                checked_default += 1;
                let expected = ref_default.get(&fid).map(String::as_str);
                assert_eq!(
                    Some(mapped),
                    expected,
                    "unity default resources fileID {fid} mismatch against Unity 6000.0.71f1 reference"
                );
            }
        }
        assert!(checked_extra >= 80);
        assert_eq!(checked_default, ref_default.len());

        // Regression checks: extra 10755 is Unlit/Color (NOT Sprites/Mask), while default 10755
        // is Hidden/FrameDebuggerRenderTargetDisplay.
        let empty_guids = HashMap::new();
        let empty_builtins = HashMap::new();
        let extra_10755 = unbound_yaml::parse_documents(
            "--- !u!21 &1\nMaterial:\n  m_Shader: {fileID: 10755, guid: 0000000000000000f000000000000000, type: 0}\n",
        )
        .unwrap();
        let default_10755 = unbound_yaml::parse_documents(
            "--- !u!21 &1\nMaterial:\n  m_Shader: {fileID: 10755, guid: 0000000000000000e000000000000000, type: 0}\n",
        )
        .unwrap();
        assert_eq!(
            resolve_material_shader_name(
                extra_10755[0].body.get("m_Shader").unwrap(),
                &empty_guids,
                &empty_builtins,
            )
            .as_deref(),
            Some("Unlit/Color")
        );
        assert_eq!(
            resolve_material_shader_name(
                default_10755[0].body.get("m_Shader").unwrap(),
                &empty_guids,
                &empty_builtins,
            )
            .as_deref(),
            Some("Hidden/FrameDebuggerRenderTargetDisplay")
        );
    }

    #[test]
    fn expand_shader_closure_canonicalizes_legacy_short_fallback_names() {
        let tmp = std::env::temp_dir().join(format!(
            "unbound_legacy_fb_closure_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        fs::write(
            tmp.join("CustomToon.shader"),
            r#"Shader "Custom/ToonMobile" {
                SubShader {
                    Pass {
                        Tags { "LightMode"="ForwardBase" }
                        CGPROGRAM
                        #pragma vertex vert
                        #pragma fragment frag
                        float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
                        float4 frag() : SV_Target { return 1; }
                        ENDCG
                    }
                }
                Fallback "Transparent/Cutout/Diffuse"
            }"#,
        )
        .unwrap();
        fs::write(
            tmp.join("CutoutDiffuse.shader"),
            r#"Shader "Legacy Shaders/Transparent/Cutout/Diffuse" {
                SubShader {
                    Pass {
                        Tags { "LightMode"="ForwardBase" }
                        CGPROGRAM
                        #pragma vertex vert
                        #pragma fragment frag
                        float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
                        float4 frag() : SV_Target { return 1; }
                        ENDCG
                    }
                }
                Fallback "Transparent/Cutout/VertexLit"
            }"#,
        )
        .unwrap();
        fs::write(
            tmp.join("CutoutVertexLit.shader"),
            r#"Shader "Legacy Shaders/Transparent/Cutout/VertexLit" {
                SubShader {
                    Pass {
                        Name "Caster"
                        Tags { "LightMode"="ShadowCaster" }
                        CGPROGRAM
                        #pragma vertex vert
                        #pragma fragment frag
                        float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
                        float4 frag() : SV_Target { return 0; }
                        ENDCG
                    }
                }
                Fallback Off
            }"#,
        )
        .unwrap();

        let mut index = ShaderIndex::scan(&[tmp.clone()]);
        let seed: BTreeSet<String> = ["Custom/ToonMobile".to_string()].into_iter().collect();
        let closed = expand_shader_closure(
            &mut index,
            &seed,
            "",
            GraphicsDevice::Vulkan,
            Some(SelectionRules::Unity6000_0),
        );

        assert!(closed.contains("Custom/ToonMobile"));
        assert!(
            closed.contains("Legacy Shaders/Transparent/Cutout/Diffuse"),
            "short fallback must canonicalize to Legacy Shaders/Transparent/Cutout/Diffuse; got {closed:?}"
        );
        assert!(
            closed.contains("Legacy Shaders/Transparent/Cutout/VertexLit"),
            "transitive short fallback must canonicalize to Legacy Shaders/Transparent/Cutout/VertexLit; got {closed:?}"
        );
        assert!(
            !closed.contains("Transparent/Cutout/Diffuse")
                && !closed.contains("Transparent/Cutout/VertexLit"),
            "raw unprefixed legacy fallback aliases must not leak into shader bundle closure; got {closed:?}"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn builtin_shader_file_id_table_and_zero_guid_resolution_match_unity() {
        assert!(
            ESSENTIAL_BUILTIN_ONLY_SHADERS
                .contains(&"Legacy Shaders/Particles/Alpha Blended Premultiply"),
            "Default-Line / Default-Particle shader must be included in Built-in RP essentials"
        );
        for (file_id, expected) in [
            (7, "Legacy Shaders/Diffuse"),
            (12, "Legacy Shaders/Self-Illumin/Specular"),
            (14, "Legacy Shaders/Self-Illumin/VertexLit"),
            (15, "Legacy Shaders/Self-Illumin/Parallax Diffuse"),
            (22, "Legacy Shaders/Reflective/Specular"),
            (25, "Legacy Shaders/Reflective/Bumped Unlit"),
            (27, "Legacy Shaders/Reflective/Parallax Diffuse"),
            (32, "Legacy Shaders/Transparent/Specular"),
            (35, "Legacy Shaders/Transparent/Parallax Diffuse"),
            (40, "Legacy Shaders/Lightmapped/VertexLit"),
            (41, "Legacy Shaders/Lightmapped/Diffuse"),
            (45, "Standard (Specular setup)"),
            (46, "Standard"),
            (50, "Legacy Shaders/Transparent/Cutout/VertexLit"),
            (51, "Legacy Shaders/Transparent/Cutout/Diffuse"),
            (105, "Hidden/Internal-Halo"),
            (106, "Skybox/Procedural"),
            (108, "Skybox/Panoramic"),
            (200, "Legacy Shaders/Particles/Additive"),
            (203, "Legacy Shaders/Particles/Alpha Blended"),
            (207, "Legacy Shaders/Particles/Alpha Blended Premultiply"),
            (211, "Particles/Standard Unlit"),
            (10703, "Mobile/Diffuse"),
            (10721, "Mobile/Particles/Alpha Blended"),
            (10750, "Unlit/Transparent"),
            (10751, "Unlit/Transparent Cutout"),
            (10752, "Unlit/Texture"),
            (10753, "Sprites/Default"),
            (10755, "Unlit/Color"),
            (10757, "Sprites/Mask"),
            (10770, "UI/Default"),
            (10782, "UI/Default Font"),
            (10783, "UI/DefaultETC1"),
        ] {
            assert_eq!(
                builtin_shader_name_for_file_id(BUILTIN_EXTRA_GUID, file_id),
                Some(expected),
                "unity_builtin_extra shader fileID {file_id} must map to {expected}"
            );
        }

        // Legacy zero-GUID material reference (`guid: 00000000000000000000000000000000`) resolves
        // via builtin_file_ids first and falls back to the canonical fileID table.
        let docs = unbound_yaml::parse_documents(
            "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Shader: {fileID: 203, guid: 00000000000000000000000000000000, type: 0}\n",
        )
        .unwrap();
        let shader_ref = docs[0].body.get("m_Shader").unwrap();
        let empty_guids = HashMap::new();
        let mut builtin_ids = HashMap::new();
        assert_eq!(
            resolve_material_shader_name(shader_ref, &empty_guids, &builtin_ids).as_deref(),
            Some("Legacy Shaders/Particles/Alpha Blended")
        );
        builtin_ids.insert(
            (BUILTIN_EXTRA_GUID.to_string(), 203),
            "Legacy Shaders/Particles/Alpha Blended".to_string(),
        );
        assert_eq!(
            resolve_material_shader_name(shader_ref, &empty_guids, &builtin_ids).as_deref(),
            Some("Legacy Shaders/Particles/Alpha Blended")
        );
    }

    #[test]
    fn resolve_platform_default_quality_index_ignores_editor_current_when_platform_absent() {
        let parse = |yaml: &str| {
            unbound_yaml::parse_documents(yaml)
                .unwrap()
                .into_iter()
                .next()
                .unwrap()
                .body
        };

        // Empty m_PerPlatformDefaultQuality with Editor m_CurrentQuality=2 -> first offered (0).
        let empty_defaults = parse(
            "%YAML 1.1\n--- !u!47 &1\nQualitySettings:\n  m_CurrentQuality: 2\n  m_QualitySettings:\n  - name: Very Low\n  - name: Medium\n  - name: Ultra\n  m_PerPlatformDefaultQuality: {}\n",
        );
        assert_eq!(
            resolve_platform_default_quality_index(&empty_defaults, "Android"),
            Some(0)
        );

        // Level 0 excludes Android and Android is absent from m_PerPlatformDefaultQuality -> level 1.
        let excl_first = parse(
            "%YAML 1.1\n--- !u!47 &1\nQualitySettings:\n  m_CurrentQuality: 2\n  m_QualitySettings:\n  - name: DesktopOnly\n    excludedTargetPlatforms:\n    - Android\n  - name: Low\n  - name: Ultra\n  m_PerPlatformDefaultQuality:\n    Standalone: 2\n",
        );
        assert_eq!(
            resolve_platform_default_quality_index(&excl_first, "Android"),
            Some(1)
        );
        assert_eq!(
            resolve_platform_default_quality_index(&excl_first, "Standalone"),
            Some(2)
        );

        // Explicit platform default pointing to an excluded level -> first non-excluded level (1).
        let excl_explicit = parse(
            "%YAML 1.1\n--- !u!47 &1\nQualitySettings:\n  m_CurrentQuality: 2\n  m_QualitySettings:\n  - name: DesktopOnly\n    excludedTargetPlatforms:\n    - Android\n  - name: Low\n  - name: Ultra\n  m_PerPlatformDefaultQuality:\n    Android: 0\n",
        );
        assert_eq!(
            resolve_platform_default_quality_index(&excl_explicit, "Android"),
            Some(1)
        );

        // Out-of-range explicit default clamps to last offered level.
        let out_of_range = parse(
            "%YAML 1.1\n--- !u!47 &1\nQualitySettings:\n  m_CurrentQuality: 0\n  m_QualitySettings:\n  - name: Low\n  - name: High\n  - name: DesktopOnly\n    excludedTargetPlatforms:\n    - Android\n  m_PerPlatformDefaultQuality:\n    Android: 99\n",
        );
        assert_eq!(
            resolve_platform_default_quality_index(&out_of_range, "Android"),
            Some(1)
        );
    }

    #[test]
    fn forwardbase_precompiles_vertexlight_on_variants_with_unlit_control() {
        let mat_sets = vec![vec!["_EMISSION".to_string()]];
        let cands = build_candidate_keyword_sets_with_profile(
            "Standard",
            Some("ForwardBase"),
            &mat_sets,
            false,
            UrpPrecompileProfile::default(),
            true,
        );

        assert!(
            cands.contains(&vec!["VERTEXLIGHT_ON".to_string()]),
            "ForwardBase must precompile VERTEXLIGHT_ON variant"
        );
        assert!(
            cands.contains(&vec![
                "DIRECTIONAL".to_string(),
                "VERTEXLIGHT_ON".to_string(),
            ]),
            "ForwardBase must precompile DIRECTIONAL + VERTEXLIGHT_ON variant"
        );
        assert!(
            cands.contains(&vec![
                "DIRECTIONAL".to_string(),
                "SHADOWS_SCREEN".to_string(),
                "VERTEXLIGHT_ON".to_string(),
            ]),
            "ForwardBase must precompile DIRECTIONAL + SHADOWS_SCREEN + VERTEXLIGHT_ON variant"
        );
        assert!(
            cands.contains(&vec![
                "DIRECTIONAL".to_string(),
                "FOG_LINEAR".to_string(),
                "SHADOWS_SCREEN".to_string(),
                "VERTEXLIGHT_ON".to_string(),
            ]),
            "ForwardBase must precompile DIRECTIONAL + SHADOWS_SCREEN + FOG_LINEAR + VERTEXLIGHT_ON"
        );
        assert!(
            cands.contains(&vec![
                "DIRECTIONAL".to_string(),
                "VERTEXLIGHT_ON".to_string(),
                "_EMISSION".to_string(),
            ]),
            "ForwardBase must cross material keywords with DIRECTIONAL + VERTEXLIGHT_ON"
        );
        assert!(
            cands.contains(&vec![
                "DIRECTIONAL".to_string(),
                "INSTANCING_ON".to_string(),
                unbound_shaders::GPU_INSTANCING_BATCH.to_string(),
                "VERTEXLIGHT_ON".to_string(),
            ]),
            "ForwardBase instanced draws must precompile DIRECTIONAL + VERTEXLIGHT_ON"
        );

        let fwdbase_shader = r#"Shader "Custom/ForwardVertexLit" {
            SubShader {
                Pass {
                    Tags { "LightMode"="ForwardBase" }
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma multi_compile_fwdbase
                    #pragma multi_compile_fog
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 1; }
                    ENDHLSL
                }
            }
        }"#;
        let unlit_shader = r#"Shader "Custom/UnlitControl" {
            SubShader {
                Pass {
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 1; }
                    ENDHLSL
                }
            }
        }"#;
        let sources = vec![
            (
                "Custom/ForwardVertexLit".to_string(),
                PathBuf::from("Assets/Shaders/ForwardVertexLit.shader"),
                None,
                fwdbase_shader.to_string(),
            ),
            (
                "Custom/UnlitControl".to_string(),
                PathBuf::from("Assets/Shaders/UnlitControl.shader"),
                None,
                unlit_shader.to_string(),
            ),
        ];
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
        let mut compiler = ShaderCompiler::new(Settings {
            includes: unbound_shaders::Includes::default(),
            unity_version: 6000071,
            cache_dir: None,
            platform_defines: Vec::new(),
            device: GraphicsDevice::Vulkan,
            opengl_shading_language: false,
        })
        .expect("shader compiler");

        let fwd_job = jobs
            .iter()
            .find(|j| j.shader_name == "Custom/ForwardVertexLit")
            .expect("ForwardBase compile job");
        let fwd_selected = resolve_job_selected_variants(&mut compiler, fwd_job, true);
        assert!(
            fwd_selected
                .iter()
                .any(|v| v.contains(&"DIRECTIONAL".to_string())
                    && v.contains(&"VERTEXLIGHT_ON".to_string())),
            "multi_compile_fwdbase pass must select a DIRECTIONAL + VERTEXLIGHT_ON variant; got {fwd_selected:?}"
        );
        assert!(
            fwd_selected.iter().any(|v| {
                v.contains(&"DIRECTIONAL".to_string())
                    && v.contains(&"SHADOWS_SCREEN".to_string())
                    && v.contains(&"VERTEXLIGHT_ON".to_string())
            }),
            "multi_compile_fwdbase pass must select a DIRECTIONAL + SHADOWS_SCREEN + VERTEXLIGHT_ON variant"
        );

        // Negative control: an unlit shader without multi_compile_fwdbase selects zero
        // VERTEXLIGHT_ON variants (deduplicated cleanly by pragmas.select).
        let unlit_job = jobs
            .iter()
            .find(|j| j.shader_name == "Custom/UnlitControl")
            .expect("Unlit compile job");
        let unlit_selected = resolve_job_selected_variants(&mut compiler, unlit_job, true);
        assert!(
            !unlit_selected
                .iter()
                .any(|v| v.contains(&"VERTEXLIGHT_ON".to_string())),
            "unlit shader without VERTEXLIGHT_ON pragma must not select VERTEXLIGHT_ON variants"
        );
    }

    #[test]
    fn builtin_material_refs_in_scenes_and_prefabs_discover_shaders_and_keywords() {
        let tmp = std::env::temp_dir().join(format!(
            "unbound_builtin_mat_scan_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let prefab = tmp.join("VfxParticles.prefab");
        fs::write(
            &prefab,
            "\
%YAML 1.1
--- !u!199 &100
ParticleSystemRenderer:
  m_Materials:
  - {fileID: 10301, guid: 0000000000000000f000000000000000, type: 0}
  - {fileID: 10308, guid: 0000000000000000F000000000000000, type: 0}
  m_Mesh: {fileID: 10202, guid: 0000000000000000e000000000000000, type: 0}
",
        )
        .unwrap();

        let scene = tmp.join("Level.unity");
        fs::write(
            &scene,
            "\
%YAML 1.1
--- !u!104 &2
RenderSettings:
  m_SkyboxMaterial: {fileID: 10304, guid: 0000000000000000f000000000000000, type: 0}
--- !u!114 &3
MonoBehaviour:
  m_CustomShader: {fileID: 203, guid: 0000000000000000f000000000000000, type: 0}
  m_ZeroGuid: {fileID: 10302, guid: 00000000000000000000000000000000, type: 0}
",
        )
        .unwrap();

        // Control: URP config asset (`UniversalRendererData`) must NOT pull in built-in materials.
        let urp_cfg = tmp.join("UniversalRenderer.asset");
        fs::write(
            &urp_cfg,
            "\
%YAML 1.1
--- !u!114 &11400000
MonoBehaviour:
  m_Name: UniversalRenderer
  m_RenderingMode: 0
  m_RendererFeatures: []
  m_DefaultMaterial: {fileID: 10302, guid: 0000000000000000f000000000000000, type: 0}
",
        )
        .unwrap();

        let empty_shaders = HashMap::new();
        let empty_mats = HashMap::new();
        let mut prof = UrpPrecompileProfile::default();
        let mut direct = BTreeSet::new();
        let mut mat_usage = BTreeMap::new();
        let mut svcs = BTreeSet::new();
        scan_reachable_scene_and_asset_signals(
            &[prefab, scene, urp_cfg],
            &HashMap::new(),
            &empty_shaders,
            &empty_mats,
            &mut prof,
            &mut direct,
            &mut mat_usage,
            &mut svcs,
        );

        assert!(
            direct.contains("Legacy Shaders/Particles/Alpha Blended Premultiply"),
            "Default-Particle (10301) must discover Legacy Shaders/Particles/Alpha Blended Premultiply; got {direct:?}"
        );
        assert!(
            direct.contains("Particles/Standard Unlit"),
            "Default-ParticleSystem (10308) must discover Particles/Standard Unlit; got {direct:?}"
        );
        assert!(
            mat_usage
                .get("Particles/Standard Unlit")
                .is_some_and(|s| s.contains(&vec!["_ALPHABLEND_ON".to_string()])),
            "Default-ParticleSystem (10308) must record _ALPHABLEND_ON keyword; got {mat_usage:?}"
        );
        assert!(
            direct.contains("Skybox/Procedural"),
            "Default-Skybox (10304) must discover Skybox/Procedural; got {direct:?}"
        );
        assert!(
            mat_usage
                .get("Skybox/Procedural")
                .is_some_and(|s| s.contains(&vec!["_SUNDISK_SIMPLE".to_string()])),
            "Default-Skybox (10304) must record _SUNDISK_SIMPLE keyword; got {mat_usage:?}"
        );
        assert!(
            direct.contains("Legacy Shaders/Particles/Alpha Blended"),
            "direct built-in shader ref (203) must be discovered; got {direct:?}"
        );
        // Controls: URP config asset's Default-Diffuse (10302) and zero-GUID ref must NOT be added.
        assert!(
            !direct.contains("Legacy Shaders/Diffuse"),
            "URP config asset and zero-GUID refs must not pull Legacy Shaders/Diffuse; got {direct:?}"
        );

        // Verify against the installed Unity 6000.0.71f1 `unity_builtin_extra` archive when present.
        let unity_data = PathBuf::from(std::env::var("HOME").unwrap_or_default())
            .join("Unity/Hub/Editor/6000.0.71f1/Editor/Data");
        if unity_data.join("Resources/unity_builtin_extra").is_file() {
            let shader_ids = collect_builtin_shader_file_ids(&unity_data);
            let mat_shaders = collect_builtin_material_shaders(&unity_data, &shader_ids);
            let dp = mat_shaders
                .get(&(BUILTIN_EXTRA_GUID, 10301))
                .expect("Default-Particle (10301) in unity_builtin_extra");
            assert_eq!(
                dp.shader_name,
                "Legacy Shaders/Particles/Alpha Blended Premultiply"
            );
            let dps = mat_shaders
                .get(&(BUILTIN_EXTRA_GUID, 10308))
                .expect("Default-ParticleSystem (10308) in unity_builtin_extra");
            assert_eq!(dps.shader_name, "Particles/Standard Unlit");
            assert!(
                dps.keywords.iter().any(|k| k == "_ALPHABLEND_ON"),
                "Default-ParticleSystem in unity_builtin_extra must include _ALPHABLEND_ON; got {:?}",
                dps.keywords
            );
        }

        // Regression test (P1): multi-byte UTF-8 text (CJK, Cyrillic, 4-byte emoji) straddling
        // both `start - 96` (before a built-in ref) and `start + 32` (after a 16-zero run) must
        // never panic on char boundaries and must still discover the built-in ref.
        let utf8_scene = tmp.join("Utf8Multibyte.unity");
        let pad_cjk = "日本語Кириллица🧪".repeat(4); // multi-byte UTF-8 straddling byte offsets
        let utf8_yaml = format!(
            "%YAML 1.1\n\
             --- !u!114 &10\n\
             MonoBehaviour:\n\
               m_Label: \"{pad_cjk}0000000000000000🎉テスト\"\n\
               m_FakeSameLine: {{fileID: 10302}} unrelated 0000000000000000f000000000000000\n\
             --- !u!199 &11\n\
             ParticleSystemRenderer:\n\
               m_Name: \"{pad_cjk}\"\n\
               m_Materials:\n\
               - {{fileID: 10301, guid: 0000000000000000f000000000000000, type: 0}}\n"
        );
        // Sweep padding lengths 0..8 bytes so multi-byte characters definitely cross both
        // `start - 96` and `start + 32` on at least one iteration.
        for extra_pad in 0..8 {
            let shifted = format!("{}{utf8_yaml}", "a".repeat(extra_pad));
            fs::write(&utf8_scene, &shifted).unwrap();
            let mut u_prof = UrpPrecompileProfile::default();
            let mut u_direct = BTreeSet::new();
            let mut u_usage = BTreeMap::new();
            let mut u_svcs = BTreeSet::new();
            scan_reachable_scene_and_asset_signals(
                std::slice::from_ref(&utf8_scene),
                &HashMap::new(),
                &empty_shaders,
                &empty_mats,
                &mut u_prof,
                &mut u_direct,
                &mut u_usage,
                &mut u_svcs,
            );
            assert!(
                u_direct.contains("Legacy Shaders/Particles/Alpha Blended Premultiply"),
                "UTF-8 scene (pad={extra_pad}) must discover Default-Particle (10301); got {u_direct:?}"
            );
            assert!(
                !u_direct.contains("Legacy Shaders/Diffuse"),
                "same-line unrelated GUID outside {{fileID: 10302}} must not match; got {u_direct:?}"
            );
        }

        // Control (P2): when installation archives are populated (`!is_empty()`), unmapped IDs
        // must NOT fall back to the hardcoded Unity 6000.0 table.
        let mut populated_mats = HashMap::new();
        populated_mats.insert(
            (BUILTIN_EXTRA_GUID, 10301),
            BuiltinMaterialShaderInfo {
                shader_name: "Custom/ReleaseSpecificParticle".to_string(),
                keywords: vec!["RELEASE_KW".to_string()],
            },
        );
        let mut populated_shaders = HashMap::new();
        populated_shaders.insert(
            (BUILTIN_EXTRA_GUID.to_string(), 207),
            "Custom/ReleaseSpecificShader".to_string(),
        );
        assert_eq!(
            resolve_builtin_material_shader(BUILTIN_EXTRA_GUID, 10301, &populated_mats),
            Some((
                "Custom/ReleaseSpecificParticle".to_string(),
                vec!["RELEASE_KW".to_string()]
            ))
        );
        assert_eq!(
            resolve_builtin_material_shader(BUILTIN_EXTRA_GUID, 10308, &populated_mats),
            None,
            "populated built-in material archive must not leak hardcoded 6000.0 fallback for unmapped ID 10308"
        );
        assert_eq!(
            resolve_builtin_shader_by_file_id(BUILTIN_EXTRA_GUID, 207, &populated_shaders),
            Some("Custom/ReleaseSpecificShader".to_string())
        );
        assert_eq!(
            resolve_builtin_shader_by_file_id(BUILTIN_EXTRA_GUID, 203, &populated_shaders),
            None,
            "populated built-in shader archive must not leak hardcoded 6000.0 fallback for unmapped ID 203"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn forward_profile_variant_set_and_content_hashes_match_pre_split() {
        let tmp =
            std::env::temp_dir().join(format!("unbound_precompile_parity_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let (project, reachable) = create_mock_urp_project(
            &tmp,
            FORWARD_ONLY_URP_YAML,
            FORWARD_ONLY_RENDERER_YAML,
            true,
        );
        let target = PrecompileTarget {
            target_name: "Android",
            device: GraphicsDevice::Vulkan,
            extra_shader_files: Vec::new(),
            reachable_files: Some(reachable),
        };

        // Hero.mat enables _CUSTOM_TINT. Only the forward pass and its runtime toggle survive.
        let shaders = project.assets.join("Shaders");
        let include = shaders.join("Tint.hlslinc");
        fs::write(&include, "#define TINT 0.25\n").unwrap();
        fs::create_dir_all(project.root.join("Modules")).unwrap();
        fs::write(
            project.root.join("Modules/Common.HLSLINC"),
            "#define COMMON 1\n",
        )
        .unwrap();
        fs::write(
            shaders.join("DualRP.shader"),
            minimal_shader(
                "Custom/DualRP",
                Some("UniversalPipeline"),
                &[
                    minimal_hlsl_pass(
                        Some("UniversalForward"),
                        concat!(
                            "#pragma shader_feature _ _CUSTOM_TINT\n",
                            "#pragma multi_compile _ RUNTIME_TOGGLE\n",
                            "#include \"Tint.hlslinc\"\n",
                        ),
                        "#ifdef _CUSTOM_TINT\n c.r = TINT;\n #endif\n #ifdef RUNTIME_TOGGLE\n c.g = 0.5;\n #endif\n",
                    ),
                    minimal_hlsl_pass(Some("UniversalGBuffer"), "", ""),
                ],
                None,
            ),
        )
        .unwrap();

        // Exclude the host's built-in shader installation and absolute package roots from the oracle.
        let scan = ProjectShaderScan::scan(&project, &[], &[], None, &[], true);
        let mut hasher = blake3::Hasher::new();
        hash_collected_shader_includes(&mut hasher, &scan.include_files);
        let path = tmp.join("profile.ushader");
        precompile_project_shaders(&project, &target, &path).unwrap();
        let original = fs::read(&path).unwrap();
        let bundle = PrecompiledShaderBundle::decode(&original).unwrap();
        let variants: Vec<_> = bundle
            .variants
            .iter()
            .filter(|v| v.shader_name == "Custom/DualRP")
            .map(|v| (v.program_key.as_str(), v.keywords.join(" ")))
            .collect();
        // Recorded from the unsplit implementation at e34b6d73c4 for this build profile.
        const KEY: &str =
            "5cc51b8755faa972adb5563fbf9e574e00fa8c4b848c796341f99d6f735e4287:universalforward";
        assert_eq!(
            hasher.finalize().to_hex().as_str(),
            "4847a298d4fcc72400b598d1efb4917c4ee6525d7457fe4d97475e2714b29758"
        );
        assert_eq!(
            variants,
            [
                (KEY, String::new()),
                (KEY, "_CUSTOM_TINT".into()),
                (KEY, "RUNTIME_TOGGLE".into()),
                (KEY, "RUNTIME_TOGGLE _CUSTOM_TINT".into()),
            ]
        );

        // A warm hit must be byte-identical. Editing just the include must invalidate that hit.
        assert!(
            precompile_project_shaders(&project, &target, &path)
                .unwrap()
                .from_cache
        );
        assert_eq!(fs::read(&path).unwrap(), original);
        fs::write(&include, "#define TINT 0.75\n").unwrap();
        precompile_project_shaders(&project, &target, &path).unwrap();
        assert_ne!(fs::read(&path).unwrap(), original);
        let _ = fs::remove_dir_all(tmp);
    }
}
