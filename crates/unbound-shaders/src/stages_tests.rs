use super::*;

#[test]
fn parses_input_patch_control_point_count() {
    assert_eq!(
        parse_input_patch_count("CP hull(InputPatch<CP, 3> p, uint id : SV_OutputControlPointID)"),
        Some(3)
    );
    assert_eq!(
        parse_input_patch_count("CP hull(InputPatch<MyType<float4>, 4> p)"),
        Some(4)
    );
    assert_eq!(parse_input_patch_count("void vert() {}"), None);
}

#[test]
fn compiles_and_fits_geometry_and_tessellation_for_vulkan_and_opengl() {
    let geom_src = r#"
        cbuffer _Globals { float _HalfSize; float4x4 _MVP; };
        Texture2D _DataTex;
        SamplerState sampler_DataTex;
        StructuredBuffer<float4> _Colors;
        struct app { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
        struct v2g { float4 pos : POSITION; float2 uv : TEXCOORD0; };
        struct g2f { float4 pos : SV_POSITION; float4 col : COLOR0; };
        v2g vert(app v) { v2g o; o.pos = v.vertex; o.uv = v.uv; return o; }
        [maxvertexcount(4)]
        void geom(point v2g input[1], uint pid : SV_PrimitiveID, inout TriangleStream<g2f> stream) {
            float4 tc = _DataTex.SampleLevel(sampler_DataTex, input[0].uv, 0);
            float4 bc = _Colors[pid];
            for (int i = 0; i < 4; i++) {
                g2f o;
                o.pos = mul(_MVP, input[0].pos + float4(_HalfSize, 0, 0, 0));
                o.col = tc * bc;
                stream.Append(o);
            }
        }
        float4 frag(g2f i) : SV_Target { return i.col; }
    "#;
    let compiler = shaderc::Compiler::new().unwrap();
    for opengl in [false, true] {
        let compile = |kind: shaderc::ShaderKind, entry: &str, invert_y: bool| -> Vec<u32> {
            let mut o = shaderc::CompileOptions::new().unwrap();
            o.set_source_language(shaderc::SourceLanguage::HLSL);
            o.set_auto_bind_uniforms(true);
            o.set_auto_map_locations(true);
            o.set_hlsl_functionality1(true);
            o.set_hlsl_io_mapping(true);
            if opengl {
                o.set_target_env(
                    shaderc::TargetEnv::OpenGL,
                    shaderc::EnvVersion::OpenGL4_5 as u32,
                );
                o.set_auto_combined_image_sampler(true);
            } else {
                o.set_target_env(
                    shaderc::TargetEnv::Vulkan,
                    shaderc::EnvVersion::Vulkan1_1 as u32,
                );
                if invert_y {
                    o.set_invert_y(true);
                }
            }
            compiler
                .compile_into_spirv(geom_src, kind, "g.hlsl", entry, Some(&o))
                .unwrap()
                .as_binary()
                .to_vec()
        };
        let vs = compile(shaderc::ShaderKind::Vertex, "vert", false);
        let gs = compile(shaderc::ShaderKind::Geometry, "geom", true);
        let fs = compile(shaderc::ShaderKind::Fragment, "frag", false);
        let compiled = fit_stages(
            (&vs, "vert"),
            None,
            None,
            Some((&gs, "geom")),
            (&fs, "frag"),
            &HashMap::new(),
            &[],
            None,
            opengl,
        )
        .unwrap();
        assert!(compiled.native_stages.is_some());
        assert!(compiled.vertex_inputs);
        assert_eq!(compiled.native_fragment_outputs, 1);
        assert!(compiled.uniforms.iter().any(|u| u.name == "_HalfSize"));
        assert!(compiled.uniforms.iter().any(|u| u.name == "_MVP"));
        assert!(compiled.textures.iter().any(|t| t == "_DataTex"));
        let data_tex_idx = compiled
            .textures
            .iter()
            .position(|t| t == "_DataTex")
            .unwrap();
        assert!(!compiled.texture_slots[data_tex_idx].comparison);
        assert_eq!(
            compiled.texture_slots[data_tex_idx].sample,
            SampleKind::Float
        );
        assert!(
            compiled
                .buffers
                .iter()
                .any(|b| b.name == "_Colors" && b.read_only)
        );
        let ns = compiled.native_stages.unwrap();
        assert!(ns.geometry.is_some());
        assert_eq!(ns.patch_control_points, 0);
        if opengl {
            assert!(!ns.geometry.unwrap().gl_binding_remaps.is_empty());
            assert!(!ns.gl_sampler_pairs.is_empty());
        }
    }
}

#[test]
fn remaps_opengl_vertex_id_and_tessellation_execution_modes_and_sampler2d() {
    let compiler = shaderc::Compiler::new().unwrap();
    let compile = |src: &str, kind: shaderc::ShaderKind, entry: &str, opengl: bool| -> Vec<u32> {
        let mut o = shaderc::CompileOptions::new().unwrap();
        o.set_source_language(shaderc::SourceLanguage::HLSL);
        o.set_auto_bind_uniforms(true);
        o.set_auto_map_locations(true);
        o.set_hlsl_functionality1(true);
        o.set_hlsl_io_mapping(true);
        o.set_optimization_level(shaderc::OptimizationLevel::Zero);
        if opengl {
            o.set_target_env(
                shaderc::TargetEnv::OpenGL,
                shaderc::EnvVersion::OpenGL4_5 as u32,
            );
            o.set_auto_combined_image_sampler(true);
        } else {
            o.set_target_env(
                shaderc::TargetEnv::Vulkan,
                shaderc::EnvVersion::Vulkan1_1 as u32,
            );
        }
        compiler
            .compile_into_spirv(src, kind, "t.hlsl", entry, Some(&o))
            .unwrap()
            .as_binary()
            .to_vec()
    };

    // 1) SV_VertexID / SV_InstanceID remap to OpenGL BuiltIn VertexId (5) / InstanceId (6).
    let proc_src = r#"
        struct v2g { float4 pos : POSITION; float4 col : COLOR0; };
        struct g2f { float4 pos : SV_POSITION; float4 col : COLOR0; };
        v2g vert(uint vid : SV_VertexID, uint iid : SV_InstanceID) {
            v2g o;
            o.pos = float4((float)vid, (float)iid, 0, 1);
            o.col = float4(1, 0, 0, 1);
            return o;
        }
        [maxvertexcount(3)]
        void geom(point v2g input[1], inout TriangleStream<g2f> stream) {
            g2f o; o.pos = input[0].pos; o.col = input[0].col;
            stream.Append(o); stream.Append(o); stream.Append(o);
        }
        float4 frag(g2f i) : SV_Target { return i.col; }
    "#;
    let vs_gl = compile(proc_src, shaderc::ShaderKind::Vertex, "vert", true);
    let gs_gl = compile(proc_src, shaderc::ShaderKind::Geometry, "geom", true);
    let fs_gl = compile(proc_src, shaderc::ShaderKind::Fragment, "frag", true);
    let fitted = fit_stages(
        (&vs_gl, "vert"),
        None,
        None,
        Some((&gs_gl, "geom")),
        (&fs_gl, "frag"),
        &HashMap::new(),
        &[],
        None,
        true,
    )
    .unwrap();
    let emitted_vs = ParsedStage::parse(
        StageKind::Vertex,
        "vert".into(),
        fitted.native_stages.unwrap().vertex.words,
    )
    .unwrap();
    assert!(
        emitted_vs
            .builtins
            .values()
            .any(|&b| b == builtin::VERTEX_ID)
    );
    assert!(
        emitted_vs
            .builtins
            .values()
            .any(|&b| b == builtin::INSTANCE_ID)
    );
    assert!(
        !emitted_vs
            .builtins
            .values()
            .any(|&b| b == builtin::VERTEX_INDEX)
    );
    assert!(
        !emitted_vs
            .builtins
            .values()
            .any(|&b| b == builtin::INSTANCE_INDEX)
    );

    // 2) Hull [partitioning("fractional_odd")] + [outputtopology("triangle_ccw")] override
    // Domain's default SpacingEqual / VertexOrderCw on both Vulkan and OpenGL.
    let tess_src = r#"
        struct sampler2D_f { Texture2D<float4> t; SamplerState s; };
        #define tex2Dlod(x, v) ((x).t.SampleLevel((x).s, (v).xy, (v).w))
        sampler2D_f _DispTex;
        struct CP { float4 pos : INTERNALTESSPOS; float2 uv : TEXCOORD0; };
        struct Factors { float edge[3] : SV_TessFactor; float inside : SV_InsideTessFactor; };
        struct d2f { float4 pos : SV_POSITION; float4 col : COLOR0; };
        CP vert(float4 p : POSITION, float2 uv : TEXCOORD0) { CP o; o.pos = p; o.uv = uv; return o; }
        Factors pc(InputPatch<CP, 3> p) {
            Factors f; f.edge[0]=2.5; f.edge[1]=2.5; f.edge[2]=2.5; f.inside=2.5; return f;
        }
        [domain("tri")]
        [partitioning("fractional_odd")]
        [outputtopology("triangle_ccw")]
        [patchconstantfunc("pc")]
        [outputcontrolpoints(3)]
        CP hull(InputPatch<CP, 3> p, uint id : SV_OutputControlPointID) { return p[id]; }
        [domain("tri")]
        d2f domain(Factors f, OutputPatch<CP, 3> p, float3 b : SV_DomainLocation) {
            d2f o;
            o.pos = p[0].pos * b.x + p[1].pos * b.y + p[2].pos * b.z;
            o.col = tex2Dlod(_DispTex, float4(p[0].uv, 0, 0));
            return o;
        }
        float4 frag(d2f i) : SV_Target { return i.col; }
    "#;
    for opengl in [false, true] {
        let vs = compile(tess_src, shaderc::ShaderKind::Vertex, "vert", opengl);
        let hs = compile(tess_src, shaderc::ShaderKind::TessControl, "hull", opengl);
        let ds = compile(
            tess_src,
            shaderc::ShaderKind::TessEvaluation,
            "domain",
            opengl,
        );
        let fs = compile(tess_src, shaderc::ShaderKind::Fragment, "frag", opengl);
        let compiled = fit_stages(
            (&vs, "vert"),
            Some((&hs, "hull", tess_src)),
            Some((&ds, "domain")),
            None,
            (&fs, "frag"),
            &HashMap::new(),
            &[],
            None,
            opengl,
        )
        .unwrap();
        assert_eq!(compiled.textures, vec!["_DispTex".to_string()]);
        let ns = compiled.native_stages.unwrap();
        assert_eq!(ns.patch_control_points, 3);
        let emitted_ds =
            ParsedStage::parse(StageKind::Domain, "domain".into(), ns.domain.unwrap().words)
                .unwrap();
        assert!(emitted_ds.exec_modes.contains(&exec_mode::TRIANGLES));
        assert!(
            emitted_ds
                .exec_modes
                .contains(&exec_mode::SPACING_FRACTIONAL_ODD)
        );
        let expected_winding = if opengl {
            exec_mode::VERTEX_ORDER_CW
        } else {
            exec_mode::VERTEX_ORDER_CCW
        };
        let unexpected_winding = if opengl {
            exec_mode::VERTEX_ORDER_CCW
        } else {
            exec_mode::VERTEX_ORDER_CW
        };
        assert!(emitted_ds.exec_modes.contains(&expected_winding));
        assert!(!emitted_ds.exec_modes.contains(&exec_mode::SPACING_EQUAL));
        assert!(!emitted_ds.exec_modes.contains(&unexpected_winding));
        assert!(
            !emitted_ds
                .patches
                .iter()
                .any(|id| emitted_ds.builtins.get(id) == Some(&builtin::TESS_COORD))
        );
        let emitted_hs =
            ParsedStage::parse(StageKind::Hull, "hull".into(), ns.hull.unwrap().words).unwrap();
        assert!(emitted_hs.exec_modes.contains(&exec_mode::OUTPUT_VERTICES));
        assert!(
            !emitted_hs
                .exec_modes
                .iter()
                .any(|&m| is_tess_eval_exec_mode(m))
        );
    }
}

#[test]
fn merges_shared_stage_uniforms_inline_and_comparison_samplers_uavs_and_geom_input() {
    let compiler = shaderc::Compiler::new().unwrap();
    let compile = |src: &str, kind: shaderc::ShaderKind, entry: &str, opengl: bool| -> Vec<u32> {
        let mut o = shaderc::CompileOptions::new().unwrap();
        o.set_source_language(shaderc::SourceLanguage::HLSL);
        o.set_auto_bind_uniforms(true);
        o.set_auto_map_locations(true);
        o.set_hlsl_functionality1(true);
        o.set_hlsl_io_mapping(true);
        o.set_optimization_level(shaderc::OptimizationLevel::Zero);
        if opengl {
            o.set_target_env(
                shaderc::TargetEnv::OpenGL,
                shaderc::EnvVersion::OpenGL4_5 as u32,
            );
            o.set_auto_combined_image_sampler(true);
        } else {
            o.set_target_env(
                shaderc::TargetEnv::Vulkan,
                shaderc::EnvVersion::Vulkan1_1 as u32,
            );
        }
        compiler
            .compile_into_spirv(src, kind, "r.hlsl", entry, Some(&o))
            .unwrap()
            .as_binary()
            .to_vec()
    };

    // 1) Differing $Globals per stage sharing `_Color`, plus inline sampler, comparison
    // sampler without "compare" in its name, write-only & read-write RWTexture2D, and
    // unnumbered RWStructuredBuffer.
    let src = r#"
        float4 _VsOnly;
        float4 _Color;
        float4 _FsOnly;
        Texture2D _Albedo;
        SamplerState sampler_linear_clamp;
        Texture2D _ShadowMap;
        SamplerComparisonState sampler_ShadowMap;
        RWStructuredBuffer<float4> _OutBuf;
        RWTexture2D<float4> _OutWoTex;
        RWTexture2D<float4> _OutRwTex;
        struct v2g { float4 pos : POSITION; float2 uv : TEXCOORD0; };
        struct g2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; float4 col : COLOR0; };
        v2g vert(float4 p : POSITION, float2 uv : TEXCOORD0) {
            v2g o;
            o.pos = p + _VsOnly + _Color;
            o.uv = uv;
            return o;
        }
        [maxvertexcount(3)]
        void geom(line v2g input[2], inout TriangleStream<g2f> stream) {
            for (int i = 0; i < 3; i++) {
                g2f o;
                o.pos = input[i % 2].pos;
                o.uv = input[i % 2].uv;
                o.col = _Color;
                stream.Append(o);
            }
        }
        float4 frag(g2f i) : SV_Target {
            float4 a = _Albedo.Sample(sampler_linear_clamp, i.uv);
            float sh = _ShadowMap.SampleCmpLevelZero(sampler_ShadowMap, i.uv, 0.5);
            _OutBuf[0] = i.col + _FsOnly;
            _OutWoTex[int2(0, 0)] = a;
            float4 prev = _OutRwTex[int2(0, 0)];
            _OutRwTex[int2(0, 0)] = prev + _Color;
            return (a * sh + _Color + _FsOnly);
        }
    "#;
    let vs = compile(src, shaderc::ShaderKind::Vertex, "vert", false);
    let gs = compile(src, shaderc::ShaderKind::Geometry, "geom", false);
    let fs = compile(src, shaderc::ShaderKind::Fragment, "frag", false);
    let compiled = fit_stages(
        (&vs, "vert"),
        None,
        None,
        Some((&gs, "geom")),
        (&fs, "frag"),
        &HashMap::new(),
        &[],
        None,
        false,
    )
    .unwrap();

    // Shared `_Color` appears exactly once in `uniforms` and at the same UBO offset in VS, GS, FS.
    let color_uniforms: Vec<_> = compiled
        .uniforms
        .iter()
        .filter(|u| u.name == "_Color")
        .collect();
    assert_eq!(
        color_uniforms.len(),
        1,
        "shared uniform must be deduplicated"
    );
    let expected_color_offset = color_uniforms[0].offset;
    let ns = compiled.native_stages.as_ref().unwrap();
    assert_eq!(ns.geometry_input, Some(GeometryInput::Lines));
    for (kind, spv) in [
        (StageKind::Vertex, &ns.vertex.words),
        (StageKind::Geometry, &ns.geometry.as_ref().unwrap().words),
        (StageKind::Fragment, &ns.fragment.words),
    ] {
        let parsed = ParsedStage::parse(kind, "ep".into(), spv.clone()).unwrap();
        let member = parsed
            .member_names
            .iter()
            .find(|&(_, name)| name == "_Color")
            .map(|(&key, _)| key)
            .expect("_Color member in stage UBO");
        assert_eq!(
            parsed.member_offsets.get(&member).copied(),
            Some(expected_color_offset),
            "stage {kind:?} must read `_Color` at the shared merged offset"
        );
    }

    // Inline sampler `sampler_linear_clamp` resolves its inline state.
    let inline_idx = compiled
        .textures
        .iter()
        .position(|t| t == "_linear_clamp")
        .expect("inline sampler slot");
    let inline_slot = compiled.texture_slots[inline_idx];
    assert!(inline_slot.sampler);
    assert_eq!(
        inline_slot.inline,
        Some(InlineSampler {
            filter: 1,
            wrap: [1, 1, 1],
            aniso: 1,
        })
    );

    // `SamplerComparisonState sampler_ShadowMap` merges into ONE comparison slot with `_ShadowMap`.
    let shadow_indices: Vec<_> = compiled
        .textures
        .iter()
        .enumerate()
        .filter(|&(_, t)| t == "_ShadowMap")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(
        shadow_indices.len(),
        1,
        "comparison image+sampler must share one slot"
    );
    let shadow_slot = compiled.texture_slots[shadow_indices[0]];
    assert!(shadow_slot.comparison);
    assert!(shadow_slot.sampler);
    assert_eq!(shadow_slot.sample, SampleKind::Depth);

    // UAVs: unnumbered buffer + two RWTextures auto-assign non-colliding registers >= 1,
    // PascalCase storage format names, and accurate write_only detection.
    assert_eq!(compiled.buffers.len(), 1);
    assert_eq!(compiled.buffers[0].register, Some(1));
    assert_eq!(compiled.storage_textures.len(), 2);
    let wo = compiled
        .storage_textures
        .iter()
        .find(|s| s.name == "_OutWoTex")
        .unwrap();
    let rw = compiled
        .storage_textures
        .iter()
        .find(|s| s.name == "_OutRwTex")
        .unwrap();
    assert!(wo.write_only, "write-only RWTexture must be detected");
    assert!(!rw.write_only, "read-write RWTexture must be detected");
    assert_eq!(wo.format, "Rgba32Float");
    assert_eq!(rw.format, "Rgba32Float");
    assert_ne!(wo.register, rw.register);
    assert!(wo.register >= 2 && rw.register >= 2);

    // Bracket anchor in `parse_hull_tess_modes`: non-attribute identifiers do not falsely match.
    let (d, sp, w) = parse_hull_tess_modes(
        "float my_domain(string s) { return my_domain(\"quad\"); }\n\
         [ domain(\"tri\") ] [outputtopology(\"triangle_ccw\")]",
    );
    assert_eq!(d, Some(exec_mode::TRIANGLES));
    assert_eq!(sp, None);
    assert_eq!(w, Some(exec_mode::VERTEX_ORDER_CCW));

    // Storage format names match PascalCase wgpu StorageFormat names.
    assert_eq!(storage_format_name(1), "Rgba32Float");
    assert_eq!(storage_format_name(2), "Rgba16Float");
    assert_eq!(storage_format_name(3), "R32Float");
    assert_eq!(storage_format_name(4), "Rgba8Unorm");
    assert_eq!(storage_format_name(8), "Rg11b10Ufloat");
    assert_eq!(storage_format_name(11), "Rgb10a2Unorm");
    assert_eq!(storage_format_name(33), "R32Uint");
}

