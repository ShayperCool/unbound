use super::*;

/// A uniform block whose second member lies 44 bytes after the first ends: the padding needs a
/// `vec4` array type the module does not have yet, which naga appends after the block's
/// struct; the types must be put back in dependency order before the module validates.
#[test]
fn padding_with_new_types_keeps_the_types_in_dependency_order() {
    let mut module = naga::front::wgsl::parse_str(
        "struct U { a: f32, b: vec4<f32> }
         @group(0) @binding(0) var<uniform> u: U;
         @fragment fn main() -> @location(0) vec4<f32> { return u.b * u.a; }",
    )
    .unwrap();
    let (block, members, _) = module
        .types
        .iter()
        .find_map(|(h, t)| match &t.inner {
            TypeInner::Struct { members, span } => Some((h, members.clone(), *span)),
            _ => None,
        })
        .unwrap();
    let mut members = members;
    members[1].offset = 48;
    module.types.replace(
        block,
        Type {
            name: Some("U".into()),
            inner: TypeInner::Struct { members, span: 64 },
        },
    );
    pad_member_gaps(&mut module).unwrap();
    let padded = module.types.iter().find_map(|(h, t)| match t.inner {
        TypeInner::Array { .. } => Some(h),
        _ => None,
    });
    assert!(
        padded.unwrap().index() > block.index(),
        "the padding type comes after the block"
    );
    assert!(to_wgsl(&module).is_err());
    order_types(&mut module);
    let wgsl = to_wgsl(&module).unwrap();
    assert!(wgsl.contains("array<vec4<f32>, 2>"), "{wgsl}");
    // A module already in order is left as it is.
    let before = format!("{:?}", module.types);
    order_types(&mut module);
    assert_eq!(before, format!("{:?}", module.types));
}

fn fragment_spirv(source: &str) -> Vec<u32> {
    let compiler = shaderc::Compiler::new().unwrap();
    let mut o = shaderc::CompileOptions::new().unwrap();
    o.set_source_language(shaderc::SourceLanguage::HLSL);
    compiler
        .compile_into_spirv(source, shaderc::ShaderKind::Fragment, "t", "frag", Some(&o))
        .unwrap()
        .as_binary()
        .to_vec()
}

#[test]
fn integer_coordinate_vectors_are_declared_once_for_arrayed_images_only() {
    let count = |words: &[u32], size: u32| {
        let mut n = 0;
        let mut at = 5;
        while at < words.len() {
            let len = (words[at] >> 16) as usize;
            if words[at] & 0xffff == 23 && words[at + 3] == size {
                n += 1;
            }
            at += len;
        }
        n
    };
    // The layer of a 2D array from scalars only, by a signed and an unsigned coordinate.
    let arrays = fragment_spirv(
        "Texture2DArray<int4> A; int L; uint U;\n\
         float4 frag() : SV_Target { return float4(A.Load(int4(1, 2, L, 0)) + A.Load(uint4(1, 2, U, 0))); }",
    );
    let declared = image_coordinate_vectors(&arrays).unwrap();
    assert!(declared.len() > arrays.len());
    // Declared once: a second pass adds nothing.
    assert_eq!(image_coordinate_vectors(&declared).unwrap(), declared);
    assert_eq!(count(&declared, 2), count(&arrays, 2) + 2);
    parse(&arrays, ClipSpace::Renderer).unwrap();
    // A cube array samples with float coordinates: unchanged.
    let cube = fragment_spirv(
        "TextureCubeArray C; SamplerState s; int L;\n\
         float4 frag() : SV_Target { return C.SampleLevel(s, float4(1, 0, 0, L), 0); }",
    );
    assert_eq!(image_coordinate_vectors(&cube).unwrap(), cube);
    // Without an arrayed image the module is unchanged.
    let plain = fragment_spirv(
        "Texture2D<int4> T; int L;\nfloat4 frag() : SV_Target { return float4(T.Load(int3(1, L, 0))); }",
    );
    assert_eq!(image_coordinate_vectors(&plain).unwrap(), plain);
}

fn layout(blocks: &[(&str, u32)]) -> BlockLayout {
    binding_layout(
        blocks
            .iter()
            .map(|(n, s)| (n.to_string(), *s, is_per_draw_block(n, &[], None)))
            .collect(),
    )
}

#[test]
fn unread_per_draw_member_in_global_cbuffer_does_not_block_shared_split() {
    // $Global declares glstate_matrix_transpose_modelview0 (like URP's UnityInput.hlsl)
    // without reading it, alongside >1 KB of globals. It must move to the shared binding (1),
    // while UnityPerDraw stays in binding 0.
    let unread_src = r#"
        cbuffer UnityPerDraw { float4x4 unity_ObjectToWorld; };
        float4x4 glstate_matrix_transpose_modelview0;
        float4 _Globals[70];
        float4 frag() : SV_Target { return unity_ObjectToWorld[0] + _Globals[0]; }
    "#;
    let unread_mod = parse(&fragment_spirv(unread_src), ClipSpace::Renderer).unwrap();
    let read_set = read_uniform_names(&[&unread_mod]);
    assert!(read_set.contains("unity_ObjectToWorld"));
    assert!(read_set.contains("_Globals"));
    assert!(
        !read_set.contains("glstate_matrix_transpose_modelview0"),
        "unread global member must not be marked read"
    );
    let l_unread = block_layout(&[&unread_mod], Some(&read_set));
    assert_eq!(l_unread.bindings.len(), 2, "{:?}", l_unread.bindings);
    assert_eq!(l_unread.binding("UnityPerDraw"), Some(0));
    assert_eq!(l_unread.binding("$Global"), Some(1));

    // Control: when glstate_matrix_transpose_modelview0 IS actually read, $Global stays in
    // per-draw binding 0.
    let read_src = r#"
        cbuffer UnityPerDraw { float4x4 unity_ObjectToWorld; };
        float4x4 glstate_matrix_transpose_modelview0;
        float4 _Globals[70];
        float4 frag() : SV_Target { return unity_ObjectToWorld[0] + glstate_matrix_transpose_modelview0[0] + _Globals[0]; }
    "#;
    let read_mod = parse(&fragment_spirv(read_src), ClipSpace::Renderer).unwrap();
    let read_set2 = read_uniform_names(&[&read_mod]);
    assert!(read_set2.contains("glstate_matrix_transpose_modelview0"));
    let l_read = block_layout(&[&read_mod], Some(&read_set2));
    assert_eq!(l_read.bindings.len(), 1, "{:?}", l_read.bindings);
    assert_eq!(l_read.binding("$Global"), Some(0));
}

