use super::buffer_members;

/// glslang (as the compiler runs it) on a vertex program.
fn compiles(source: &str) -> Result<(), String> {
    let compiler = shaderc::Compiler::new().unwrap();
    let mut o = shaderc::CompileOptions::new().unwrap();
    o.set_source_language(shaderc::SourceLanguage::HLSL);
    o.set_auto_bind_uniforms(true);
    o.set_hlsl_functionality1(true);
    o.set_target_env(
        shaderc::TargetEnv::Vulkan,
        shaderc::EnvVersion::Vulkan1_1 as u32,
    );
    compiler
        .compile_into_spirv(source, shaderc::ShaderKind::Vertex, "t", "main", Some(&o))
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// URP's Adaptive Probe Volume resources: a struct holding a structured buffer and a texture,
/// filled from globals and read by another function.
const APV: &str = "StructuredBuffer<int> _APVResIndex;\n\
    Texture3D _APVResL0;\n\
    SamplerState s_linear_clamp_sampler;\n\
    struct APVResources\n{\n StructuredBuffer < int > index;\n Texture3D L0;\n};\n\
    struct Other { int index; };\n\
    APVResources FillAPVResources()\n{\n APVResources apvRes;\n apvRes.index = _APVResIndex;\n apvRes.L0 = _APVResL0;\n return apvRes;\n}\n\
    float Sample(APVResources apvRes, float3 uvw, Other other)\n{\n \
    return apvRes.L0.SampleLevel(s_linear_clamp_sampler, uvw, 0).x + apvRes . index[other.index];\n}\n\
    float4 main(float4 p : POSITION) : SV_Position\n{\n Other o; o.index = 2;\n \
    APVResources r = FillAPVResources();\n return float4(Sample(r, p.xyz, o), 0, 0, 1);\n}\n";

#[test]
fn a_buffer_member_given_one_global_is_that_global() {
    assert!(
        compiles(APV).is_err(),
        "glslang holds no buffer in a struct"
    );
    let fixed = buffer_members(APV);
    assert!(
        !fixed.contains("StructuredBuffer < int > index;"),
        "{fixed}"
    );
    assert!(!fixed.contains("apvRes.index = _APVResIndex;"), "{fixed}");
    assert!(fixed.contains("_APVResIndex[other.index]"), "{fixed}");
    // The texture member and the other struct's `index` are left alone.
    assert!(fixed.contains("apvRes.L0 = _APVResL0;"), "{fixed}");
    assert!(fixed.contains("o.index = 2;"), "{fixed}");
    compiles(&fixed).unwrap();
}

#[test]
fn a_write_that_is_a_statement_body_leaves_an_empty_one() {
    let guarded = APV.replace(
        " apvRes.index = _APVResIndex;\n apvRes.L0 = _APVResL0;",
        " if (_APVResL0.Load(int4(0, 0, 0, 0)).x > 0) apvRes.index = _APVResIndex;\n apvRes.L0 = _APVResL0;",
    );
    assert_ne!(guarded, APV);
    let fixed = buffer_members(&guarded);
    // The texture assignment stays unconditional.
    assert!(fixed.contains(") ;\n apvRes.L0 = _APVResL0;"), "{fixed}");
    compiles(&fixed).unwrap();
}

#[test]
fn a_member_given_two_globals_is_left_for_glslang_to_report() {
    let two = APV
        .replace(
            "StructuredBuffer<int> _APVResIndex;",
            "StructuredBuffer<int> _APVResIndex;\nStructuredBuffer<int> _Other;",
        )
        .replace(
            "return float4(",
            "APVResources s = r; s.index = _Other;\n return float4(",
        );
    assert_eq!(buffer_members(&two), two);
    assert!(compiles(&two).is_err());
}

#[test]
fn a_member_given_a_non_global_is_left_alone() {
    let local = APV.replace(
        "apvRes.index = _APVResIndex;",
        "apvRes.index = Pick(_APVResIndex);",
    );
    assert_eq!(buffer_members(&local), local);
}

#[test]
fn a_struct_left_without_members_keeps_one() {
    let only = "StructuredBuffer<float> _B;\nstruct R { StructuredBuffer<float> b; };\n\
        float4 main(float4 p : POSITION) : SV_Position { R r; r.b = _B; return float4(r.b[0], 0, 0, 1); }";
    let fixed = buffer_members(only);
    assert!(
        fixed.contains("struct R { int unbound_no_members; }"),
        "{fixed}"
    );
    assert!(fixed.contains("float4(_B[0], 0, 0, 1)"), "{fixed}");
    compiles(&fixed).unwrap();
}

#[test]
fn programs_without_buffer_members_are_unchanged() {
    let plain = "StructuredBuffer<float> _B;\nstruct R { float x; };\nfloat4 main() : SV_Position { return _B[0]; }";
    assert_eq!(buffer_members(plain), plain);
}

#[test]
fn rw_texture_struct_members_resolve_to_globals_and_drop_unused_fields() {
    let src = "RWTexture3D<float4> _Out_L0;\n\
        RWTexture3D<float4> _Out_L1;\n\
        struct APVResourcesRW {\n\
            RWTexture3D<float4> L0;\n\
            RWTexture3D<float4> L1;\n\
            RWTexture3D<float4> UnusedL2;\n\
        };\n\
        void Store(APVResourcesRW r, int3 loc, float4 v) {\n\
            r.L0[loc].rgba = v;\n\
            r.L1[loc].rgba = v;\n\
        }\n\
        [numthreads(4, 4, 4)]\n\
        void CSMain(uint3 id : SV_DispatchThreadID) {\n\
            APVResourcesRW outRes;\n\
            outRes.L0 = _Out_L0;\n\
            outRes.L1 = _Out_L1;\n\
            Store(outRes, int3(id), float4(1, 2, 3, 4));\n\
        }\n";
    assert!(super::has_rw_texture_member(src));
    let fixed = buffer_members(src);
    assert!(
        fixed.contains("struct APVResourcesRW { int unbound_no_members;"),
        "{fixed}"
    );
    assert!(fixed.contains("_Out_L0[loc].rgba = v;"), "{fixed}");
    assert!(fixed.contains("_Out_L1[loc].rgba = v;"), "{fixed}");
    assert!(!fixed.contains("UnusedL2"), "{fixed}");
}

#[test]
fn comma_separated_struct_locals_detect_multiple_global_assignments() {
    let src = "RWTexture3D<float4> _A;\n\
        RWTexture3D<float4> _B;\n\
        struct S { RWTexture3D<float4> tex; };\n\
        void Write(S s, int3 p) { s.tex[p] = float4(1, 0, 0, 1); }\n\
        [numthreads(1, 1, 1)]\n\
        void CSMain(uint3 id : SV_DispatchThreadID) {\n\
            S a, b;\n\
            a.tex = _A;\n\
            b.tex = _B;\n\
            Write(a, int3(id));\n\
            Write(b, int3(id));\n\
        }\n";
    assert_eq!(buffer_members(src), src);
}

#[test]
fn comma_separated_locals_with_initializers_detect_all_declarators() {
    let cast_init = "RWTexture3D<float4> _A;\n\
        RWTexture3D<float4> _B;\n\
        struct S { RWTexture3D<float4> tex; };\n\
        void Write(S s, int3 p) { s.tex[p] = float4(1, 0, 0, 1); }\n\
        [numthreads(1, 1, 1)]\n\
        void CSMain(uint3 id : SV_DispatchThreadID) {\n\
            S a = (S)0, b;\n\
            a.tex = _A;\n\
            b.tex = _B;\n\
            Write(a, int3(id));\n\
            Write(b, int3(id));\n\
        }\n";
    assert_eq!(buffer_members(cast_init), cast_init);

    let call_init = "RWTexture3D<float4> _A;\n\
        RWTexture3D<float4> _B;\n\
        struct S { RWTexture3D<float4> tex; };\n\
        S MakeS(int x, int y) { S r; r.tex = _A; return r; }\n\
        void Write(S s, int3 p) { s.tex[p] = float4(1, 0, 0, 1); }\n\
        [numthreads(1, 1, 1)]\n\
        void CSMain(uint3 id : SV_DispatchThreadID) {\n\
            S a = MakeS(1, 2), b = MakeS(3, 4), c;\n\
            c.tex = _B;\n\
            Write(a, int3(id));\n\
            Write(c, int3(id));\n\
        }\n";
    assert_eq!(buffer_members(call_init), call_init);
}

#[test]
fn indirect_rw_texture_struct_uses_are_left_untouched() {
    // Nested struct field (`outer.inner.tex`).
    let nested = "RWTexture3D<float4> _A;\n\
        struct Inner { RWTexture3D<float4> tex; };\n\
        struct Outer { Inner inner; };\n\
        [numthreads(1, 1, 1)]\n\
        void CSMain(uint3 id : SV_DispatchThreadID) {\n\
            Outer o;\n\
            o.inner.tex = _A;\n\
            o.inner.tex[int3(id)] = float4(1, 0, 0, 1);\n\
        }\n";
    assert_eq!(buffer_members(nested), nested);

    // Struct array (`S arr[2]; arr[0].tex = _A;`).
    let array = "RWTexture3D<float4> _A;\n\
        struct S { RWTexture3D<float4> tex; };\n\
        [numthreads(1, 1, 1)]\n\
        void CSMain(uint3 id : SV_DispatchThreadID) {\n\
            S arr[2];\n\
            arr[0].tex = _A;\n\
            arr[0].tex[int3(id)] = float4(1, 0, 0, 1);\n\
        }\n";
    assert_eq!(buffer_members(array), array);

    // Brace initializer (`S s = { _A, _B };`).
    let brace = "RWTexture3D<float4> _A;\n\
        RWTexture3D<float4> _B;\n\
        struct S { RWTexture3D<float4> a; RWTexture3D<float4> b; };\n\
        [numthreads(1, 1, 1)]\n\
        void CSMain(uint3 id : SV_DispatchThreadID) {\n\
            S s = { _A, _B };\n\
            s.a[int3(id)] = float4(1, 0, 0, 1);\n\
        }\n";
    assert_eq!(buffer_members(brace), brace);

    // Top-level static struct variable (`static S g;`).
    let global_var = "RWTexture3D<float4> _A;\n\
        struct S { RWTexture3D<float4> tex; };\n\
        static S g;\n\
        [numthreads(1, 1, 1)]\n\
        void CSMain(uint3 id : SV_DispatchThreadID) {\n\
            g.tex = _A;\n\
            g.tex[int3(id)] = float4(1, 0, 0, 1);\n\
        }\n";
    assert_eq!(buffer_members(global_var), global_var);

    // Trailing declarator on struct definition (`struct S { ... } g;`).
    let trailing_global = "RWTexture3D<float4> _A;\n\
        struct S { RWTexture3D<float4> tex; } g;\n\
        [numthreads(1, 1, 1)]\n\
        void CSMain(uint3 id : SV_DispatchThreadID) {\n\
            g.tex = _A;\n\
            g.tex[int3(id)] = float4(1, 0, 0, 1);\n\
        }\n";
    assert_eq!(buffer_members(trailing_global), trailing_global);

    // Call-result and parenthesized ternary dereference (`MakeS().tex`, `(cond ? a : b).tex`).
    let call_deref = "RWTexture3D<float4> _A;\n\
        struct S { RWTexture3D<float4> tex; };\n\
        S MakeS() { S r; r.tex = _A; return r; }\n\
        [numthreads(1, 1, 1)]\n\
        void CSMain(uint3 id : SV_DispatchThreadID) {\n\
            MakeS().tex[int3(id)] = float4(1, 0, 0, 1);\n\
        }\n";
    assert_eq!(buffer_members(call_deref), call_deref);

    let ternary_deref = "RWTexture3D<float4> _A;\n\
        struct S { RWTexture3D<float4> tex; };\n\
        [numthreads(1, 1, 1)]\n\
        void CSMain(uint3 id : SV_DispatchThreadID) {\n\
            S a; a.tex = _A;\n\
            S b; b.tex = _A;\n\
            (id.x == 0 ? a : b).tex[int3(id)] = float4(1, 0, 0, 1);\n\
        }\n";
    assert_eq!(buffer_members(ternary_deref), ternary_deref);
}

#[test]
fn unrelated_member_accesses_forward_prototypes_and_line_directives_still_rewrite() {
    let extended = format!("#line 1 \"APVResources.hlsl\"\n{APV}")
        .replace(
            "struct Other { int index; };",
            "struct Other { int index; };\n\
            StructuredBuffer<Other> _Others;\n\
            Other GetOther() { return _Others[0]; }\n\
            float Sample(APVResources apvRes, float3 uvw, Other other);",
        )
        .replace(
            "Other o; o.index = 2;",
            "Other o; o.index = _Others[0].index + GetOther().index;",
        );
    let fixed = buffer_members(&extended);
    assert!(
        !fixed.contains("StructuredBuffer < int > index;"),
        "{fixed}"
    );
    assert!(fixed.contains("_APVResIndex[other.index]"), "{fixed}");
    assert!(fixed.contains("_Others[0].index"), "{fixed}");
    assert!(fixed.contains("GetOther().index"), "{fixed}");
    compiles(&fixed).unwrap();
}

#[test]
fn preprocessor_directives_inside_struct_and_hoisted_globals_preserve_lines_and_crlf() {
    let src = "#line 1 \"helper.hlsl\"\r\n\
        struct APVResourcesRW {\r\n\
        #line 5 \"helper.hlsl\"\r\n\
            RWTexture3D<float4> L0;\r\n\
        #line 8 \"helper.hlsl\"\r\n\
            RWTexture3D<float4> Unused;\r\n\
        };\r\n\
        void Store(APVResourcesRW r, int3 loc, float4 v) {\r\n\
            r.L0[loc] = v;\r\n\
        }\r\n\
        #line 1 \"main.compute\"\r\n\
        globallycoherent\tuniform\tRWTexture3D<float4> _Out_L0;\r\n\
        [numthreads(1, 1, 1)]\r\n\
        void CSMain(uint3 id : SV_DispatchThreadID) {\r\n\
            APVResourcesRW outRes;\r\n\
            outRes.L0 = _Out_L0;\r\n\
            Store(outRes, int3(id), float4(1, 0, 0, 1));\r\n\
        }\r\n";
    assert!(super::has_rw_texture_member(src));
    let fixed = buffer_members(src);
    // Preprocessor #line directives are preserved.
    assert!(fixed.contains("#line 5 \"helper.hlsl\""), "{fixed}");
    assert!(fixed.contains("#line 8 \"helper.hlsl\""), "{fixed}");
    assert!(fixed.contains("#line 1 \"main.compute\""), "{fixed}");
    // Global declaration is hoisted above Store and not duplicated below.
    let decl_pos = fixed
        .find("globallycoherent\tuniform\tRWTexture3D<float4> _Out_L0;")
        .expect("hoisted global declaration");
    let store_pos = fixed.find("void Store(").expect("Store helper");
    assert!(decl_pos < store_pos, "{fixed}");
    assert_eq!(
        fixed
            .matches("globallycoherent\tuniform\tRWTexture3D<float4> _Out_L0;")
            .count(),
        1,
        "{fixed}"
    );
    assert!(fixed.contains("_Out_L0[loc] = v;"), "{fixed}");
    assert!(!fixed.contains("Unused"), "{fixed}");
}