#[test]
fn named_cbuffer_compare_texture_and_inline_sampler_rules() {
    let compiler = shaderc::Compiler::new().unwrap();
    let compile = |src: &str, kind: shaderc::ShaderKind, entry: &str| -> Vec<u32> {
        let mut o = shaderc::CompileOptions::new().unwrap();
        o.set_source_language(shaderc::SourceLanguage::HLSL);
        o.set_auto_bind_uniforms(true);
        o.set_auto_map_locations(true);
        o.set_hlsl_functionality1(true);
        o.set_hlsl_io_mapping(true);
        o.set_optimization_level(shaderc::OptimizationLevel::Zero);
        o.set_target_env(
            shaderc::TargetEnv::Vulkan,
            shaderc::EnvVersion::Vulkan1_1 as u32,
        );
        compiler
            .compile_into_spirv(src, kind, "test.hlsl", entry, Some(&o))
            .unwrap()
            .as_binary()
            .to_vec()
    };

    let source = r#"
cbuffer MyBuf {
float _A;
float _B;
};
float4 _LooseColor;
Texture2D _CompareTex;
SamplerState sampler_CompareTex;

struct v2g { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
struct g2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };

v2g vert(float4 v : POSITION, float2 uv : TEXCOORD0) {
v2g o;
o.pos = v + float4(_A, _B, 0, 0) + _LooseColor * 0.01;
o.uv = uv;
return o;
}

[maxvertexcount(3)]
void geom(triangle v2g inp[3], inout TriangleStream<g2f> stream) {
for (int i = 0; i < 3; i++) {
    g2f o;
    o.pos = inp[i].pos + float4(_B, _A, 0, 0);
    o.uv = inp[i].uv;
    stream.Append(o);
}
}

float4 frag(g2f i) : SV_Target {
return _CompareTex.Sample(sampler_CompareTex, i.uv) * _LooseColor + float4(_A, _B, 0, 0);
}
"#;
    let strict_rule = unbound_graphics::NamedSamplers {
        per_stage: false,
        refuses_misspelt_inline: true,
    };
    let vs = compile(source, shaderc::ShaderKind::Vertex, "vert");
    let gs = compile(source, shaderc::ShaderKind::Geometry, "geom");
    let fs = compile(source, shaderc::ShaderKind::Fragment, "frag");
    let compiled = fit_stages(
        (&vs, "vert"),
        None,
        None,
        Some((&gs, "geom")),
        (&fs, "frag"),
        &HashMap::new(),
        &[],
        Some(strict_rule),
        false,
    )
    .expect("named cbuffer + _CompareTex compile");

    // 1) Named cbuffer `MyBuf` stays distinct from `$Global` and keeps packed offsets [0, 4].
    let my_buf = compiled
        .blocks
        .iter()
        .find(|b| b.name == "MyBuf")
        .expect("MyBuf preserved in compiled.blocks");
    assert!(
        compiled.blocks.iter().any(|b| b.name == "$Global"),
        "loose globals stay in $Global: {:?}",
        compiled.blocks
    );
    let u_a = compiled
        .uniforms
        .iter()
        .find(|u| u.name == "_A")
        .expect("_A uniform");
    let u_b = compiled
        .uniforms
        .iter()
        .find(|u| u.name == "_B")
        .expect("_B uniform");
    assert_eq!(u_a.offset - my_buf.offset, 0);
    assert_eq!(u_b.offset - my_buf.offset, 4);

    // 2) Ordinary `_CompareTex` + `sampler_CompareTex` merge into one non-comparison slot.
    let cmp_indices: Vec<_> = compiled
        .textures
        .iter()
        .enumerate()
        .filter(|&(_, t)| t == "_CompareTex")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(
        cmp_indices.len(),
        1,
        "_CompareTex and sampler_CompareTex must merge into one slot: {:?}",
        compiled.textures
    );
    let cmp_slot = compiled.texture_slots[cmp_indices[0]];
    assert!(!cmp_slot.comparison);
    assert!(cmp_slot.sampler);
    assert_eq!(cmp_slot.sample, SampleKind::Float);
    assert_eq!(cmp_slot.inline, None);

    // 3) Misspelt inline samplers: strict Vulkan rejects `sampler_PointLinearClamp`,
    // while lenient mode accepts `my_point_clamp_aniso3_sampler`.
    let make_inline_source = |sampler_name: &str| {
        format!(
            r#"
Texture2D _Tex;
SamplerState {sampler_name};
struct v2g {{ float4 pos : SV_POSITION; float2 uv : TEXCOORD0; }};
v2g vert(float4 v : POSITION, float2 uv : TEXCOORD0) {{
v2g o; o.pos = v; o.uv = uv; return o;
}}
[maxvertexcount(3)]
void geom(triangle v2g inp[3], inout TriangleStream<v2g> stream) {{
for (int i = 0; i < 3; i++) stream.Append(inp[i]);
}}
float4 frag(v2g i) : SV_Target {{
return _Tex.Sample({sampler_name}, i.uv);
}}
"#
        )
    };

    let strict_src = make_inline_source("sampler_PointLinearClamp");
    let s_vs = compile(&strict_src, shaderc::ShaderKind::Vertex, "vert");
    let s_gs = compile(&strict_src, shaderc::ShaderKind::Geometry, "geom");
    let s_fs = compile(&strict_src, shaderc::ShaderKind::Fragment, "frag");
    let strict_err = fit_stages(
        (&s_vs, "vert"),
        None,
        None,
        Some((&s_gs, "geom")),
        (&s_fs, "frag"),
        &HashMap::new(),
        &[],
        Some(strict_rule),
        false,
    );
    assert!(
        strict_err.is_err(),
        "Vulkan strict named_samplers must reject misspelt inline sampler"
    );

    let lenient_src = make_inline_source("my_point_clamp_aniso3_sampler");
    let l_vs = compile(&lenient_src, shaderc::ShaderKind::Vertex, "vert");
    let l_gs = compile(&lenient_src, shaderc::ShaderKind::Geometry, "geom");
    let l_fs = compile(&lenient_src, shaderc::ShaderKind::Fragment, "frag");
    let lenient_rule = unbound_graphics::NamedSamplers {
        per_stage: false,
        refuses_misspelt_inline: false,
    };
    let lenient_compiled = fit_stages(
        (&l_vs, "vert"),
        None,
        None,
        Some((&l_gs, "geom")),
        (&l_fs, "frag"),
        &HashMap::new(),
        &[],
        Some(lenient_rule),
        false,
    )
    .expect("lenient named_samplers must accept my_point_clamp_aniso3_sampler");
    let idx = lenient_compiled
        .textures
        .iter()
        .position(|t| t == "my_point_clamp_aniso3_sampler")
        .expect("lenient inline sampler slot");
    assert_eq!(
        lenient_compiled.texture_slots[idx].inline,
        Some(InlineSampler {
            filter: 0,
            wrap: [1, 1, 1],
            aniso: 1,
        })
    );
}

