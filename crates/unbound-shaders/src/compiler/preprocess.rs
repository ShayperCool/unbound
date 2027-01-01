use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::fxc_semantics::strip_empty_instancing_cbuffers;
use crate::{
    GPU_INSTANCING_BATCH, GPU_INSTANCING_MAX_COUNT, Includes, MESH_INSTANCE_REPLAY, Program,
    ShaderCompiler, fetch, precache, preprocess, targets,
};

pub(crate) const MESH_INSTANCE_MACROS: &str = r#"
#define INSTANCING_ON 1
#define UNITY_INSTANCING_ENABLED
static uint unity_InstanceID;
void UnitySetupInstanceID(uint id) { unity_InstanceID = id; }
#undef UNITY_VERTEX_INPUT_INSTANCE_ID
#define UNITY_VERTEX_INPUT_INSTANCE_ID uint instanceID : SV_InstanceID;
#undef UNITY_GET_INSTANCE_ID
#define UNITY_GET_INSTANCE_ID(input) input.instanceID
#undef UNITY_SETUP_INSTANCE_ID
#define UNITY_SETUP_INSTANCE_ID(input) UnitySetupInstanceID(UNITY_GET_INSTANCE_ID(input))
#undef UNITY_TRANSFER_INSTANCE_ID
#define UNITY_TRANSFER_INSTANCE_ID(input, output) output.instanceID = UNITY_GET_INSTANCE_ID(input)
"#;

/// The render pipelines' instancing library's flag for any instancing path, which their
/// generated passes test to declare the instance ID input.
const SRP_INSTANCE_MACROS: &str =
    "#undef UNITY_ANY_INSTANCING_ENABLED\n#define UNITY_ANY_INSTANCING_ENABLED 1\n";

/// OpenGL 4.5 SPIR-V macro replacement for the DX9 `tex*` helpers in [`SAMPLERS`]: glslang's
/// `set_auto_combined_image_sampler(true)` combines `x.t` and `x.s` on direct global `sampler*_f`
/// references, whereas passing `sampler*_f` through a helper function leaves an uncombined
/// `OpTypeImage` inside `OpImageSampleExplicitLod`.
const SAMPLERS_TEX_MACROS_OPENGL: &str = "\
float _unbound_tex1dproj_u(float2 v) { return v.x / v.y; } float _unbound_tex1dproj_u(float4 v) { return v.x / v.w; }\n\
float2 _unbound_tex2dproj_uv(float3 v) { return v.xy / v.z; } float2 _unbound_tex2dproj_uv(float4 v) { return v.xy / v.w; }\n\
#define _UNBOUND_T1D_2(smp, coord) ((smp).t.Sample((smp).s, float2((coord), 0.5)))\n\
#define _UNBOUND_T1D_4(smp, coord, dx, dy) ((smp).t.SampleGrad((smp).s, float2((coord), 0.5), float2((dx), 0.0), float2((dy), 0.0)))\n\
#define _UNBOUND_T1D_PICK(_1, _2, _3, _4, M, ...) M\n\
#define tex1D(...) _UNBOUND_T1D_PICK(__VA_ARGS__, _UNBOUND_T1D_4, _, _UNBOUND_T1D_2)(__VA_ARGS__)\n\
#define tex1Dlod(smp, coord) ((smp).t.SampleLevel((smp).s, float2((coord).x, 0.5), (coord).w))\n\
#define tex1Dbias(smp, coord) ((smp).t.SampleBias((smp).s, float2((coord).x, 0.5), (coord).w))\n\
#define tex1Dgrad(smp, coord, dx, dy) ((smp).t.SampleGrad((smp).s, float2((coord), 0.5), float2((dx), 0.0), float2((dy), 0.0)))\n\
#define tex1Dproj(smp, coord) ((smp).t.Sample((smp).s, float2(_unbound_tex1dproj_u(coord), 0.5)))\n\
#define _UNBOUND_T2D_2(x, v) ((x).t.Sample((x).s, (v)))\n\
#define _UNBOUND_T2D_4(x, v, dx, dy) ((x).t.SampleGrad((x).s, (v), (dx), (dy)))\n\
#define _UNBOUND_T2D_PICK(_1, _2, _3, _4, M, ...) M\n\
#define tex2D(...) _UNBOUND_T2D_PICK(__VA_ARGS__, _UNBOUND_T2D_4, _, _UNBOUND_T2D_2)(__VA_ARGS__)\n\
#define tex2Dlod(x, v) ((x).t.SampleLevel((x).s, (v).xy, (v).w))\n\
#define tex2Dbias(x, v) ((x).t.SampleBias((x).s, (v).xy, (v).w))\n\
#define tex2Dgrad(x, v, dx, dy) ((x).t.SampleGrad((x).s, (v), (dx), (dy)))\n\
#define tex2Dproj(x, v) ((x).t.Sample((x).s, _unbound_tex2dproj_uv(v)))\n\
#define tex3D(x, v) ((x).t.Sample((x).s, (v)))\n\
#define tex3Dlod(x, v) ((x).t.SampleLevel((x).s, (v).xyz, (v).w))\n\
#define texCUBE(x, v) ((x).t.Sample((x).s, (v)))\n\
#define texCUBElod(x, v) ((x).t.SampleLevel((x).s, (v).xyz, (v).w))\n\
#define texCUBEbias(x, v) ((x).t.SampleBias((x).s, (v).xyz, (v).w))";