#[test]
fn shared_globals_split_from_per_draw_within_budget() {
    // GL Forward+ layout: per-draw+material in binding 0, shared globals in binding 1,
    // large standalone tables in bindings 2 and 3.
    let gl = layout(&[
        ("UnityPerDraw", 720),
        ("$Global", 2192),
        ("LightShadows", 528),
        ("AdditionalLights", 3072),
        ("urp_ReflectionProbeBuffer", 5120),
        ("UnityPerMaterial", 224),
        ("urp_ZBinBuffer", 16384),
        ("urp_TileBuffer", 16384),
    ]);
    assert_eq!(gl.bindings.len(), 4);
    assert_eq!(gl.binding("UnityPerDraw"), Some(0));
    assert_eq!(gl.binding("UnityPerMaterial"), Some(0));
    assert_eq!(gl.binding("$Global"), Some(1));
    assert_eq!(gl.binding("LightShadows"), Some(1));
    assert_eq!(gl.binding("AdditionalLights"), Some(1));
    assert_eq!(gl.binding("urp_ReflectionProbeBuffer"), Some(1));
    assert_eq!(gl.binding("urp_ZBinBuffer"), Some(2));
    assert_eq!(gl.binding("urp_TileBuffer"), Some(3));
    assert_eq!(gl.bindings[0].size, 944);

    // Disambiguated duplicate per-material blocks (`UnityPerMaterial__unbound_cb1`) are also
    // classified as per-draw/per-material and stay in binding 0 rather than the shared binding.
    let dup_mat = layout(&[
        ("UnityPerDraw", 720),
        ("$Global", 2048),
        ("UnityPerMaterial", 128),
        ("UnityPerMaterial__unbound_cb1", 64),
    ]);
    assert!(is_per_draw_block(
        "UnityPerMaterial__unbound_cb1",
        &[],
        None
    ));
    assert_eq!(dup_mat.bindings.len(), 2);
    assert_eq!(dup_mat.binding("UnityPerDraw"), Some(0));
    assert_eq!(dup_mat.binding("UnityPerMaterial"), Some(0));
    assert_eq!(dup_mat.binding("UnityPerMaterial__unbound_cb1"), Some(0));
    assert_eq!(dup_mat.binding("$Global"), Some(1));

    // Vulkan Forward+ layout: AdditionalLights is >= 16 KB so it gets its own binding too
    // (total 5 <= MAX_SPLIT_BINDINGS).
    let vk = layout(&[
        ("UnityPerDraw", 720),
        ("$Global", 2176),
        ("LightShadows", 528),
        ("urp_ReflectionProbeBuffer", 10240),
        ("UnityPerMaterial", 208),
        ("urp_ZBinBuffer", 16384),
        ("urp_TileBuffer", 65536),
        ("AdditionalLights", 24576),
    ]);
    assert_eq!(vk.bindings.len(), 5);
    assert_eq!(vk.binding("UnityPerDraw"), Some(0));
    assert_eq!(vk.binding("UnityPerMaterial"), Some(0));
    assert_eq!(vk.binding("$Global"), Some(1));
    assert_eq!(vk.binding("LightShadows"), Some(1));
    assert_eq!(vk.binding("urp_ReflectionProbeBuffer"), Some(1));
    assert_eq!(vk.binding("urp_ZBinBuffer"), Some(2));
    assert_eq!(vk.binding("urp_TileBuffer"), Some(3));
    assert_eq!(vk.binding("AdditionalLights"), Some(4));

    // Tiny shared blocks (< SHARED_SPLIT_MIN_BYTES) stay in binding 0.
    let tiny = layout(&[("UnityPerDraw", 720), ("$Global", 256)]);
    assert_eq!(tiny.bindings.len(), 1);
}

#[test]
fn cbuffers_that_fit_one_binding_keep_the_single_block_layout() {
    let l = layout(&[("A", 68), ("B", 20), ("C", 4)]);
    assert_eq!(
        l.bases,
        vec![("A".into(), 0), ("B".into(), 80), ("C".into(), 112)]
    );
    assert_eq!(
        l.bindings,
        vec![crate::UniformBinding {
            offset: 0,
            size: 128
        }]
    );
    assert_eq!(l.size, 128);
}

#[test]
fn large_cbuffers_get_aligned_standalone_bindings_within_budget() {
    let l = layout(&[
        ("UnityPerDraw", 800),
        ("urp_TileBuffer", 65536),
        ("urp_ZBinBuffer", 16384),
        ("AdditionalLights", 24576),
        ("UnityPerMaterial", 20),
    ]);
    let binding = |name: &str| l.binding(name).unwrap();
    assert_eq!(binding("UnityPerDraw"), 0);
    assert_eq!(binding("UnityPerMaterial"), 0);
    assert_eq!(binding("urp_TileBuffer"), 1);
    assert_eq!(binding("urp_ZBinBuffer"), 2);
    assert_eq!(binding("AdditionalLights"), 3);
    assert_eq!(l.bindings.len(), 4);
    assert_eq!(l.bindings[0].offset, 0);
    assert_eq!(l.bindings[0].size, 832);
    assert_eq!(l.bindings[1].offset, 1024);
    assert_eq!(l.bindings[1].size, 65536);
    assert_eq!(l.bindings[2].offset, 1024 + 65536);
    assert_eq!(l.bindings[2].size, 16384);
    assert_eq!(l.bindings[3].offset, 1024 + 65536 + 16384);
    assert_eq!(l.bindings[3].size, 24576);
    assert_eq!(l.size, l.bindings[3].offset + l.bindings[3].size);

    // Even when all cbuffers would fit one 64 KB binding (e.g. GL Forward+ with 16 KB
    // tile/z-bin tables), isolating large cbuffers keeps per-draw data compact.
    let gl = layout(&[
        ("UnityPerDraw", 720),
        ("urp_ZBinBuffer", 16384),
        ("urp_TileBuffer", 16384),
        ("UnityPerMaterial", 160),
    ]);
    assert_eq!(gl.bindings.len(), 3);
    assert_eq!(gl.binding("UnityPerDraw"), Some(0));
    assert_eq!(gl.binding("UnityPerMaterial"), Some(0));
    assert_eq!(gl.binding("urp_ZBinBuffer"), Some(1));
    assert_eq!(gl.binding("urp_TileBuffer"), Some(2));

    // Past MAX_SPLIT_BINDINGS, fall back to sequential 64 KB packing so binding counts stay
    // within device limits.
    let many = layout(&[
        ("Small", 128),
        ("L0", 16384),
        ("L1", 16384),
        ("L2", 16384),
        ("L3", 16384),
        ("L4", 16384),
        ("L5", 16384),
    ]);
    assert!(many.bindings.len() <= 3, "{:?}", many.bindings);

    // The 4 KB DOTS visibility array (`UnityInstancingDOTS_InstanceVisibility`) is isolated into
    // its own standalone uniform binding even below STANDALONE_CBUFFER_BYTES so DOTS draws can
    // allocate compact visibility slices while caching UnityPerDraw/UnityPerMaterial/metadata.
    let dots = binding_layout(vec![
        ("UnityPerDraw".into(), 720, true),
        ("UnityPerMaterial".into(), 256, true),
        ("UnityDOTSInstancing_Props".into(), 64, true),
        ("UnityInstancingDOTS_InstanceVisibility".into(), 4096, true),
        ("$Global".into(), 1536, false),
        ("urp_ZBinBuffer".into(), 16384, false),
        ("urp_TileBuffer".into(), 65536, false),
    ]);
    let vis_b = dots
        .binding("UnityInstancingDOTS_InstanceVisibility")
        .expect("dots vis binding");
    assert_eq!(dots.bindings[vis_b].size, 4096);
    assert_ne!(dots.binding("UnityPerDraw"), Some(vis_b));
    assert_ne!(dots.binding("UnityDOTSInstancing_Props"), Some(vis_b));
    assert_ne!(dots.binding("$Global"), Some(vis_b));
    assert_eq!(dots.bindings.len(), 5);

    // Even when large non-DOTS buffers would exceed MAX_SPLIT_BINDINGS, DOTS visibility stays
    // isolated so per-draw DOTS metadata remains cacheable.
    let dots_many = binding_layout(vec![
        ("UnityPerDraw".into(), 720, true),
        ("UnityInstancingDOTS_InstanceVisibility".into(), 4096, true),
        ("L0".into(), 16384, false),
        ("L1".into(), 16384, false),
        ("L2".into(), 16384, false),
        ("L3".into(), 16384, false),
        ("L4".into(), 16384, false),
        ("L5".into(), 16384, false),
    ]);
    let vis_many_b = dots_many
        .binding("UnityInstancingDOTS_InstanceVisibility")
        .expect("dots vis binding");
    assert_eq!(dots_many.bindings[vis_many_b].size, 4096);
    assert_ne!(dots_many.binding("UnityPerDraw"), Some(vis_many_b));
    assert!(dots_many.bindings.len() <= MAX_SPLIT_BINDINGS);
}

/// A cbuffer larger than a binding holds is a binding of its own, which the renderer then
/// refuses by name on a device that does not take it.
#[test]
fn an_oversized_cbuffer_is_a_binding_of_its_own() {
    let l = layout(&[("Small", 16), ("$Global", 70000), ("After", 16)]);
    assert_eq!(l.binding("Small"), Some(0));
    assert_eq!(l.binding("After"), Some(0));
    assert_eq!(l.binding("$Global"), Some(1));
    assert_eq!(l.bindings[1].size, 70000);
    assert_eq!(l.bindings[1].offset, 256);
}

