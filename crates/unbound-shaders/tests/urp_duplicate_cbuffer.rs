#![cfg(feature = "compile")]

use std::path::PathBuf;
use unbound_graphics::GraphicsDevice;
use unbound_shaders::{Includes, Program, Settings, ShaderCompiler};

fn wgsl_to_gles300(
    wgsl: &str,
    stage: naga::ShaderStage,
    entry_point: &str,
) -> Result<String, String> {
    let module = naga::front::wgsl::parse_str(wgsl)
        .map_err(|e| format!("wgsl parse: {}", e.emit_to_string(wgsl)))?;
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .map_err(|e| format!("naga validate: {e}"))?;

    let options = naga::back::glsl::Options {
        version: naga::back::glsl::Version::Embedded {
            version: 300,
            is_webgl: false,
        },
        writer_flags: naga::back::glsl::WriterFlags::ADJUST_COORDINATE_SPACE
            | naga::back::glsl::WriterFlags::FORCE_POINT_SIZE,
        ..Default::default()
    };
    let pipeline_options = naga::back::glsl::PipelineOptions {
        shader_stage: stage,
        entry_point: entry_point.to_string(),
        multiview: None,
    };
    let policies = naga::proc::BoundsCheckPolicies {
        index: naga::proc::BoundsCheckPolicy::Unchecked,
        buffer: naga::proc::BoundsCheckPolicy::Unchecked,
        image_load: naga::proc::BoundsCheckPolicy::Unchecked,
        binding_array: naga::proc::BoundsCheckPolicy::Unchecked,
    };
    let mut output = String::new();
    let mut writer = naga::back::glsl::Writer::new(
        &mut output,
        &module,
        &info,
        &options,
        &pipeline_options,
        policies,
    )
    .map_err(|e| format!("glsl writer new: {e}"))?;
    writer
        .write()
        .map_err(|e| format!("glsl writer write: {e}"))?;
    Ok(output)
}

fn assert_gles300_stages(compiled: &unbound_shaders::Compiled, label: &str) {
    let vs = wgsl_to_gles300(
        &compiled.vertex,
        naga::ShaderStage::Vertex,
        &compiled.vertex_entry,
    )
    .unwrap_or_else(|e| panic!("{label}: vertex GLES 3.00 emission failed: {e}"));
    assert!(
        vs.contains("#version 300 es"),
        "{label}: expected #version 300 es in vertex GLSL"
    );
    let fs = wgsl_to_gles300(
        &compiled.fragment,
        naga::ShaderStage::Fragment,
        &compiled.fragment_entry,
    )
    .unwrap_or_else(|e| panic!("{label}: fragment GLES 3.00 emission failed: {e}"));
    assert!(
        fs.contains("#version 300 es"),
        "{label}: expected #version 300 es in fragment GLSL"
    );
}

fn android_defines() -> Vec<String> {
    vec![
        "SHADER_API_MOBILE".into(),
        "UNITY_NO_DXT5nm".into(),
        "UNITY_LIGHTMAP_DLDR_ENCODING".into(),
    ]
}

fn urp_packages() -> Option<Vec<(String, PathBuf)>> {
    let base = PathBuf::from(std::env::var("HOME").ok()?).join(
        ".cache/unbound/editors/v3/6000.0.71f1/Editor/Data/Resources/PackageManager/BuiltInPackages",
    );
    if !base.is_dir() {
        return None;
    }
    let mut pkgs = Vec::new();
    for name in [
        "com.unity.render-pipelines.core",
        "com.unity.render-pipelines.universal",
        "com.unity.render-pipelines.universal-config",
        "com.unity.shadergraph",
    ] {
        let p = base.join(name);
        if p.is_dir() {
            pkgs.push((name.to_string(), p));
        }
    }
    Some(pkgs)
}