/// DX9-style samplers as texture-and-sampler pairs (glslang has no `sampler2D` for HLSL), the
/// way Unity's own DXC path emulates them; Unity's emulation is skipped (it names the struct
/// `sampler2D` on OpenGL, a glslang keyword). `sampler1D` wraps a 2D texture sampled at `v = 0.5`
/// (matches the Unity 6000.0.71f1 Editor, `tests/projects/shaderlab1d`).
const SAMPLERS_HEAD: &str = r#"
#define DXC_SAMPLER_COMPATIBILITY 1
struct sampler1D_f { Texture2D<float4> t; SamplerState s; };
struct sampler2D_f { Texture2D<float4> t; SamplerState s; };
struct sampler3D_f { Texture3D<float4> t; SamplerState s; };
struct samplerCUBE_f { TextureCube<float4> t; SamplerState s; };
#define sampler1D sampler1D_f
#define sampler2D sampler2D_f
#define sampler3D sampler3D_f
#define samplerCUBE samplerCUBE_f
#define sampler2D_half sampler2D_f
#define sampler2D_float sampler2D_f
#define samplerCUBE_half samplerCUBE_f
#define samplerCUBE_float samplerCUBE_f
"#;

const SAMPLERS_TAIL: &str = r#"
// abs of a matrix, which FXC takes per component: glslang's would be invalid SPIR-V (FAbs of a
// matrix type), so it goes row by row.
float2x2 abs(float2x2 m) { return float2x2(abs(m[0]), abs(m[1])); }
float2x3 abs(float2x3 m) { return float2x3(abs(m[0]), abs(m[1])); }
float2x4 abs(float2x4 m) { return float2x4(abs(m[0]), abs(m[1])); }
float3x2 abs(float3x2 m) { return float3x2(abs(m[0]), abs(m[1]), abs(m[2])); }
float3x3 abs(float3x3 m) { return float3x3(abs(m[0]), abs(m[1]), abs(m[2])); }
float3x4 abs(float3x4 m) { return float3x4(abs(m[0]), abs(m[1]), abs(m[2])); }
float4x2 abs(float4x2 m) { return float4x2(abs(m[0]), abs(m[1]), abs(m[2]), abs(m[3])); }
float4x3 abs(float4x3 m) { return float4x3(abs(m[0]), abs(m[1]), abs(m[2]), abs(m[3])); }
float4x4 abs(float4x4 m) { return float4x4(abs(m[0]), abs(m[1]), abs(m[2]), abs(m[3])); }
"#;

