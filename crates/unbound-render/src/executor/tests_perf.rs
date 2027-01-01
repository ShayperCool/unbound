//! Renderer hot-path benchmarks and permanent performance/parity regression tests.

use super::tests::test_renderer;
use super::*;

const URP_LIKE_LIT_SHADER: &str = r#"
Shader "Perf/UrpLikeLit" {
    Properties {
        _MainTex ("Albedo", 2D) = "white" {}
        _BumpMap ("Normal", 2D) = "bump" {}
        _BaseColor ("Color", Color) = (1, 1, 1, 1)
        _Metallic ("Metallic", Float) = 0.25
        _Smoothness ("Smoothness", Float) = 0.5
    }
    SubShader {
        Tags { "RenderType"="Opaque" "RenderPipeline"="UniversalPipeline" }
        Pass {
            Name "UniversalForward"
            Tags { "LightMode"="UniversalForward" }
            Cull Back
            ZWrite On
            ZTest LEqual
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile _ _MAIN_LIGHT_SHADOWS
            #pragma multi_compile_instancing
            Texture2D _MainTex;
            SamplerState sampler_MainTex;
            Texture2D _BumpMap;
            SamplerState sampler_BumpMap;
            Texture2D _MainLightShadowmapTexture;
            SamplerState sampler_MainLightShadowmapTexture;
            cbuffer UnityPerMaterial {
                float4 _MainTex_ST;
                float4 _MainTex_TexelSize;
                float4 _BaseColor;
                float _Metallic;
                float _Smoothness;
            }
            cbuffer UnityPerDraw {
                float4x4 unity_ObjectToWorld;
                float4x4 unity_WorldToObject;
                float4 unity_LODFade;
                float4 unity_WorldTransformParams;
                float4 unity_RenderingLayer;
            }
            float4 _MainLightPosition;
            float4 _MainLightColor;
            float4 _AdditionalLightsColor[16];
            float4 _WorldSpaceCameraPos;
            float4 _Time;
            float4 _ProjectionParams;
            float4 _ScreenParams;
            float4 _ZBufferParams;
            float4x4 unity_MatrixVP;
            struct appdata {
                float4 vertex : POSITION;
                float3 normal : NORMAL;
                float4 tangent : TANGENT;
                float2 uv : TEXCOORD0;
                float4 color : COLOR;
            };
            struct v2f {
                float4 pos : SV_POSITION;
                float2 uv : TEXCOORD0;
                float3 worldNormal : TEXCOORD1;
                float3 worldPos : TEXCOORD2;
                float4 color : COLOR;
            };
            v2f vert(appdata v) {
                v2f o;
                float4 wp = mul(unity_ObjectToWorld, v.vertex);
                o.pos = mul(unity_MatrixVP, wp);
                o.uv = v.uv * _MainTex_ST.xy + _MainTex_ST.zw;
                o.worldNormal = normalize(mul(v.normal, (float3x3)unity_WorldToObject));
                o.worldPos = wp.xyz;
                o.color = v.color + unity_LODFade * 0.0001 + unity_WorldTransformParams * 0.0001 + unity_RenderingLayer * 0.00001;
                return o;
            }
            float4 frag(v2f i) : SV_Target {
                float4 albedo = _MainTex.Sample(sampler_MainTex, i.uv) * _BaseColor * i.color;
                float3 bump = _BumpMap.Sample(sampler_BumpMap, i.uv).xyz;
                float ndotl = saturate(dot(normalize(i.worldNormal + bump * 0.05), normalize(_MainLightPosition.xyz)));
                float sh = 1.0;
                #ifdef _MAIN_LIGHT_SHADOWS
                sh = _MainLightShadowmapTexture.Sample(sampler_MainLightShadowmapTexture, i.uv).r * 0.5 + 0.5;
                #endif
                float3 lit = albedo.rgb * (_MainLightColor.rgb * ndotl * sh + _AdditionalLightsColor[0].rgb * 0.1 + 0.15);
                return float4(lit + _MainTex_TexelSize.x * 0.001 + _Smoothness * 0.01 + _Metallic * 0.01 + (_Time.y >= 0.0 ? 0.001 : 0.0), albedo.a);
            }
            ENDHLSL
        }
        Pass {
            Name "ShadowCaster"
            Tags { "LightMode"="ShadowCaster" }
            Cull Back
            ZWrite On
            ZTest LEqual
            ColorMask 0
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4x4 unity_ObjectToWorld;
            float4x4 unity_MatrixVP;
            struct appdata {
                float4 vertex : POSITION;
            };
            float4 vert(appdata v) : SV_POSITION {
                return mul(unity_MatrixVP, mul(unity_ObjectToWorld, v.vertex));
            }
            float4 frag() : SV_Target { return float4(0, 0, 0, 1); }
            ENDHLSL
        }
    }
}
"#;

const TRANSPARENT_SHADER: &str = r#"
Shader "Perf/Transparent" {
    Properties {
        _MainTex ("Albedo", 2D) = "white" {}
        _BaseColor ("Color", Color) = (1, 1, 1, 0.5)
    }
    SubShader {
        Tags { "Queue"="Transparent" "RenderType"="Transparent" }
        Pass {
            Name "UniversalForward"
            Tags { "LightMode"="UniversalForward" }
            Cull Off
            ZWrite Off
            ZTest LEqual
            Blend SrcAlpha OneMinusSrcAlpha
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            Texture2D _MainTex;
            SamplerState sampler_MainTex;
            float4 _MainTex_ST;
            float4 _BaseColor;
            float4x4 unity_ObjectToWorld;
            float4x4 unity_MatrixVP;
            struct appdata {
                float4 vertex : POSITION;
                float2 uv : TEXCOORD0;
                float4 color : COLOR;
            };
            struct v2f {
                float4 pos : SV_POSITION;
                float2 uv : TEXCOORD0;
                float4 color : COLOR;
            };
            v2f vert(appdata v) {
                v2f o;
                o.pos = mul(unity_MatrixVP, mul(unity_ObjectToWorld, v.vertex));
                o.uv = v.uv * _MainTex_ST.xy + _MainTex_ST.zw;
                o.color = v.color;
                return o;
            }
            float4 frag(v2f i) : SV_Target {
                return _MainTex.Sample(sampler_MainTex, i.uv) * _BaseColor * i.color;
            }
            ENDHLSL
        }
    }
}
"#;

const INSTANCED_SHADER: &str = r#"
Shader "Perf/Instanced" {
    Properties {
        _MainTex ("Albedo", 2D) = "white" {}
        _BaseColor ("Color", Color) = (0.8, 0.6, 0.4, 1)
    }
    SubShader {
        Tags { "RenderType"="Opaque" }
        Pass {
            Name "UniversalForward"
            Tags { "LightMode"="UniversalForward" }
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile_instancing
            Texture2D _MainTex;
            SamplerState sampler_MainTex;
            float4 _BaseColor;
            float4x4 unity_MatrixVP;
            cbuffer UnityDrawCallInfo {
                int unity_BaseInstanceID;
                int unity_InstanceCount;
            };
            cbuffer UnityInstancing_PerDraw0 {
                float4x4 unity_ObjectToWorldArray[64];
                float4x4 unity_WorldToObjectArray[64];
            };
            struct appdata {
                float4 vertex : POSITION;
                float2 uv : TEXCOORD0;
                uint instanceID : SV_InstanceID;
            };
            struct v2f {
                float4 pos : SV_POSITION;
                float2 uv : TEXCOORD0;
            };
            v2f vert(appdata v) {
                v2f o;
                uint idx = (uint)unity_BaseInstanceID + v.instanceID;
                float4 wp = mul(unity_ObjectToWorldArray[idx], v.vertex);
                o.pos = mul(unity_MatrixVP, wp);
                o.uv = v.uv;
                return o;
            }
            float4 frag(v2f i) : SV_Target {
                return _MainTex.Sample(sampler_MainTex, i.uv) * _BaseColor;
            }
            ENDHLSL
        }
    }
}
"#;

const UI_SHADER: &str = r#"
Shader "Perf/UI" {
    Properties {
        _MainTex ("Sprite", 2D) = "white" {}
        _Color ("Tint", Color) = (1, 1, 1, 1)
    }
    SubShader {
        Tags { "Queue"="Transparent" }
        Pass {
            Cull Off
            ZWrite Off
            ZTest [unity_GUIZTestMode]
            Blend SrcAlpha OneMinusSrcAlpha
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            Texture2D _MainTex;
            SamplerState sampler_MainTex;
            float4 _Color;
            float4x4 unity_ObjectToWorld;
            float4x4 unity_MatrixVP;
            struct appdata {
                float4 vertex : POSITION;
                float2 uv : TEXCOORD0;
                float4 color : COLOR;
            };
            struct v2f {
                float4 pos : SV_POSITION;
                float2 uv : TEXCOORD0;
                float4 color : COLOR;
            };
            v2f vert(appdata v) {
                v2f o;
                o.pos = mul(unity_MatrixVP, mul(unity_ObjectToWorld, v.vertex));
                o.uv = v.uv;
                o.color = v.color;
                return o;
            }
            float4 frag(v2f i) : SV_Target {
                return _MainTex.Sample(sampler_MainTex, i.uv) * _Color * i.color;
            }
            ENDHLSL
        }
    }
}
"#;

fn make_mesh(verts: usize, seed: f32) -> owned::Mesh {
    use crate::protocol::{SubMeshPacket, Vector3, Vector4};
    let n = verts.max(3);
    let mut positions = Vec::with_capacity(n);
    let mut normals = Vec::with_capacity(n);
    let mut tangents = Vec::with_capacity(n);
    let mut colors = Vec::with_capacity(n);
    let mut uv0 = Vec::with_capacity(n);
    for i in 0..n {
        let a = (i as f32) * 0.17 + seed;
        positions.push(Vector3 {
            x: a.cos() * 0.08,
            y: a.sin() * 0.08,
            z: ((i % 7) as f32) * 0.01,
        });
        normals.push(Vector3 {
            x: 0.0,
            y: 0.0,
            z: 1.0,
        });
        tangents.push(Vector4 {
            x: 1.0,
            y: 0.0,
            z: 0.0,
            w: 1.0,
        });
        colors.push(Vector4 {
            x: 1.0,
            y: 1.0,
            z: 1.0,
            w: 1.0,
        });
        uv0.push(Vector4 {
            x: (i % 4) as f32 * 0.25,
            y: ((i / 4) % 4) as f32 * 0.25,
            z: 0.0,
            w: 0.0,
        });
    }
    let tri_count = (n / 3).max(1);
    let mut indices = Vec::with_capacity(tri_count * 3);
    for t in 0..tri_count {
        let base = (t * 3) as u32;
        indices.push(base);
        indices.push((base + 1) % n as u32);
        indices.push((base + 2) % n as u32);
    }
    let mut uv = std::array::from_fn(|_| Vec::new());
    uv[0] = uv0;
    owned::Mesh {
        positions,
        normals,
        tangents,
        colors,
        uv,
        indices: indices.clone(),
        submeshes: vec![SubMeshPacket {
            index_start: 0,
            index_count: indices.len() as i32,
            topology: 0,
            base_vertex: 0,
        }],
    }
}

fn make_rgba_tex(w: i32, h: i32, r: u8, g: u8, b: u8) -> owned::Texture {
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..(w * h) {
        data.extend_from_slice(&[r, g, b, 255]);
    }
    owned::Texture {
        width: w,
        height: h,
        format: 0,
        mip_count: 1,
        data,
        filter_mode: 1,
        wrap_u: 0,
        wrap_v: 0,
        wrap_w: 0,
        aniso_level: 1,
        render_target: false,
        random_write: false,
        auto_generate_mips: false,
        defer_mips: false,
        retain_resolve: false,
        bind_ms: false,
        depth_compare: None,
        samples: 1,
        depth_bits: 0,
        layers: 1,
        dimension: 2,
        logical: None,
        screen_order: false,
        blue_first: false,
        packed: 0,
    }
}

fn make_shadow_rt(size: i32) -> owned::Texture {
    owned::Texture {
        width: size,
        height: size,
        format: 5, // Depth-only
        mip_count: 1,
        data: Vec::new(),
        filter_mode: 1,
        wrap_u: 1,
        wrap_v: 1,
        wrap_w: 1,
        aniso_level: 0,
        render_target: true,
        random_write: false,
        auto_generate_mips: false,
        defer_mips: false,
        retain_resolve: false,
        bind_ms: false,
        depth_compare: None,
        samples: 1,
        depth_bits: 24,
        layers: 1,
        dimension: 2,
        logical: None,
        screen_order: false,
        blue_first: false,
        packed: 0,
    }
}

fn translate_model(x: f32, y: f32, z: f32, scale: f32) -> [f32; 16] {
    [
        scale, 0.0, 0.0, 0.0, //
        0.0, scale, 0.0, 0.0, //
        0.0, 0.0, scale, 0.0, //
        x, y, z, 1.0,
    ]
}