/// Self-contained regression test mirroring a URP multi-splat shader with:
/// - two `cbuffer UnityPerMaterial` blocks (as when including `BakedLitInput.hlsl` and opening a
///   second `CBUFFER_START(UnityPerMaterial)` block),
/// - 10 `Texture2D` + `SamplerState` pairs,
/// - an empty `cbuffer UnityInstancing_PerDraw1 { struct {} unity_Builtins1Array[2]; }` block
///   under plain `INSTANCING_ON` (without `UNBOUND_GPU_INSTANCING_BATCH`).
///
/// Fails before fixing unconditional `strip_empty_instancing_cbuffers` with
/// `0 compilation errors: ... Structure id ... decorated as Block must be explicitly laid out with
/// ArrayStride decorations. %UnityInstancing_PerDraw1`.
#[test]
fn duplicate_unity_per_material_ten_textures_and_plain_instancing_compile_and_emit_gles300() {
    const SELF_CONTAINED_SPLAT: &str = r#"
#pragma target 2.0
#pragma vertex vert
#pragma fragment frag
#pragma multi_compile_instancing

#ifdef INSTANCING_ON
cbuffer UnityInstancing_PerDraw0 {
    struct {
        float4x4 unity_ObjectToWorldArray;
    } unity_Builtins0Array[2];
};
cbuffer UnityInstancing_PerDraw1 {
    struct {
    } unity_Builtins1Array[2];
};
cbuffer UnityInstancing_PerDraw2 {
    struct {
    } unity_Builtins2Array[2];
};
#endif

cbuffer UnityPerMaterial {
    float4 _BaseMap_ST;
    float4 _BaseMap_TexelSize;
    half4 _BaseColor;
    half _Cutoff;
    half _Glossiness;
    half _Metallic;
    half _Surface;;
};

Texture2D _Channels;
SamplerState sampler_Channels;
Texture2D _SecondChannels;
SamplerState sampler_SecondChannels;
Texture2D _AdditionalMap_R;
SamplerState sampler_AdditionalMap_R;
Texture2D _AdditionalMap_G;
SamplerState sampler_AdditionalMap_G;
Texture2D _AdditionalMap_B;
SamplerState sampler_AdditionalMap_B;
Texture2D _AdditionalMap_A;
SamplerState sampler_AdditionalMap_A;
Texture2D _SecondAdditionalMap_R;
SamplerState sampler_SecondAdditionalMap_R;
Texture2D _SecondAdditionalMap_G;
SamplerState sampler_SecondAdditionalMap_G;
Texture2D _SecondAdditionalMap_B;
SamplerState sampler_SecondAdditionalMap_B;
Texture2D _SecondAdditionalMap_A;
SamplerState sampler_SecondAdditionalMap_A;

cbuffer UnityPerMaterial {
    float4 _Channels_ST;
    float4 _SecondChannels_ST;
    float4 _ShadowColor;
    half _RedMap_uvScale;
    half _GreenMap_uvScale;
    half _BlueMap_uvScale;
    half _AlphaMap_uvScale;
    half _SecondRedMap_uvScale;
    half _SecondGreenMap_uvScale;
    half _SecondBlueMap_uvScale;
    half _SecondAlphaMap_uvScale;
};

struct Attributes {
    float4 positionOS : POSITION;
    float2 uv : TEXCOORD0;
};

struct Varyings {
    float4 positionCS : SV_POSITION;
    float2 uv : TEXCOORD0;
    float2 uvSecond : TEXCOORD1;
};

Varyings vert(Attributes input) {
    Varyings output;
    output.positionCS = input.positionOS;
    output.uv = input.uv * _Channels_ST.xy + _Channels_ST.zw;
    output.uvSecond = input.uv * _SecondChannels_ST.xy + _SecondChannels_ST.zw;
    return output;
}

half4 frag(Varyings input) : SV_Target {
    half4 m1 = _Channels.Sample(sampler_Channels, input.uv);
    half4 m2 = _SecondChannels.Sample(sampler_SecondChannels, input.uvSecond);
    half4 r1 = _AdditionalMap_R.Sample(sampler_AdditionalMap_R, input.uv * _RedMap_uvScale);
    half4 g1 = _AdditionalMap_G.Sample(sampler_AdditionalMap_G, input.uv * _GreenMap_uvScale);
    half4 b1 = _AdditionalMap_B.Sample(sampler_AdditionalMap_B, input.uv * _BlueMap_uvScale);
    half4 a1 = _AdditionalMap_A.Sample(sampler_AdditionalMap_A, input.uv * _AlphaMap_uvScale);
    half4 r2 = _SecondAdditionalMap_R.Sample(sampler_SecondAdditionalMap_R, input.uvSecond * _SecondRedMap_uvScale);
    half4 g2 = _SecondAdditionalMap_G.Sample(sampler_SecondAdditionalMap_G, input.uvSecond * _SecondGreenMap_uvScale);
    half4 b2 = _SecondAdditionalMap_B.Sample(sampler_SecondAdditionalMap_B, input.uvSecond * _SecondBlueMap_uvScale);
    half4 a2 = _SecondAdditionalMap_A.Sample(sampler_SecondAdditionalMap_A, input.uvSecond * _SecondAlphaMap_uvScale);
    half3 albedo = r1.rgb * m1.r + g1.rgb * m1.g + b1.rgb * m1.b + a1.rgb * m1.a
                 + r2.rgb * m2.r + g2.rgb * m2.g + b2.rgb * m2.b + a2.rgb * m2.a;
    albedo = albedo * _BaseColor.rgb + _ShadowColor.rgb * _Cutoff;
    return half4(albedo, 1.0);
}
"#;

    let program = Program {
        file: PathBuf::from("SelfContainedSplat.shader"),
        source: SELF_CONTAINED_SPLAT.into(),
        cg: false,
        light_mode: Some("UniversalForwardOnly".into()),
    };

    let targets = [
        ("desktop-vulkan", GraphicsDevice::Vulkan, false, vec![]),
        ("desktop-glcore", GraphicsDevice::OpenGLCore, true, vec![]),
        (
            "android-gles3",
            GraphicsDevice::OpenGLCore,
            false,
            android_defines(),
        ),
        (
            "android-vulkan",
            GraphicsDevice::Vulkan,
            false,
            android_defines(),
        ),
    ];

    for (label, device, opengl_shading_language, platform_defines) in targets {
        let mut compiler = ShaderCompiler::new(Settings {
            includes: Includes::default(),
            unity_version: 6000071,
            cache_dir: None,
            platform_defines,
            device,
            opengl_shading_language,
        })
        .unwrap();

        for kws in [vec![], vec!["INSTANCING_ON".to_string()]] {
            let compiled = compiler
                .compile(&program, &kws, false)
                .unwrap_or_else(|e| panic!("[{label}] kws={kws:?} failed: {e:#}"));

            assert_eq!(
                compiled.textures.len(),
                10,
                "[{label}] expected all 10 textures reflected"
            );
            let mat_blocks: Vec<_> = compiled
                .blocks
                .iter()
                .filter(|b| b.name == "UnityPerMaterial")
                .collect();
            assert_eq!(
                mat_blocks.len(),
                1,
                "[{label}] duplicate UnityPerMaterial blocks must merge into one SRP-Batcher block"
            );

            for expected in [
                "_BaseMap_ST",
                "_BaseColor",
                "_Cutoff",
                "_Channels_ST",
                "_SecondChannels_ST",
                "_ShadowColor",
                "_RedMap_uvScale",
                "_GreenMap_uvScale",
                "_BlueMap_uvScale",
                "_AlphaMap_uvScale",
                "_SecondRedMap_uvScale",
                "_SecondGreenMap_uvScale",
                "_SecondBlueMap_uvScale",
                "_SecondAlphaMap_uvScale",
            ] {
                assert!(
                    compiled.uniforms.iter().any(|u| u.name == expected),
                    "[{label}] missing reflected uniform `{expected}` in {:?}",
                    compiled
                        .uniforms
                        .iter()
                        .map(|u| &u.name)
                        .collect::<Vec<_>>()
                );
            }

            if label == "android-gles3" {
                assert_gles300_stages(&compiled, &format!("{label} {kws:?}"));
            }
        }
    }
}