#[test]
fn read_uniform_names_matches_compacted_module() {
    let wgsl = "
        struct Globals {
            used_a: vec4<f32>,
            dead_b: vec4<f32>,
            via_helper: vec4<f32>,
        }
        @group(0) @binding(0) var<uniform> g: Globals;
        fn live_helper() -> vec4<f32> { return g.via_helper; }
        fn dead_helper() -> vec4<f32> { return g.dead_b; }
        @fragment fn main() -> @location(0) vec4<f32> {
            return g.used_a + live_helper();
        }
    ";
    let module = naga::front::wgsl::parse_str(wgsl).unwrap();
    let reads = read_uniform_names(&[&module]);
    assert!(reads.contains("used_a"));
    assert!(reads.contains("via_helper"));
    assert!(!reads.contains("dead_b"));
}

#[test]
fn read_uniform_names_traces_local_variable_init() {
    let wgsl = "
        struct Globals {
            used_a: vec4<f32>,
            via_init: vec4<f32>,
            dead_b: vec4<f32>,
        }
        @group(0) @binding(0) var<uniform> g: Globals;
        @fragment fn main() -> @location(0) vec4<f32> {
            return g.used_a;
        }
    ";
    let mut module = naga::front::wgsl::parse_str(wgsl).unwrap();
    let global_handle = module.global_variables.iter().next().unwrap().0;
    let vec4_ty = module
        .types
        .iter()
        .find_map(|(h, ty)| matches!(ty.inner, TypeInner::Vector { .. }).then_some(h))
        .unwrap();
    let func = &mut module.entry_points[0].function;
    let g_expr = func
        .expressions
        .append(Expression::GlobalVariable(global_handle), Span::UNDEFINED);
    let field_ptr = func.expressions.append(
        Expression::AccessIndex {
            base: g_expr,
            index: 1,
        },
        Span::UNDEFINED,
    );
    let load_expr = func
        .expressions
        .append(Expression::Load { pointer: field_ptr }, Span::UNDEFINED);
    func.local_variables.append(
        naga::LocalVariable {
            name: Some("initialized_from_uniform".into()),
            ty: vec4_ty,
            init: Some(load_expr),
        },
        Span::UNDEFINED,
    );

    let reads = read_uniform_names(&[&module]);
    assert!(reads.contains("used_a"));
    assert!(reads.contains("via_init"));
    assert!(!reads.contains("dead_b"));
}

#[test]
fn promote_readonly_const_locals_deduplicates_static_const_arrays_from_hlsl() {
    // Models URP's `DebugMipmapStreaming.hlsl` pattern: a large `static const` 2D uint table
    // dynamically indexed from multiple inlined call sites. Without promotion, unoptimized
    // HLSL-to-SPIR-V emits a separate stack-local array copy per lookup.
    let mut rows = String::new();
    for r in 0..30 {
        rows.push_str("    {");
        for c in 0..32 {
            if c > 0 {
                rows.push(',');
            }
            rows.push_str(&format!("{}u", (r * 32 + c) as u32));
        }
        rows.push_str("},\n");
    }
    let hlsl = format!(
        "static const uint kTable[30][32] = {{\n{rows}}};\n\
         uint _Mode; uint _Row; uint _Col;\n\
         uint ReadRow(uint row, uint col) {{\n\
             uint acc = kTable[row][0];\n\
             for (uint i = 1u; i < 4u; ++i) {{ acc += kTable[row][(col + i) & 31u]; }}\n\
             return acc;\n\
         }}\n\
         float4 frag() : SV_Target {{\n\
             uint v = 0u;\n\
             if (_Mode == 1u) v = ReadRow(29u, _Col);\n\
             else if (_Mode == 2u) v = ReadRow(_Row % 30u, _Col);\n\
             else if (_Mode == 3u) v = ReadRow(5u, _Col + 1u);\n\
             return float4(float(v), 0.0, 0.0, 1.0);\n\
         }}\n"
    );

    let spv = fragment_spirv(&hlsl);
    let mut module = parse(&spv, ClipSpace::Renderer).unwrap();
    // Before promotion, glslang emits multiple local copies of the 30x32 array.
    let array_locals_before = module
        .functions
        .iter()
        .map(|(_, f)| f)
        .chain(module.entry_points.iter().map(|e| &e.function))
        .flat_map(|f| f.local_variables.iter())
        .filter(|(_, lv)| matches!(module.types[lv.ty].inner, TypeInner::Array { .. }))
        .count();
    assert!(
        array_locals_before >= 2,
        "expected glslang to emit multiple local copies of kTable, got {array_locals_before}"
    );

    promote_readonly_const_locals(&mut module);
    let array_locals_after = module
        .functions
        .iter()
        .map(|(_, f)| f)
        .chain(module.entry_points.iter().map(|e| &e.function))
        .flat_map(|f| f.local_variables.iter())
        .filter(|(_, lv)| matches!(module.types[lv.ty].inner, TypeInner::Array { .. }))
        .count();
    assert_eq!(
        array_locals_after, 0,
        "all read-only constant array locals should be promoted"
    );

    // Round-trip through WGSL emission, parsing, and validation.
    let (wgsl, back) = to_wgsl_checked(&module).expect("promoted WGSL must round-trip cleanly");
    assert_eq!(
        wgsl.matches(": array<array<u32, 32>, 30> =").count(),
        1,
        "all duplicate copies of kTable should share one named module const:\n{wgsl}"
    );
    assert!(
        !wgsl.contains(": array<array<u32, 32>, 30>;") && !wgsl.contains(": array<u32, 32>;"),
        "no stack-local array variables should remain in WGSL:\n{wgsl}"
    );

    // Confirm the parsed-back module still preserves the named constant(s) (which lower to Metal
    // `constant` address space with zero stack footprint).
    let named_array_consts = back
        .constants
        .iter()
        .filter(|(_, c)| {
            c.name.is_some() && matches!(back.types[c.ty].inner, TypeInner::Array { .. })
        })
        .count();
    assert!(named_array_consts >= 1);
}

#[test]
fn promote_readonly_const_locals_keeps_mutated_and_conditionally_initialized_arrays() {
    let hlsl = "
        uint _Idx; uint _Flag;
        float4 frag() : SV_Target {
            uint mutArr[4] = { 1u, 2u, 3u, 4u };
            mutArr[_Idx & 3u] = 99u;
            uint condArr[4];
            condArr[0] = 0u; condArr[1] = 0u; condArr[2] = 0u; condArr[3] = 0u;
            if (_Flag != 0u) {
                uint tmp[4] = { 10u, 20u, 30u, 40u };
                condArr = tmp;
            }
            return float4(float(mutArr[(_Idx + 1u) & 3u]), float(condArr[_Idx & 3u]), 0.0, 1.0);
        }
    ";
    let spv = fragment_spirv(hlsl);
    let mut module = parse(&spv, ClipSpace::Renderer).unwrap();
    promote_readonly_const_locals(&mut module);

    // Both `mutArr` (element-written) and `condArr` (written in branch) must remain local vars.
    let remaining_array_locals = module
        .functions
        .iter()
        .map(|(_, f)| f)
        .chain(module.entry_points.iter().map(|e| &e.function))
        .flat_map(|f| f.local_variables.iter())
        .filter(|(_, lv)| matches!(module.types[lv.ty].inner, TypeInner::Array { .. }))
        .count();
    assert!(
        remaining_array_locals >= 2,
        "mutated and conditionally-assigned local arrays must not be promoted"
    );
    to_wgsl_checked(&module).expect("module with non-promoted arrays must validate cleanly");
}

