//! Feature flags shared by dependency discovery, pass selection and cache key generation.

/// Script GUID of `ScreenSpaceAmbientOcclusion.cs` in Unity's `com.unity.render-pipelines.universal` package.
pub(super) const UNITY_URP_SSAO_SCRIPT_GUID: &str = "f62c9c65cf3354c93be831c8bc075510";
/// Script GUID of `ScreenSpaceAmbientOcclusion.cs` in Unbound's `com.unbound.render-pipelines.universal` package.
pub(super) const UNBOUND_URP_SSAO_SCRIPT_GUID: &str = "424d9f4c96b84b3d988183c8413bb640";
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
pub(super) struct UrpPrecompileProfile {
    pub(super) parsed: bool,
    pub(super) gpu_resident_drawer: bool,
    pub(super) forward: bool,
    pub(super) deferred: bool,
    pub(super) forward_plus: bool,
    pub(super) is_2d_renderer: bool,
    pub(super) renderer_seen: bool,
    pub(super) main_light_shadows: bool,
    pub(super) main_light_shadows_seen: bool,
    pub(super) soft_shadows: bool,
    pub(super) soft_shadows_seen: bool,
    pub(super) soft_shadows_low: bool,
    pub(super) soft_shadows_medium: bool,
    pub(super) soft_shadows_high: bool,
    pub(super) supports_hdr: bool,
    pub(super) supports_hdr_seen: bool,
    pub(super) msaa_samples: u8,
    pub(super) render_scale_non_one: bool,
    pub(super) probe_volumes_l1: bool,
    pub(super) probe_volumes_l2: bool,
    pub(super) reflection_probe_blending: bool,
    pub(super) reflection_probe_blending_seen: bool,
    pub(super) reflection_probe_box_projection: bool,
    pub(super) reflection_probe_box_projection_seen: bool,
    pub(super) ssao: bool,
    pub(super) screen_space_shadows: bool,
    pub(super) additional_lights: bool,
    pub(super) additional_lights_vertex: bool,
    pub(super) additional_lights_seen: bool,
    pub(super) additional_light_shadows: bool,
    pub(super) additional_light_shadows_seen: bool,
    pub(super) upscaling_point: bool,
    pub(super) upscaling_fsr: bool,
    pub(super) upscaling_stp: bool,
    pub(super) upscaling_seen: bool,
    pub(super) lens_flare_screen_space: bool,
    pub(super) lens_flare_data_driven: bool,
    pub(super) lens_flare_seen: bool,
    pub(super) scene_signals_scanned: bool,
    pub(super) has_fog: bool,
    pub(super) has_lightmaps: bool,
    pub(super) has_terrain: bool,
    pub(super) has_post_processing: bool,
    pub(super) has_fxaa: bool,
    pub(super) has_smaa: bool,
    pub(super) has_taa: bool,
    pub(super) has_lens_flare: bool,
}

impl UrpPrecompileProfile {
    pub(super) fn effective_main_light_shadows(&self) -> bool {
        !self.parsed || !self.main_light_shadows_seen || self.main_light_shadows
    }

    pub(super) fn effective_soft_shadows(&self) -> bool {
        !self.parsed
            || !self.soft_shadows_seen
            || self.soft_shadows
            || self.soft_shadows_low
            || self.soft_shadows_medium
            || self.soft_shadows_high
    }

    pub(super) fn effective_additional_lights(&self) -> bool {
        !self.parsed || !self.additional_lights_seen || self.additional_lights
    }

    pub(super) fn effective_additional_light_shadows(&self) -> bool {
        !self.parsed || !self.additional_light_shadows_seen || self.additional_light_shadows
    }

    pub(super) fn effective_deferred(&self) -> bool {
        !self.parsed || !self.renderer_seen || self.deferred
    }

    pub(super) fn effective_forward_plus(&self) -> bool {
        !self.parsed || !self.renderer_seen || self.forward_plus
    }

    pub(super) fn effective_is_2d_renderer(&self) -> bool {
        !self.parsed || !self.renderer_seen || self.is_2d_renderer
    }

    pub(super) fn effective_ssao(&self) -> bool {
        !self.parsed || !self.renderer_seen || self.ssao
    }

    pub(super) fn effective_supports_hdr(&self) -> bool {
        !self.parsed || !self.supports_hdr_seen || self.supports_hdr
    }

    pub(super) fn effective_reflection_probe_blending(&self) -> bool {
        !self.parsed || !self.reflection_probe_blending_seen || self.reflection_probe_blending
    }

    pub(super) fn effective_reflection_probe_box_projection(&self) -> bool {
        !self.parsed
            || !self.reflection_probe_box_projection_seen
            || self.reflection_probe_box_projection
    }

    pub(super) fn effective_has_fog(&self) -> bool {
        !self.scene_signals_scanned || self.has_fog
    }

    pub(super) fn effective_has_lightmaps(&self) -> bool {
        !self.scene_signals_scanned || self.has_lightmaps
    }

    pub(super) fn effective_has_terrain(&self) -> bool {
        !self.scene_signals_scanned || self.has_terrain
    }

    pub(super) fn effective_has_post_processing(&self) -> bool {
        !self.scene_signals_scanned || self.has_post_processing
    }

    pub(super) fn effective_has_fxaa(&self) -> bool {
        !self.scene_signals_scanned || self.has_fxaa
    }

    pub(super) fn effective_has_smaa(&self) -> bool {
        !self.scene_signals_scanned || self.has_smaa
    }

    pub(super) fn effective_has_taa(&self) -> bool {
        !self.scene_signals_scanned || self.has_taa
    }

    pub(super) fn effective_upscaling_point(&self) -> bool {
        !self.parsed || !self.upscaling_seen || self.upscaling_point || self.render_scale_non_one
    }

    pub(super) fn effective_upscaling_fsr(&self) -> bool {
        !self.parsed || !self.upscaling_seen || self.upscaling_fsr
    }

    pub(super) fn effective_upscaling_stp(&self) -> bool {
        !self.parsed || !self.upscaling_seen || self.upscaling_stp
    }

    pub(super) fn effective_lens_flare_screen_space(&self) -> bool {
        (!self.parsed || !self.lens_flare_seen || self.lens_flare_screen_space)
            && self.effective_has_post_processing()
    }

    pub(super) fn effective_lens_flare_data_driven(&self) -> bool {
        (!self.parsed || !self.lens_flare_seen || self.lens_flare_data_driven)
            && (!self.scene_signals_scanned || self.has_lens_flare)
    }

    pub(super) fn fold_into(&self, hasher: &mut blake3::Hasher) {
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

    pub(super) fn scan_yaml_text(&mut self, text: &str) {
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