/// Regression test for opaque `Texture2D`/`SamplerState` declarations placed inside
/// `cbuffer UnityPerMaterial` (accepted by FXC/DXC, previously failed SPIR-V legalization with
/// `0 compilation errors` / `VUID-StandaloneSpirv-UniformConstant-04655`).
#[test]
fn opaque_textures_inside_duplicate_unity_per_material_compile_and_emit_gles300() {
    const SRC: &str = r#"
#pragma vertex vert
#pragma fragment frag

cbuffer UnityPerMaterial {
    float4 _BaseColor;
};
cbuffer UnityPerMaterial {
    Texture2D _Channels;
    SamplerState sampler_Channels;
    float4 _Channels_ST;
    half _RedMap_uvScale;
};

struct V2F {
    float4 pos : SV_POSITION;
    float2 uv : TEXCOORD0;
};

V2F vert(float4 p : POSITION, float2 uv : TEXCOORD0) {
    V2F o;
    o.pos = p;
    o.uv = uv * _Channels_ST.xy + _Channels_ST.zw;
    return o;
}

half4 frag(V2F i) : SV_Target {
    return _Channels.Sample(sampler_Channels, i.uv * _RedMap_uvScale) * half4(_BaseColor);
}
"#;
    let program = Program {
        file: PathBuf::from("OpaqueInCbuffer.shader"),
        source: SRC.into(),
        cg: false,
        light_mode: Some("UniversalForwardOnly".into()),
    };

    for (label, device, defines) in [
        ("desktop-vulkan", GraphicsDevice::Vulkan, vec![]),
        (
            "android-gles3",
            GraphicsDevice::OpenGLCore,
            android_defines(),
        ),
    ] {
        let mut compiler = ShaderCompiler::new(Settings {
            includes: Includes::default(),
            unity_version: 6000071,
            cache_dir: None,
            platform_defines: defines,
            device,
            opengl_shading_language: false,
        })
        .unwrap();
        let compiled = compiler
            .compile(&program, &[], false)
            .unwrap_or_else(|e| panic!("[{label}] failed: {e:#}"));
        assert_eq!(compiled.textures.len(), 1);
        assert_eq!(compiled.textures[0], "_Channels");
        for expected in ["_BaseColor", "_Channels_ST", "_RedMap_uvScale"] {
            assert!(
                compiled.uniforms.iter().any(|u| u.name == expected),
                "[{label}] missing uniform `{expected}`"
            );
        }
        if label == "android-gles3" {
            assert_gles300_stages(&compiled, label);
        }
    }
}