#[test]
fn promote_readonly_const_locals_assigns_deterministic_names_for_multiple_arrays() {
    let hlsl = "
        static const uint kFirst[4] = { 11u, 22u, 33u, 44u };
        static const uint kSecond[4] = { 55u, 66u, 77u, 88u };
        static const uint kThird[4] = { 101u, 102u, 103u, 104u };
        uint _Idx;
        float4 frag() : SV_Target {
            uint a = kFirst[_Idx & 3u];
            uint b = kSecond[(_Idx + 1u) & 3u];
            uint c = kThird[(_Idx + 2u) & 3u];
            return float4(float(a), float(b), float(c), 1.0);
        }
    ";
    let spv = fragment_spirv(hlsl);

    let mut first_wgsl: Option<String> = None;
    for _ in 0..8 {
        let mut module = parse(&spv, ClipSpace::Renderer).unwrap();
        promote_readonly_const_locals(&mut module);
        let (wgsl, _) =
            to_wgsl_checked(&module).expect("promoted multi-array WGSL must validate cleanly");
        assert!(
            wgsl.contains(
                "const unbound_const_0_: array<u32, 4> = array<u32, 4>(11u, 22u, 33u, 44u);"
            ),
            "first constant should deterministically receive unbound_const_0_:\n{wgsl}"
        );
        assert!(
            wgsl.contains(
                "const unbound_const_1_: array<u32, 4> = array<u32, 4>(55u, 66u, 77u, 88u);"
            ),
            "second constant should deterministically receive unbound_const_1_:\n{wgsl}"
        );
        assert!(
            wgsl.contains(
                "const unbound_const_2_: array<u32, 4> = array<u32, 4>(101u, 102u, 103u, 104u);"
            ),
            "third constant should deterministically receive unbound_const_2_:\n{wgsl}"
        );
        if let Some(prev) = &first_wgsl {
            assert_eq!(
                prev, &wgsl,
                "emitted WGSL must be byte-identical across runs"
            );
        } else {
            first_wgsl = Some(wgsl);
        }
    }
}

#[test]
fn spv_parser_guard_converts_naga_panics_into_errors() {
    let err = run_spv_parser_guarded(|| -> std::result::Result<Module, naga::front::spv::Error> {
        panic!("Atomic operations on Access expressions only work for arrays");
    })
    .unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("naga parser panicked"));
    assert!(msg.contains("Atomic operations on Access expressions"));

    // Control: normal valid SPIR-V parses without error.
    let spv = fragment_spirv("float4 frag() : SV_Target { return float4(1.0, 0.0, 0.0, 1.0); }");
    assert!(parse(&spv, ClipSpace::Renderer).is_ok());
}

#[test]
fn lowers_hlsl_smoothstep_for_inverted_edge_compatibility() {
    let spv = fragment_spirv(
        r#"
cbuffer Params {
    float _Edge0;
    float _Edge1;
    float3 _Vec0;
    float3 _Vec1;
    float3 _Val;
};
float4 frag() : SV_Target {
    float s = smoothstep(_Edge0, _Edge1, _Val.x);
    float3 v = smoothstep(_Vec0, _Vec1, _Val);
    return float4(v, s);
}
"#,
    );
    let module = parse(&spv, ClipSpace::Renderer).expect("lowered smoothstep must parse");
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all() - naga::valid::ValidationFlags::BINDINGS,
        naga::valid::Capabilities::default(),
    )
    .validate(&module)
    .expect("lowered smoothstep must validate");
    let wgsl =
        naga::back::wgsl::write_string(&module, &info, naga::back::wgsl::WriterFlags::empty())
            .expect("lowered smoothstep must emit WGSL");
    assert!(
        !wgsl.contains("smoothstep("),
        "WGSL must not retain WGSL/MSL smoothstep() (UB for edge0 > edge1):\n{wgsl}"
    );
    assert!(
        wgsl.contains("clamp("),
        "lowered HLSL smoothstep must emit explicit clamp() Hermite polynomial:\n{wgsl}"
    );
    assert!(
        naga::front::wgsl::parse_str(&wgsl).is_ok(),
        "emitted WGSL must parse back cleanly:\n{wgsl}"
    );
}

#[test]
fn lowers_hlsl_pow_with_non_positive_base_guard_scalar_and_vector() {
    let spv = fragment_spirv(
        r#"
cbuffer Params {
    float _Base;
    float _Exp;
    float3 _VecBase;
    float3 _VecExp;
};
float4 frag() : SV_Target {
    float s = pow(_Base, _Exp);
    float3 v = pow(_VecBase, _VecExp);
    return float4(v, s);
}
"#,
    );
    let module = parse(&spv, ClipSpace::Renderer).expect("lowered pow must parse");
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all() - naga::valid::ValidationFlags::BINDINGS,
        naga::valid::Capabilities::default(),
    )
    .validate(&module)
    .expect("lowered pow must validate");
    let wgsl =
        naga::back::wgsl::write_string(&module, &info, naga::back::wgsl::WriterFlags::empty())
            .expect("lowered pow must emit WGSL");
    assert!(
        wgsl.contains("pow("),
        "lowered pow must still call pow() for positive bases:\n{wgsl}"
    );
    assert!(
        wgsl.contains("select("),
        "lowered pow must guard non-positive bases with select():\n{wgsl}"
    );
    assert!(
        wgsl.contains("> 0f") || wgsl.contains("> 0.0") || wgsl.contains("> vec3<f32>(0"),
        "lowered pow must test base > 0 before calling pow():\n{wgsl}"
    );
    assert!(
        naga::front::wgsl::parse_str(&wgsl).is_ok(),
        "emitted WGSL must parse back cleanly:\n{wgsl}"
    );

    // Verify OpSelect operand polarity directly in the lowered Naga IR:
    //   safe_x   = select(1.0, x, x > 0.0)
    //   fallback = select(0.0, 1.0, y == 0.0)
    //   result   = select(fallback, pow(safe_x, y), x > 0.0)
    fn global_is_const_f(
        module: &naga::Module,
        h: naga::Handle<naga::Expression>,
        expected: f32,
    ) -> bool {
        match module.global_expressions[h] {
            naga::Expression::Literal(naga::Literal::F32(v)) => v == expected,
            naga::Expression::ZeroValue(_) => expected == 0.0,
            naga::Expression::Constant(c) => {
                global_is_const_f(module, module.constants[c].init, expected)
            }
            naga::Expression::Splat { value, .. } => global_is_const_f(module, value, expected),
            naga::Expression::Compose { ref components, .. } => {
                !components.is_empty()
                    && components
                        .iter()
                        .all(|&comp| global_is_const_f(module, comp, expected))
            }
            _ => false,
        }
    }
    fn expr_is_const_f(
        module: &naga::Module,
        func: &naga::Function,
        h: naga::Handle<naga::Expression>,
        expected: f32,
    ) -> bool {
        match func.expressions[h] {
            naga::Expression::Literal(naga::Literal::F32(v)) => v == expected,
            naga::Expression::ZeroValue(_) => expected == 0.0,
            naga::Expression::Constant(c) => {
                global_is_const_f(module, module.constants[c].init, expected)
            }
            naga::Expression::Splat { value, .. } => expr_is_const_f(module, func, value, expected),
            naga::Expression::Compose { ref components, .. } => {
                !components.is_empty()
                    && components
                        .iter()
                        .all(|&comp| expr_is_const_f(module, func, comp, expected))
            }
            _ => false,
        }
    }
    let is_const_f = |func: &naga::Function, h: naga::Handle<naga::Expression>, expected: f32| {
        expr_is_const_f(&module, func, h, expected)
    };
    let mut verified_pow_guards = 0usize;
    for func in module
        .functions
        .iter()
        .map(|(_, f)| f)
        .chain(module.entry_points.iter().map(|ep| &ep.function))
    {
        for (_, expr) in func.expressions.iter() {
            let naga::Expression::Select {
                condition,
                accept,
                reject,
            } = *expr
            else {
                continue;
            };
            let naga::Expression::Math {
                fun: naga::MathFunction::Pow,
                arg: pow_base,
                arg1: Some(pow_exp),
                ..
            } = func.expressions[accept]
            else {
                continue;
            };
            // Outer condition must be `x > 0.0` (accept = pow, reject = fallback).
            let naga::Expression::Binary {
                op: naga::BinaryOperator::Greater,
                left: orig_x,
                right: zero_x,
            } = func.expressions[condition]
            else {
                panic!("expected x > 0 condition on outer pow select:\n{wgsl}");
            };
            assert!(
                is_const_f(func, zero_x, 0.0),
                "outer condition RHS must be 0.0:\n{wgsl}"
            );
            // Safe base fed into pow() must be `select(1.0, orig_x, x > 0.0)`.
            let naga::Expression::Select {
                condition: safe_cond,
                accept: safe_accept,
                reject: safe_reject,
            } = func.expressions[pow_base]
            else {
                panic!("expected guarded base select inside pow():\n{wgsl}");
            };
            assert_eq!(safe_cond, condition, "safe base must reuse x > 0 condition");
            assert_eq!(
                safe_accept, orig_x,
                "when x > 0, pow() must receive the original base x (not 1.0)"
            );
            assert!(
                is_const_f(func, safe_reject, 1.0),
                "when x <= 0, pow() must receive safe dummy base 1.0"
            );
            // Fallback branch for x <= 0 must be `select(0.0, 1.0, y == 0.0)`.
            let naga::Expression::Select {
                condition: fb_cond,
                accept: fb_accept,
                reject: fb_reject,
            } = func.expressions[reject]
            else {
                panic!("expected y == 0 fallback select for x <= 0:\n{wgsl}");
            };
            let naga::Expression::Binary {
                op: naga::BinaryOperator::Equal,
                left: eq_y,
                right: zero_y,
            } = func.expressions[fb_cond]
            else {
                panic!("expected y == 0 condition on fallback select:\n{wgsl}");
            };
            assert_eq!(eq_y, pow_exp, "fallback condition must test exponent y");
            assert!(
                is_const_f(func, zero_y, 0.0),
                "fallback condition RHS must be 0.0"
            );
            assert!(
                is_const_f(func, fb_accept, 1.0),
                "when x <= 0 && y == 0, pow must yield 1.0"
            );
            assert!(
                is_const_f(func, fb_reject, 0.0),
                "when x <= 0 && y != 0, pow must yield 0.0"
            );
            verified_pow_guards += 1;
        }
    }
    assert_eq!(
        verified_pow_guards, 2,
        "must verify exact select polarity for both scalar and vec3 pow() calls:\n{wgsl}"
    );

    // Also verify GLSL ES 3.00 emission succeeds for both scalar and vector guarded pow().
    let mut glsl = String::new();
    let glsl_opts = naga::back::glsl::Options {
        version: naga::back::glsl::Version::Embedded {
            version: 300,
            is_webgl: false,
        },
        ..Default::default()
    };
    let ep_name = module.entry_points[0].name.clone();
    let pipe_opts = naga::back::glsl::PipelineOptions {
        shader_stage: naga::ShaderStage::Fragment,
        entry_point: ep_name,
        multiview: None,
    };
    let mut writer = naga::back::glsl::Writer::new(
        &mut glsl,
        &module,
        &info,
        &glsl_opts,
        &pipe_opts,
        naga::proc::BoundsCheckPolicies::default(),
    )
    .expect("GLSL ES 3.00 writer must initialize for lowered pow");
    writer
        .write()
        .expect("GLSL ES 3.00 emission must succeed for lowered pow");
    assert!(
        glsl.contains("pow("),
        "GLSL ES 3.00 output must preserve pow() for positive bases:\n{glsl}"
    );
    assert!(
        glsl.contains("mix(") || glsl.contains('?'),
        "GLSL ES 3.00 output must guard non-positive bases:\n{glsl}"
    );
}