struct StressScene {
    shader_dir: std::path::PathBuf,
    shadow_rt_0: u64,
    shadow_rt_1: u64,
    opaque_mats: Vec<u64>,
    trans_mats: Vec<u64>,
    inst_mat: u64,
    ui_mats: Vec<u64>,
    ui_texs: Vec<u64>,
    static_meshes: Vec<u64>,
    skinned_meshes: Vec<u64>,
    ui_mesh: u64,
    deform_positions: Vec<Vec<crate::protocol::Vector3>>,
    deform_normals: Vec<Vec<crate::protocol::Vector3>>,
    deform_tangents: Vec<Vec<crate::protocol::Vector4>>,
}

impl Drop for StressScene {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.shader_dir);
    }
}

fn setup_stress_scene(renderer: &mut UnityRenderer, tag: &str) -> StressScene {
    renderer.shaders.compiled =
        compiled::CompiledPrograms::new(Some(unbound_shaders::Settings::default()));
    let shader_dir =
        std::env::temp_dir().join(format!("unbound-perf-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&shader_dir);
    std::fs::create_dir_all(&shader_dir).expect("create shader dir");
    std::fs::write(shader_dir.join("UrpLikeLit.shader"), URP_LIKE_LIT_SHADER).unwrap();
    std::fs::write(shader_dir.join("Transparent.shader"), TRANSPARENT_SHADER).unwrap();
    std::fs::write(shader_dir.join("Instanced.shader"), INSTANCED_SHADER).unwrap();
    std::fs::write(shader_dir.join("UI.shader"), UI_SHADER).unwrap();
    renderer.shaders.resolver =
        Resolver::new(crate::shaderlab::ShaderIndex::scan(&[shader_dir.clone()]));

    let shadow_rt_0 = 500u64;
    let shadow_rt_1 = 501u64;
    renderer.apply(Upload::UploadTexture(shadow_rt_0, make_shadow_rt(512)));
    renderer.apply(Upload::UploadTexture(shadow_rt_1, make_shadow_rt(512)));

    let mut opaque_mats = Vec::new();
    for i in 0..32u64 {
        let alb = 1000 + i * 2;
        let bump = 1001 + i * 2;
        renderer.apply(Upload::UploadTexture(
            alb,
            make_rgba_tex(16, 16, (50 + i * 6) as u8, (100 + i * 4) as u8, 200),
        ));
        renderer.apply(Upload::UploadTexture(
            bump,
            make_rgba_tex(16, 16, 128, 128, 255),
        ));
        let mh = 2000 + i;
        let mut mat = owned::Material {
            shader: "Perf/UrpLikeLit".into(),
            render_queue: 2000,
            ..owned::Material::default()
        };
        mat.properties.push((
            PropName::intern("_MainTex"),
            owned::PropertyValue::Texture {
                handle: alb,
                st: [1.0, 1.0, 0.0, 0.0],
            },
        ));
        mat.properties.push((
            PropName::intern("_BumpMap"),
            owned::PropertyValue::Texture {
                handle: bump,
                st: [1.0, 1.0, 0.0, 0.0],
            },
        ));
        mat.properties.push((
            PropName::intern("_BaseColor"),
            owned::PropertyValue::Vector([
                0.5 + (i as f32) * 0.015,
                0.7,
                0.9 - (i as f32) * 0.01,
                1.0,
            ]),
        ));
        mat.properties.push((
            PropName::intern("_Metallic"),
            owned::PropertyValue::Float((i as f32) * 0.02),
        ));
        mat.properties.push((
            PropName::intern("_Smoothness"),
            owned::PropertyValue::Float(0.4 + (i as f32) * 0.01),
        ));
        renderer.apply(Upload::UpdateMaterial(mh, mat));
        opaque_mats.push(mh);
    }

    let mut trans_mats = Vec::new();
    for i in 0..8u64 {
        let mh = 2100 + i;
        let mut mat = owned::Material {
            shader: "Perf/Transparent".into(),
            render_queue: 3000,
            ..owned::Material::default()
        };
        mat.properties.push((
            PropName::intern("_MainTex"),
            owned::PropertyValue::Texture {
                handle: 1000 + i * 2,
                st: [1.0, 1.0, 0.0, 0.0],
            },
        ));
        mat.properties.push((
            PropName::intern("_BaseColor"),
            owned::PropertyValue::Vector([1.0, 0.5, 0.25 + (i as f32) * 0.08, 0.4]),
        ));
        renderer.apply(Upload::UpdateMaterial(mh, mat));
        trans_mats.push(mh);
    }

    let inst_mat = 2200u64;
    let mut imat = owned::Material {
        shader: "Perf/Instanced".into(),
        render_queue: 2000,
        ..owned::Material::default()
    };
    imat.properties.push((
        PropName::intern("_MainTex"),
        owned::PropertyValue::Texture {
            handle: 1000,
            st: [1.0, 1.0, 0.0, 0.0],
        },
    ));
    renderer.apply(Upload::UpdateMaterial(inst_mat, imat));

    let mut ui_texs = Vec::new();
    for i in 0..8u64 {
        let th = 1200 + i;
        renderer.apply(Upload::UploadTexture(
            th,
            make_rgba_tex(16, 16, 220, (40 + i * 25) as u8, 120),
        ));
        ui_texs.push(th);
    }
    let mut ui_mats = Vec::new();
    for i in 0..4u64 {
        let mh = 2300 + i;
        let mut mat = owned::Material {
            shader: "Perf/UI".into(),
            render_queue: 3000,
            ..owned::Material::default()
        };
        mat.properties.push((
            PropName::intern("_Color"),
            owned::PropertyValue::Vector([1.0, 1.0, 1.0, 0.85]),
        ));
        renderer.apply(Upload::UpdateMaterial(mh, mat));
        ui_mats.push(mh);
    }

    let mut static_meshes = Vec::new();
    for i in 0..16u64 {
        let mh = 3000 + i;
        renderer.apply(Upload::UploadMesh(mh, make_mesh(36, i as f32)));
        static_meshes.push(mh);
    }

    let mut skinned_meshes = Vec::new();
    let mut deform_positions = Vec::new();
    let mut deform_normals = Vec::new();
    let mut deform_tangents = Vec::new();
    for i in 0..20u64 {
        let mh = 3100 + i;
        let m = make_mesh(480, 10.0 + i as f32);
        deform_positions.push(m.positions.clone());
        deform_normals.push(m.normals.clone());
        deform_tangents.push(m.tangents.clone());
        renderer.apply(Upload::UploadMesh(mh, m));
        skinned_meshes.push(mh);
    }

    let ui_mesh = 3200u64;
    renderer.apply(Upload::UploadMesh(ui_mesh, make_mesh(6, 99.0)));

    StressScene {
        shader_dir,
        shadow_rt_0,
        shadow_rt_1,
        opaque_mats,
        trans_mats,
        inst_mat,
        ui_mats,
        ui_texs,
        static_meshes,
        skinned_meshes,
        ui_mesh,
        deform_positions,
        deform_normals,
        deform_tangents,
    }
}

fn build_urp_frame(
    scene: &StressScene,
    frame_idx: u32,
    opaque_draws: usize,
    shadow0_draws: usize,
    shadow1_draws: usize,
    trans_draws: usize,
    ui_draws: usize,
    srp_batching: bool,
) -> CommandBatch {
    let mut batch = CommandBatch::new();
    let empty_targets = batch.push_targets(&[]);
    let empty_props = batch.push_properties(std::iter::empty());
    let shadow_tags = batch.push_names([PropName::intern("ShadowCaster")]);
    let forward_tags = batch.push_names([PropName::intern("UniversalForward")]);
    let phase = (frame_idx as f32) * 0.01;

    batch.push(Command::BeginFrame {
        screen_width: 640,
        screen_height: 360,
        color_space: 1,
        fixed_game_view: false,
    });
    batch.push(Command::RenderPipeline(PropName::intern(
        "UniversalPipeline",
    )));
    batch.push(Command::SrpBatching(srp_batching));
    batch.push(Command::Keyword(
        PropName::intern("_MAIN_LIGHT_SHADOWS"),
        true,
    ));

    // Shadow Cascade 0
    batch.push(Command::SetTarget {
        color: scene.shadow_rt_0,
        depth: scene.shadow_rt_0,
        mip: 0,
        slice: 0,
        extra: empty_targets,
    });
    batch.push(Command::Clear {
        flags: commands::clear::DEPTH,
        color: [0.0; 4],
        depth: 1.0,
        stencil: 0,
    });
    batch.push(Command::Camera {
        view: IDENTITY,
        projection: IDENTITY,
        flags: commands::camera::PROPERTIES,
        clip_planes: Some([0.1, 100.0]),
    });
    batch.push(Command::DepthBias {
        bias: 1.0,
        slope: 1.5,
    });
    batch.push(Command::PassTags(shadow_tags));
    for i in 0..shadow0_draws {
        let is_skinned = i < scene.skinned_meshes.len();
        let mesh = if is_skinned {
            scene.skinned_meshes[i]
        } else {
            scene.static_meshes[i % scene.static_meshes.len()]
        };
        let mat = scene.opaque_mats[(i / 8) % scene.opaque_mats.len()];
        let x = -0.8 + ((i % 20) as f32) * 0.08;
        let y = -0.8 + ((i / 20) as f32) * 0.08;
        batch.push(Command::Draw(commands::Draw {
            mesh,
            submesh: 0,
            material: mat,
            pass: commands::TAGGED_PASSES,
            model: translate_model(x, y, 0.2, 0.5),
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            main_texture: 0,
            clip: None,
            raw_winding: false,
            flip_winding: false,
            properties: empty_props,
        }));
    }

    // Shadow Cascade 1
    batch.push(Command::SetTarget {
        color: scene.shadow_rt_1,
        depth: scene.shadow_rt_1,
        mip: 0,
        slice: 0,
        extra: empty_targets,
    });
    batch.push(Command::Clear {
        flags: commands::clear::DEPTH,
        color: [0.0; 4],
        depth: 1.0,
        stencil: 0,
    });
    for i in 0..shadow1_draws {
        let mesh = scene.static_meshes[i % scene.static_meshes.len()];
        let mat = scene.opaque_mats[(i / 5) % scene.opaque_mats.len()];
        batch.push(Command::Draw(commands::Draw {
            mesh,
            submesh: 0,
            material: mat,
            pass: commands::TAGGED_PASSES,
            model: translate_model(-0.5 + (i % 15) as f32 * 0.07, 0.1, 0.3, 0.4),
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            main_texture: 0,
            clip: None,
            raw_winding: false,
            flip_winding: false,
            properties: empty_props,
        }));
    }

    // Global lighting + shadow map bind (URP updates these every frame before main pass)
    batch.push(Command::DepthBias {
        bias: 0.0,
        slope: 0.0,
    });
    batch.push(Command::Global(
        PropName::intern("_MainLightShadowmapTexture"),
        owned::PropertyValue::Texture {
            handle: scene.shadow_rt_0,
            st: [1.0, 1.0, 0.0, 0.0],
        },
    ));
    batch.push(Command::Global(
        PropName::intern("_MainLightPosition"),
        owned::PropertyValue::Vector([phase.cos() * 0.5, 0.8, 0.4, 0.0]),
    ));
    batch.push(Command::Global(
        PropName::intern("_MainLightColor"),
        owned::PropertyValue::Vector([1.0, 0.96, 0.9, 1.0]),
    ));
    let add_lights: Arc<[f32]> = Arc::from(vec![0.2f32; 64]);
    batch.push(Command::Global(
        PropName::intern("_AdditionalLightsColor"),
        owned::PropertyValue::Array {
            components: 4,
            data: add_lights,
        },
    ));

    // Main Forward Opaque Pass
    batch.push(Command::SetTarget {
        color: 0,
        depth: 0,
        mip: 0,
        slice: 0,
        extra: empty_targets,
    });
    batch.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.05, 0.07, 0.1, 1.0],
        depth: 1.0,
        stencil: 0,
    });
    batch.push(Command::Camera {
        view: IDENTITY,
        projection: IDENTITY,
        flags: commands::camera::PROPERTIES | commands::camera::BEGIN,
        clip_planes: Some([0.1, 100.0]),
    });
    batch.push(Command::PassTags(forward_tags));

    // Opaque draws sorted into SRP batches (some with MPB overrides)
    for i in 0..opaque_draws {
        let mat_idx = (i * scene.opaque_mats.len()) / opaque_draws.max(1);
        let mat = scene.opaque_mats[mat_idx.min(scene.opaque_mats.len() - 1)];
        let mesh = if i < scene.skinned_meshes.len() {
            scene.skinned_meshes[i]
        } else {
            scene.static_meshes[i % scene.static_meshes.len()]
        };
        let props = if i % 4 == 0 {
            batch.push_properties([(
                PropName::intern("_BaseColor"),
                owned::PropertyValue::Vector([0.9, 0.2 + (i % 10) as f32 * 0.07, 0.4, 1.0]),
            )])
        } else if i % 10 == 1 {
            batch.push_properties([(
                PropName::intern("_MainTex"),
                owned::PropertyValue::Texture {
                    handle: scene.ui_texs[i % scene.ui_texs.len()],
                    st: [1.0, 1.0, 0.0, 0.0],
                },
            )])
        } else {
            empty_props
        };
        let x = -0.9 + ((i % 25) as f32) * 0.075;
        let y = -0.85 + ((i / 25) as f32) * 0.095;
        batch.push(Command::Draw(commands::Draw {
            mesh,
            submesh: 0,
            material: mat,
            pass: commands::TAGGED_PASSES,
            model: translate_model(x, y, 0.25 + (i % 5) as f32 * 0.02, 0.6),
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            main_texture: 0,
            clip: None,
            raw_winding: false,
            flip_winding: false,
            properties: props,
        }));
    }

    // 4 GPU Instanced batches x 64 instances = 256 instanced renderers
    for b in 0..4usize {
        let mut floats = Vec::with_capacity(64 * 16);
        for inst in 0..64usize {
            let x = -0.8 + ((inst % 8) as f32) * 0.2 + (b as f32) * 0.02;
            let y = -0.7 + ((inst / 8) as f32) * 0.18;
            floats.extend_from_slice(&translate_model(x, y, 0.5, 0.3));
        }
        let f_range = batch.push_floats(&floats);
        batch.push(Command::InstancedBatch(commands::InstancedBatch {
            count: 64,
            flags: 0,
            floats: f_range,
        }));
        batch.push(Command::Draw(commands::Draw {
            mesh: scene.static_meshes[b % scene.static_meshes.len()],
            submesh: 0,
            material: scene.inst_mat,
            pass: commands::TAGGED_PASSES,
            model: IDENTITY,
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            main_texture: 0,
            clip: None,
            raw_winding: false,
            flip_winding: false,
            properties: empty_props,
        }));
    }

    // Transparent pass draws
    for i in 0..trans_draws {
        let mat = scene.trans_mats[i % scene.trans_mats.len()];
        let mesh = scene.static_meshes[i % scene.static_meshes.len()];
        batch.push(Command::Draw(commands::Draw {
            mesh,
            submesh: 0,
            material: mat,
            pass: commands::TAGGED_PASSES,
            model: translate_model(
                -0.7 + (i % 16) as f32 * 0.09,
                -0.5 + (i / 16) as f32 * 0.15,
                0.15,
                0.5,
            ),
            color: [1.0, 1.0, 1.0, 0.5],
            tint: commands::DrawTint::None,
            main_texture: 0,
            clip: None,
            raw_winding: false,
            flip_winding: false,
            properties: empty_props,
        }));
    }

    // UI Canvas Overlay draws
    batch.push(Command::Camera {
        view: IDENTITY,
        projection: IDENTITY,
        flags: commands::camera::OVERLAY,
        clip_planes: None,
    });
    for i in 0..ui_draws {
        let mat = scene.ui_mats[i % scene.ui_mats.len()];
        let tex = scene.ui_texs[i % scene.ui_texs.len()];
        let clip = if i % 3 == 0 {
            Some([10.0, 10.0, 620.0, 340.0])
        } else {
            None
        };
        batch.push(Command::Draw(commands::Draw {
            mesh: scene.ui_mesh,
            submesh: 0,
            material: mat,
            pass: commands::FORWARD_PASSES,
            model: translate_model(-0.8 + (i % 20) as f32 * 0.08, 0.75, 0.0, 0.25),
            color: [1.0, 0.9, 0.8, 0.9],
            tint: commands::DrawTint::Vertices,
            main_texture: tex,
            clip,
            raw_winding: false,
            flip_winding: false,
            properties: empty_props,
        }));
    }

    batch.push(Command::EndFrame);
    batch
}