/// Regression test for a fragment entry point whose semantics live inside its return struct
/// (`struct FragOut { half4 color : SV_Target; }; FragOut frag(Varyings i)`) alongside a helper
/// overload named `frag`. Previously failed with silent `0 compilation errors` (`2 top-level
/// definitions share entry point name 'frag'`).
#[test]
fn struct_return_fragment_entry_overload_compiles_and_emits_gles300() {
    const SRC: &str = r#"
#pragma vertex vert
#pragma fragment frag

cbuffer UnityPerMaterial {
    float4 _Tint;
};

struct Varyings {
    float4 pos : SV_POSITION;
    float2 uv : TEXCOORD0;
};

struct FragOut {
    half4 color : SV_Target;
};

Varyings vert(float4 p : POSITION, float2 uv : TEXCOORD0) {
    Varyings o;
    o.pos = p;
    o.uv = uv;
    return o;
}

half4 frag(Varyings i, half scale) {
    return half4(i.uv * scale, 0.0, 1.0) * half4(_Tint);
}

FragOut frag(Varyings i) {
    FragOut o;
    o.color = frag(i, 1.5h);
    return o;
}
"#;
    let program = Program {
        file: PathBuf::from("StructReturnFragOverload.shader"),
        source: SRC.into(),
        cg: false,
        light_mode: Some("UniversalForwardOnly".into()),
    };

    for (label, device, defines) in [
        ("desktop-vulkan", GraphicsDevice::Vulkan, vec![]),
        (
            "android-gles3",
            GraphicsDevice::OpenGLCore,
            android_defines(),
        ),
    ] {
        let mut compiler = ShaderCompiler::new(Settings {
            includes: Includes::default(),
            unity_version: 6000071,
            cache_dir: None,
            platform_defines: defines,
            device,
            opengl_shading_language: false,
        })
        .unwrap();
        let compiled = compiler
            .compile(&program, &[], false)
            .unwrap_or_else(|e| panic!("[{label}] failed: {e:#}"));
        assert!(compiled.uniforms.iter().any(|u| u.name == "_Tint"));
        if label == "android-gles3" {
            assert_gles300_stages(&compiled, label);
        }
    }
}