#[test]
fn lowers_hlsl_pow_reusing_existing_bool_and_bvec_types() {
    // Control 1: shader that already declares bool and bool3 (bvec3) must not duplicate
    // OpTypeBool or OpTypeVector(bool, 3) when lowering pow().
    // Control 2: shader that already declares bool and bool2 (bvec2) but NOT bool3 must reuse
    // existing OpTypeBool while synthesizing OpTypeVector(bool, 3) for pow(float3, float3).
    for src in [
        r#"
cbuffer Params {
    float3 _A;
    float3 _B;
    float _S;
};
float4 frag() : SV_Target {
    bool3 mask = _A > _B;
    bool flag = _S > 0.5;
    float3 v = mask ? pow(_A, _B) : float3(0.0, 0.0, 0.0);
    float s = flag ? pow(_S, 2.0) : 0.0;
    return float4(v, s);
}
"#,
        r#"
cbuffer Params {
    float2 _P;
    float2 _Q;
    float3 _A;
    float3 _B;
};
float4 frag() : SV_Target {
    bool2 m2 = _P > _Q;
    float2 a2 = m2 ? _P : _Q;
    float3 v3 = pow(_A, _B);
    return float4(v3, a2.x + a2.y);
}
"#,
    ] {
        let spv = fragment_spirv(src);
        let module =
            parse(&spv, ClipSpace::Renderer).expect("lowered pow with existing bools must parse");
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all() - naga::valid::ValidationFlags::BINDINGS,
            naga::valid::Capabilities::default(),
        )
        .validate(&module)
        .expect("lowered pow with existing bools must validate");
        let wgsl =
            naga::back::wgsl::write_string(&module, &info, naga::back::wgsl::WriterFlags::empty())
                .expect("WGSL emission must succeed");
        assert!(
            naga::front::wgsl::parse_str(&wgsl).is_ok(),
            "emitted WGSL must parse back cleanly:\n{wgsl}"
        );
    }
}