/// Manual 1,000-draw Metal/GPU hot-path breakdown benchmark (run via
/// `cargo test --release -p unbound-render -- --ignored --nocapture bench_renderer_hotpath_1000_draws_breakdown`).
#[test]
#[ignore]
fn bench_renderer_hotpath_1000_draws_breakdown() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let scene = setup_stress_scene(&mut renderer, "bench1000");

    // Warmup 10 frames (compile shaders, pipelines, steady-state pools).
    for f in 0..10u32 {
        for (idx, &mh) in scene.skinned_meshes.iter().enumerate() {
            renderer.apply(Upload::UploadMeshDeformed {
                handle: mh,
                positions: scene.deform_positions[idx].clone(),
                normals: scene.deform_normals[idx].clone(),
                tangents: scene.deform_tangents[idx].clone(),
            });
        }
        let batch = build_urp_frame(&scene, f, 400, 250, 150, 80, 100, true);
        renderer.execute(batch);
    }

    let run_bench = |renderer: &mut UnityRenderer,
                     label: &str,
                     frames: u32,
                     opaque: usize,
                     sh0: usize,
                     sh1: usize,
                     trans: usize,
                     ui: usize,
                     deforms: bool,
                     srp: bool,
                     disable_metal_wait: bool| {
        assert!(
            frames < 60,
            "keep < 60 so RenderPerfAccum does not auto-reset"
        );
        #[cfg(target_os = "macos")]
        let saved_timing = if disable_metal_wait {
            renderer.gpu.metal_timing.take()
        } else {
            None
        };
        #[cfg(not(target_os = "macos"))]
        let _ = disable_metal_wait;

        let staging_allocs_before = renderer.batch.staging_ring.allocations();
        let mut total_upload_ns = 0u128;
        let mut total_exec_ns = 0u128;
        let mut total_draws = 0u64;
        let mut total_setpass = 0u64;
        let mut total_passes = 0u64;

        // Reset perf accumulators
        renderer.frame.perf = RenderPerfAccum::default();

        for f in 0..frames {
            if deforms {
                let t0 = Instant::now();
                for (idx, &mh) in scene.skinned_meshes.iter().enumerate() {
                    renderer.apply(Upload::UploadMeshDeformed {
                        handle: mh,
                        positions: scene.deform_positions[idx].clone(),
                        normals: scene.deform_normals[idx].clone(),
                        tangents: scene.deform_tangents[idx].clone(),
                    });
                }
                total_upload_ns += t0.elapsed().as_nanos();
            }
            let batch = build_urp_frame(&scene, 100 + f, opaque, sh0, sh1, trans, ui, srp);
            let t1 = Instant::now();
            renderer.execute(batch);
            total_exec_ns += t1.elapsed().as_nanos();
            total_draws += u64::from(renderer.frame.frame_stats.draw_calls);
            total_setpass += u64::from(renderer.frame.frame_stats.set_pass_calls);
            total_passes += u64::from(renderer.frame.frame_stats.render_passes);
        }

        #[cfg(target_os = "macos")]
        if let Some(t) = saved_timing {
            renderer.gpu.metal_timing = Some(t);
        }

        let staging_allocs = renderer.batch.staging_ring.allocations() - staging_allocs_before;
        let n = f64::from(frames);
        let up_ms = total_upload_ns as f64 / (1e6 * n);
        let exec_ms = total_exec_ns as f64 / (1e6 * n);
        let p = &renderer.frame.perf;
        let pre_ms = p.precompile_us as f64 / (1000.0 * n);
        let enc_ms = p.encode_us as f64 / (1000.0 * n);
        let sub_ms = p.submit_us as f64 / (1000.0 * n);
        let poll_ms = p.poll_us as f64 / (1000.0 * n);
        let plan_ms = (exec_ms - pre_ms - enc_ms - sub_ms - poll_ms).max(0.0);
        eprintln!(
            "[PERF {label}] total={:.3}ms (up={:.3}ms exec={:.3}ms | pre={:.3} plan={:.3} enc={:.3} sub={:.3} poll={:.3}) | draws={:.0} setpass={:.0} passes={:.1} srp_hit={:.0} srp_miss={:.0} bg_new={:.1} flushes={:.1} staging_allocs={}",
            up_ms + exec_ms,
            up_ms,
            exec_ms,
            pre_ms,
            plan_ms,
            enc_ms,
            sub_ms,
            poll_ms,
            total_draws as f64 / n,
            total_setpass as f64 / n,
            total_passes as f64 / n,
            p.srp_hits as f64 / n,
            p.srp_misses as f64 / n,
            p.bg_creates as f64 / n,
            p.flushes as f64 / n,
            staging_allocs,
        );
    };

    eprintln!(
        "[PERF STRUCTS] PlannedDraw={}B PassItem={}B SrpCacheKey={}B PrecompileWarmKey={}B",
        std::mem::size_of::<PlannedDraw>(),
        std::mem::size_of::<PassItem>(),
        std::mem::size_of::<SrpCacheKey>(),
        std::mem::size_of::<PrecompileWarmKey>(),
    );

    run_bench(
        &mut renderer,
        "URP-984-CPU+GPU",
        50,
        400,
        250,
        150,
        80,
        100,
        true,
        true,
        false,
    );
    run_bench(
        &mut renderer,
        "URP-984-CPU-ONLY",
        50,
        400,
        250,
        150,
        80,
        100,
        true,
        true,
        true,
    );
    run_bench(
        &mut renderer,
        "NO-SRP-984-CPU-ONLY",
        40,
        400,
        250,
        150,
        80,
        100,
        false,
        false,
        true,
    );
    run_bench(
        &mut renderer,
        "SCALE-250-CPU",
        40,
        100,
        62,
        38,
        25,
        25,
        false,
        true,
        true,
    );
    run_bench(
        &mut renderer,
        "SCALE-500-CPU",
        40,
        200,
        125,
        75,
        50,
        50,
        false,
        true,
        true,
    );
    run_bench(
        &mut renderer,
        "SCALE-1000-CPU",
        40,
        400,
        250,
        150,
        100,
        100,
        false,
        true,
        true,
    );
}

const BIRP_MV_SHADER: &str = r#"
Shader "Perf/BirpModelView" {
    Properties {
        _MainTex ("MainTex", 2D) = "white" {}
        _Color ("Color", Color) = (1, 1, 1, 1)
    }
    SubShader {
        Tags { "RenderType"="Opaque" }
        Pass {
            Cull Off
            ZWrite On
            ZTest LEqual
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile _ _TINT_SHIFT
            Texture2D _MainTex;
            SamplerState sampler_MainTex;
            StructuredBuffer<float4> _TestTintBuf;
            float4 _Color;
            float4 _GlobalAccent;
            float4x4 unity_ObjectToWorld;
            float4x4 unity_WorldToObject;
            float4x4 glstate_matrix_modelview0;
            float4x4 glstate_matrix_transpose_modelview0;
            float4x4 glstate_matrix_invtrans_modelview0;
            float4x4 glstate_matrix_projection;
            float4 unity_RenderingLayer;
            struct appdata {
                float4 vertex : POSITION;
                float3 normal : NORMAL;
                float2 uv : TEXCOORD0;
            };
            struct v2f {
                float4 pos : SV_POSITION;
                float2 uv : TEXCOORD0;
                float3 mvInfo : TEXCOORD1;
            };
            v2f vert(appdata v) {
                v2f o;
                float4 viewPos = mul(glstate_matrix_modelview0, v.vertex);
                o.pos = mul(glstate_matrix_projection, viewPos);
                o.uv = v.uv;
                float3 n1 = normalize(mul(v.normal, (float3x3)unity_WorldToObject));
                float3 n2 = normalize(mul((float3x3)glstate_matrix_invtrans_modelview0, v.normal));
                float t0 = glstate_matrix_transpose_modelview0[0][0];
                o.mvInfo = saturate(abs(n1) * 0.25 + abs(n2) * 0.25 + float3(t0 * 0.1, 0.1, 0.1) + unity_RenderingLayer.x * 0.0);
                return o;
            }
            float4 frag(v2f i) : SV_Target {
                float4 tex = _MainTex.Sample(sampler_MainTex, i.uv);
                float4 buf = _TestTintBuf[0];
                float3 c = tex.rgb * _Color.rgb * (0.5 + 0.5 * i.mvInfo) + _GlobalAccent.rgb + buf.rgb;
                #ifdef _TINT_SHIFT
                c = c.gbr;
                #endif
                return float4(saturate(c), 1.0);
            }
            ENDHLSL
        }
    }
}
"#;