pub(super) const SAMPLERS: &str = r#"
#define DXC_SAMPLER_COMPATIBILITY 1
struct sampler1D_f { Texture2D<float4> t; SamplerState s; };
struct sampler2D_f { Texture2D<float4> t; SamplerState s; };
struct sampler3D_f { Texture3D<float4> t; SamplerState s; };
struct samplerCUBE_f { TextureCube<float4> t; SamplerState s; };
#define sampler1D sampler1D_f
#define sampler2D sampler2D_f
#define sampler3D sampler3D_f
#define samplerCUBE samplerCUBE_f
#define sampler2D_half sampler2D_f
#define sampler2D_float sampler2D_f
#define samplerCUBE_half samplerCUBE_f
#define samplerCUBE_float samplerCUBE_f
float4 tex1D(sampler1D_f x, float v) { return x.t.Sample(x.s, float2(v, 0.5)); }
float4 tex1D(sampler1D_f x, float v, float dx, float dy) { return x.t.SampleGrad(x.s, float2(v, 0.5), float2(dx, 0.0), float2(dy, 0.0)); }
float4 tex1Dlod(sampler1D_f x, float4 v) { return x.t.SampleLevel(x.s, float2(v.x, 0.5), v.w); }
float4 tex1Dbias(sampler1D_f x, float4 v) { return x.t.SampleBias(x.s, float2(v.x, 0.5), v.w); }
float4 tex1Dgrad(sampler1D_f x, float v, float dx, float dy) { return x.t.SampleGrad(x.s, float2(v, 0.5), float2(dx, 0.0), float2(dy, 0.0)); }
float4 tex1Dproj(sampler1D_f x, float2 v) { return x.t.Sample(x.s, float2(v.x / v.y, 0.5)); }
float4 tex1Dproj(sampler1D_f x, float4 v) { return x.t.Sample(x.s, float2(v.x / v.w, 0.5)); }
float4 tex2D(sampler2D_f x, float2 v) { return x.t.Sample(x.s, v); }
float4 tex2D(sampler2D_f x, float2 v, float2 dx, float2 dy) { return x.t.SampleGrad(x.s, v, dx, dy); }
float4 tex2Dlod(sampler2D_f x, float4 v) { return x.t.SampleLevel(x.s, v.xy, v.w); }
float4 tex2Dbias(sampler2D_f x, float4 v) { return x.t.SampleBias(x.s, v.xy, v.w); }
float4 tex2Dgrad(sampler2D_f x, float2 v, float2 dx, float2 dy) { return x.t.SampleGrad(x.s, v, dx, dy); }
float4 tex2Dproj(sampler2D_f x, float3 v) { return x.t.Sample(x.s, v.xy / v.z); }
float4 tex2Dproj(sampler2D_f x, float4 v) { return x.t.Sample(x.s, v.xy / v.w); }
float4 tex3D(sampler3D_f x, float3 v) { return x.t.Sample(x.s, v); }
float4 tex3Dlod(sampler3D_f x, float4 v) { return x.t.SampleLevel(x.s, v.xyz, v.w); }
float4 texCUBE(samplerCUBE_f x, float3 v) { return x.t.Sample(x.s, v); }
float4 texCUBElod(samplerCUBE_f x, float4 v) { return x.t.SampleLevel(x.s, v.xyz, v.w); }
float4 texCUBEbias(samplerCUBE_f x, float4 v) { return x.t.SampleBias(x.s, v.xyz, v.w); }
// abs of a matrix, which FXC takes per component: glslang's would be invalid SPIR-V (FAbs of a
// matrix type), so it goes row by row.
float2x2 abs(float2x2 m) { return float2x2(abs(m[0]), abs(m[1])); }
float2x3 abs(float2x3 m) { return float2x3(abs(m[0]), abs(m[1])); }
float2x4 abs(float2x4 m) { return float2x4(abs(m[0]), abs(m[1])); }
float3x2 abs(float3x2 m) { return float3x2(abs(m[0]), abs(m[1]), abs(m[2])); }
float3x3 abs(float3x3 m) { return float3x3(abs(m[0]), abs(m[1]), abs(m[2])); }
float3x4 abs(float3x4 m) { return float3x4(abs(m[0]), abs(m[1]), abs(m[2])); }
float4x2 abs(float4x2 m) { return float4x2(abs(m[0]), abs(m[1]), abs(m[2]), abs(m[3])); }
float4x3 abs(float4x3 m) { return float4x3(abs(m[0]), abs(m[1]), abs(m[2]), abs(m[3])); }
float4x4 abs(float4x4 m) { return float4x4(abs(m[0]), abs(m[1]), abs(m[2]), abs(m[3])); }
"#;

/// The device's framebuffer fetch define (Metal). With it every program also compiles with
/// [`FRAMEBUFFER_FETCH_ENABLED`], as in the macOS Editor (tests/projects/shadertargets
/// `fetch.Flags`); [`fetch`] takes the programs' fetch paths. (Metal's fallback,
/// `UNITY_NEEDS_RENDERPASS_FBFETCH_FALLBACK`, compiles as it is: its framebuffer inputs read
/// `_UnityFBInput<i>`, the textures the render pipelines' inputs are bound to.)
pub(crate) const FRAMEBUFFER_FETCH_AVAILABLE: &str = "UNITY_FRAMEBUFFER_FETCH_AVAILABLE";
const FRAMEBUFFER_FETCH_ENABLED: &str = "UNITY_FRAMEBUFFER_FETCH_ENABLED";