#[test]
fn prune_unread_uniform_members_strips_stage_unused_fields_and_preserves_offsets_and_reflection() {
    let hlsl = r#"
        #pragma vertex vert
        #pragma fragment frag
        cbuffer Params {
            float _UsedInVsOnly0;
            float4 _UsedInBoth;
            float _UnusedInterior[64];
            float4 _UsedInFsOnly;
            float _VsOnlyLargeArray[300];
            float4 _TrailingUnread[32];
        };
        struct V2F { float4 pos : SV_POSITION; float v : TEXCOORD0; };
        V2F vert(float4 p : POSITION) {
            V2F o;
            int idx = clamp(int(p.x), 0, 299);
            o.pos = p + _UsedInBoth + float4(_UsedInVsOnly0, _VsOnlyLargeArray[idx], 0.0, 0.0);
            o.v = _VsOnlyLargeArray[idx];
            return o;
        }
        float4 frag(V2F i) : SV_Target {
            return _UsedInBoth + _UsedInFsOnly + float4(i.v, 0.0, 0.0, 0.0);
        }
    "#;
    let mut compiler = crate::ShaderCompiler::new(crate::Settings::default()).unwrap();
    let program = crate::Program {
        file: std::path::PathBuf::new(),
        source: hlsl.into(),
        cg: false,
        light_mode: None,
    };
    let compiled = compiler.compile(&program, &[], false).unwrap();

    // Cross-stage reflection must stay intact for every uniform at its exact original offset.
    let find_u = |name: &str| {
        compiled
            .uniforms
            .iter()
            .find(|u| u.name == name)
            .unwrap_or_else(|| panic!("missing uniform `{name}` in {:?}", compiled.uniforms))
    };
    let u_both = find_u("_UsedInBoth");
    let u_fs = find_u("_UsedInFsOnly");
    let u_vs_arr = find_u("_VsOnlyLargeArray");
    assert_eq!(
        (u_vs_arr.scalar, u_vs_arr.rows, u_vs_arr.columns),
        (crate::Scalar::Float, 1, 1)
    );
    assert_eq!((u_vs_arr.count, u_vs_arr.stride), (300, 16));
    assert!(compiled.uniform_size >= u_vs_arr.offset + 300 * 16);

    // Fragment stage must drop VS-only large array and trailing unread array completely.
    assert!(
        !compiled.fragment.contains("_VsOnlyLargeArray"),
        "fragment WGSL must prune VS-only large array:\n{}",
        compiled.fragment
    );
    assert!(
        !compiled.fragment.contains("_TrailingUnread"),
        "fragment WGSL must prune trailing unread array:\n{}",
        compiled.fragment
    );
    assert!(
        !compiled.vertex.contains("_TrailingUnread"),
        "vertex WGSL must prune trailing unread array:\n{}",
        compiled.vertex
    );
    assert!(
        !compiled.vertex.contains("_UsedInFsOnly"),
        "vertex WGSL must prune FS-only field:\n{}",
        compiled.vertex
    );

    // Verify exact byte offsets of every kept member in both emitted WGSL modules.
    let check_offsets = |wgsl: &str, expected: &[(&str, u32)]| {
        let parsed = naga::front::wgsl::parse_str(wgsl).expect("pruned WGSL must parse");
        let mut layouter = naga::proc::Layouter::default();
        layouter.update(parsed.to_ctx()).unwrap();
        let (_, ubo_g) = parsed
            .global_variables
            .iter()
            .find(|(_, g)| {
                g.space == AddressSpace::Uniform
                    && g.binding
                        == Some(naga::ResourceBinding {
                            group: 0,
                            binding: 0,
                        })
            })
            .expect("binding 0 UBO");
        let TypeInner::Struct { members, span } = &parsed.types[ubo_g.ty].inner else {
            panic!("UBO must be a struct");
        };
        assert!(
            *span <= compiled.uniform_size,
            "pruned UBO span ({span}) must never exceed compiled.uniform_size ({})",
            compiled.uniform_size
        );
        for &(name, offset) in expected {
            let m = members
                .iter()
                .find(|m| m.name.as_deref() == Some(name))
                .unwrap_or_else(|| panic!("kept member `{name}` missing from {members:?}"));
            assert_eq!(m.offset, offset, "offset mismatch for `{name}`");
        }
    };
    check_offsets(
        &compiled.fragment,
        &[
            ("_UsedInBoth", u_both.offset),
            ("_UsedInFsOnly", u_fs.offset),
        ],
    );
    check_offsets(
        &compiled.vertex,
        &[
            ("_UsedInBoth", u_both.offset),
            ("_VsOnlyLargeArray", u_vs_arr.offset),
        ],
    );

    // GLSL ES 3.00 pre-translation must succeed and also omit pruned fields.
    let gles = crate::gles_pretranslate::pretranslate_compiled_gles(&compiled)
        .expect("GLSL ES pre-translation must succeed");
    assert!(!gles.fragment.glsl.contains("_VsOnlyLargeArray"));
    assert!(!gles.fragment.glsl.contains("_TrailingUnread"));
    assert!(!gles.vertex.glsl.contains("_TrailingUnread"));

    // Control: small non-16-aligned single-cbuffer struct (6 floats = 24 bytes) where only `_F4`
    // is read must prune trailing `_F5` (24 -> 20 bytes) and must NOT inflate its struct span
    // above `compiled.uniform_size` (24 bytes) via a 16-byte-aligned `vec4` pad (which would
    // round span up to 32 bytes).
    let small_hlsl = r#"
        #pragma vertex vert
        #pragma fragment frag
        cbuffer Small {
            float _F0; float _F1; float _F2; float _F3; float _KeepLast; float _F5;
        };
        float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
        float4 frag() : SV_Target { return float4(_KeepLast, _KeepLast, _KeepLast, 1.0); }
    "#;
    let small_compiled = compiler
        .compile(
            &crate::Program {
                file: std::path::PathBuf::new(),
                source: small_hlsl.into(),
                cg: false,
                light_mode: None,
            },
            &[],
            false,
        )
        .unwrap();
    assert!(
        !small_compiled.fragment.contains("_F5"),
        "trailing unread _F5 must be pruned:\n{}",
        small_compiled.fragment
    );
    let parsed_small = naga::front::wgsl::parse_str(&small_compiled.fragment).unwrap();
    let (_, small_g) = parsed_small
        .global_variables
        .iter()
        .find(|(_, g)| {
            g.space == AddressSpace::Uniform
                && g.binding
                    == Some(naga::ResourceBinding {
                        group: 0,
                        binding: 0,
                    })
        })
        .unwrap();
    let TypeInner::Struct { members, span } = &parsed_small.types[small_g.ty].inner else {
        panic!("small UBO must be a struct");
    };
    assert!(
        *span <= small_compiled.uniform_size,
        "small pruned UBO span ({span}) must not exceed uniform_size ({})",
        small_compiled.uniform_size
    );
    let keep_offset = small_compiled
        .uniforms
        .iter()
        .find(|u| u.name == "_KeepLast")
        .unwrap()
        .offset;
    assert_eq!(
        members
            .iter()
            .find(|m| m.name.as_deref() == Some("_KeepLast"))
            .unwrap_or_else(|| panic!("_KeepLast missing in:\n{}", small_compiled.fragment))
            .offset,
        keep_offset
    );

    // Control: a uniform block whose pointer escapes (whole-block load) must stay unpruned.
    let mut escaping = naga::front::wgsl::parse_str(
        "struct U { a: vec4<f32>, b: vec4<f32>, c: vec4<f32> }
         @group(0) @binding(0) var<uniform> u: U;
         @fragment fn main() -> @location(0) vec4<f32> {
             let whole = u;
             return whole.a;
         }",
    )
    .unwrap();
    prune_unread_uniform_members(&mut escaping).unwrap();
    let (_, esc_g) = escaping.global_variables.iter().next().unwrap();
    let TypeInner::Struct { members, .. } = &escaping.types[esc_g.ty].inner else {
        panic!();
    };
    assert_eq!(
        members.len(),
        3,
        "escaping whole-block uniform load must not prune any members"
    );

    // Control: a kept nested-struct member with span % 16 != 0 (size 8) followed by a gap and a
    // kept vec4 at offset 32 must NOT emit scalar f32 padding inside WGSL/std140's mandatory
    // roundUp(16, SizeOf(Inner)) = 16 tail before the next member.
    let mut nested = naga::front::wgsl::parse_str(
        "struct Inner { a: f32, b: f32 }
         struct Outer { inner: Inner, gap: vec4<f32>, kept: vec4<f32>, tail: vec4<f32> }
         @group(0) @binding(0) var<uniform> u: Outer;
         @fragment fn main() -> @location(0) vec4<f32> {
             return vec4<f32>(u.inner.a, u.inner.b, u.kept.x, u.kept.y);
         }",
    )
    .unwrap();
    prune_unread_uniform_members(&mut nested).unwrap();
    let (nested_wgsl, _) =
        to_wgsl_checked(&nested).expect("pruned nested-struct UBO must pass Naga validation");
    let (_, nested_g) = nested.global_variables.iter().next().unwrap();
    let TypeInner::Struct { members, .. } = &nested.types[nested_g.ty].inner else {
        panic!();
    };
    let kept_member = members
        .iter()
        .find(|m| m.name.as_deref() == Some("kept"))
        .unwrap_or_else(|| panic!("kept member missing in:\n{nested_wgsl}"));
    assert_eq!(
        kept_member.offset, 32,
        "kept member after nested struct + pruned gap must stay at offset 32:\n{nested_wgsl}"
    );
    assert!(
        !nested_wgsl.contains("tail"),
        "trailing unread member after nested struct must be pruned:\n{nested_wgsl}"
    );
}

