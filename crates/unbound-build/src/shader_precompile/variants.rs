//! Select active passes, apply profile and material keywords, and resolve pragma variants.
//! No shader programs are compiled here.

use super::{
    discovery::{BuildProfile, ComputeSource, ShaderSource},
    profile::UrpPrecompileProfile,
};
use rayon::prelude::*;
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
};
use unbound_shaders::{
    Program, Settings, ShaderCompiler, SharedShaderCache,
    bundle::{PackedShaderEntry, program_key, qualify_program_key, strip_shaderlab_for_bundle},
    compute::ComputeProgram,
    shaderlab::ShaderLab,
};

pub(super) struct PassCompileJob {
    pub(super) shader_name: String,
    pub(super) program_key: String,
    pub(super) program: Program,
    pub(super) linear: bool,
    pub(super) candidate_keyword_sets: Vec<Vec<String>>,
}

/// Ordered keyword sets after pragma selection, ready for parallel compilation.
pub(super) struct SelectedPass<'a> {
    pub(super) job: &'a PassCompileJob,
    pub(super) is_project_shader: bool,
    pub(super) keyword_sets: Vec<Vec<String>>,
}

pub(super) struct SelectedCompute<'a> {
    pub(super) rel_key: &'a str,
    pub(super) program: ComputeProgram,
    pub(super) kernels: Vec<String>,
    pub(super) keyword_sets: Vec<Vec<String>>,
}

pub(super) fn build_compile_jobs(
    shader_sources: &[ShaderSource],
    profile: &BuildProfile,
) -> (Vec<PackedShaderEntry>, Vec<PassCompileJob>) {
    let BuildProfile {
        device,
        linear,
        has_urp,
        urp_profile,
        rules,
        ..
    } = *profile;
    let active_pipeline = profile.active_pipeline.as_str();
    let mut entries = Vec::with_capacity(shader_sources.len());
    let mut jobs_by_key: BTreeMap<(String, bool), (PassCompileJob, HashSet<Vec<String>>)> =
        BTreeMap::new();
    let renderer_name = device.pragma_renderer();

    for (idx, shader) in shader_sources.iter().enumerate() {
        let ShaderSource {
            name,
            path,
            guid,
            text: source,
            ..
        } = shader;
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
                    &shader.material_sets,
                    has_urp,
                    urp_profile,
                    shader.material_instancing,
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
pub(super) fn build_candidate_keyword_sets(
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

pub(super) fn build_candidate_keyword_sets_with_profile(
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

pub(super) fn is_project_or_generated_shader(
    path: &Path,
    project_assets_root: &Path,
    generated_shaders_root: &Path,
) -> bool {
    (!project_assets_root.as_os_str().is_empty() && path.starts_with(project_assets_root))
        || (!generated_shaders_root.as_os_str().is_empty()
            && path.starts_with(generated_shaders_root))
}

pub(super) fn resolve_job_selected_variants(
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

pub(super) fn select_passes<'a>(
    jobs: &'a [PassCompileJob],
    settings: &Settings,
    shared_cache: &SharedShaderCache,
    project_assets_root: &Path,
    generated_shaders_root: &Path,
) -> Vec<SelectedPass<'a>> {
    jobs.par_iter()
        .map_init(
            || ShaderCompiler::with_shared_cache(settings.clone(), shared_cache.clone()).ok(),
            |compiler, job| {
                let is_project_shader = is_project_or_generated_shader(
                    &job.program.file,
                    project_assets_root,
                    generated_shaders_root,
                );
                let keyword_sets = compiler
                    .as_mut()
                    .map(|c| resolve_job_selected_variants(c, job, is_project_shader))
                    .unwrap_or_default();
                SelectedPass {
                    job,
                    is_project_shader,
                    keyword_sets,
                }
            },
        )
        .collect()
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

pub(super) fn prepare_compute_file<'a>(
    compiler: &mut ShaderCompiler,
    rel_key: &'a str,
    path: &Path,
    bytes: &[u8],
) -> Option<SelectedCompute<'a>> {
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
    Some(SelectedCompute {
        rel_key,
        program,
        kernels: kernel_names,
        keyword_sets,
    })
}

pub(super) fn select_compute<'a>(
    files: &'a [ComputeSource],
    settings: &Settings,
    shared_cache: &SharedShaderCache,
) -> Vec<SelectedCompute<'a>> {
    files
        .par_iter()
        .map_init(
            || ShaderCompiler::with_shared_cache(settings.clone(), shared_cache.clone()).ok(),
            |compiler, file| {
                prepare_compute_file(compiler.as_mut()?, &file.rel_key, &file.path, &file.bytes)
            },
        )
        .flatten()
        .collect()
}