#[test]
fn specializes_storage_image_formats_and_widens_narrow_image_writes() {
    // Round-trip every SPIR-V ImageFormat 1..=39 through name <-> (spv_fmt, scalar).
    for fmt in 1..=39u32 {
        let name = storage_format_name(fmt);
        let (roundtrip, _) = spv_storage_format(name)
            .unwrap_or_else(|| panic!("missing inverse mapping for format {fmt} ({name})"));
        assert_eq!(roundtrip, fmt, "format {fmt} ({name}) round-trip mismatch");
    }

    let compiler = shaderc::Compiler::new().unwrap();
    let compile = |src: &str, kind: shaderc::ShaderKind, entry: &str, opengl: bool| -> Vec<u32> {
        let mut o = shaderc::CompileOptions::new().unwrap();
        o.set_source_language(shaderc::SourceLanguage::HLSL);
        o.set_auto_bind_uniforms(true);
        o.set_auto_map_locations(true);
        o.set_hlsl_functionality1(true);
        o.set_hlsl_io_mapping(true);
        o.set_optimization_level(shaderc::OptimizationLevel::Zero);
        if opengl {
            o.set_target_env(
                shaderc::TargetEnv::OpenGL,
                shaderc::EnvVersion::OpenGL4_5 as u32,
            );
            o.set_auto_combined_image_sampler(true);
        } else {
            o.set_target_env(
                shaderc::TargetEnv::Vulkan,
                shaderc::EnvVersion::Vulkan1_1 as u32,
            );
        }
        compiler
            .compile_into_spirv(src, kind, "vox.hlsl", entry, Some(&o))
            .unwrap()
            .as_binary()
            .to_vec()
    };

    // 1) Single RWTexture3D<float> : register(u4) specialized to Rgba16Float (APV voxelizer
    // pattern): OpTypeImage must become Rgba16f (2) and scalar OpImageWrite must widen to
    // vec4 via OpCompositeConstruct (v.xxxx) on both OpenGL Core and Vulkan.
    let vox_src = r#"
RWTexture3D<float> _Output : register(u4);
struct v2g { float4 vertex : SV_POSITION; float3 pos01 : TEXCOORD0; };
v2g vert(float4 v : POSITION) {
v2g o;
o.vertex = v;
o.pos01 = v.xyz * 0.5 + 0.5;
return o;
}
[maxvertexcount(3)]
void geom(triangle v2g inp[3], inout TriangleStream<v2g> stream) {
for (int i = 0; i < 3; i++) stream.Append(inp[i]);
}
float4 frag(v2g i) : SV_Target {
_Output[uint3(i.pos01 * 4.0)] = 1.0;
return float4(i.pos01, 1.0);
}
"#;
    let mut regs = HashMap::new();
    regs.insert("_Output".to_string(), 4);
    for opengl in [false, true] {
        let vs = compile(vox_src, shaderc::ShaderKind::Vertex, "vert", opengl);
        let gs = compile(vox_src, shaderc::ShaderKind::Geometry, "geom", opengl);
        let fs = compile(vox_src, shaderc::ShaderKind::Fragment, "frag", opengl);
        let compiled = fit_stages(
            (&vs, "vert"),
            None,
            None,
            Some((&gs, "geom")),
            (&fs, "frag"),
            &regs,
            &[(4, "Rgba16Float".to_string())],
            None,
            opengl,
        )
        .unwrap();
        assert_eq!(compiled.storage_textures.len(), 1);
        assert_eq!(compiled.storage_textures[0].format, "Rgba16Float");
        let fs_words = &compiled.native_stages.as_ref().unwrap().fragment.words;
        let parsed =
            ParsedStage::parse(StageKind::Fragment, "frag".into(), fs_words.clone()).unwrap();
        let img_fmt = parsed
            .types
            .values()
            .find_map(|t| match *t {
                SpvType::Image {
                    sampled: 2, format, ..
                } => Some(format),
                _ => None,
            })
            .expect("storage OpTypeImage");
        assert_eq!(
            img_fmt, 2,
            "opengl={opengl}: OpTypeImage format must be specialized to Rgba16f (2)"
        );
        // Verify OpImageWrite writes a 4-component float vector built by OpCompositeConstruct.
        let list = spirv::instructions(fs_words).unwrap();
        let mut val_type: HashMap<u32, u32> = HashMap::new();
        let mut construct_ids: HashSet<u32> = HashSet::new();
        let mut write_texel = None;
        for &(at, count) in &list {
            let inst = &fs_words[at..at + count];
            let op = inst[0] & 0xffff;
            if op == spv_op::COMPOSITE_CONSTRUCT && count == 7 {
                construct_ids.insert(inst[2]);
                val_type.insert(inst[2], inst[1]);
            } else if op == spv_op::IMAGE_WRITE && count >= 4 {
                write_texel = Some(inst[3]);
            } else if !matches!(op, 0..=40 | 54 | 56 | 59 | 62..=64 | 71..=76 | 99) && count >= 3 {
                val_type.insert(inst[2], inst[1]);
            }
        }
        let texel = write_texel.expect("OpImageWrite");
        assert!(
            construct_ids.contains(&texel),
            "opengl={opengl}: scalar OpImageWrite texel must be widened via OpCompositeConstruct"
        );
        let texel_ty = val_type[&texel];
        assert!(
            matches!(
                parsed.types.get(&texel_ty),
                Some(SpvType::Vector { count: 4, .. })
            ),
            "opengl={opengl}: widened OpImageWrite texel must be vec4"
        );
    }

    // 2) Two RWTexture2D<float> globals sharing one OpTypeImage specialized to distinct
    // formats (Rgba16Float + extended R16Float), plus RWTexture2D<float2> (.xyxx),
    // RWTexture2D<float3> (.xyzx), RWTexture2D<uint> (.xxxx into Rgba32Uint), and a
    // RWTexture2D<float4> control (no redundant shuffle/construct).
    let multi_src = r#"
RWTexture2D<float> _OutA : register(u1);
RWTexture2D<float> _OutB : register(u2);
RWTexture2D<float2> _Out2 : register(u3);
RWTexture2D<float3> _Out3 : register(u4);
RWTexture2D<uint> _OutU : register(u5);
RWTexture2D<float4> _Out4 : register(u6);
float4 _Val;
uint _UVal;
struct v2g { float4 vertex : SV_POSITION; };
v2g vert(float4 v : POSITION) { v2g o; o.vertex = v; return o; }
[maxvertexcount(3)]
void geom(triangle v2g inp[3], inout TriangleStream<v2g> stream) {
for (int i = 0; i < 3; i++) stream.Append(inp[i]);
}
float4 frag(v2g i) : SV_Target {
_OutA[uint2(0, 0)] = _Val.x;
_OutB[uint2(0, 0)] = _Val.y;
_Out2[uint2(0, 0)] = _Val.xy;
_Out3[uint2(0, 0)] = _Val.xyz;
_OutU[uint2(0, 0)] = _UVal;
_Out4[uint2(0, 0)] = _Val;
return _Val;
}
"#;
    let mut multi_regs = HashMap::new();
    for (name, reg) in [
        ("_OutA", 1),
        ("_OutB", 2),
        ("_Out2", 3),
        ("_Out3", 4),
        ("_OutU", 5),
        ("_Out4", 6),
    ] {
        multi_regs.insert(name.to_string(), reg);
    }
    let vs = compile(multi_src, shaderc::ShaderKind::Vertex, "vert", false);
    let gs = compile(multi_src, shaderc::ShaderKind::Geometry, "geom", false);
    let fs = compile(multi_src, shaderc::ShaderKind::Fragment, "frag", false);
    let compiled = fit_stages(
        (&vs, "vert"),
        None,
        None,
        Some((&gs, "geom")),
        (&fs, "frag"),
        &multi_regs,
        &[
            (1, "Rgba16Float".to_string()),
            (2, "R16Float".to_string()),
            (3, "Rgba16Float".to_string()),
            (4, "Rgba16Float".to_string()),
            (5, "Rgba32Uint".to_string()),
            (6, "Rgba16Float".to_string()),
        ],
        None,
        false,
    )
    .unwrap();
    let fs_words = &compiled.native_stages.as_ref().unwrap().fragment.words;
    let parsed = ParsedStage::parse(StageKind::Fragment, "frag".into(), fs_words.clone()).unwrap();
    let var_fmt = |name: &str| -> u32 {
        let &(var_id, ptr_ty, _) = parsed
            .variables
            .iter()
            .find(|&&(id, _, _)| parsed.names.get(&id).map(String::as_str) == Some(name))
            .unwrap_or_else(|| panic!("missing variable {name}"));
        let _ = var_id;
        let img_ty = parsed.pointee(ptr_ty).unwrap();
        match parsed.types.get(&img_ty) {
            Some(&SpvType::Image { format, .. }) => format,
            other => panic!("unexpected image type for {name}: {other:?}"),
        }
    };
    assert_eq!(var_fmt("_OutA"), 2, "_OutA must specialize to Rgba16f (2)");
    assert_eq!(var_fmt("_OutB"), 9, "_OutB must clone to R16f (9)");
    assert_eq!(var_fmt("_Out2"), 2, "_Out2 must specialize to Rgba16f (2)");
    assert_eq!(var_fmt("_Out3"), 2, "_Out3 must specialize to Rgba16f (2)");
    assert_eq!(
        var_fmt("_OutU"),
        30,
        "_OutU must specialize to Rgba32ui (30)"
    );
    assert_eq!(var_fmt("_Out4"), 2, "_Out4 must specialize to Rgba16f (2)");

    // R16Float (9) requires OpCapability StorageImageExtendedFormats (42).
    let list = spirv::instructions(fs_words).unwrap();
    let has_ext_cap = list.iter().any(|&(at, count)| {
        let inst = &fs_words[at..at + count];
        (inst[0] & 0xffff) == spv_op::CAPABILITY
            && count >= 2
            && inst[1] == cap::STORAGE_IMAGE_EXTENDED_FORMATS
    });
    assert!(
        has_ext_cap,
        "specializing to R16Float must emit OpCapability StorageImageExtendedFormats"
    );
    // Verify exact shuffle masks: .xyxx (0,1,0,0) for float2 and .xyzx (0,1,2,0) for float3.
    let shuffles: Vec<[u32; 4]> = list
        .iter()
        .filter_map(|&(at, count)| {
            let inst = &fs_words[at..at + count];
            ((inst[0] & 0xffff) == spv_op::VECTOR_SHUFFLE && count == 9)
                .then(|| [inst[5], inst[6], inst[7], inst[8]])
        })
        .collect();
    assert!(
        shuffles.contains(&[0, 1, 0, 0]),
        "expected .xyxx shuffle for float2 store, got {shuffles:?}"
    );
    assert!(
        shuffles.contains(&[0, 1, 2, 0]),
        "expected .xyzx shuffle for float3 store, got {shuffles:?}"
    );
    // 3) OpExtInst results (saturate/abs -> GLSL.std.450 FClamp/FAbs) written directly to
    // narrow RWTexture2D<float> / RWTexture2D<float2> must also widen to vec4.
    let ext_src = r#"
RWTexture2D<float> _OutExt1 : register(u1);
RWTexture2D<float2> _OutExt2 : register(u2);
float4 _Val;
struct v2g { float4 vertex : SV_POSITION; };
v2g vert(float4 v : POSITION) { v2g o; o.vertex = v; return o; }
[maxvertexcount(3)]
void geom(triangle v2g inp[3], inout TriangleStream<v2g> stream) {
for (int i = 0; i < 3; i++) stream.Append(inp[i]);
}
float4 frag(v2g i) : SV_Target {
_OutExt1[uint2(0, 0)] = saturate(_Val.x);
_OutExt2[uint2(0, 0)] = abs(_Val.xy);
return _Val;
}
"#;
    let mut ext_regs = HashMap::new();
    ext_regs.insert("_OutExt1".to_string(), 1);
    ext_regs.insert("_OutExt2".to_string(), 2);
    let vs_e = compile(ext_src, shaderc::ShaderKind::Vertex, "vert", false);
    let gs_e = compile(ext_src, shaderc::ShaderKind::Geometry, "geom", false);
    let fs_e = compile(ext_src, shaderc::ShaderKind::Fragment, "frag", false);
    let ext_compiled = fit_stages(
        (&vs_e, "vert"),
        None,
        None,
        Some((&gs_e, "geom")),
        (&fs_e, "frag"),
        &ext_regs,
        &[
            (1, "Rgba16Float".to_string()),
            (2, "Rgba16Float".to_string()),
        ],
        None,
        false,
    )
    .unwrap();
    let ext_words = &ext_compiled.native_stages.as_ref().unwrap().fragment.words;
    let ext_list = spirv::instructions(ext_words).unwrap();
    let mut ext_inst_ids: HashSet<u32> = HashSet::new();
    let mut ext_construct_from_ext = false;
    let mut ext_shuffle_from_ext = false;
    let mut ext_write_texels: Vec<u32> = Vec::new();
    let mut construct_res: HashSet<u32> = HashSet::new();
    let mut shuffle_res: HashSet<u32> = HashSet::new();
    for &(at, count) in &ext_list {
        let inst = &ext_words[at..at + count];
        let op = inst[0] & 0xffff;
        if op == spv_op::EXT_INST && count >= 5 {
            ext_inst_ids.insert(inst[2]);
        } else if op == spv_op::COMPOSITE_CONSTRUCT && count == 7 {
            construct_res.insert(inst[2]);
            if ext_inst_ids.contains(&inst[3]) {
                ext_construct_from_ext = true;
            }
        } else if op == spv_op::VECTOR_SHUFFLE
            && count == 9
            && [inst[5], inst[6], inst[7], inst[8]] == [0, 1, 0, 0]
        {
            shuffle_res.insert(inst[2]);
            if ext_inst_ids.contains(&inst[3]) {
                ext_shuffle_from_ext = true;
            }
        } else if op == spv_op::IMAGE_WRITE && count >= 4 {
            ext_write_texels.push(inst[3]);
        }
    }
    assert!(
        !ext_inst_ids.is_empty(),
        "test control: saturate/abs must emit OpExtInst in SPIR-V"
    );
    assert!(
        ext_construct_from_ext,
        "scalar OpExtInst result must widen via OpCompositeConstruct"
    );
    assert!(
        ext_shuffle_from_ext,
        "float2 OpExtInst result must widen via OpVectorShuffle [0, 1, 0, 0]"
    );
    assert_eq!(ext_write_texels.len(), 2);
    assert!(
        ext_write_texels
            .iter()
            .all(|t| construct_res.contains(t) || shuffle_res.contains(t)),
        "both OpImageWrite texels from OpExtInst must be widened: {ext_write_texels:?}"
    );

    // 4) Passing an RWTexture to a helper function fails loudly (matching `compute.rs`), and
    // indirect use of a cloned storage image variable fails loudly rather than emitting
    // type-mismatched SPIR-V. (shaderc's HLSL legalizer inlines simple HLSL helpers, so test
    // both guards directly on SPIR-V emitted with an uninlined OpFunctionParameter /
    // OpCopyObject.)
    {
        let mut fn_stage =
            ParsedStage::parse(StageKind::Fragment, "frag".into(), fs_e.clone()).unwrap();
        let &(var_id, ptr_ty, _) = fn_stage
            .variables
            .iter()
            .find(|&&(id, _, _)| fn_stage.names.get(&id).map(String::as_str) == Some("_OutExt1"))
            .unwrap();
        let _ = var_id;
        let void_ty = fn_stage
            .types
            .iter()
            .find_map(|(&id, ty)| matches!(ty, SpvType::Void).then_some(id))
            .unwrap();
        let b = fn_stage.words[3];
        let helper_fn_ty = b;
        let helper_fn_id = b + 1;
        let helper_param_id = b + 2;
        let helper_label = b + 3;
        fn_stage.words[3] = b + 4;
        // Insert OpTypeFunction before the first OpFunction, and append a helper function with
        // OpFunctionParameter taking a pointer to the storage OpTypeImage.
        let first_fn_at = spirv::instructions(&fn_stage.words)
            .unwrap()
            .into_iter()
            .find(|&(at, _)| (fn_stage.words[at] & 0xffff) == spv_op::FUNCTION)
            .unwrap()
            .0;
        let mut patched = Vec::with_capacity(fn_stage.words.len() + 20);
        patched.extend_from_slice(&fn_stage.words[..first_fn_at]);
        patched.extend_from_slice(&[(4 << 16) | 33, helper_fn_ty, void_ty, ptr_ty]); // OpTypeFunction
        patched.extend_from_slice(&fn_stage.words[first_fn_at..]);
        patched.extend_from_slice(&[
            (5 << 16) | spv_op::FUNCTION,
            void_ty,
            helper_fn_id,
            0,
            helper_fn_ty,
            (3 << 16) | spv_op::FUNCTION_PARAMETER,
            ptr_ty,
            helper_param_id,
            (2 << 16) | spv_op::LABEL,
            helper_label,
            (1 << 16) | spv_op::RETURN,
            (1 << 16) | spv_op::FUNCTION_END,
        ]);
        let parsed_fn = ParsedStage::parse(StageKind::Fragment, "frag".into(), patched).unwrap();
        let fn_err = parsed_fn
            .emit(false)
            .expect_err("OpFunctionParameter with storage image type must fail loudly");
        assert!(
            format!("{fn_err:#}").contains("RW textures passed to functions are not supported"),
            "unexpected error: {fn_err:#}"
        );

        // Indirect use (OpCopyObject) of a storage image variable whose shared OpTypeImage
        // must be cloned to a distinct format fails loudly.
        let mut ind_stage =
            ParsedStage::parse(StageKind::Fragment, "frag".into(), fs.clone()).unwrap();
        let &(out_a_id, out_a_ptr_ty, _) = ind_stage
            .variables
            .iter()
            .find(|&&(id, _, _)| ind_stage.names.get(&id).map(String::as_str) == Some("_OutA"))
            .unwrap();
        let &(out_b_id, _, _) = ind_stage
            .variables
            .iter()
            .find(|&&(id, _, _)| ind_stage.names.get(&id).map(String::as_str) == Some("_OutB"))
            .unwrap();
        let copy_id = ind_stage.words[3];
        ind_stage.words[3] = copy_id + 1;
        let first_label_end = spirv::instructions(&ind_stage.words)
            .unwrap()
            .into_iter()
            .find(|&(at, _)| (ind_stage.words[at] & 0xffff) == spv_op::LABEL)
            .map(|(at, count)| at + count)
            .unwrap();
        let mut ind_words = Vec::with_capacity(ind_stage.words.len() + 4);
        ind_words.extend_from_slice(&ind_stage.words[..first_label_end]);
        ind_words.extend_from_slice(&[
            (4 << 16) | spv_op::COPY_OBJECT,
            out_a_ptr_ty,
            copy_id,
            out_a_id,
        ]);
        ind_words.extend_from_slice(&ind_stage.words[first_label_end..]);
        let mut parsed_ind =
            ParsedStage::parse(StageKind::Fragment, "frag".into(), ind_words).unwrap();
        parsed_ind.storage_image_formats.insert(out_a_id, 2); // Rgba16f
        parsed_ind.storage_image_formats.insert(out_b_id, 9); // R16f
        let ind_err = parsed_ind
            .emit(false)
            .expect_err("indirect use of cloned storage image variable must fail loudly");
        assert!(
            format!("{ind_err:#}").contains("cannot be specialized to a distinct format"),
            "unexpected error: {ind_err:#}"
        );
    }

    // 5) Controls: mismatched scalar kind (Uint format on RWTexture3D<float>) and unrecognized
    // format name both keep BOTH StorageTextureSlot.format ("R32Float") and OpTypeImage (3)
    // in sync rather than letting bind-group layout and SPIR-V diverge.
    for bad_fmt in ["Rgba32Uint", "BogusFormat"] {
        let vs_c = compile(vox_src, shaderc::ShaderKind::Vertex, "vert", false);
        let gs_c = compile(vox_src, shaderc::ShaderKind::Geometry, "geom", false);
        let fs_c = compile(vox_src, shaderc::ShaderKind::Fragment, "frag", false);
        let fallback = fit_stages(
            (&vs_c, "vert"),
            None,
            None,
            Some((&gs_c, "geom")),
            (&fs_c, "frag"),
            &regs,
            &[(4, bad_fmt.to_string())],
            None,
            false,
        )
        .unwrap();
        assert_eq!(
            fallback.storage_textures[0].format, "R32Float",
            "{bad_fmt}: StorageTextureSlot.format must fall back to R32Float"
        );
        let parsed_m = ParsedStage::parse(
            StageKind::Fragment,
            "frag".into(),
            fallback.native_stages.unwrap().fragment.words,
        )
        .unwrap();
        let kept_fmt = parsed_m
            .types
            .values()
            .find_map(|t| match *t {
                SpvType::Image {
                    sampled: 2, format, ..
                } => Some(format),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            kept_fmt, 3,
            "{bad_fmt}: OpTypeImage must stay R32f (3) to match StorageTextureSlot.format"
        );
    }
}