const SHADOW_READER_SHADER: &str = r#"
Shader "Perf/ShadowReader" {
    Properties {
        _BaseColor ("Color", Color) = (1, 1, 1, 1)
    }
    SubShader {
        Tags { "RenderType"="Opaque" "RenderPipeline"="UniversalPipeline" }
        Pass {
            Name "UniversalForward"
            Tags { "LightMode"="UniversalForward" }
            Cull Off
            ZWrite On
            ZTest LEqual
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            Texture2D _MainLightShadowmapTexture;
            SamplerState sampler_MainLightShadowmapTexture;
            float4 _BaseColor;
            float4x4 unity_ObjectToWorld;
            float4x4 unity_MatrixVP;
            struct appdata {
                float4 vertex : POSITION;
                float2 uv : TEXCOORD0;
            };
            struct v2f {
                float4 pos : SV_POSITION;
                float2 uv : TEXCOORD0;
            };
            v2f vert(appdata v) {
                v2f o;
                o.pos = mul(unity_MatrixVP, mul(unity_ObjectToWorld, v.vertex));
                o.uv = v.uv;
                return o;
            }
            float4 frag(v2f i) : SV_Target {
                float d = _MainLightShadowmapTexture.Sample(sampler_MainLightShadowmapTexture, float2(0.5, 0.5)).r;
                return float4(saturate(d * _BaseColor.rgb), 1.0);
            }
            ENDHLSL
        }
        Pass {
            Name "ShadowCaster"
            Tags { "LightMode"="ShadowCaster" }
            Cull Off
            ZWrite On
            ZTest LEqual
            ColorMask 0
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4x4 unity_ObjectToWorld;
            float4x4 unity_MatrixVP;
            struct appdata {
                float4 vertex : POSITION;
            };
            float4 vert(appdata v) : SV_POSITION {
                return mul(unity_MatrixVP, mul(unity_ObjectToWorld, v.vertex));
            }
            float4 frag() : SV_Target { return float4(0, 0, 0, 1); }
            ENDHLSL
        }
    }
}
"#;

fn make_fullscreen_quad(z: f32, with_uv0: bool) -> owned::Mesh {
    use crate::protocol::{SubMeshPacket, Vector3, Vector4};
    let positions = vec![
        Vector3 {
            x: -1.0,
            y: -1.0,
            z,
        },
        Vector3 { x: 1.0, y: -1.0, z },
        Vector3 { x: 1.0, y: 1.0, z },
        Vector3 { x: -1.0, y: 1.0, z },
    ];
    let normals = vec![
        Vector3 {
            x: 0.0,
            y: 0.0,
            z: 1.0
        };
        4
    ];
    let tangents = vec![
        Vector4 {
            x: 1.0,
            y: 0.0,
            z: 0.0,
            w: 1.0
        };
        4
    ];
    let mut uv = std::array::from_fn(|_| Vec::new());
    if with_uv0 {
        uv[0] = vec![
            Vector4 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 0.0,
            },
            Vector4 {
                x: 1.0,
                y: 0.0,
                z: 0.0,
                w: 0.0,
            },
            Vector4 {
                x: 1.0,
                y: 1.0,
                z: 0.0,
                w: 0.0,
            },
            Vector4 {
                x: 0.0,
                y: 1.0,
                z: 0.0,
                w: 0.0,
            },
        ];
    }
    owned::Mesh {
        positions,
        normals,
        tangents,
        colors: Vec::new(),
        uv,
        indices: vec![0, 1, 2, 0, 2, 3],
        submeshes: vec![SubMeshPacket {
            index_start: 0,
            index_count: 6,
            topology: 0,
            base_vertex: 0,
        }],
    }
}

fn make_color_rt(w: i32, h: i32, format: i32) -> owned::Texture {
    owned::Texture {
        width: w,
        height: h,
        format,
        mip_count: 1,
        data: Vec::new(),
        filter_mode: 0,
        wrap_u: 1,
        wrap_v: 1,
        wrap_w: 1,
        aniso_level: 0,
        render_target: true,
        random_write: false,
        auto_generate_mips: false,
        defer_mips: false,
        retain_resolve: false,
        bind_ms: false,
        depth_compare: None,
        samples: 1,
        depth_bits: 24,
        layers: 1,
        dimension: 2,
        logical: None,
        screen_order: false,
        blue_first: false,
        packed: 0,
    }
}

fn make_checker_2x2_tex(filter_mode: i32) -> owned::Texture {
    let mut tex = make_rgba_tex(2, 2, 0, 0, 0);
    // 2x2 red/blue checkerboard so Point vs Linear sampling produces distinct pixels at uv=(0.5, 0.5).
    tex.data = vec![
        255, 0, 0, 255, 0, 0, 255, 255, //
        0, 0, 255, 255, 255, 0, 0, 255,
    ];
    tex.filter_mode = filter_mode;
    tex.wrap_u = 1;
    tex.wrap_v = 1;
    tex
}

pub(super) fn assert_pixels_exact_with_tiles(
    actual: &[u8],
    expected: &[u8],
    w: usize,
    h: usize,
    tile: usize,
    label: &str,
) {
    assert_eq!(
        actual.len(),
        expected.len(),
        "{label}: buffer size mismatch"
    );
    assert_eq!(actual.len(), w * h * 4, "{label}: unexpected pixel count");
    let mut global_max = 0u8;
    let mut worst_tile = (0usize, 0usize, 0u8);
    for ty in (0..h).step_by(tile) {
        for tx in (0..w).step_by(tile) {
            let mut tile_max = 0u8;
            for y in ty..(ty + tile).min(h) {
                for x in tx..(tx + tile).min(w) {
                    let off = (y * w + x) * 4;
                    for c in 0..4 {
                        let d = actual[off + c].abs_diff(expected[off + c]);
                        tile_max = tile_max.max(d);
                        global_max = global_max.max(d);
                    }
                }
            }
            if tile_max > worst_tile.2 {
                worst_tile = (tx, ty, tile_max);
            }
        }
    }
    assert_eq!(
        global_max, 0,
        "{label}: pixel mismatch (global_max={global_max}, worst_tile=({},{}) diff={})",
        worst_tile.0, worst_tile.1, worst_tile.2
    );
}

#[test]
fn hotpath_visual_parity_across_all_draw_paths_pixel_exact() {
    let Some((mut warm, _gpu_lock)) = test_renderer() else {
        return;
    };
    let warm_scene = setup_stress_scene(&mut warm, "parity_warm");

    // Warm all renderer caches (srp_cache, precompile_warm, fast_texture_bgs, binding_templates,
    // target_format_ids, staging_ring) across 8 steady-state frames including deformed uploads.
    for _f in 0..8u32 {
        for (idx, &mh) in warm_scene.skinned_meshes.iter().enumerate() {
            warm.apply(Upload::UploadMeshDeformed {
                handle: mh,
                positions: warm_scene.deform_positions[idx].clone(),
                normals: warm_scene.deform_normals[idx].clone(),
                tangents: warm_scene.deform_tangents[idx].clone(),
            });
        }
        let batch = build_urp_frame(&warm_scene, 42, 120, 60, 40, 24, 32, true);
        warm.execute(batch);
    }
    let warm_pixels = warm
        .read_pixels(0, [0, 0, 640, 360], false)
        .expect("readback warm screen");

    // Verify non-trivial rendered coverage (distinct non-background pixels across multiple regions).
    let bg = [
        warm_pixels[0],
        warm_pixels[1],
        warm_pixels[2],
        warm_pixels[3],
    ];
    let non_bg_pixels = warm_pixels.chunks_exact(4).filter(|px| *px != bg).count();
    assert!(
        non_bg_pixels > 500,
        "parity scene must render non-trivial geometry, got only {non_bg_pixels} non-bg pixels"
    );

    // Render the exact same frame on a cold renderer with SRP batching disabled (no srp_cache,
    // no precompile_warm, no fast_texture_bgs reuse) and verify 0-diff pixel-for-pixel parity
    // globally and across every 16x16 tile.
    drop(warm_scene);
    drop(warm);
    drop(_gpu_lock);
    let Some((mut cold, _gpu_lock2)) = test_renderer() else {
        return;
    };
    let cold_scene = setup_stress_scene(&mut cold, "parity_cold");
    for (idx, &mh) in cold_scene.skinned_meshes.iter().enumerate() {
        cold.apply(Upload::UploadMeshDeformed {
            handle: mh,
            positions: cold_scene.deform_positions[idx].clone(),
            normals: cold_scene.deform_normals[idx].clone(),
            tangents: cold_scene.deform_tangents[idx].clone(),
        });
    }
    let cold_batch = build_urp_frame(&cold_scene, 42, 120, 60, 40, 24, 32, false);
    cold.execute(cold_batch);
    let cold_pixels = cold
        .read_pixels(0, [0, 0, 640, 360], false)
        .expect("readback cold screen");

    assert_pixels_exact_with_tiles(
        &warm_pixels,
        &cold_pixels,
        640,
        360,
        16,
        "warm SRP-cached vs cold uncached multi-pass scene",
    );
}