/// The precision texture and sampler type names on devices where Unity's compiler provides
/// them (`GraphicsDevice::compiler_precision_types`): plain types, as `HLSLSupport.cginc`
/// defines them elsewhere (`UNITY_DECLARE_SHADOWMAP` declares a `Texture2D_float`).
pub(super) const PRECISION_TYPES: &str = r#"
#define sampler1D_half sampler1D
#define sampler1D_float sampler1D
#define sampler3D_half sampler3D
#define sampler3D_float sampler3D
#define Texture2D_half Texture2D
#define Texture2D_float Texture2D
#define Texture2DArray_half Texture2DArray
#define Texture2DArray_float Texture2DArray
#define Texture2DMS_half Texture2DMS
#define Texture2DMS_float Texture2DMS
#define TextureCube_half TextureCube
#define TextureCube_float TextureCube
#define TextureCubeArray_half TextureCubeArray
#define TextureCubeArray_float TextureCubeArray
#define Texture3D_half Texture3D
#define Texture3D_float Texture3D
"#;

/// `fwidth` from coarse derivatives (see [`unbound_graphics::GraphicsDevice::coarse_derivatives`]).
const COARSE_FWIDTH: &str = "fwidth(x) (abs(ddx_coarse(x)) + abs(ddy_coarse(x)))";

/// Framebuffer inputs on devices where the render pipelines read them as subpass inputs
/// (`GraphicsDevice::subpass_inputs`): Unbound reads each as its input attachment's texture,
/// `_UnityFBInput<idx>` at the fragment's pixel, as the Core RP library declares them where
/// there are no subpass inputs. The render pass binds input `idx` of a subpass there
/// (`RenderPasses` on the managed side). The `_X_` macros from `TextureXR.hlsl` and URP's
/// `Core.hlsl` delegate to the same 2D definitions so Metal's fallback does not declare a
/// `Texture2DMSArray` and `LOAD_FRAMEBUFFER_INPUT_X_MS` passes its coordinate argument through.
const FRAMEBUFFER_INPUT_MACROS: &[&str] = &[
    "FRAMEBUFFER_INPUT_FLOAT(idx) TEXTURE2D_FLOAT(_UnityFBInput##idx); float4 _UnityFBInput##idx##_TexelSize",
    "FRAMEBUFFER_INPUT_HALF(idx) TEXTURE2D_HALF(_UnityFBInput##idx); float4 _UnityFBInput##idx##_TexelSize",
    "FRAMEBUFFER_INPUT_INT(idx) TEXTURE2D_INT(_UnityFBInput##idx); float4 _UnityFBInput##idx##_TexelSize",
    "FRAMEBUFFER_INPUT_UINT(idx) TEXTURE2D_UINT(_UnityFBInput##idx); float4 _UnityFBInput##idx##_TexelSize",
    "LOAD_FRAMEBUFFER_INPUT(idx, v2fvertexname) _UnityFBInput##idx.Load(uint3(v2fvertexname.xy, 0))",
    "FRAMEBUFFER_INPUT_FLOAT_MS(idx) Texture2DMS<float4> _UnityFBInput##idx; float4 _UnityFBInput##idx##_TexelSize",
    "FRAMEBUFFER_INPUT_HALF_MS(idx) Texture2DMS<float4> _UnityFBInput##idx; float4 _UnityFBInput##idx##_TexelSize",
    "FRAMEBUFFER_INPUT_INT_MS(idx) Texture2DMS<int4> _UnityFBInput##idx; float4 _UnityFBInput##idx##_TexelSize",
    "FRAMEBUFFER_INPUT_UINT_MS(idx) Texture2DMS<uint4> _UnityFBInput##idx; float4 _UnityFBInput##idx##_TexelSize",
    "LOAD_FRAMEBUFFER_INPUT_MS(idx, sampleIdx, v2fvertexname) _UnityFBInput##idx.Load(uint2(v2fvertexname.xy), sampleIdx)",
    "FRAMEBUFFER_INPUT_X_FLOAT(idx) FRAMEBUFFER_INPUT_FLOAT(idx)",
    "FRAMEBUFFER_INPUT_X_HALF(idx) FRAMEBUFFER_INPUT_HALF(idx)",
    "FRAMEBUFFER_INPUT_X_INT(idx) FRAMEBUFFER_INPUT_INT(idx)",
    "FRAMEBUFFER_INPUT_X_UINT(idx) FRAMEBUFFER_INPUT_UINT(idx)",
    "LOAD_FRAMEBUFFER_INPUT_X(idx, v2fvertexname) LOAD_FRAMEBUFFER_INPUT(idx, v2fvertexname)",
    "LOAD_FRAMEBUFFER_X_INPUT(idx, v2fvertexname) LOAD_FRAMEBUFFER_INPUT(idx, v2fvertexname)",
    "FRAMEBUFFER_INPUT_X_FLOAT_MS(idx) FRAMEBUFFER_INPUT_FLOAT_MS(idx)",
    "FRAMEBUFFER_INPUT_X_HALF_MS(idx) FRAMEBUFFER_INPUT_HALF_MS(idx)",
    "FRAMEBUFFER_INPUT_X_INT_MS(idx) FRAMEBUFFER_INPUT_INT_MS(idx)",
    "FRAMEBUFFER_INPUT_X_UINT_MS(idx) FRAMEBUFFER_INPUT_UINT_MS(idx)",
    "LOAD_FRAMEBUFFER_INPUT_X_MS(idx, sampleIdx, v2fvertexname) LOAD_FRAMEBUFFER_INPUT_MS(idx, sampleIdx, v2fvertexname)",
];