#[test]
fn unwrap_padded_uniform_arrays_replaces_scalar_wrapper_structs_with_vec4_and_preserves_reflection()
{
    let hlsl = r#"
        #pragma vertex vert
        #pragma fragment frag
        cbuffer Props {
            float _Radii[300];
            int _Flags[16];
            uint _Masks[16];
            float4 _Tint;
        };
        struct V2F { float4 pos : SV_POSITION; float r : TEXCOORD0; };
        V2F vert(float4 p : POSITION) {
            V2F o;
            int i = clamp(int(p.x), 0, 299);
            int j = clamp(int(p.y), 0, 15);
            float r = _Radii[i] + float(_Flags[j]) + float(_Masks[j]);
            o.pos = p + float4(r, 0.0, 0.0, 0.0);
            o.r = r;
            return o;
        }
        float4 frag(V2F i) : SV_Target {
            return _Tint * i.r;
        }
    "#;
    let mut compiler = crate::ShaderCompiler::new(crate::Settings::default()).unwrap();
    let compiled = compiler
        .compile(
            &crate::Program {
                file: std::path::PathBuf::new(),
                source: hlsl.into(),
                cg: false,
                light_mode: None,
            },
            &[],
            false,
        )
        .unwrap();

    // Reflection must keep exact scalar types and 16-byte stride for SetFloatArray/int/uint arrays.
    for (name, expected_scalar, expected_count) in [
        ("_Radii", crate::Scalar::Float, 300u32),
        ("_Flags", crate::Scalar::Int, 16u32),
        ("_Masks", crate::Scalar::Uint, 16u32),
    ] {
        let u = compiled
            .uniforms
            .iter()
            .find(|u| u.name == name)
            .unwrap_or_else(|| panic!("missing uniform `{name}`"));
        assert_eq!(u.scalar, expected_scalar, "{name}");
        assert_eq!(
            (u.rows, u.columns, u.count, u.stride),
            (1, 1, expected_count, 16),
            "{name}"
        );
    }

    // Vertex WGSL must use direct vec4 arrays (`array<vec4<f32>, 300>`, `vec4<i32>`, `vec4<u32>`)
    // with ZERO synthetic 4-field wrapper structs.
    assert!(
        compiled.vertex.contains("array<vec4<f32>, 300>"),
        "expected vec4<f32> array in VS WGSL:\n{}",
        compiled.vertex
    );
    assert!(
        compiled.vertex.contains("array<vec4<i32>, 16>"),
        "expected vec4<i32> array in VS WGSL:\n{}",
        compiled.vertex
    );
    assert!(
        compiled.vertex.contains("array<vec4<u32>, 16>"),
        "expected vec4<u32> array in VS WGSL:\n{}",
        compiled.vertex
    );
    assert!(
        !compiled.vertex.contains("struct type_"),
        "no synthetic padded wrapper struct should remain in VS WGSL:\n{}",
        compiled.vertex
    );

    // GLSL ES 3.00 pre-translation must emit `vec4 _Radii[300];`, `ivec4 _Flags[16];`,
    // `uvec4 _Masks[16];` with zero wrapper structs, and completely drop them in FS.
    let gles = crate::gles_pretranslate::pretranslate_compiled_gles(&compiled)
        .expect("GLSL ES pre-translation must succeed");
    assert!(
        gles.vertex.glsl.contains("vec4 _Radii[300];"),
        "expected vec4 _Radii[300] in VS GLSL:\n{}",
        gles.vertex.glsl
    );
    assert!(
        !gles.vertex.glsl.contains("struct type_"),
        "no synthetic padded wrapper struct should remain in VS GLSL:\n{}",
        gles.vertex.glsl
    );
    assert!(
        !gles.fragment.glsl.contains("_Radii")
            && !gles.fragment.glsl.contains("_Flags")
            && !gles.fragment.glsl.contains("_Masks"),
        "FS GLSL must prune all VS-only arrays:\n{}",
        gles.fragment.glsl
    );

    // Control: deeply nested index expression (depth >= 16 triggers `name_deep_expressions`)
    // indexing a stride-16 scalar uniform array must NOT bind a uniform pointer to `let` and must
    // still unwrap cleanly to `array<vec4<f32>, 300>` with valid WGSL and GLSL ES.
    let deep_hlsl = r#"
        #pragma vertex vert
        #pragma fragment frag
        cbuffer Props {
            float _Radii[300];
            float4 _Tint;
        };
        struct V2F { float4 pos : SV_POSITION; float r : TEXCOORD0; };
        V2F vert(float4 p : POSITION) {
            V2F o;
            int idx = clamp(
                int(p.x) + (int(p.y) + (int(p.z) + (int(p.w)
                + (int(p.x * 2.0) + (int(p.y * 2.0) + (int(p.z * 2.0) + (int(p.w * 2.0)
                + (int(p.x * 3.0) + (int(p.y * 3.0) + (int(p.z * 3.0) + (int(p.w * 3.0)
                + (int(p.x * 4.0) + (int(p.y * 4.0) + (int(p.z * 4.0) + (int(p.w * 4.0)
                + 1))))))))))))))),
                0,
                299
            );
            float r = _Radii[idx];
            o.pos = p + float4(r, 0.0, 0.0, 0.0);
            o.r = r;
            return o;
        }
        float4 frag(V2F i) : SV_Target {
            return _Tint * i.r;
        }
    "#;
    let deep_compiled = compiler
        .compile(
            &crate::Program {
                file: std::path::PathBuf::new(),
                source: deep_hlsl.into(),
                cg: false,
                light_mode: None,
            },
            &[],
            false,
        )
        .expect("deep-index padded uniform array must compile and validate");
    assert!(
        deep_compiled.vertex.contains("let deep"),
        "deep-index control must actually exercise name_deep_expressions:\n{}",
        deep_compiled.vertex
    );
    assert!(
        deep_compiled.vertex.contains("array<vec4<f32>, 300>"),
        "deep-index array should unwrap to vec4<f32>:\n{}",
        deep_compiled.vertex
    );
    assert!(
        !deep_compiled.vertex.contains("struct type_"),
        "no synthetic wrapper struct should remain in deep-index VS WGSL:\n{}",
        deep_compiled.vertex
    );
    crate::gles_pretranslate::pretranslate_compiled_gles(&deep_compiled)
        .expect("deep-index GLSL ES pre-translation must succeed");

    // Control: when a field pointer `&u.arr[i].m0` is bound to a `let` alias (appears in
    // `named_expressions`), `unwrap_padded_uniform_arrays` must conservatively keep the wrapper
    // struct untouched instead of changing the pointee type or leaving an invalid `let` binding.
    let mut escaping_field = naga::front::wgsl::parse_str(
        "struct Wrap { m0: f32, m1: f32, m2: f32, m3: f32 }
         struct U { arr: array<Wrap, 8> }
         @group(0) @binding(0) var<uniform> u: U;
         @fragment fn main() -> @location(0) vec4<f32> {
             let p = &u.arr[2].m0;
             return vec4<f32>(*p, 0.0, 0.0, 1.0);
         }",
    )
    .unwrap();
    unwrap_padded_uniform_arrays(&mut escaping_field);
    let (esc_wgsl, _) = to_wgsl_checked(&escaping_field)
        .expect("aliased field pointer control must remain valid WGSL");
    assert!(
        esc_wgsl.contains("struct Wrap"),
        "wrapper struct must NOT be unwrapped when a field pointer is aliased/named:\n{esc_wgsl}"
    );

    // Control 1 (non-16-aligned cbuffer span): `cbuffer { float _Arr[4]; float _Tail; }` has
    // span = 68 (align 4). Unwrapping `_Arr` to `array<vec4<f32>, 4>` would raise struct alignment
    // to 16 and fail Naga `Disalignment::StructSpan` (or exceed `uniform_size = 68`). It must
    // safely skip unwrapping and compile/pre-translate cleanly.
    let tail_only_hlsl = r#"
        #pragma vertex vert
        #pragma fragment frag
        cbuffer Props {
            float _Arr[4];
            float _Tail;
        };
        struct V2F { float4 pos : SV_POSITION; float v : TEXCOORD0; };
        V2F vert(float4 p : POSITION) {
            V2F o;
            int idx = clamp(int(p.x), 0, 3);
            o.pos = p;
            o.v = _Arr[idx] + _Tail;
            return o;
        }
        float4 frag(V2F i) : SV_Target {
            return float4(i.v, _Tail, 0.0, 1.0);
        }
    "#;
    let tail_only = compiler
        .compile(
            &crate::Program {
                file: std::path::PathBuf::new(),
                source: tail_only_hlsl.into(),
                cg: false,
                light_mode: None,
            },
            &[],
            false,
        )
        .expect("non-16-aligned scalar array + tail cbuffer must compile cleanly");
    assert_eq!(tail_only.uniform_size, 68);
    let tail_parsed = naga::front::wgsl::parse_str(&tail_only.vertex).unwrap();
    let (_, tail_g) = tail_parsed
        .global_variables
        .iter()
        .find(|(_, g)| {
            g.space == AddressSpace::Uniform
                && g.binding
                    == Some(naga::ResourceBinding {
                        group: 0,
                        binding: 0,
                    })
        })
        .unwrap();
    let TypeInner::Struct { span, .. } = tail_parsed.types[tail_g.ty].inner else {
        panic!();
    };
    assert!(
        span <= tail_only.uniform_size,
        "VS uniform span ({span}) must not exceed uniform_size ({})",
        tail_only.uniform_size
    );
    crate::gles_pretranslate::pretranslate_compiled_gles(&tail_only)
        .expect("non-16-aligned scalar array + tail GLSL ES pre-translation must succeed");

    // Control 2 (pass ordering with `prune_unread_uniform_members`): original cbuffer has
    // `span = 96` (16-byte aligned) because of `_FsOnly: float4`. Running `unwrap` BEFORE `prune`
    // unwraps `_Arr` to `array<vec4<f32>, 4>` first, so `prune` sees alignment 16 and shrinks VS
    // span from 96 to 80 (`<= 96`) instead of shrinking to 68 and breaking Naga validation.
    let pruned_tail_hlsl = r#"
        #pragma vertex vert
        #pragma fragment frag
        cbuffer Props {
            float _Arr[4];
            float _Tail;
            float4 _FsOnly;
        };
        struct V2F { float4 pos : SV_POSITION; float v : TEXCOORD0; };
        V2F vert(float4 p : POSITION) {
            V2F o;
            int idx = clamp(int(p.x), 0, 3);
            o.pos = p;
            o.v = _Arr[idx] + _Tail;
            return o;
        }
        float4 frag(V2F i) : SV_Target {
            return _FsOnly * i.v;
        }
    "#;
    let pruned_tail = compiler
        .compile(
            &crate::Program {
                file: std::path::PathBuf::new(),
                source: pruned_tail_hlsl.into(),
                cg: false,
                light_mode: None,
            },
            &[],
            false,
        )
        .expect("scalar array + tail + FS-only float4 cbuffer must compile cleanly");
    assert_eq!(pruned_tail.uniform_size, 96);
    assert!(
        pruned_tail.vertex.contains("array<vec4<f32>, 4>"),
        "VS must still unwrap _Arr to array<vec4<f32>, 4> when original span is 16-aligned:\n{}",
        pruned_tail.vertex
    );
    assert!(
        !pruned_tail.vertex.contains("_FsOnly"),
        "VS must still prune unread trailing _FsOnly:\n{}",
        pruned_tail.vertex
    );
    let pt_parsed = naga::front::wgsl::parse_str(&pruned_tail.vertex).unwrap();
    let (_, pt_g) = pt_parsed
        .global_variables
        .iter()
        .find(|(_, g)| {
            g.space == AddressSpace::Uniform
                && g.binding
                    == Some(naga::ResourceBinding {
                        group: 0,
                        binding: 0,
                    })
        })
        .unwrap();
    let TypeInner::Struct { span: pt_span, .. } = pt_parsed.types[pt_g.ty].inner else {
        panic!();
    };
    assert_eq!(
        pt_span, 80,
        "VS pruned struct span should be roundUp(16, 68) = 80 <= 96"
    );
    crate::gles_pretranslate::pretranslate_compiled_gles(&pruned_tail)
        .expect("pruned scalar array + tail GLSL ES pre-translation must succeed");
}