const URP_MULTI_SPLAT_HLSL: &str = r#"
#pragma target 2.0
#pragma vertex vert
#pragma fragment frag

#pragma multi_compile _ _MAIN_LIGHT_SHADOWS _MAIN_LIGHT_SHADOWS_CASCADE _MAIN_LIGHT_SHADOWS_SCREEN
#pragma multi_compile_fragment _ _SHADOWS_SOFT
#pragma multi_compile_fragment _ _SCREEN_SPACE_OCCLUSION
#pragma multi_compile _ LIGHTMAP_ON
#pragma multi_compile _ DIRLIGHTMAP_COMBINED
#pragma multi_compile_fog
#pragma multi_compile_instancing

#include "Packages/com.unity.render-pipelines.universal/ShaderLibrary/Lighting.hlsl"
#include "Packages/com.unity.render-pipelines.universal/Shaders/BakedLitInput.hlsl"

TEXTURE2D(_Channels);
SAMPLER(sampler_Channels);
TEXTURE2D(_SecondChannels);
SAMPLER(sampler_SecondChannels);

TEXTURE2D(_AdditionalMap_R);
SAMPLER(sampler_AdditionalMap_R);
TEXTURE2D(_AdditionalMap_G);
SAMPLER(sampler_AdditionalMap_G);
TEXTURE2D(_AdditionalMap_B);
SAMPLER(sampler_AdditionalMap_B);
TEXTURE2D(_AdditionalMap_A);
SAMPLER(sampler_AdditionalMap_A);

TEXTURE2D(_SecondAdditionalMap_R);
SAMPLER(sampler_SecondAdditionalMap_R);
TEXTURE2D(_SecondAdditionalMap_G);
SAMPLER(sampler_SecondAdditionalMap_G);
TEXTURE2D(_SecondAdditionalMap_B);
SAMPLER(sampler_SecondAdditionalMap_B);
TEXTURE2D(_SecondAdditionalMap_A);
SAMPLER(sampler_SecondAdditionalMap_A);

CBUFFER_START(UnityPerMaterial)
    float4 _Channels_ST;
    float4 _SecondChannels_ST;
    float4 _ShadowColor;
    half _RedMap_uvScale;
    half _GreenMap_uvScale;
    half _BlueMap_uvScale;
    half _AlphaMap_uvScale;
    half _SecondRedMap_uvScale;
    half _SecondGreenMap_uvScale;
    half _SecondBlueMap_uvScale;
    half _SecondAlphaMap_uvScale;
CBUFFER_END

struct Attributes
{
    float4 positionOS : POSITION;
    float3 normalOS : NORMAL;
    float2 uv : TEXCOORD0;
    float2 staticLightmapUV : TEXCOORD1;
    UNITY_VERTEX_INPUT_INSTANCE_ID
};

struct Varyings
{
    float4 positionCS : SV_POSITION;
    float2 uv : TEXCOORD0;
    float2 uvSecond : TEXCOORD1;
    float3 normalWS : TEXCOORD2;
    float3 positionWS : TEXCOORD3;
    float fogFactor : TEXCOORD4;
    DECLARE_LIGHTMAP_OR_SH(staticLightmapUV, vertexSH, 5);
    float4 shadowCoord : TEXCOORD6;
    UNITY_VERTEX_INPUT_INSTANCE_ID
    UNITY_VERTEX_OUTPUT_STEREO
};