#[test]
fn hotpath_cache_invalidation_visual_parity_exhaustive() {
    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    renderer.shaders.compiled =
        compiled::CompiledPrograms::new(Some(unbound_shaders::Settings::default()));
    let shader_dir = std::env::temp_dir().join(format!("unbound-inv-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&shader_dir);
    std::fs::create_dir_all(&shader_dir).unwrap();
    let birp_path = shader_dir.join("BirpModelView.shader");
    std::fs::write(&birp_path, BIRP_MV_SHADER).unwrap();
    std::fs::write(shader_dir.join("ShadowReader.shader"), SHADOW_READER_SHADER).unwrap();
    renderer.shaders.resolver =
        Resolver::new(crate::shaderlab::ShaderIndex::scan(&[shader_dir.clone()]));

    let rt_rgba8 = 700u64;
    let rt_rgba16f = 701u64;
    let rt_shadow = 702u64;
    let tex_main = 710u64;
    let tex_alt = 711u64;
    let mesh_uv = 720u64;
    let mesh_nouv = 721u64;
    let mat_birp = 730u64;
    let mat_shadow = 731u64;
    let buf_tint = 740u64;

    renderer.apply(Upload::UploadTexture(rt_rgba8, make_color_rt(32, 32, 0)));
    renderer.apply(Upload::UploadTexture(rt_rgba16f, make_color_rt(32, 32, 4)));
    renderer.apply(Upload::UploadTexture(rt_shadow, make_shadow_rt(32)));
    renderer.apply(Upload::UploadTexture(
        tex_main,
        make_rgba_tex(4, 4, 200, 40, 40),
    ));
    renderer.apply(Upload::UploadTexture(
        tex_alt,
        make_rgba_tex(4, 4, 40, 200, 40),
    ));
    renderer.apply(Upload::UploadMesh(mesh_uv, make_fullscreen_quad(0.5, true)));
    renderer.apply(Upload::UploadMesh(
        mesh_nouv,
        make_fullscreen_quad(0.5, false),
    ));

    let make_birp_mat = |color: [f32; 4], tex: u64| {
        let mut m = owned::Material {
            shader: "Perf/BirpModelView".into(),
            render_queue: 2000,
            ..owned::Material::default()
        };
        m.properties.push((
            PropName::intern("_Color"),
            owned::PropertyValue::Vector(color),
        ));
        m.properties.push((
            PropName::intern("_MainTex"),
            owned::PropertyValue::Texture {
                handle: tex,
                st: [1.0, 1.0, 0.0, 0.0],
            },
        ));
        m
    };
    renderer.apply(Upload::UpdateMaterial(
        mat_birp,
        make_birp_mat([1.0, 1.0, 1.0, 1.0], tex_main),
    ));
    let mut smat = owned::Material {
        shader: "Perf/ShadowReader".into(),
        render_queue: 2000,
        ..owned::Material::default()
    };
    smat.properties.push((
        PropName::intern("_BaseColor"),
        owned::PropertyValue::Vector([1.0, 1.0, 1.0, 1.0]),
    ));
    renderer.apply(Upload::UpdateMaterial(mat_shadow, smat));

    let draw_birp = |renderer: &mut UnityRenderer,
                     target: u64,
                     mesh: u64,
                     accent: [f32; 4],
                     kw_shift: bool,
                     buf_data: Option<[f32; 4]>,
                     release_buf: bool,
                     create_buf: bool|
     -> [u8; 4] {
        let mut b = CommandBatch::new();
        let empty_t = b.push_targets(&[]);
        let empty_p = b.push_properties(std::iter::empty());
        b.push(Command::BeginFrame {
            screen_width: 32,
            screen_height: 32,
            color_space: 0,
            fixed_game_view: false,
        });
        b.push(Command::SrpBatching(true));
        if create_buf {
            b.push(Command::CreateBuffer {
                handle: buf_tint,
                size: 16,
                usage: commands::buffer::STRUCTURED,
            });
        }
        if let Some(v) = buf_data {
            let bytes = b.push_bytes(bytemuck::cast_slice(&v));
            b.push(Command::BufferData {
                handle: buf_tint,
                offset: 0,
                data: bytes,
            });
            b.push(Command::Global(
                PropName::intern("_TestTintBuf"),
                owned::PropertyValue::Buffer(buf_tint),
            ));
        }
        if release_buf {
            b.push(Command::ReleaseBuffer(buf_tint));
        }
        b.push(Command::Global(
            PropName::intern("_GlobalAccent"),
            owned::PropertyValue::Vector(accent),
        ));
        b.push(Command::Keyword(PropName::intern("_TINT_SHIFT"), kw_shift));
        b.push(Command::SetTarget {
            color: target,
            depth: target,
            mip: 0,
            slice: 0,
            extra: empty_t,
        });
        b.push(Command::Clear {
            flags: commands::clear::COLOR | commands::clear::DEPTH,
            color: [0.0, 0.0, 0.0, 1.0],
            depth: 1.0,
            stencil: 0,
        });
        b.push(Command::Camera {
            view: IDENTITY,
            projection: IDENTITY,
            flags: commands::camera::PROPERTIES,
            clip_planes: Some([0.1, 100.0]),
        });
        b.push(Command::Draw(commands::Draw {
            mesh,
            submesh: 0,
            material: mat_birp,
            pass: commands::FORWARD_PASSES,
            model: IDENTITY,
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            main_texture: 0,
            clip: None,
            raw_winding: false,
            flip_winding: false,
            properties: empty_p,
        }));
        b.push(Command::EndFrame);
        renderer.execute(b);
        let px = renderer.read_pixels(target, [16, 16, 1, 1], false).unwrap();
        [px[0], px[1], px[2], px[3]]
    };

    // Warm up 2 frames on rt_rgba8 with ModelView/InvTransModelView/TransposeModelView + StructuredBuffer.
    let _ = draw_birp(
        &mut renderer,
        rt_rgba8,
        mesh_uv,
        [0.0; 4],
        false,
        Some([0.0, 0.0, 0.0, 0.0]),
        false,
        true,
    );
    let px_base = draw_birp(
        &mut renderer,
        rt_rgba8,
        mesh_uv,
        [0.0; 4],
        false,
        None,
        false,
        false,
    );
    assert!(
        px_base[0] > px_base[1] + 50,
        "red base texture: {px_base:?}"
    );

    // 1. UpdateMaterial (same shader, uniform-only): must apply the new color immediately while
    // keeping structural caches intact.
    renderer.apply(Upload::UpdateMaterial(
        mat_birp,
        make_birp_mat([0.2, 1.0, 1.0, 1.0], tex_main),
    ));
    let px_mat = draw_birp(
        &mut renderer,
        rt_rgba8,
        mesh_uv,
        [0.0; 4],
        false,
        None,
        false,
        false,
    );
    assert!(
        px_mat[0] + 60 < px_base[0],
        "UpdateMaterial must drop red immediately: base={px_base:?} after={px_mat:?}"
    );
    renderer.apply(Upload::UpdateMaterial(
        mat_birp,
        make_birp_mat([1.0, 1.0, 1.0, 1.0], tex_main),
    ));
    let _ = draw_birp(
        &mut renderer,
        rt_rgba8,
        mesh_uv,
        [0.0; 4],
        false,
        None,
        false,
        false,
    );

    // 2. UploadTexture replace (same handle): must invalidate cached texture bind group immediately.
    renderer.apply(Upload::UploadTexture(
        tex_main,
        make_rgba_tex(4, 4, 20, 220, 40),
    ));
    let px_tex_rep = draw_birp(
        &mut renderer,
        rt_rgba8,
        mesh_uv,
        [0.0; 4],
        false,
        None,
        false,
        false,
    );
    assert!(
        px_tex_rep[1] > px_tex_rep[0] + 80,
        "UploadTexture replace must switch to green immediately: {px_tex_rep:?}"
    );

    // 3. TextureSampler change (Point vs Linear on 2x2 red/blue checkerboard at center UV 0.5,0.5).
    renderer.apply(Upload::UploadTexture(tex_main, make_checker_2x2_tex(0)));
    let px_point = draw_birp(
        &mut renderer,
        rt_rgba8,
        mesh_uv,
        [0.0; 4],
        false,
        None,
        false,
        false,
    );
    renderer.apply(Upload::TextureSampler(tex_main, [1, 1, 1, 1, 1]));
    let px_linear = draw_birp(
        &mut renderer,
        rt_rgba8,
        mesh_uv,
        [0.0; 4],
        false,
        None,
        false,
        false,
    );
    assert_ne!(
        px_point, px_linear,
        "TextureSampler Point->Linear must change filtered center pixel immediately: point={px_point:?} linear={px_linear:?}"
    );

    // 4. ReleaseTexture: must fall back to white default immediately.
    renderer.apply(Upload::ReleaseTexture(tex_main));
    let px_rel = draw_birp(
        &mut renderer,
        rt_rgba8,
        mesh_uv,
        [0.0; 4],
        false,
        None,
        false,
        false,
    );
    assert!(
        px_rel[0] >= 135 && px_rel[1] >= 135 && px_rel[2] >= 195,
        "ReleaseTexture must fall back to white default: {px_rel:?}"
    );
    renderer.apply(Upload::UpdateMaterial(
        mat_birp,
        make_birp_mat([1.0, 1.0, 1.0, 1.0], tex_alt),
    ));
    let px_alt = draw_birp(
        &mut renderer,
        rt_rgba8,
        mesh_uv,
        [0.0; 4],
        false,
        None,
        false,
        false,
    );

    // 5. Global vector update (_GlobalAccent): must reflect immediately.
    let px_global = draw_birp(
        &mut renderer,
        rt_rgba8,
        mesh_uv,
        [0.5, 0.0, 0.5, 0.0],
        false,
        None,
        false,
        false,
    );
    assert!(
        px_global[0] > px_alt[0] + 60 && px_global[2] > px_alt[2] + 60,
        "Global vector update must boost R/B immediately: before={px_alt:?} after={px_global:?}"
    );

    // 6. Keyword toggle (_TINT_SHIFT swizzles rgb -> gbr): must reflect immediately.
    let px_kw = draw_birp(
        &mut renderer,
        rt_rgba8,
        mesh_uv,
        [0.0; 4],
        true,
        None,
        false,
        false,
    );
    assert!(
        px_kw[0] > px_kw[1] + 50,
        "Keyword toggle _TINT_SHIFT must swizzle green into red: before={px_alt:?} after={px_kw:?}"
    );

    // 7. Buffer update & ReleaseBuffer: must reflect immediately.
    let px_buf_hi = draw_birp(
        &mut renderer,
        rt_rgba8,
        mesh_uv,
        [0.0; 4],
        false,
        Some([0.6, 0.0, 0.0, 0.0]),
        false,
        false,
    );
    assert!(
        px_buf_hi[0] > px_alt[0] + 80,
        "BufferData update must boost red: before={px_alt:?} after={px_buf_hi:?}"
    );
    let px_buf_rel = draw_birp(
        &mut renderer,
        rt_rgba8,
        mesh_uv,
        [0.0; 4],
        false,
        None,
        true,
        false,
    );
    assert!(
        px_buf_rel[0] + 60 < px_buf_hi[0],
        "ReleaseBuffer must drop buffer contribution immediately: hi={px_buf_hi:?} rel={px_buf_rel:?}"
    );

    // 8. Target format switch (RGBA8 -> RGBA16Float) + target destroy/recreate: interned
    //    TargetFormatKey must select matching pipeline with no mismatch or stale pixels.
    let px_f16 = draw_birp(
        &mut renderer,
        rt_rgba16f,
        mesh_uv,
        [0.0; 4],
        false,
        None,
        false,
        false,
    );
    assert!(
        px_f16[1] > px_f16[0] + 50,
        "RGBA16Float target switch must render valid green pixel: {px_f16:?}"
    );
    renderer.apply(Upload::ReleaseTexture(rt_rgba8));
    renderer.apply(Upload::UploadTexture(rt_rgba8, make_color_rt(32, 32, 0)));
    let px_recreated = draw_birp(
        &mut renderer,
        rt_rgba8,
        mesh_uv,
        [0.0; 4],
        false,
        None,
        false,
        false,
    );
    assert_eq!(
        px_recreated, px_alt,
        "Recreated RT must render identically after destroy/recreate"
    );

    // 9. Mid-frame UploadMeshDeformed: both UV0-present (2-copy pair) AND UV0-absent
    //    (contiguous single-copy pair) must update positions & normals immediately.
    for (mh, label) in [(mesh_uv, "with_uv0"), (mesh_nouv, "without_uv0")] {
        let px_before = draw_birp(
            &mut renderer,
            rt_rgba8,
            mh,
            [0.0; 4],
            false,
            None,
            false,
            false,
        );
        // First, exercise `stage_direct_write_pair` with two back-to-back on-screen deforms
        // before drawing: the first writes normal (1,0,0) (red-shifted `mvInfo`), and the second
        // supersedes it (including pruning any earlier coalesced copy when UV0 is absent) with
        // normal (0,1,0) (green-shifted `mvInfo`). This directly verifies `data_b` (normal/tangent
        // stream) updates on both non-contiguous (`with_uv0`) and contiguous (`without_uv0`) paths.
        use crate::protocol::{Vector3, Vector4};
        let onscreen_positions = vec![
            Vector3 {
                x: -1.0,
                y: -1.0,
                z: 0.5,
            },
            Vector3 {
                x: 1.0,
                y: -1.0,
                z: 0.5,
            },
            Vector3 {
                x: 1.0,
                y: 1.0,
                z: 0.5,
            },
            Vector3 {
                x: -1.0,
                y: 1.0,
                z: 0.5,
            },
        ];
        renderer.apply(Upload::UploadMeshDeformed {
            handle: mh,
            positions: onscreen_positions.clone(),
            normals: vec![
                Vector3 {
                    x: 1.0,
                    y: 0.0,
                    z: 0.0
                };
                4
            ],
            tangents: vec![
                Vector4 {
                    x: 0.0,
                    y: 1.0,
                    z: 0.0,
                    w: 1.0
                };
                4
            ],
        });
        renderer.apply(Upload::UploadMeshDeformed {
            handle: mh,
            positions: onscreen_positions,
            normals: vec![
                Vector3 {
                    x: 0.0,
                    y: 1.0,
                    z: 0.0
                };
                4
            ],
            tangents: vec![
                Vector4 {
                    x: 1.0,
                    y: 0.0,
                    z: 0.0,
                    w: 1.0
                };
                4
            ],
        });
        let px_normal_changed = draw_birp(
            &mut renderer,
            rt_rgba8,
            mh,
            [0.0; 4],
            false,
            None,
            false,
            false,
        );
        // With the green-tinted material active here, changing the normal from (0,0,1) to (0,1,0)
        // boosts G by ~+50 and drops B by ~-10 while keeping R flat (confirming the earlier
        // (1,0,0) deform in the same batch was superseded rather than applied).
        assert!(
            px_normal_changed[1] >= px_before[1] + 40
                && px_normal_changed[2] + 6 <= px_before[2]
                && px_normal_changed[0] <= px_before[0] + 2,
            "UploadMeshDeformed ({label}) must update normals/tangents (data_b) and supersede earlier queued deform: before={px_before:?} after_normal={px_normal_changed:?}"
        );

        // Next, move quad off-screen (x in [2.0, 4.0]) via deformed upload -> center pixel must become clear black.
        renderer.apply(Upload::UploadMeshDeformed {
            handle: mh,
            positions: vec![
                Vector3 {
                    x: 2.0,
                    y: -1.0,
                    z: 0.5,
                },
                Vector3 {
                    x: 4.0,
                    y: -1.0,
                    z: 0.5,
                },
                Vector3 {
                    x: 4.0,
                    y: 1.0,
                    z: 0.5,
                },
                Vector3 {
                    x: 2.0,
                    y: 1.0,
                    z: 0.5,
                },
            ],
            normals: vec![
                Vector3 {
                    x: 0.0,
                    y: 1.0,
                    z: 0.0
                };
                4
            ],
            tangents: vec![
                Vector4 {
                    x: 1.0,
                    y: 0.0,
                    z: 0.0,
                    w: 1.0
                };
                4
            ],
        });
        let px_moved = draw_birp(
            &mut renderer,
            rt_rgba8,
            mh,
            [0.0; 4],
            false,
            None,
            false,
            false,
        );
        assert!(
            px_before[1] > 80 && px_moved == [0, 0, 0, 255],
            "UploadMeshDeformed ({label}) must move geometry immediately: before={px_before:?} moved={px_moved:?}"
        );
    }

    // 10. Dirty depth-only shadow RT refresh on steady-state cross-batch SRP cache hit:
    //     Shadow pass writes depth Z=0.25 -> forward pass warms srp_cache -> shadow pass writes
    //     depth Z=0.80 -> forward pass MUST hit srp_cache AND refresh depth_copy to show Z=0.80.
    let mesh_sh_near = 722u64;
    let mesh_sh_far = 723u64;
    renderer.apply(Upload::UploadMesh(
        mesh_sh_near,
        make_fullscreen_quad(-0.75, true),
    ));
    renderer.apply(Upload::UploadMesh(
        mesh_sh_far,
        make_fullscreen_quad(0.75, true),
    ));
    let run_shadow_frame = |renderer: &mut UnityRenderer, shadow_mesh: u64| -> [u8; 4] {
        let mut b = CommandBatch::new();
        let empty_t = b.push_targets(&[]);
        let empty_p = b.push_properties(std::iter::empty());
        let sh_tags = b.push_names([PropName::intern("ShadowCaster")]);
        let fw_tags = b.push_names([PropName::intern("UniversalForward")]);
        b.push(Command::BeginFrame {
            screen_width: 32,
            screen_height: 32,
            color_space: 0,
            fixed_game_view: false,
        });
        b.push(Command::RenderPipeline(PropName::intern(
            "UniversalPipeline",
        )));
        b.push(Command::SrpBatching(true));
        b.push(Command::SetTarget {
            color: rt_shadow,
            depth: rt_shadow,
            mip: 0,
            slice: 0,
            extra: empty_t,
        });
        b.push(Command::Clear {
            flags: commands::clear::DEPTH,
            color: [0.0; 4],
            depth: 1.0,
            stencil: 0,
        });
        b.push(Command::Camera {
            view: IDENTITY,
            projection: IDENTITY,
            flags: commands::camera::PROPERTIES,
            clip_planes: Some([0.1, 100.0]),
        });
        b.push(Command::PassTags(sh_tags));
        b.push(Command::Draw(commands::Draw {
            mesh: shadow_mesh,
            submesh: 0,
            material: mat_shadow,
            pass: commands::TAGGED_PASSES,
            model: IDENTITY,
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            main_texture: 0,
            clip: None,
            raw_winding: false,
            flip_winding: false,
            properties: empty_p,
        }));
        b.push(Command::Global(
            PropName::intern("_MainLightShadowmapTexture"),
            owned::PropertyValue::Texture {
                handle: rt_shadow,
                st: [1.0, 1.0, 0.0, 0.0],
            },
        ));
        b.push(Command::SetTarget {
            color: rt_rgba8,
            depth: rt_rgba8,
            mip: 0,
            slice: 0,
            extra: empty_t,
        });
        b.push(Command::Clear {
            flags: commands::clear::COLOR | commands::clear::DEPTH,
            color: [0.0, 0.0, 0.0, 1.0],
            depth: 1.0,
            stencil: 0,
        });
        b.push(Command::PassTags(fw_tags));
        b.push(Command::Draw(commands::Draw {
            mesh: mesh_sh_near,
            submesh: 0,
            material: mat_shadow,
            pass: commands::TAGGED_PASSES,
            model: IDENTITY,
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            main_texture: 0,
            clip: None,
            raw_winding: false,
            flip_winding: false,
            properties: empty_p,
        }));
        b.push(Command::EndFrame);
        renderer.execute(b);
        let px = renderer
            .read_pixels(rt_rgba8, [16, 16, 1, 1], false)
            .unwrap();
        [px[0], px[1], px[2], px[3]]
    };
    let _ = run_shadow_frame(&mut renderer, mesh_sh_near);
    let px_sh_near = run_shadow_frame(&mut renderer, mesh_sh_near);
    let px_sh_far = run_shadow_frame(&mut renderer, mesh_sh_far);
    assert!(
        renderer.resources.materials[&mat_shadow]
            .srp_cache
            .values()
            .any(|e| e.can_cross_batch && e.any_render_target),
        "shadow-reading material must retain cross-batch srp_cache entry across depth_copy refreshes"
    );
    assert!(
        !renderer.resources.textures[&rt_shadow].depth_copy_dirty,
        "shadow depth_copy must be clean after steady-state SRP cache hit"
    );
    assert!(
        px_sh_far[0].abs_diff(px_sh_near[0]) > 40,
        "dirty shadow depth_copy must refresh on SRP cache hit (no stale shadow): near={px_sh_near:?} far={px_sh_far:?}"
    );

    // 11. Shader reload (`invalidate_shaders`): modified shader on disk must take effect immediately.
    let modified = BIRP_MV_SHADER.replace(
        "return float4(saturate(c), 1.0);",
        "return float4(0.0, 0.0, 1.0, 1.0);",
    );
    std::fs::write(&birp_path, modified).unwrap();
    renderer.invalidate_shaders();
    let px_reloaded = draw_birp(
        &mut renderer,
        rt_rgba8,
        mesh_sh_near,
        [0.0; 4],
        false,
        None,
        false,
        false,
    );
    assert_eq!(
        px_reloaded,
        [0, 0, 255, 255],
        "invalidate_shaders must drop cached pipelines/SRP entries and render updated shader"
    );

    let _ = std::fs::remove_dir_all(&shader_dir);
}

#[test]
fn hotpath_zero_alloc_struct_sizes_and_cleanup_regression() {
    // Structural memory-footprint guards against accidental regressions in hot draw/cache structs.
    assert!(
        std::mem::size_of::<PlannedDraw>() <= 184,
        "PlannedDraw regressed to {} bytes (limit 184B)",
        std::mem::size_of::<PlannedDraw>()
    );
    assert!(
        std::mem::size_of::<PassItem>() <= 184,
        "PassItem regressed to {} bytes (limit 184B)",
        std::mem::size_of::<PassItem>()
    );
    assert!(
        std::mem::size_of::<SrpCacheKey>() <= 80,
        "SrpCacheKey regressed to {} bytes (limit 80B)",
        std::mem::size_of::<SrpCacheKey>()
    );
    assert!(
        std::mem::size_of::<PrecompileWarmKey>() <= 40,
        "PrecompileWarmKey regressed to {} bytes (limit 40B)",
        std::mem::size_of::<PrecompileWarmKey>()
    );

    let Some((mut renderer, _gpu_lock)) = test_renderer() else {
        return;
    };
    let scene = setup_stress_scene(&mut renderer, "zeroalloc");

    // Warm up 6 frames. Wait for GPU completion per frame to model swapchain-paced rendering
    // deterministically on asynchronous backends (Vulkan) without unbounded in-flight growth.
    for f in 0..6u32 {
        for (idx, &mh) in scene.skinned_meshes.iter().enumerate() {
            renderer.apply(Upload::UploadMeshDeformed {
                handle: mh,
                positions: scene.deform_positions[idx].clone(),
                normals: scene.deform_normals[idx].clone(),
                tangents: scene.deform_tangents[idx].clone(),
            });
        }
        let batch = build_urp_frame(&scene, f, 200, 100, 50, 32, 40, true);
        renderer.execute(batch);
        let _ = renderer
            .gpu
            .device
            .poll(wgpu::PollType::wait_indefinitely());
    }

    // Steady-state check: 0 new staging allocations, 0 new program texture bind groups,
    // 0 new interned TargetFormatKey entries, and every opaque material retains cross-batch SRP
    // cache + precompile_warm entries.
    let staging_before = renderer.batch.staging_ring.allocations();
    let tex_groups_before = renderer.shaders.program_texture_groups.len();
    let format_ids_before = renderer.targets.target_format_ids.len();
    renderer.frame.perf = RenderPerfAccum::default();

    for f in 0..12u32 {
        for (idx, &mh) in scene.skinned_meshes.iter().enumerate() {
            renderer.apply(Upload::UploadMeshDeformed {
                handle: mh,
                positions: scene.deform_positions[idx].clone(),
                normals: scene.deform_normals[idx].clone(),
                tangents: scene.deform_tangents[idx].clone(),
            });
        }
        let batch = build_urp_frame(&scene, 100 + f, 200, 100, 50, 32, 40, true);
        renderer.execute(batch);
        let _ = renderer
            .gpu
            .device
            .poll(wgpu::PollType::wait_indefinitely());
    }

    assert_eq!(
        renderer.batch.staging_ring.allocations(),
        staging_before,
        "steady-state frames must perform zero new staging ring allocations"
    );
    assert_eq!(
        renderer.shaders.program_texture_groups.len(),
        tex_groups_before,
        "steady-state frames must not grow program_texture_groups"
    );
    assert_eq!(
        renderer.targets.target_format_ids.len(),
        format_ids_before,
        "steady-state frames must not grow interned target_format_ids"
    );
    assert!(
        renderer.frame.perf.srp_hits > 0,
        "steady-state shadow+forward frames must record SRP cache hits"
    );
    assert_eq!(
        renderer.frame.perf.srp_misses, 0,
        "steady-state shadow+forward frames must have 0 SRP misses"
    );
    assert_eq!(
        renderer.frame.perf.bg_creates, 0,
        "steady-state frames must create 0 new bind groups"
    );
    for &mh in &scene.opaque_mats {
        let mat = &renderer.resources.materials[&mh];
        assert!(
            mat.srp_cache.len() > 0 && mat.srp_cache.values().any(|e| e.can_cross_batch),
            "opaque material {mh} must hold a cross-batch srp_cache entry"
        );
        assert!(
            mat.precompile_warm.iter().any(|s| s.is_some()),
            "opaque material {mh} must populate precompile_warm fast path"
        );
    }

    // Linear scaling guard (CPU-only): 1000-draw frame must not scale quadratically vs 250-draw.
    #[cfg(target_os = "macos")]
    let saved_timing = renderer.gpu.metal_timing.take();
    // Warm the 1000-draw pool size once so scaling measures pure steady-state CPU cost.
    for _ in 0..3 {
        let b = build_urp_frame(&scene, 200, 400, 250, 150, 100, 100, true);
        renderer.execute(b);
    }
    // Best of 2 trials so brief background contention does not cause false flakes while
    // quadratic (~16x) scaling still fails loudly.
    let mut best_ratio = f64::INFINITY;
    let mut best_250_ms = 0.0;
    let mut best_1000_ms = 0.0;
    for trial in 0..2u32 {
        let t250 = Instant::now();
        for f in 0..16u32 {
            let b = build_urp_frame(&scene, 210 + trial * 40 + f, 100, 62, 38, 25, 25, true);
            renderer.execute(b);
        }
        let dur250 = t250.elapsed().as_secs_f64();
        let t1000 = Instant::now();
        for f in 0..16u32 {
            let b = build_urp_frame(&scene, 230 + trial * 40 + f, 400, 250, 150, 100, 100, true);
            renderer.execute(b);
        }
        let dur1000 = t1000.elapsed().as_secs_f64();
        let ratio = dur1000 / dur250.max(1e-9);
        if ratio < best_ratio {
            best_ratio = ratio;
            best_250_ms = dur250 * 1000.0 / 16.0;
            best_1000_ms = dur1000 * 1000.0 / 16.0;
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(t) = saved_timing {
        renderer.gpu.metal_timing = Some(t);
    }
    assert!(
        best_ratio < 8.0,
        "1000-draw CPU time ({best_1000_ms:.3}ms/f) scaled super-linearly vs 250-draw ({best_250_ms:.3}ms/f, ratio={best_ratio:.2}x)"
    );

    // Cleanup guard: releasing meshes, textures, and materials removes their GPU entries and
    // advances texture_group_epoch without leaking handles.
    let epoch_before = renderer.shaders.texture_group_epoch;
    for &mh in &scene.static_meshes {
        renderer.apply(Upload::ReleaseMesh(mh));
    }
    for &mh in &scene.skinned_meshes {
        renderer.apply(Upload::ReleaseMesh(mh));
    }
    renderer.apply(Upload::ReleaseMesh(scene.ui_mesh));
    for &mh in &scene.opaque_mats {
        renderer.apply(Upload::ReleaseMaterial(mh));
    }
    for &mh in &scene.trans_mats {
        renderer.apply(Upload::ReleaseMaterial(mh));
    }
    renderer.apply(Upload::ReleaseMaterial(scene.inst_mat));
    for &mh in &scene.ui_mats {
        renderer.apply(Upload::ReleaseMaterial(mh));
    }
    renderer.apply(Upload::ReleaseTexture(scene.shadow_rt_0));
    renderer.apply(Upload::ReleaseTexture(scene.shadow_rt_1));
    assert!(
        renderer.resources.meshes.is_empty(),
        "released meshes leaked"
    );
    assert!(
        renderer.resources.materials.is_empty(),
        "released materials leaked"
    );
    assert!(
        renderer.shaders.texture_group_epoch != epoch_before,
        "releasing textures must bump texture_group_epoch"
    );
}

#[test]
fn inline_update_material_coalesces_ping_pong_blits_with_exact_pixels() {
    use crate::protocol::{SubMeshPacket, Vector3, Vector4};

    let Some((mut renderer, _guard)) = test_renderer() else {
        return;
    };

    const BLIT_SHADER: &str = r#"
Shader "Test/InlineMaterialBlit" {
    Properties {
        _MainTex ("Main", 2D) = "white" {}
        _Color ("Color", Color) = (1, 1, 1, 1)
    }
    SubShader {
        Pass {
            Cull Off
            ZWrite Off
            ZTest Always
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            Texture2D _MainTex;
            SamplerState sampler_MainTex;
            float4 _Color;
            struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
            struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
            v2f vert(appdata v) {
                v2f o;
                o.pos = float4(v.vertex.xy * 2.0, 0.0, 1.0);
                o.uv = v.uv;
                return o;
            }
            float4 frag(v2f i) : SV_Target {
                return _MainTex.Sample(sampler_MainTex, i.uv) * _Color;
            }
            ENDHLSL
        }
    }
}
"#;
    struct DirGuard(std::path::PathBuf);
    impl Drop for DirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let shader_dir =
        std::env::temp_dir().join(format!("unbound-inline-update-mat-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&shader_dir);
    std::fs::create_dir_all(&shader_dir).expect("create shader dir");
    std::fs::write(shader_dir.join("InlineMaterialBlit.shader"), BLIT_SHADER).unwrap();
    let _dir_guard = DirGuard(shader_dir.clone());
    renderer.shaders.compiled =
        compiled::CompiledPrograms::new(Some(unbound_shaders::Settings::default()));
    renderer.shaders.resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[shader_dir]));

    // Fullscreen quad [-0.5..0.5] -> NDC [-1..1].
    let mut uv = std::array::from_fn(|_| Vec::new());
    uv[0] = vec![
        Vector4 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 0.0,
        },
        Vector4 {
            x: 1.0,
            y: 0.0,
            z: 0.0,
            w: 0.0,
        },
        Vector4 {
            x: 1.0,
            y: 1.0,
            z: 0.0,
            w: 0.0,
        },
        Vector4 {
            x: 0.0,
            y: 1.0,
            z: 0.0,
            w: 0.0,
        },
    ];
    let mesh = owned::Mesh {
        positions: vec![
            Vector3 {
                x: -0.5,
                y: -0.5,
                z: 0.0,
            },
            Vector3 {
                x: 0.5,
                y: -0.5,
                z: 0.0,
            },
            Vector3 {
                x: 0.5,
                y: 0.5,
                z: 0.0,
            },
            Vector3 {
                x: -0.5,
                y: 0.5,
                z: 0.0,
            },
        ],
        normals: Vec::new(),
        tangents: Vec::new(),
        colors: Vec::new(),
        uv,
        indices: vec![0, 1, 2, 0, 2, 3],
        submeshes: vec![SubMeshPacket {
            index_start: 0,
            index_count: 6,
            topology: 0,
            base_vertex: 0,
        }],
    };
    const MESH: u64 = 1;
    const RT_A: u64 = 101;
    const RT_B: u64 = 102;
    const MAT: u64 = 50;
    renderer.apply(Upload::UploadMesh(MESH, mesh));
    for rt in [RT_A, RT_B] {
        let mut tex = make_rgba_tex(4, 4, 0, 0, 0);
        tex.data.clear();
        tex.render_target = true;
        tex.wrap_u = 1;
        tex.wrap_v = 1;
        tex.wrap_w = 1;
        renderer.apply(Upload::UploadTexture(rt, tex));
    }

    // Initial material state: solid red.
    renderer.apply(Upload::UpdateMaterial(
        MAT,
        owned::Material {
            shader: "Test/InlineMaterialBlit".into(),
            render_queue: 2000,
            keywords: Vec::new(),
            properties: vec![(
                PropName::intern("_Color"),
                owned::PropertyValue::Vector([1.0, 0.0, 0.0, 1.0]),
            )],
            index: Default::default(),
        },
    ));

    let identity = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    let make_draw = || {
        Command::Draw(commands::Draw {
            mesh: MESH,
            submesh: 0,
            material: MAT,
            pass: 0,
            model: identity,
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            main_texture: 0,
            clip: None,
            raw_winding: false,
            flip_winding: false,
            properties: commands::ArenaRange::EMPTY,
        })
    };

    // Single CommandBatch: draw red to RT_A, update MAT inline to blue, draw blue to RT_B.
    let mut batch = CommandBatch::default();
    batch.push(Command::BeginFrame {
        screen_width: 4,
        screen_height: 4,
        color_space: 1,
        fixed_game_view: false,
    });
    batch.push(Command::SetTarget {
        color: RT_A,
        depth: commands::NO_TEXTURE,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    batch.push(Command::Viewport([0.0, 0.0, 4.0, 4.0]));
    batch.push(Command::Clear {
        flags: commands::clear::COLOR,
        color: [0.0; 4],
        depth: 1.0,
        stencil: 0,
    });
    batch.push(make_draw());

    // Inline material mutation to blue without splitting the batch.
    let blue_props = batch.push_properties([(
        PropName::intern("_Color"),
        owned::PropertyValue::Vector([0.0, 0.0, 1.0, 1.0]),
    )]);
    batch.push(Command::UpdateMaterial(commands::UpdateMaterial {
        handle: MAT,
        shader: PropName::intern("Test/InlineMaterialBlit"),
        render_queue: 2000,
        keywords: commands::ArenaRange::EMPTY,
        properties: blue_props,
    }));

    batch.push(Command::SetTarget {
        color: RT_B,
        depth: commands::NO_TEXTURE,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    batch.push(Command::Viewport([0.0, 0.0, 4.0, 4.0]));
    batch.push(Command::Clear {
        flags: commands::clear::COLOR,
        color: [0.0; 4],
        depth: 1.0,
        stencil: 0,
    });
    batch.push(make_draw());
    batch.push(Command::EndFrame);

    renderer.execute(batch);

    let px_a = renderer
        .read_pixels(RT_A, [0, 0, 4, 4], false)
        .expect("read RT_A");
    let px_b = renderer
        .read_pixels(RT_B, [0, 0, 4, 4], false)
        .expect("read RT_B");
    assert_eq!(
        &px_a[0..4],
        &[255, 0, 0, 255],
        "RT_A must keep pre-update red"
    );
    assert_eq!(
        &px_b[0..4],
        &[0, 0, 255, 255],
        "RT_B must observe post-update blue"
    );

    // Control: ping-pong texture sample in a single batch (write green into RT_B, inline-update
    // MAT to sample RT_B, blit into RT_A).
    let mut ping = CommandBatch::default();
    ping.push(Command::BeginFrame {
        screen_width: 4,
        screen_height: 4,
        color_space: 1,
        fixed_game_view: false,
    });
    let green_props = ping.push_properties([(
        PropName::intern("_Color"),
        owned::PropertyValue::Vector([0.0, 1.0, 0.0, 1.0]),
    )]);
    ping.push(Command::UpdateMaterial(commands::UpdateMaterial {
        handle: MAT,
        shader: PropName::intern("Test/InlineMaterialBlit"),
        render_queue: 2000,
        keywords: commands::ArenaRange::EMPTY,
        properties: green_props,
    }));
    ping.push(Command::SetTarget {
        color: RT_B,
        depth: commands::NO_TEXTURE,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    ping.push(Command::Viewport([0.0, 0.0, 4.0, 4.0]));
    ping.push(make_draw());

    let sample_b_props = ping.push_properties([
        (
            PropName::intern("_MainTex"),
            owned::PropertyValue::Texture {
                handle: RT_B,
                st: [1.0, 1.0, 0.0, 0.0],
            },
        ),
        (
            PropName::intern("_Color"),
            owned::PropertyValue::Vector([1.0, 1.0, 1.0, 1.0]),
        ),
    ]);
    ping.push(Command::UpdateMaterial(commands::UpdateMaterial {
        handle: MAT,
        shader: PropName::intern("Test/InlineMaterialBlit"),
        render_queue: 2000,
        keywords: commands::ArenaRange::EMPTY,
        properties: sample_b_props,
    }));
    ping.push(Command::SetTarget {
        color: RT_A,
        depth: commands::NO_TEXTURE,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    ping.push(Command::Viewport([0.0, 0.0, 4.0, 4.0]));
    ping.push(make_draw());
    ping.push(Command::EndFrame);

    renderer.execute(ping);
    let px_a2 = renderer
        .read_pixels(RT_A, [0, 0, 4, 4], false)
        .expect("read RT_A after ping-pong");
    assert_eq!(
        &px_a2[0..4],
        &[0, 255, 0, 255],
        "RT_A must sample green written to RT_B earlier in the same batch"
    );

    renderer.apply(Upload::ReleaseMaterial(MAT));
    renderer.apply(Upload::ReleaseMesh(MESH));
    renderer.apply(Upload::ReleaseTexture(RT_A));
    renderer.apply(Upload::ReleaseTexture(RT_B));
}

/// Regression test for preserving `SrpMaterialCache` across uniform-only `UpdateMaterial` calls:
/// animating `_Color` / `_MainTex_ST` without changing keywords, textures, buffers, or ShaderLab
/// render state must hit `srp_cache` (0 misses, 0 bind-group creations) while rendering the new
/// uniform values immediately; changing a texture handle or dynamic render state (`_Mask`)
/// must invalidate `srp_cache` and render the updated state.
#[test]
fn uniform_only_update_material_preserves_srp_cache_and_updates_pixels() {
    use crate::protocol::{SubMeshPacket, Vector3, Vector4};

    let Some((mut renderer, _guard)) = test_renderer() else {
        return;
    };

    const SHADER: &str = r#"
Shader "Test/UniformOnlySrp" {
    Properties {
        _MainTex ("Main", 2D) = "white" {}
        _Color ("Color", Color) = (1, 1, 1, 1)
        _Mask ("Mask", Float) = 15
    }
    SubShader {
        Pass {
            Cull Off
            ZWrite Off
            ZTest Always
            ColorMask [_Mask]
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            Texture2D _MainTex;
            SamplerState sampler_MainTex;
            float4 _MainTex_ST;
            float4 _Color;
            struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
            struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
            v2f vert(appdata v) {
                v2f o;
                o.pos = float4(v.vertex.xy * 2.0, 0.0, 1.0);
                o.uv = v.uv * _MainTex_ST.xy + _MainTex_ST.zw;
                return o;
            }
            float4 frag(v2f i) : SV_Target {
                return _MainTex.Sample(sampler_MainTex, i.uv) * _Color;
            }
            ENDHLSL
        }
    }
}
"#;
    struct DirGuard(std::path::PathBuf);
    impl Drop for DirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let dir = std::env::temp_dir().join(format!(
        "unbound_srp_uniform_update_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create shader dir");
    std::fs::write(dir.join("UniformOnlySrp.shader"), SHADER).unwrap();
    let _dir_guard = DirGuard(dir.clone());
    renderer.shaders.compiled =
        compiled::CompiledPrograms::new(Some(unbound_shaders::Settings::default()));
    renderer.shaders.resolver = Resolver::new(crate::shaderlab::ShaderIndex::scan(&[dir]));

    const RT: u64 = 998_101;
    const TEX_WHITE: u64 = 998_102;
    const TEX_GREEN: u64 = 998_103;
    const MESH: u64 = 998_104;
    const MAT: u64 = 998_105;

    let mut rt_tex = make_rgba_tex(4, 4, 0, 0, 0);
    rt_tex.data.clear();
    rt_tex.render_target = true;
    rt_tex.wrap_u = 1;
    rt_tex.wrap_v = 1;
    rt_tex.wrap_w = 1;
    renderer.apply(Upload::UploadTexture(RT, rt_tex));
    renderer.apply(Upload::UploadTexture(
        TEX_WHITE,
        make_rgba_tex(2, 2, 255, 255, 255),
    ));
    renderer.apply(Upload::UploadTexture(
        TEX_GREEN,
        make_rgba_tex(2, 2, 0, 255, 0),
    ));
    let mut uv = std::array::from_fn(|_| Vec::new());
    uv[0] = vec![
        Vector4 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 0.0,
        },
        Vector4 {
            x: 1.0,
            y: 0.0,
            z: 0.0,
            w: 0.0,
        },
        Vector4 {
            x: 1.0,
            y: 1.0,
            z: 0.0,
            w: 0.0,
        },
        Vector4 {
            x: 0.0,
            y: 1.0,
            z: 0.0,
            w: 0.0,
        },
    ];
    renderer.apply(Upload::UploadMesh(
        MESH,
        owned::Mesh {
            positions: vec![
                Vector3 {
                    x: -0.5,
                    y: -0.5,
                    z: 0.0,
                },
                Vector3 {
                    x: 0.5,
                    y: -0.5,
                    z: 0.0,
                },
                Vector3 {
                    x: 0.5,
                    y: 0.5,
                    z: 0.0,
                },
                Vector3 {
                    x: -0.5,
                    y: 0.5,
                    z: 0.0,
                },
            ],
            normals: Vec::new(),
            tangents: Vec::new(),
            colors: Vec::new(),
            uv,
            indices: vec![0, 1, 2, 0, 2, 3],
            submeshes: vec![SubMeshPacket {
                index_start: 0,
                index_count: 6,
                topology: 0,
                base_vertex: 0,
            }],
        },
    ));

    let make_mat = |color: [f32; 4], tex: u64, mask: f32| owned::Material {
        shader: "Test/UniformOnlySrp".into(),
        render_queue: 2000,
        keywords: Vec::new(),
        properties: vec![
            (
                PropName::intern("_MainTex"),
                owned::PropertyValue::Texture {
                    handle: tex,
                    st: [1.0, 1.0, 0.0, 0.0],
                },
            ),
            (
                PropName::intern("_Color"),
                owned::PropertyValue::Vector(color),
            ),
            (PropName::intern("_Mask"), owned::PropertyValue::Float(mask)),
        ],
        index: Default::default(),
    };

    let identity = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    let run_draw = |r: &mut UnityRenderer| -> [u8; 4] {
        r.frame.perf = Default::default();
        let mut batch = CommandBatch::default();
        batch.push(Command::BeginFrame {
            screen_width: 4,
            screen_height: 4,
            color_space: 1,
            fixed_game_view: false,
        });
        batch.push(Command::SetTarget {
            color: RT,
            depth: commands::NO_TEXTURE,
            mip: 0,
            slice: 0,
            extra: commands::ArenaRange::EMPTY,
        });
        batch.push(Command::Viewport([0.0, 0.0, 4.0, 4.0]));
        batch.push(Command::Clear {
            flags: commands::clear::COLOR,
            color: [0.0, 0.0, 0.0, 1.0],
            depth: 1.0,
            stencil: 0,
        });
        batch.push(Command::Draw(commands::Draw {
            mesh: MESH,
            submesh: 0,
            material: MAT,
            pass: 0,
            model: identity,
            color: [1.0; 4],
            tint: commands::DrawTint::None,
            main_texture: 0,
            clip: None,
            raw_winding: false,
            flip_winding: false,
            properties: commands::ArenaRange::EMPTY,
        }));
        batch.push(Command::EndFrame);
        r.execute(batch);
        let px = r.read_pixels(RT, [0, 0, 4, 4], false).expect("read RT");
        [px[0], px[1], px[2], px[3]]
    };

    // Frame 1: cold populate with red.
    renderer.apply(Upload::UpdateMaterial(
        MAT,
        make_mat([1.0, 0.0, 0.0, 1.0], TEX_WHITE, 15.0),
    ));
    let px_red = run_draw(&mut renderer);
    assert_eq!(px_red, [255, 0, 0, 255], "initial red draw");

    // Verify `srp_cache` does not hold extra `Arc<ResolvedMaterial>` clones so `Arc::make_mut`
    // mutates in place with zero deep clones on subsequent uniform-only updates.
    let resolved_ptr_before = {
        let mat = renderer.resources.materials.get(&MAT).expect("material");
        assert!(!mat.srp_cache.is_empty(), "frame 1 must populate srp_cache");
        assert_eq!(
            Arc::strong_count(&mat.resolved),
            1,
            "srp_cache must not bump ResolvedMaterial Arc strong_count"
        );
        Arc::as_ptr(&mat.resolved)
    };

    // Frame 2: uniform-only _Color update to blue MUST hit srp_cache (0 misses, 0 bg_creates),
    // mutate `mat.resolved` in place without cloning, AND render blue immediately.
    renderer.apply(Upload::UpdateMaterial(
        MAT,
        make_mat([0.0, 0.0, 1.0, 1.0], TEX_WHITE, 15.0),
    ));
    {
        let mat = renderer.resources.materials.get(&MAT).expect("material");
        assert_eq!(
            Arc::as_ptr(&mat.resolved),
            resolved_ptr_before,
            "uniform-only UpdateMaterial must mutate ResolvedMaterial in place without deep-cloning"
        );
        assert_eq!(Arc::strong_count(&mat.resolved), 1);
    }
    let px_blue = run_draw(&mut renderer);
    assert_eq!(
        px_blue,
        [0, 0, 255, 255],
        "uniform-only update must render blue"
    );
    assert_eq!(
        renderer.frame.perf.srp_hits, 1,
        "uniform-only UpdateMaterial must hit srp_cache"
    );
    assert_eq!(
        renderer.frame.perf.srp_misses, 0,
        "uniform-only UpdateMaterial must not miss srp_cache"
    );
    assert_eq!(
        renderer.frame.perf.bg_creates, 0,
        "uniform-only UpdateMaterial must not recreate bind groups"
    );

    // Control 1: texture handle change MUST invalidate srp_cache and sample green texture.
    renderer.apply(Upload::UpdateMaterial(
        MAT,
        make_mat([1.0, 1.0, 1.0, 1.0], TEX_GREEN, 15.0),
    ));
    let px_green = run_draw(&mut renderer);
    assert_eq!(px_green, [0, 255, 0, 255], "texture swap must render green");
    assert_eq!(
        renderer.frame.perf.srp_misses, 1,
        "texture change must invalidate srp_cache"
    );

    // Control 2: dynamic render state change (_Mask 15 -> 0 = ColorMask 0) MUST invalidate
    // srp_cache and leave cleared black pixels untouched.
    renderer.apply(Upload::UpdateMaterial(
        MAT,
        make_mat([1.0, 1.0, 1.0, 1.0], TEX_GREEN, 0.0),
    ));
    let px_masked = run_draw(&mut renderer);
    assert_eq!(
        px_masked,
        [0, 0, 0, 255],
        "ColorMask 0 state change must suppress color write"
    );
    assert_eq!(
        renderer.frame.perf.srp_misses, 1,
        "dynamic render state change must invalidate srp_cache"
    );

    renderer.apply(Upload::ReleaseMaterial(MAT));
    renderer.apply(Upload::ReleaseMesh(MESH));
    renderer.apply(Upload::ReleaseTexture(TEX_WHITE));
    renderer.apply(Upload::ReleaseTexture(TEX_GREEN));
    renderer.apply(Upload::ReleaseTexture(RT));
}

// One material per texture. The last texture has a fixed limit, the others
// switch between a red 2x2 level and a green 1x1 level.
fn mip_limit_scene(r: &mut UnityRenderer, count: u64) {
    r.shaders.compiled =
        compiled::CompiledPrograms::new(Some(unbound_shaders::Settings::default()));
    r.shaders.resolver = Resolver::new(crate::shaderlab::ShaderIndex::from_in_memory(
        vec![(
            "Perf/UI".into(),
            "UI.shader".into(),
            // Exercise the shared program table, bypassing the special _MainTex group.
            UI_SHADER.replace("_MainTex", "_MipTex"),
        )],
        None,
    ));
    r.apply(Upload::UploadMesh(1, make_fullscreen_quad(0.0, true)));
    r.apply(Upload::UploadTexture(2, make_color_rt(8, 4, 0)));
    for i in 0..count {
        let handle = 100 + i;
        let mut tex = make_rgba_tex(2, 2, 255, 0, 0);
        tex.mip_count = 2;
        tex.filter_mode = 0;
        tex.data.extend_from_slice(&[0, 255, 0, 255]);
        r.apply(Upload::UploadTexture(handle, tex));
        r.apply(Upload::TextureMipLimit(handle, 1, i == count - 1));
        r.apply(Upload::UpdateMaterial(
            10000 + i,
            owned::Material {
                shader: "Perf/UI".into(),
                properties: vec![
                    (
                        PropName::intern("_MipTex"),
                        owned::PropertyValue::Texture {
                            handle,
                            st: [1., 1., 0., 0.],
                        },
                    ),
                    (
                        PropName::intern("_Color"),
                        owned::PropertyValue::Vector([1.; 4]),
                    ),
                ],
                ..Default::default()
            },
        ));
    }
    r.execute(mip_limit_draws(count, false));
    assert_eq!(r.shaders.program_texture_groups.len(), count as usize);
}

fn mip_limit_draws(count: u64, switch_between_draws: bool) -> CommandBatch {
    let mut batch = CommandBatch::new();
    batch.push(Command::BeginFrame {
        screen_width: 8,
        screen_height: 4,
        color_space: 0,
        fixed_game_view: false,
    });
    batch.push(Command::SrpBatching(true));
    batch.push(Command::SetTarget {
        color: 2,
        depth: 2,
        mip: 0,
        slice: 0,
        extra: commands::ArenaRange::EMPTY,
    });
    batch.push(Command::Viewport([0., 0., 8., 4.]));
    batch.push(Command::Clear {
        flags: commands::clear::COLOR | commands::clear::DEPTH,
        color: [0.; 4],
        depth: 1.,
        stencil: 0,
    });
    let draw = |material| {
        Command::Draw(commands::Draw {
            mesh: 1,
            submesh: 0,
            material,
            pass: 0,
            model: IDENTITY,
            color: [1.; 4],
            tint: commands::DrawTint::None,
            properties: commands::ArenaRange::EMPTY,
            main_texture: 0,
            clip: None,
            flip_winding: false,
            raw_winding: false,
        })
    };
    if switch_between_draws {
        batch.push(Command::Viewport([0., 0., 4., 4.]));
        batch.push(draw(10000));
        batch.push(Command::MipmapLimit(1));
        batch.push(Command::Viewport([4., 0., 4., 4.]));
        batch.push(draw(10000));
    } else {
        for i in 0..count {
            batch.push(draw(10000 + i));
        }
    }
    batch.push(Command::EndFrame);
    batch
}

#[test]
fn mipmap_limit_evicts_once_in_draw_order() {
    let Some((mut r, _gpu)) = test_renderer() else {
        return;
    };
    mip_limit_scene(&mut r, 3);
    assert_eq!(r.resources.textures[&102].mip_base, 1);
    let fixed = r.resources.textures[&102].generation;
    let generation = r.resources.generation;
    r.frame.perf = Default::default();
    r.execute(mip_limit_draws(3, true));
    let px = r.read_pixels(2, [0, 0, 8, 4], false).unwrap();
    let row = [[255u8, 0, 0, 255].repeat(4), [0, 255, 0, 255].repeat(4)].concat();
    assert_pixels_exact_with_tiles(&px, &row.repeat(4), 8, 4, 2, "draws around mip limit");
    assert_eq!(r.resources.generation, generation + 2);
    assert_eq!(r.resources.textures[&102].generation, fixed);
    assert_eq!(r.shaders.program_texture_groups.len(), 2);
    assert_eq!(r.frame.perf.bg_creates, 1);
    let visits = r.frame.perf.texture_eviction_material_visits;
    // A repeat and a higher limit capped by every texture must do no eviction.
    let mut batch = CommandBatch::new();
    batch.push(Command::MipmapLimit(1));
    batch.push(Command::MipmapLimit(2));
    r.execute(batch);
    assert_eq!(r.resources.generation, generation + 2);
    assert_eq!(r.frame.perf.texture_eviction_material_visits, visits);
    r.execute(mip_limit_draws(3, false));
    assert_eq!(r.frame.perf.bg_creates, 2);
    assert_eq!(
        visits, 3,
        "one visit per material, regardless of changed texture count"
    );

    // Restoring full resolution must leave the fixed texture at level one.
    let mut batch = CommandBatch::new();
    batch.push(Command::MipmapLimit(-1));
    r.execute(batch);
    assert_eq!(r.resources.textures[&100].mip_base, 0);
    assert_eq!(r.resources.textures[&101].mip_base, 0);
    assert_eq!(r.resources.textures[&102].generation, fixed);
    assert_eq!(r.shaders.program_texture_groups.len(), 1);
    assert_eq!(r.frame.perf.texture_eviction_material_visits, 2 * visits);
}

#[test]
#[ignore = "headless GPU mip-limit benchmark"]
fn bench_mipmap_limit_quality_switch() {
    let (mut r, _gpu) = test_renderer().expect("benchmark needs a headless GPU adapter");
    const CHANGED: u64 = 2048;
    mip_limit_scene(&mut r, CHANGED + 1);
    let mut times = Vec::new();
    for i in 0..23 {
        let mut batch = CommandBatch::new();
        batch.push(Command::MipmapLimit(1 - i % 2));
        r.gpu
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
        r.frame.perf = Default::default();
        let epoch = r.shaders.texture_group_epoch;
        let start = Instant::now();
        r.execute(batch);
        let elapsed = start.elapsed();
        let scans = r.shaders.texture_group_epoch - epoch;
        let visits = r.frame.perf.texture_eviction_material_visits;
        assert_eq!(scans, 1);
        assert_eq!(visits as u64, CHANGED + 1);
        r.execute(mip_limit_draws(CHANGED + 1, false));
        let creates = r.frame.perf.bg_creates;
        assert_eq!(creates, CHANGED);
        if i >= 2 {
            times.push(elapsed);
            eprintln!("mip limit {elapsed:?} scans={scans} visits={visits} groups={creates}");
        }
    }
    times.sort_unstable();
    eprintln!("mip limit p50={:?} p95={:?}", times[10], times[19]);
}