#[test]
fn promote_readonly_const_locals_handles_repeated_identical_stores_and_rejects_differing_ones() {
    // Unrolled multi-tap post-processing kernel pattern (e.g. 16-tap disk filter) where the
    // compiler emits repeated identical `OpStore`s of the same `static const` array into one local.
    let hlsl = r#"
        static const float2 kDisk[16] = {
            float2(0.0, 0.0), float2(0.5, 0.0), float2(0.4, 0.3), float2(0.3, 0.4),
            float2(0.0, 0.5), float2(-0.3, 0.4), float2(-0.4, 0.3), float2(-0.5, 0.0),
            float2(-0.4, -0.3), float2(-0.3, -0.4), float2(0.0, -0.5), float2(0.3, -0.4),
            float2(0.4, -0.3), float2(0.25, 0.25), float2(-0.25, 0.25), float2(0.25, -0.25)
        };
        int _Offset;
        float4 frag() : SV_Target {
            float2 acc = float2(0.0, 0.0);
            [unroll]
            for (int i = 0; i < 16; ++i) {
                acc += kDisk[(i + _Offset) & 15];
            }
            return float4(acc, 0.0, 1.0);
        }
    "#;
    let spv = fragment_spirv(hlsl);
    let mut module = parse(&spv, ClipSpace::Renderer).unwrap();
    promote_readonly_const_locals(&mut module);
    let (wgsl, _) = to_wgsl_checked(&module).expect("promoted repeated-store WGSL must validate");
    assert_eq!(
        wgsl.matches("array<vec2<f32>, 16>(").count(),
        1,
        "all repeated identical stores of kDisk must collapse to one module const:\n{wgsl}"
    );
    assert!(
        !wgsl.contains("var local"),
        "no local array variable should remain after promoting repeated identical stores:\n{wgsl}"
    );

    // Controls that must NOT be promoted:
    // 1. A local array reassigned with TWO DIFFERENT constant arrays.
    // 2. A local array stored only inside an `if` branch and read outside (non-dominating store).
    // 3. A local array read BEFORE its store inside a loop (store does not dominate the read).
    let control_hlsl = r#"
        static const float2 kA[4] = { float2(1,0), float2(0,1), float2(-1,0), float2(0,-1) };
        static const float2 kB[4] = { float2(2,0), float2(0,2), float2(-2,0), float2(0,-2) };
        int _Idx;
        int _Pick;
        float4 frag() : SV_Target {
            float2 diff_arr[4] = kA;
            float2 r0 = diff_arr[_Idx & 3];
            diff_arr = kB;
            float2 r1 = diff_arr[(_Idx + 1) & 3];

            float2 cond_arr[4];
            if (_Pick != 0) {
                cond_arr = kA;
            }
            float2 r2 = cond_arr[_Idx & 3];

            float2 loop_arr[4];
            float2 r3 = float2(0.0, 0.0);
            [loop]
            for (int i = 0; i < _Pick; ++i) {
                r3 += loop_arr[(_Idx + i) & 3];
                loop_arr = kA;
            }
            return float4(r0 + r2, r1 + r3);
        }
    "#;
    let ctrl_spv = fragment_spirv(control_hlsl);
    let mut ctrl_mod = parse(&ctrl_spv, ClipSpace::Renderer).unwrap();
    promote_readonly_const_locals(&mut ctrl_mod);
    let remaining = ctrl_mod
        .functions
        .iter()
        .map(|(_, f)| f)
        .chain(ctrl_mod.entry_points.iter().map(|ep| &ep.function))
        .flat_map(|f| f.local_variables.iter())
        .filter(|(_, lv)| matches!(ctrl_mod.types[lv.ty].inner, TypeInner::Array { .. }))
        .count();
    assert!(
        remaining >= 3,
        "all 3 control local arrays (differing stores, conditional-only store, read-before-store loop) must remain local variables; got {remaining}"
    );
    to_wgsl_checked(&ctrl_mod)
        .expect("control module with non-promotable constant stores must validate");
}