Varyings vert(Attributes input)
{
    Varyings output = (Varyings)0;
    UNITY_SETUP_INSTANCE_ID(input);
    UNITY_TRANSFER_INSTANCE_ID(input, output);
    UNITY_INITIALIZE_VERTEX_OUTPUT_STEREO(output);

    VertexPositionInputs posInputs = GetVertexPositionInputs(input.positionOS.xyz);
    VertexNormalInputs normInputs = GetVertexNormalInputs(input.normalOS);

    output.positionCS = posInputs.positionCS;
    output.positionWS = posInputs.positionWS;
    output.normalWS = normInputs.normalWS;
    output.uv = TRANSFORM_TEX(input.uv, _Channels);
    output.uvSecond = TRANSFORM_TEX(input.uv, _SecondChannels);
    output.fogFactor = ComputeFogFactor(posInputs.positionCS.z);
    output.shadowCoord = GetShadowCoord(posInputs);

    OUTPUT_LIGHTMAP_UV(input.staticLightmapUV, unity_LightmapST, output.staticLightmapUV);
    OUTPUT_SH(output.normalWS, output.vertexSH);
    return output;
}

half4 frag(Varyings input) : SV_Target
{
    UNITY_SETUP_INSTANCE_ID(input);
    UNITY_SETUP_STEREO_EYE_INDEX_POST_VERTEX(input);

    half4 mask1 = SAMPLE_TEXTURE2D(_Channels, sampler_Channels, input.uv);
    half4 mask2 = SAMPLE_TEXTURE2D(_SecondChannels, sampler_SecondChannels, input.uvSecond);

    half4 colR1 = SAMPLE_TEXTURE2D(_AdditionalMap_R, sampler_AdditionalMap_R, input.uv * _RedMap_uvScale);
    half4 colG1 = SAMPLE_TEXTURE2D(_AdditionalMap_G, sampler_AdditionalMap_G, input.uv * _GreenMap_uvScale);
    half4 colB1 = SAMPLE_TEXTURE2D(_AdditionalMap_B, sampler_AdditionalMap_B, input.uv * _BlueMap_uvScale);
    half4 colA1 = SAMPLE_TEXTURE2D(_AdditionalMap_A, sampler_AdditionalMap_A, input.uv * _AlphaMap_uvScale);

    half4 colR2 = SAMPLE_TEXTURE2D(_SecondAdditionalMap_R, sampler_SecondAdditionalMap_R, input.uvSecond * _SecondRedMap_uvScale);
    half4 colG2 = SAMPLE_TEXTURE2D(_SecondAdditionalMap_G, sampler_SecondAdditionalMap_G, input.uvSecond * _SecondGreenMap_uvScale);
    half4 colB2 = SAMPLE_TEXTURE2D(_SecondAdditionalMap_B, sampler_SecondAdditionalMap_B, input.uvSecond * _SecondBlueMap_uvScale);
    half4 colA2 = SAMPLE_TEXTURE2D(_SecondAdditionalMap_A, sampler_SecondAdditionalMap_A, input.uvSecond * _SecondAlphaMap_uvScale);

    half3 albedo = colR1.rgb * mask1.r + colG1.rgb * mask1.g + colB1.rgb * mask1.b + colA1.rgb * mask1.a
                 + colR2.rgb * mask2.r + colG2.rgb * mask2.g + colB2.rgb * mask2.b + colA2.rgb * mask2.a;
    albedo *= _BaseColor.rgb;

    half3 normalWS = NormalizeNormalPerPixel(input.normalWS);
    Light mainLight = GetMainLight(input.shadowCoord);
    half3 bakedGI = SAMPLE_GI(input.staticLightmapUV, input.vertexSH, normalWS);
#if defined(_SCREEN_SPACE_OCCLUSION)
    float2 normalizedScreenSpaceUV = GetNormalizedScreenSpaceUV(input.positionCS);
    half ao = SampleAmbientOcclusion(normalizedScreenSpaceUV);
    bakedGI *= ao;
#endif
    half3 shadowTint = lerp(_ShadowColor.rgb, half3(1.0, 1.0, 1.0), mainLight.shadowAttenuation);
    half3 color = albedo * (bakedGI + mainLight.color * shadowTint);
    color = MixFog(color, input.fogFactor);
    return half4(color, 1.0);
}
"#;