impl ShaderCompiler {
    pub(crate) fn defines(
        &self,
        program: &Program,
        keywords: &[String],
        instancing_options: &[String],
        variant: &targets::Variant,
        linear: bool,
        stage: &str,
    ) -> Vec<(String, String)> {
        let mut d: Vec<(String, String)> = [
            (self.settings.device.shader_api(), "1"),
            ("UNITY_COMPILER_HLSL", "1"),
            ("UNITY_COMPILER_HLSLCC", "1"),
            ("UNITY_ENABLE_REFLECTION_BUFFERS", "1"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        d.extend(
            self.settings
                .platform_defines
                .iter()
                .map(|k| (k.clone(), "1".to_string())),
        );
        if self
            .settings
            .platform_defines
            .iter()
            .any(|k| k == FRAMEBUFFER_FETCH_AVAILABLE)
        {
            d.push((FRAMEBUFFER_FETCH_ENABLED.into(), "1".into()));
        }
        d.extend(variant.defines());
        d.push((
            "UNITY_VERSION".into(),
            self.settings.unity_version.to_string(),
        ));
        d.push((stage.into(), "1".into()));
        if !linear {
            d.push(("UNITY_COLORSPACE_GAMMA".into(), "1".into()));
        }
        if let Some(mode) = &program.light_mode {
            let pass = match mode.to_ascii_lowercase().as_str() {
                "forwardbase" => Some("UNITY_PASS_FORWARDBASE"),
                "forwardadd" => Some("UNITY_PASS_FORWARDADD"),
                "shadowcaster" => Some("UNITY_PASS_SHADOWCASTER"),
                "deferred" => Some("UNITY_PASS_DEFERRED"),
                "meta" => Some("UNITY_PASS_META"),
                "prepassbase" => Some("UNITY_PASS_PREPASSBASE"),
                "prepassfinal" => Some("UNITY_PASS_PREPASSFINAL"),
                _ => None,
            };
            if let Some(pass) = pass {
                d.push((pass.into(), "1".into()));
            }
        }
        for k in keywords {
            d.push((k.clone(), "1".into()));
        }
        if keywords.iter().any(|k| k == GPU_INSTANCING_BATCH) {
            d.push((
                "UNITY_FORCE_MAX_INSTANCE_COUNT".into(),
                GPU_INSTANCING_MAX_COUNT.to_string(),
            ));
            // Match Unity's `UnityInstancing` headers for `#pragma instancing_options`:
            // `nomatrices` keeps `unity_ObjectToWorld` per-draw instead of indexing a matrix
            // array; `assumeuniformscaling` omits `unity_WorldToObjectArray` and enables direct
            // uniform-scale normal transforms.
            if instancing_options.iter().any(|o| o == "nomatrices") {
                d.push(("UNITY_DONT_INSTANCE_OBJECT_MATRICES".into(), "1".into()));
            }
            if instancing_options
                .iter()
                .any(|o| o == "assumeuniformscaling")
            {
                d.push(("UNITY_ASSUME_UNIFORM_SCALING".into(), "1".into()));
            }
        }
        d
    }

    pub(crate) fn preprocess(
        &self,
        program: &Program,
        defines: &[(String, String)],
    ) -> Result<preprocess::Output> {
        self.preprocess_tracked(program, defines, None)
    }

    pub(crate) fn preprocess_tracked(
        &self,
        program: &Program,
        defines: &[(String, String)],
        deps: Option<&mut precache::DepRecorder>,
    ) -> Result<preprocess::Output> {
        self.preprocess_with_options_tracked(program, defines, &[], false, false, false, deps)
    }

    pub(crate) fn preprocess_with_dynamic_branch_tracked(
        &self,
        program: &Program,
        defines: &[(String, String)],
        dynamic_branch_keywords: &[String],
        deps: Option<&mut precache::DepRecorder>,
    ) -> Result<preprocess::Output> {
        self.preprocess_with_options_tracked(
            program,
            defines,
            dynamic_branch_keywords,
            false,
            false,
            false,
            deps,
        )
    }

    pub(crate) fn preprocess_pragmas_only_tracked(
        &self,
        program: &Program,
        defines: &[(String, String)],
        deps: Option<&mut precache::DepRecorder>,
    ) -> Result<preprocess::Output> {
        self.preprocess_with_options_tracked(program, defines, &[], false, false, true, deps)
    }

    pub(super) fn preprocess_stage_tracked(
        &self,
        program: &Program,
        defines: &[(String, String)],
        dynamic_branch_keywords: &[String],
        opengl_tex_macros: bool,
        deps: Option<&mut precache::DepRecorder>,
    ) -> Result<preprocess::Output> {
        self.preprocess_with_options_tracked(
            program,
            defines,
            dynamic_branch_keywords,
            false,
            opengl_tex_macros,
            false,
            deps,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn preprocess_with_options_tracked(
        &self,
        program: &Program,
        defines: &[(String, String)],
        dynamic_branch_keywords: &[String],
        defer_errors: bool,
        opengl_tex_macros: bool,
        pragmas_only: bool,
        deps: Option<&mut precache::DepRecorder>,
    ) -> Result<preprocess::Output> {
        self.preprocess_runs
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let includes = &self.settings.includes;
        let include_cache = self.shared.includes();
        let root = program.file.parent();
        let replay = defines.iter().any(|(k, _)| k == MESH_INSTANCE_REPLAY);
        let mut local = precache::DepRecorder::default();
        let tracked = std::cell::RefCell::new(
            deps.or_else(|| self.live_includes.as_ref().map(|_| &mut local)),
        );
        let resolve = |dir: Option<&Path>, name: &str| {
            let (path, parsed) = {
                let mut guard = tracked.borrow_mut();
                resolve_include_parsed(
                    includes,
                    include_cache,
                    root,
                    dir,
                    name,
                    guard.as_deref_mut(),
                )?
            };
            // The instancing library, built-in or the render pipelines', is read without
            // instancing (its instanced properties are plain per-draw uniforms), then the
            // replay's instance ID macros follow.
            let srp = name.ends_with("/UnityInstancing.hlsl");
            let parsed = if replay && (name == "UnityInstancing.cginc" || srp) {
                let any = if srp { SRP_INSTANCE_MACROS } else { "" };
                include_cache.get_replay_wrapped(&path, &parsed.hash, srp, |text| {
                    let text = text.trim_start_matches('\u{feff}');
                    format!(
                        "#ifndef UNBOUND_REPLAY_INSTANCING_INCLUDED\n#define UNBOUND_REPLAY_INSTANCING_INCLUDED\n#undef INSTANCING_ON\n{text}\n{MESH_INSTANCE_MACROS}{any}\n#endif\n"
                    )
                })?
            } else {
                parsed
            };
            Some((path, parsed))
        };
        let mut pp = preprocess::Preprocessor::new_parsed(&resolve);
        if defer_errors {
            pp.defer_errors();
        }
        if pragmas_only {
            pp.pragmas_only();
        }
        if self.settings.device.subpass_inputs() {
            for definition in FRAMEBUFFER_INPUT_MACROS {
                pp.provide(definition)?;
            }
        }
        for (k, v) in defines {
            pp.define(k, v);
        }
        if self.settings.device.coarse_derivatives() {
            pp.define("ddx", "ddx_coarse");
            pp.define("ddy", "ddy_coarse");
            // `fwidth` is `abs(ddx(x)) + abs(ddy(x))`, which Shader Model 5 compiles from the same
            // coarse derivatives (it has no instruction of its own).
            pp.provide(COARSE_FWIDTH)?;
        }
        let mut source = if opengl_tex_macros {
            let mut s = String::with_capacity(
                SAMPLERS_HEAD.len() + SAMPLERS_TEX_MACROS_OPENGL.len() + SAMPLERS_TAIL.len(),
            );
            s.push_str(SAMPLERS_HEAD);
            s.push_str(SAMPLERS_TEX_MACROS_OPENGL);
            s.push('\n');
            s.push_str(SAMPLERS_TAIL);
            s
        } else {
            String::from(SAMPLERS)
        };
        if self.settings.device.compiler_precision_types() {
            source.push_str(PRECISION_TYPES);
        }
        // As the Editor's: `UnityObjectToClipPos` works in a CG program (or its CGINCLUDE) that
        // includes nothing, `UnityObjectToWorldNormal` (UnityCG) does not (measured, 6000.0).
        if program.cg {
            source.push_str(
                "#include \"HLSLSupport.cginc\"\n#include \"UnityShaderVariables.cginc\"\n\
                 #include \"UnityShaderUtilities.cginc\"\n",
            );
        }
        // `#pragma dynamic_branch` keywords may be evaluated as runtime HLSL booleans
        // (`UNITY_BRANCH if (_KW)`) as well as preprocessor conditionals (`#if _KW`). When a
        // dynamic_branch keyword is enabled in `defines` it expands to `1` (true for both `#if`
        // and `if`); when disabled, `#ifndef` leaves preprocessor checks false while declaring a
        // `static const bool` false value so HLSL `if (_KW)` compiles and folds accurately.
        if !pragmas_only {
            use std::fmt::Write as _;
            for kw in dynamic_branch_keywords {
                if is_valid_hlsl_ident(kw) {
                    let _ = writeln!(
                        source,
                        "#ifndef {kw}\nstatic const bool {kw} = false;\n#endif"
                    );
                }
            }
        }
        // The program's own lines start after a marker, so errors can name them.
        // Strip any leading UTF-8 BOM from the program source so a directive on line 1 (such as
        // `#pragma kernel` or `#include`) is never glued to a leading `\u{FEFF}` after the preamble.
        source.push_str(program.source.trim_start_matches('\u{feff}'));
        let recording = self.live_includes.as_ref().map(|index| index.recording());
        let result = pp.run(&source, Some(&program.file));
        // A failed compile is cached by the renderer too. Remember absent candidates before
        // propagating the error, so creating or restoring a nested include retries that pass.
        if let Some(index) = &self.live_includes
            && let Some(deps) = tracked.into_inner()
        {
            index.record_paths(&program.file, deps.paths());
        }
        drop(recording);
        let mut out =
            result.with_context(|| format!("preprocessing {}", program.file.display()))?;
        // With fetch enabled HLSLSupport renames color semantics: every reader of the text
        // (surface analysis, the compilers) gets them by their usual names.
        if defines.iter().any(|(k, _)| k == FRAMEBUFFER_FETCH_ENABLED) {
            out.text = fetch::semantics(&out.text);
        }
        // UnityInstancing declares empty `UnityInstancing_PerDraw*` struct-array cbuffers when
        // instancing is active (both plain `INSTANCING_ON` and `GPU_INSTANCING_BATCH`) and
        // options or inactive features leave a builtin block empty; glslang emits such empty
        // block arrays without `ArrayStride`, failing SPIR-V legalization with `0 compilation
        // errors`. `strip_empty_instancing_cbuffers` fast-paths when `"UnityInstancing_"` is
        // absent.
        out.text = strip_empty_instancing_cbuffers(out.text);
        Ok(out)
    }
}

pub(super) fn dynamic_branch_preamble_lines(keywords: &[String]) -> u32 {
    keywords.iter().filter(|kw| is_valid_hlsl_ident(kw)).count() as u32 * 3
}

fn is_valid_hlsl_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Joins `name` onto a local directory (`dir` or `root`), lexically normalizing `..` and keeping
/// the resolved path inside whichever known root (`includes.project`, a package root, or
/// `includes.cg_includes`) encloses `base`.
pub(crate) fn join_relative_checked(
    base: &Path,
    name: &str,
    includes: &Includes,
) -> Option<PathBuf> {
    use preprocess::{is_absolute_include_path, lexical_normalize, path_within_root};
    if base.as_os_str().is_empty() || name.is_empty() || is_absolute_include_path(name) {
        return None;
    }
    let norm_base = lexical_normalize(base);
    let candidate = lexical_normalize(&norm_base.join(name));

    // Keep relative `..` traversal within the project root when `base` lies inside the project
    // (allowing e.g. `Assets/Sub/A.shader` or an embedded `Packages/...` file to reach
    // `Modules/...`), otherwise within whichever external package root or CGIncludes encloses it.
    let mut enclosing: Option<PathBuf> = None;
    if !includes.project.as_os_str().is_empty() {
        let norm_project = lexical_normalize(&includes.project);
        if norm_base == norm_project || path_within_root(&norm_base, &norm_project) {
            enclosing = Some(norm_project);
        }
    }
    if enclosing.is_none() {
        for (_, pkg_root) in &includes.packages {
            if pkg_root.as_os_str().is_empty() {
                continue;
            }
            let norm_root = lexical_normalize(pkg_root);
            if norm_base == norm_root || path_within_root(&norm_base, &norm_root) {
                enclosing = Some(norm_root);
                break;
            }
        }
    }
    if enclosing.is_none()
        && let Some(cg) = &includes.cg_includes
        && !cg.as_os_str().is_empty()
    {
        let norm_cg = lexical_normalize(cg);
        if norm_base == norm_cg || path_within_root(&norm_base, &norm_cg) {
            enclosing = Some(norm_cg);
        }
    }
    if let Some(enclosing_root) = enclosing
        && !path_within_root(&candidate, &enclosing_root)
    {
        return None;
    }
    Some(candidate)
}

/// Unity's include lookup (matches Unity 6000.0.71f1): relative to the including file's directory,
/// the `.shader` file's directory, `Packages/<name>/...` package roots, the project root
/// (`Assets/...`, `Modules/...`, and other root-relative paths), then the release's CGIncludes.
fn resolve_include_parsed(
    includes: &Includes,
    cache: &precache::IncludeCache,
    root: Option<&Path>,
    dir: Option<&Path>,
    name: &str,
    mut deps: Option<&mut precache::DepRecorder>,
) -> Option<(PathBuf, Arc<preprocess::ParsedInclude>)> {
    use preprocess::{is_absolute_include_path, lexical_normalize, normalize_contained_relative};
    let normalized;
    let name = if name.contains('\\') {
        normalized = name.replace('\\', "/");
        normalized.as_str()
    } else {
        name
    };
    if name.is_empty() || is_absolute_include_path(name) {
        return None;
    }
    let mut candidates: Vec<PathBuf> = Vec::with_capacity(5);
    let mut push_unique = |p: PathBuf| {
        if !candidates.contains(&p) {
            candidates.push(p);
        }
    };
    if let Some(dir) = dir
        && let Some(p) = join_relative_checked(dir, name, includes)
    {
        push_unique(p);
    }
    if let Some(root) = root
        && let Some(p) = join_relative_checked(root, name, includes)
    {
        push_unique(p);
    }
    if let Some(rel) = normalize_contained_relative(name) {
        if let Ok(rest) = rel.strip_prefix("Packages") {
            let mut comps = rest.components();
            if let Some(std::path::Component::Normal(pkg_os)) = comps.next()
                && let Some(package) = pkg_os.to_str()
                && let Some((_, pkg_root)) = includes.packages.iter().find(|(n, _)| n == package)
            {
                let sub: PathBuf = comps.collect();
                if !sub.as_os_str().is_empty() {
                    push_unique(lexical_normalize(pkg_root).join(sub));
                }
            }
        }
        if !includes.project.as_os_str().is_empty() {
            push_unique(lexical_normalize(&includes.project).join(&rel));
        }
        if let Some(cg) = &includes.cg_includes {
            push_unique(lexical_normalize(cg).join(&rel));
        }
    }
    for p in candidates {
        match cache.get(&p) {
            Some(parsed) => {
                if let Some(recorder) = deps.as_deref_mut() {
                    recorder.record_resolved_hash(p.clone(), parsed.hash.clone());
                }
                return Some((p, parsed));
            }
            None => {
                if let Some(recorder) = deps.as_deref_mut() {
                    recorder.record_absent(p);
                }
            }
        }
    }
    None
}