/// Full URP `Lighting.hlsl` + `BakedLitInput.hlsl` multi-splat shader test covering duplicate
/// `CBUFFER_START(UnityPerMaterial)`, 10 `TEXTURE2D`/`SAMPLER` pairs, all multi-compile variants
/// including `INSTANCING_ON`, Desktop + Android targets, uniform reflection from BOTH
/// `UnityPerMaterial` blocks, and Android GLSL ES 3.00 emission.
#[test]
fn urp_baked_lit_input_duplicate_cbuffer_multi_splat_all_variants_and_gles300() {
    let Some(packages) = urp_packages() else {
        return;
    };

    let configs: Vec<(&str, GraphicsDevice, bool, Vec<String>)> = vec![
        ("desktop-vulkan", GraphicsDevice::Vulkan, false, vec![]),
        (
            "desktop-glcore-glsl",
            GraphicsDevice::OpenGLCore,
            true,
            vec![],
        ),
        (
            "android-gles3",
            GraphicsDevice::OpenGLCore,
            false,
            android_defines(),
        ),
        (
            "android-vulkan",
            GraphicsDevice::Vulkan,
            false,
            android_defines(),
        ),
    ];

    let variant_sets: &[&[&str]] = &[
        &[],
        &["_MAIN_LIGHT_SHADOWS"],
        &["_MAIN_LIGHT_SHADOWS_CASCADE", "_SHADOWS_SOFT"],
        &["_MAIN_LIGHT_SHADOWS_SCREEN", "_SCREEN_SPACE_OCCLUSION"],
        &["LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED", "FOG_LINEAR"],
        &["INSTANCING_ON"],
        &["INSTANCING_ON", "_MAIN_LIGHT_SHADOWS_CASCADE", "FOG_LINEAR"],
    ];

    let program = Program {
        file: PathBuf::from("MultiSplat.shader"),
        source: URP_MULTI_SPLAT_HLSL.into(),
        cg: false,
        light_mode: Some("UniversalForwardOnly".into()),
    };

    for (label, device, glsl, platform_defines) in configs {
        let mut compiler = ShaderCompiler::new(Settings {
            includes: Includes {
                project: PathBuf::new(),
                packages: packages.clone(),
                cg_includes: None,
            },
            unity_version: 6000071,
            cache_dir: None,
            platform_defines,
            device,
            opengl_shading_language: glsl,
        })
        .unwrap();

        for kws in variant_sets {
            let kws_vec: Vec<String> = kws.iter().map(|s| s.to_string()).collect();
            let compiled = compiler
                .compile(&program, &kws_vec, false)
                .unwrap_or_else(|e| panic!("[{label}] kws={kws:?} failed: {e:#}"));

            let mat_blocks: Vec<_> = compiled
                .blocks
                .iter()
                .filter(|b| b.name == "UnityPerMaterial")
                .collect();
            assert_eq!(
                mat_blocks.len(),
                1,
                "[{label}] kws={kws:?}: expected one merged UnityPerMaterial block"
            );

            for expected in [
                "_BaseMap_ST",
                "_BaseColor",
                "_Cutoff",
                "_Channels_ST",
                "_SecondChannels_ST",
                "_ShadowColor",
                "_RedMap_uvScale",
                "_GreenMap_uvScale",
                "_BlueMap_uvScale",
                "_AlphaMap_uvScale",
                "_SecondRedMap_uvScale",
                "_SecondGreenMap_uvScale",
                "_SecondBlueMap_uvScale",
                "_SecondAlphaMap_uvScale",
            ] {
                assert!(
                    compiled.uniforms.iter().any(|u| u.name == expected),
                    "[{label}] kws={kws:?}: missing uniform `{expected}`"
                );
            }

            if kws.is_empty() {
                assert_eq!(
                    compiled.textures.len(),
                    10,
                    "[{label}] base variant must reflect all 10 splat textures"
                );
            }

            if label == "android-gles3" {
                assert_gles300_stages(&compiled, &format!("{label} {kws:?}"));
            }
        }
    }
}
