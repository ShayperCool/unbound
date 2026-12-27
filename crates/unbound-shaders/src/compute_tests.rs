use super::*;
use crate::Settings;

#[test]
fn kernel_cache_key_separates_its_fields() {
    let rw = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    };
    // Field boundaries move without the bytes changing: every key must differ.
    let a = kernel_cache_key("s", "CSMain", &rw(&[("ab", "Rgba8Unorm")]), false);
    let b = kernel_cache_key("s", "CSMain", &rw(&[("a", "bRgba8Unorm")]), false);
    let c = kernel_cache_key("s", "CSMai", &rw(&[("nab", "Rgba8Unorm")]), false);
    let d = kernel_cache_key("sCS", "Main", &rw(&[]), false);
    let e = kernel_cache_key("s", "CSMain", &rw(&[]), false);
    // A kernel compiled for OpenGL's shading language is cached apart.
    assert_ne!(
        kernel_cache_key("s", "CSMain", &rw(&[]), false),
        kernel_cache_key("s", "CSMain", &rw(&[]), true)
    );
    let all = [&a, &b, &c, &d, &e];
    for (i, x) in all.iter().enumerate() {
        for y in &all[i + 1..] {
            assert_ne!(x, y);
        }
    }
    assert_eq!(
        a,
        kernel_cache_key("s", "CSMain", &rw(&[("ab", "Rgba8Unorm")]), false)
    );
}

const SOURCE: &str = r#"
#pragma kernel Fill
#pragma kernel Scale SCALE_TWICE=1
#pragma multi_compile __ OFFSET_ON
RWStructuredBuffer<float> _Values;
StructuredBuffer<float4> _Input;
RWTexture2D<float4> _Result;
Texture2D<float4> _Source;
SamplerState sampler_Source;
float _Factor;
float4 _Tint;
cbuffer Params { uint _Count; float _Offset; };
[numthreads(8, 4, 1)]
void Fill(uint3 id : SV_DispatchThreadID)
{
float v = _Input[id.x].x * _Factor;
#ifdef OFFSET_ON
v += _Offset;
#endif
if (id.x < _Count) _Values[id.x] = v;
_Result[id.xy] = _Tint * _Source.SampleLevel(sampler_Source, float2(0.5, 0.5), 0);
}
[numthreads(64, 1, 1)]
void Scale(uint3 id : SV_DispatchThreadID)
{
#ifdef SCALE_TWICE
_Values[id.x] = _Values[id.x] * 2;
#endif
}
"#;

fn program() -> ComputeProgram {
    ComputeProgram {
        file: PathBuf::from("Test.compute"),
        source: SOURCE.into(),
    }
}

#[test]
fn typed_scalar_buffers_become_structured_buffers_of_their_element() {
    let source = "RWBuffer<uint> a; Buffer< float > b; RWBuffer<float4> c; StructuredBuffer<uint> d; \
                  RWStructuredBuffer<int> e; ByteAddressBuffer f; MyBuffer<uint> g; Buffer<int>h;";
    assert_eq!(
        typed_scalar_buffers_as_structured(source),
        "RWStructuredBuffer<uint> a; StructuredBuffer<float> b; RWBuffer<float4> c; StructuredBuffer<uint> d; \
                  RWStructuredBuffer<int> e; ByteAddressBuffer f; MyBuffer<uint> g; StructuredBuffer<int>h;"
    );
}

/// A character of several bytes right before a typed buffer's name is not split (it is
/// no identifier's part, so the name is the buffer's).
#[test]
fn a_character_of_several_bytes_before_a_typed_buffer_is_not_split() {
    assert_eq!(
        typed_scalar_buffers_as_structured("\"\u{20ac}Buffer<uint>\" Buffer<uint> b;"),
        "\"\u{20ac}StructuredBuffer<uint>\" StructuredBuffer<uint> b;"
    );
}

/// A kernel writing a `RWBuffer<uint>` and reading a `Buffer<uint>` translates: both are
/// the words of their buffers.
#[test]
fn a_kernel_with_typed_scalar_buffers_translates() {
    let program = ComputeProgram {
        file: PathBuf::from("Typed.compute"),
        source: "#pragma kernel K\nRWBuffer<uint> outArgs;\nBuffer<uint> counts;\n[numthreads(64,1,1)] void K(uint3 id : SV_DispatchThreadID) { outArgs[id.x * 10] = counts[id.x] + counts.Load(id.x + 1); }".into(),
    };
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let kernel = compiler.compile_kernel(&program, "K", &[], &[]).unwrap();
    assert!(
        kernel.wgsl.contains("outArgs") && kernel.wgsl.contains("counts"),
        "{}",
        kernel.wgsl
    );
    let module = naga::front::wgsl::parse_str(&kernel.wgsl).unwrap();
    let storage = module
        .global_variables
        .iter()
        .filter(|(_, v)| matches!(v.space, naga::AddressSpace::Storage { .. }))
        .count();
    assert_eq!(storage, 2);
}

#[test]
fn packed_float3_buffers_support_whole_vector_and_component_accesses() {
    let program = ComputeProgram {
        file: PathBuf::from("Packed.compute"),
        source: "#pragma kernel Copy\nRWStructuredBuffer<float3> values;\n[numthreads(1,1,1)] void Copy(uint3 id : SV_DispatchThreadID) { float3 v = values[id.x]; values[id.x + 1] = v + 1; values[id.x].y = 9; }".into(),
    };
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let kernel = compiler.compile_kernel(&program, "Copy", &[], &[]).unwrap();
    let module = naga::front::wgsl::parse_str(&kernel.wgsl).unwrap();
    assert!(module.types.iter().any(|(_, t)| matches!(
        t.inner,
        naga::TypeInner::Array {
            size: naga::ArraySize::Dynamic,
            stride: 12,
            ..
        }
    )));
}

#[test]
fn packed_struct_buffers_use_tight_hlsl_offsets_for_float3_fields() {
    let program = ComputeProgram {
        file: PathBuf::from("PackedStruct.compute"),
        source: "#pragma kernel Run
struct OBB {
float3 corner;
float3 X;
float3 Y;
float3 Z;
int a;
int b;
int c;
int d;
};
RWStructuredBuffer<OBB> _Boxes;
RWStructuredBuffer<float4> _Out;
float3 Sum(OBB obb) { return obb.corner + obb.X + obb.Y + obb.Z; }
[numthreads(1,1,1)]
void Run(uint3 id : SV_DispatchThreadID) {
OBB obb = _Boxes[id.x];
_Out[id.x] = float4(Sum(obb), float(obb.a + obb.b + obb.c + obb.d));
obb.Y = obb.X;
_Boxes[id.x] = obb;
_Boxes[id.x].Z = float3(1, 2, 3);
_Boxes[id.x].X.y = 4.0;
}"
        .into(),
    };
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let kernel = compiler.compile_kernel(&program, "Run", &[], &[]).unwrap();
    let module = naga::front::wgsl::parse_str(&kernel.wgsl).unwrap();
    // 4 x float3 (48 B) + 4 x int (16 B) = 64 B, not 80 B (std430).
    assert!(
        module.types.iter().any(|(_, t)| matches!(
            t.inner,
            naga::TypeInner::Array {
                size: naga::ArraySize::Dynamic,
                stride: 64,
                ..
            }
        )),
        "expected 64-byte stride in WGSL:\n{}",
        kernel.wgsl
    );
}

/// A kernel can fetch stored depth while comparing through a separate binding in GLSL.
/// Other backends and comparison-only kernels retain their original resource count.
#[test]
fn a_kernel_can_load_a_compared_texture_in_opengl_shading_language() {
    let program = |body: &str| ComputeProgram {
        file: PathBuf::from("Depth.compute"),
        source: format!(
            "#pragma kernel K\nTexture2D<float> _Depth;\nSamplerComparisonState sampler_Depth;\nRWStructuredBuffer<float> _Out;\n[numthreads(1, 1, 1)] void K(uint3 id : SV_DispatchThreadID) {{ _Out[0] = {body}; }}"
        ),
    };
    let compile = |body: &str, opengl_shading_language| {
        let mut compiler = ShaderCompiler::new(Settings {
            opengl_shading_language,
            ..Settings::default()
        })
        .unwrap();
        compiler.compile_kernel(&program(body), "K", &[], &[])
    };
    let both = "_Depth.SampleCmpLevelZero(sampler_Depth, float2(0.5, 0.5), 0.5) + _Depth.Load(int3(0, 0, 0))";
    let gl = compile(both, true).unwrap();
    let textures = |kernel: &CompiledKernel| {
        kernel
            .resources
            .iter()
            .filter(|r| matches!(r.kind, ResourceKind::Texture { .. }))
            .count()
    };
    assert_eq!(textures(&gl), 2);
    for sample in ["float", "depth"] {
        assert!(gl.resources.iter().any(|r| r.name == "_Depth"
            && matches!(&r.kind, ResourceKind::Texture { sample: kind, .. } if kind == sample)));
    }
    assert_eq!(textures(&compile(both, false).unwrap()), 1);
    compile(
        "_Depth.SampleCmpLevelZero(sampler_Depth, float2(0.5, 0.5), 0.5)",
        true,
    )
    .unwrap();
}

#[test]
fn compared_fetches_reject_unavailable_depth_copy_shapes_and_mips() {
    let compile = |array: bool, location: &str, gl: bool| {
        let (texture, sample_coord) = if array {
            ("Texture2DArray<float>", "float3(.25,.5,1)")
        } else {
            ("Texture2D<float>", "float2(.25,.5)")
        };
        let program = ComputeProgram {
            file: PathBuf::from("DepthFetch.compute"),
            source: format!(
                "#pragma kernel K\n{texture} _Depth; SamplerComparisonState sampler_Depth; RWStructuredBuffer<float2> _Out; [numthreads(1,1,1)] void K(uint3 id : SV_DispatchThreadID) {{ _Out[0] = float2(_Depth.SampleCmpLevelZero(sampler_Depth, {sample_coord}, .5), _Depth.Load({location})); }}"
            ),
        };
        ShaderCompiler::new(Settings {
            opengl_shading_language: gl,
            ..Settings::default()
        })
        .unwrap()
        .compile_kernel(&program, "K", &[], &[])
    };
    // Coordinates outside the original two-texel probe remain valid.
    compile(false, "int3(3,5,0)", true).unwrap();
    for (array, location, message) in [
        (true, "int4(0,0,1,0)", "non-array, single-sampled 2D"),
        (false, "int3(0,0,2)", "constant mip zero"),
        (false, "int3(0,0,id.x)", "constant mip zero"),
    ] {
        let error = compile(array, location, true).unwrap_err();
        assert!(format!("{error:#}").contains(message), "{error:#}");
        compile(array, location, false).unwrap();
    }
}

#[test]
fn reserved_entry_names_match_emitted_wgsl() {
    let program = ComputeProgram {
        file: PathBuf::from("Reserved.compute"),
        source: "#pragma kernel array\nRWStructuredBuffer<float> _Out;\n[numthreads(1, 1, 1)] void array(uint3 id : SV_DispatchThreadID) { _Out[id.x] = 1; }".into(),
    };
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let kernel = compiler
        .compile_kernel(&program, "array", &[], &[])
        .unwrap();
    let module = naga::front::wgsl::parse_str(&kernel.wgsl).unwrap();
    assert_ne!(kernel.entry, "array");
    assert_eq!(module.entry_points[0].name, kernel.entry);
}

/// Append, Consume and counter methods compile with each buffer's hidden counter in a block
/// of its own, `<name>@count`, which the renderer binds to the buffer's counter.
#[test]
fn counters_are_blocks_named_after_their_buffers() {
    let program = ComputeProgram {
        file: PathBuf::from("Counters.compute"),
        source: r#"
#pragma kernel Append
#pragma kernel Consume
#pragma kernel Count
AppendStructuredBuffer<uint> _Append;
ConsumeStructuredBuffer<uint> _Consume;
RWStructuredBuffer<uint> _Counter;
RWStructuredBuffer<uint> _Out;
[numthreads(64, 1, 1)] void Append(uint3 id : SV_DispatchThreadID) { if (id.x % 3 == 0) _Append.Append(id.x); }
[numthreads(8, 1, 1)] void Consume(uint3 id : SV_DispatchThreadID) { _Out[id.x] = _Consume.Consume(); }
[numthreads(16, 1, 1)] void Count(uint3 id : SV_DispatchThreadID) { uint i = _Counter.IncrementCounter(); _Counter[i] = id.x; InterlockedAdd(_Out[0], 1); }
"#
        .into(),
    };
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    for (kernel, buffer) in [
        ("Append", "_Append"),
        ("Consume", "_Consume"),
        ("Count", "_Counter"),
    ] {
        let k = compiler.compile_kernel(&program, kernel, &[], &[]).unwrap();
        let names: Vec<_> = k.resources.iter().map(|r| r.name.as_str()).collect();
        let counter = format!("{buffer}@count");
        assert!(names.contains(&buffer), "{kernel}: {names:?}");
        assert!(names.contains(&counter.as_str()), "{kernel}: {names:?}");
        naga::front::wgsl::parse_str(&k.wgsl).unwrap();
    }
}

/// A cbuffer's block carries the cbuffer's name, which a constant buffer binds it by
/// (`ComputeShader.SetConstantBuffer`); loose uniforms stay in `$Global`.
#[test]
fn cbuffer_blocks_are_named_after_their_cbuffers() {
    let program = ComputeProgram {
        file: PathBuf::from("Constants.compute"),
        source: "#pragma kernel Read\ncbuffer Params { uint4 _Values; };\nuint _Tag;\nRWStructuredBuffer<uint> _Out;\n[numthreads(4, 1, 1)] void Read(uint id : SV_DispatchThreadID) { _Out[id] = _Values[id] + _Tag; }".into(),
    };
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let k = compiler.compile_kernel(&program, "Read", &[], &[]).unwrap();
    let block = |member: &str| {
        k.blocks
            .iter()
            .find(|b| b.uniforms.iter().any(|u| u.name == member))
            .map(|b| b.name.clone())
    };
    assert_eq!(
        block("_Values").as_deref(),
        Some("Params"),
        "{:?}",
        k.blocks
    );
    assert_eq!(block("_Tag").as_deref(), Some("$Global"), "{:?}", k.blocks);
}

/// Render textures of the normalized 16-bit formats are written in them (where the device
/// lets kernels write them, the renderer stores them so and names them here).
#[test]
fn rw_textures_compile_in_normalized_16_bit_formats() {
    use naga::StorageFormat as F;
    assert_eq!(storage_format("Rg16Unorm"), Some(F::Rg16Unorm));
    assert_eq!(storage_format("Rgba16Unorm"), Some(F::Rgba16Unorm));
    assert_eq!(storage_format("R16Unorm"), Some(F::R16Unorm));
    assert_eq!(storage_format("Rgb10a2Uint"), Some(F::Rgb10a2Uint));
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    for (name, wgsl) in [
        ("R16Unorm", "r16unorm"),
        ("Rg16Unorm", "rg16unorm"),
        ("Rgba16Unorm", "rgba16unorm"),
        ("R16Snorm", "r16snorm"),
        ("Rg16Snorm", "rg16snorm"),
        ("Rgba16Snorm", "rgba16snorm"),
    ] {
        let k = compiler
            .compile_kernel(&program(), "Fill", &[], &[("_Result".into(), name.into())])
            .unwrap();
        let result = k.resources.iter().find(|r| r.name == "_Result").unwrap();
        assert_eq!(
            result.kind,
            ResourceKind::StorageTexture {
                dim: TextureDim::D2,
                format: name.into(),
                write_only: true
            }
        );
        assert!(k.wgsl.contains(wgsl), "{}", k.wgsl);
    }
}

#[test]
fn kernels_and_keywords() {
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let p = compiler.compute_pragmas(&program()).unwrap();
    let names: Vec<_> = p.kernels.iter().map(|k| k.name.as_str()).collect();
    assert_eq!(names, ["Fill", "Scale"]);
    assert_eq!(p.kernels[1].defines, [("SCALE_TWICE".into(), "1".into())]);
    assert_eq!(p.select(&["OFFSET_ON".into()]), ["OFFSET_ON"]);
}

/// A buffer with a counter passed to a function, as the Visual Effect Graph's output kernels
/// append to their indirect buffers: the function works on the buffer the call names.
#[test]
fn compiles_a_counter_buffer_passed_to_a_function() {
    let source = "#pragma kernel Append\n\
        struct Kvp { float sortKey; uint index; };\n\
        RWStructuredBuffer<Kvp> outputBuffer0;\n\
        RWStructuredBuffer<Kvp> outputBuffer1;\n\
        void AppendOutput(RWStructuredBuffer<Kvp> outputBuffer, Kvp output, uint slot, uint increment = 1)\n\
        {\n\
            uint at;\n\
            InterlockedAdd(outputBuffer[slot].index, increment, at);\n\
            outputBuffer[at] = output;\n\
        }\n\
        [numthreads(64,1,1)]\n\
        void Append(uint3 id : SV_DispatchThreadID)\n\
        {\n\
            Kvp k; k.sortKey = 1; k.index = id.x;\n\
            AppendOutput(outputBuffer0, k, 0);\n\
            AppendOutput(outputBuffer1, k, 0, 2);\n\
        }\n";
    let program = ComputeProgram {
        file: PathBuf::from("Append.compute"),
        source: source.into(),
    };
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let k = compiler
        .compile_kernel(&program, "Append", &[], &[])
        .unwrap();
    for buffer in ["outputBuffer0", "outputBuffer1"] {
        assert!(
            k.resources
                .iter()
                .any(|r| r.name == buffer && r.kind == ResourceKind::Buffer { read_only: false }),
            "{buffer} in {:?}",
            k.resources
        );
    }
    assert_eq!(k.wgsl.matches("atomicAdd(").count(), 2, "{}", k.wgsl);
}

#[test]
fn compiles_a_kernel() {
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let k = compiler
        .compile_kernel(
            &program(),
            "Fill",
            &["OFFSET_ON".into()],
            &[("_Result".into(), "Rgba8Unorm".into())],
        )
        .unwrap();
    assert_eq!(k.workgroup_size, [8, 4, 1]);
    let kind = |n: &str| {
        k.resources
            .iter()
            .find(|r| r.name == n)
            .map(|r| r.kind.clone())
            .unwrap_or_else(|| panic!("{n} in {:?}", k.resources))
    };
    assert_eq!(kind("_Values"), ResourceKind::Buffer { read_only: false });
    assert_eq!(kind("_Input"), ResourceKind::Buffer { read_only: true });
    assert_eq!(
        kind("_Result"),
        ResourceKind::StorageTexture {
            dim: TextureDim::D2,
            format: "Rgba8Unorm".into(),
            write_only: true
        }
    );
    assert!(
        matches!(kind("sampler_Source"), ResourceKind::Sampler { texture: Some(t), .. } if t == "Source" || t == "_Source")
    );
    let members: Vec<_> = k
        .blocks
        .iter()
        .flat_map(|b| b.uniforms.iter().map(|u| u.name.as_str()))
        .collect();
    for name in ["_Factor", "_Tint", "_Count", "_Offset"] {
        assert!(members.contains(&name), "{name} in {members:?}");
    }
    assert!(k.wgsl.contains("@compute"), "{}", k.wgsl);
    assert!(k.wgsl.contains("rgba8unorm"), "{}", k.wgsl);
    let second = compiler
        .compile_kernel(&program(), "Scale", &[], &[])
        .unwrap();
    assert_eq!(second.workgroup_size, [64, 1, 1]);
}

/// A sampler that gathers an integer texture is marked unfiltered (STP gathers its packed
/// depth and motion through a point sampler); one sampling a float texture is not.
#[test]
fn samplers_of_integer_textures_are_unfiltered() {
    let program = ComputeProgram {
        file: PathBuf::from("Gather.compute"),
        source: "#pragma kernel Main\nTexture2D<uint> _Ids; Texture2D _Color;\n\
            SamplerState s_point_clamp_sampler; SamplerState s_linear_clamp_sampler;\n\
            RWStructuredBuffer<float> _Out;\n\
            [numthreads(1,1,1)] void Main(uint3 id : SV_DispatchThreadID) \
            { _Out[id.x] = _Ids.GatherRed(s_point_clamp_sampler, float2(0.5, 0.5)).x \
            + _Color.SampleLevel(s_linear_clamp_sampler, float2(0.5, 0.5), 0).x; }"
            .into(),
    };
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let k = compiler.compile_kernel(&program, "Main", &[], &[]).unwrap();
    let unfiltered = |n: &str| {
        k.resources
            .iter()
            .find(|r| r.name == n)
            .map(|r| match r.kind {
                ResourceKind::Sampler { unfiltered, .. } => unfiltered,
                _ => panic!("{n} is not a sampler"),
            })
    };
    assert_eq!(unfiltered("s_point_clamp_sampler"), Some(true));
    assert_eq!(unfiltered("s_linear_clamp_sampler"), Some(false));
}
#[test]
fn multisampled_compute_loads_preserve_sample_queries() {
    let program = ComputeProgram {
        file: PathBuf::from("Multisampled.compute"),
        source: r#"
#pragma kernel Main
Texture2DMS<float4> _Source;
Texture2D<float4> _Single;
RWStructuredBuffer<float4> _Out;
[numthreads(1,1,1)] void Main(uint3 id : SV_DispatchThreadID) {
uint w,h,s; _Source.GetDimensions(w,h,s);
_Out[0] = _Source.Load(int2(id.xy), s - 1) + _Single.Load(int3(0,0,0));
}"#
        .into(),
    };
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let compiled = compiler.compile_kernel(&program, "Main", &[], &[]).unwrap();
    let multisampled = |name| {
        compiled.resources.iter().find_map(|r| {
            if r.name != name {
                return None;
            }
            match r.kind {
                ResourceKind::Texture { multisampled, .. } => Some(multisampled),
                _ => None,
            }
        })
    };
    assert_eq!(multisampled("_Source"), Some(true));
    assert_eq!(multisampled("_Single"), Some(false));
    assert!(compiled.wgsl.contains("texture_multisampled_2d<f32>"));
    assert!(compiled.wgsl.contains("textureNumSamples"));
}

#[test]
fn named_and_predefined_compute_samplers_keep_distinct_bindings() {
    let program = ComputeProgram {
        file: PathBuf::from("SamplerBindings.compute"),
        source: r#"#pragma kernel Main
Texture2D<float4> _Source;
SamplerState sampler_Source;
SamplerState s_linear_clamp_sampler;
SamplerState s_point_repeat_sampler;
RWStructuredBuffer<float4> _Out;
[numthreads(1,1,1)] void Main(uint3 id : SV_DispatchThreadID) {
_Out[0] = _Source.SampleLevel(sampler_Source, float2(.5,.5), 0);
_Out[1] = _Source.SampleLevel(s_linear_clamp_sampler, float2(.5,.5), 0);
_Out[2] = _Source.SampleLevel(s_point_repeat_sampler, float2(.5,.5), 0);
}"#
        .into(),
    };
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let compiled = compiler.compile_kernel(&program, "Main", &[], &[]).unwrap();
    let samplers: Vec<_> = compiled
        .resources
        .iter()
        .filter_map(|resource| {
            if let ResourceKind::Sampler {
                texture,
                comparison,
                unfiltered,
            } = &resource.kind
            {
                assert!(!comparison && !unfiltered);
                Some((resource.name.as_str(), texture.as_deref()))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(samplers.len(), 3);
    // The texture has a variable for each of them, every one bound by the texture's name.
    let textures: Vec<u32> = compiled
        .resources
        .iter()
        .filter(|r| matches!(r.kind, ResourceKind::Texture { .. }))
        .map(|r| {
            assert_eq!(r.name, "_Source");
            r.binding
        })
        .collect();
    assert_eq!(textures.len(), 3);
    assert!(textures[0] != textures[1] && textures[1] != textures[2]);
    assert!(
        samplers
            .iter()
            .any(|&(name, texture)| name == "sampler_Source"
                && matches!(texture, Some("Source" | "_Source")))
    );
    assert!(samplers.contains(&("s_linear_clamp_sampler", None)));
    assert!(samplers.contains(&("s_point_repeat_sampler", None)));
}

#[test]
fn rw_texture_struct_members_specialize_formats_and_compile() {
    // Mirrors ProbeVolumeBlendStates.compute: the helper function is defined before
    // the RWTexture3D globals it writes through the struct parameter.
    let program = ComputeProgram {
        file: PathBuf::from("ApvBlendLike.compute"),
        source: r#"#pragma kernel Blend
struct APVResourcesRW {
RWTexture3D<float4> L0;
RWTexture3D<float4> L1;
RWTexture3D<float4> UnusedL2;
};
void Store(APVResourcesRW r, int3 loc, float4 a, float4 b) {
r.L0[loc].rgba = a;
r.L1[loc].rgba = b;
}
Texture3D<float4> _State0_L0;
Texture3D<float4> _State1_L0;
RWTexture3D<float4> _Out_L0;
RWTexture3D<float4> _Out_L1;
[numthreads(4, 4, 4)]
void Blend(uint3 id : SV_DispatchThreadID) {
float4 s0 = _State0_L0.Load(int4(id, 0));
float4 s1 = _State1_L0.Load(int4(id, 0));
APVResourcesRW output;
output.L0 = _Out_L0;
output.L1 = _Out_L1;
Store(output, int3(id), lerp(s0, s1, 0.5), s0);
}"#
        .into(),
    };
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let compiled = compiler
        .compile_kernel(
            &program,
            "Blend",
            &[],
            &[
                ("_Out_L0".into(), "Rgba16Float".into()),
                ("_Out_L1".into(), "Rgba8Unorm".into()),
            ],
        )
        .unwrap();
    let storage_format = |name: &str| {
        compiled.resources.iter().find_map(|r| match &r.kind {
            ResourceKind::StorageTexture { format, .. } if r.name == name => Some(format.as_str()),
            _ => None,
        })
    };
    assert_eq!(storage_format("_Out_L0"), Some("Rgba16Float"));
    assert_eq!(storage_format("_Out_L1"), Some("Rgba8Unorm"));
}

#[test]
fn out_float3_called_with_uint3_compiles() {
    let program = ComputeProgram {
        file: PathBuf::from("ApvUploadLike.compute"),
        source: r#"#pragma kernel Upload
ByteAddressBuffer _ScratchBuffer;
RWTexture3D<float4> _Out;
void GetLoc(uint idx, out float3 loc) {
uint3 dst = _ScratchBuffer.Load4(idx * 16).xyz;
loc = dst + uint3(1, 2, 3);
}
[numthreads(64, 1, 1)]
void Upload(uint3 id : SV_DispatchThreadID) {
uint3 loc;
GetLoc(id.z, loc);
_Out[loc] = float4(1, 2, 3, 4);
}"#
        .into(),
    };
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let compiled = compiler
        .compile_kernel(
            &program,
            "Upload",
            &[],
            &[("_Out".into(), "Rgba16Float".into())],
        )
        .unwrap();
    assert!(compiled.wgsl.contains("textureStore"));
}

#[test]
fn interlocked_add_on_uint4_buffer_and_groupshared_compiles_without_naga_panic() {
    // Mirrors PostProcessing's `Waveform.compute::KWaveformGather` where `InterlockedAdd`
    // targets constant (`.x`/`.y`/`.z`) and dynamic (`[c]`) components of `uint4` elements in
    // both `RWStructuredBuffer<uint4>` and `groupshared uint4[]`, alongside whole-vector
    // zeroing/reads and a non-atomic `StructuredBuffer<uint4>` sharing the same vector type.
    let program = ComputeProgram {
        file: PathBuf::from("WaveformLike.compute"),
        source: r#"#pragma kernel KWaveformGather
StructuredBuffer<uint4> _InputBins;
RWStructuredBuffer<uint4> _WaveformBuffer;
groupshared uint4 gs_waveform[64];

[numthreads(8, 8, 1)]
void KWaveformGather(uint3 id : SV_DispatchThreadID, uint gi : SV_GroupIndex) {
    gs_waveform[gi] = uint4(0u, 0u, 0u, 0u);
    GroupMemoryBarrierWithGroupSync();

    uint4 sampleBin = _InputBins[id.x];
    uint channel = id.y & 3u;
    InterlockedAdd(gs_waveform[sampleBin.x & 63u].x, 1u);
    InterlockedAdd(gs_waveform[sampleBin.y & 63u].y, 1u);
    InterlockedAdd(gs_waveform[sampleBin.z & 63u][channel], 1u);
    GroupMemoryBarrierWithGroupSync();

    uint4 acc = gs_waveform[gi];
    InterlockedAdd(_WaveformBuffer[gi].x, acc.x);
    InterlockedAdd(_WaveformBuffer[gi].y, acc.y);
    InterlockedAdd(_WaveformBuffer[gi][channel], acc.z);
}"#
        .into(),
    };
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let compiled = compiler
        .compile_kernel(&program, "KWaveformGather", &[], &[])
        .expect("InterlockedAdd on uint4 buffer/groupshared must compile without naga panic");
    assert!(
        compiled.wgsl.contains("atomicAdd"),
        "expected atomicAdd in WGSL:\n{}",
        compiled.wgsl
    );
    assert!(
        compiled.wgsl.contains("atomic<u32>"),
        "expected atomic<u32> in WGSL:\n{}",
        compiled.wgsl
    );
    // Non-atomic `_InputBins` keeps its read-only buffer resource and ordinary vec4 type.
    assert!(compiled.resources.iter().any(|r| {
        r.name == "_InputBins" && matches!(r.kind, ResourceKind::Buffer { read_only: true })
    }));
    assert!(compiled.resources.iter().any(|r| {
        r.name == "_WaveformBuffer" && matches!(r.kind, ResourceKind::Buffer { read_only: false })
    }));
}

#[test]
fn interlocked_add_on_struct_uint3_and_signed_int4_compiles_cleanly() {
    // Exercises struct-embedded uint3 (12-byte tight stride) + signed int4 dynamic & constant
    // atomic accesses plus whole-struct read/write decomposition.
    let program = ComputeProgram {
        file: PathBuf::from("AtomicStructVec.compute"),
        source: r#"#pragma kernel Accum
struct Entry {
    uint3 counts;
    float weight;
};
RWStructuredBuffer<Entry> _Entries;
RWStructuredBuffer<int4> _SignedBins;

[numthreads(16, 1, 1)]
void Accum(uint3 id : SV_DispatchThreadID) {
    uint idx = id.x;
    uint c = idx % 3u;
    InterlockedAdd(_Entries[idx].counts[c], 1u);
    InterlockedAdd(_Entries[idx].counts.x, 2u);
    Entry e = _Entries[idx];
    e.weight = e.weight + 1.0;
    _Entries[idx] = e;

    InterlockedMax(_SignedBins[idx].y, int(idx));
    InterlockedAdd(_SignedBins[idx][idx & 3u], -1);
    int4 s = _SignedBins[idx];
    _SignedBins[idx] = s;
}"#
        .into(),
    };
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let compiled = compiler
        .compile_kernel(&program, "Accum", &[], &[])
        .expect("struct uint3 and signed int4 atomics must compile cleanly");
    assert!(compiled.wgsl.contains("atomicAdd"));
    assert!(compiled.wgsl.contains("atomicMax"));
    assert!(compiled.wgsl.contains("atomic<u32>"));
    assert!(compiled.wgsl.contains("atomic<i32>"));
}

#[test]
fn interlocked_add_on_struct_with_non_atomic_sibling_uint4_field_compiles_cleanly() {
    // Regression test: when a struct has two fields of the SAME integer vector type (`uint4`),
    // only one of which is accessed via `InterlockedAdd`, the non-atomic sibling field must
    // retain its original `vec4<u32>` type across direct field accesses AND whole-struct loads
    // and stores (plus `GetDimensions` / `OpArrayLength` on the rewritten buffer).
    let program = ComputeProgram {
        file: PathBuf::from("AtomicSiblingStruct.compute"),
        source: r#"#pragma kernel UpdateEntries
struct Entry {
    uint4 atomicCounts;
    uint4 plainData;
};
RWStructuredBuffer<Entry> _Entries;

[numthreads(8, 1, 1)]
void UpdateEntries(uint3 id : SV_DispatchThreadID) {
    uint count, stride;
    _Entries.GetDimensions(count, stride);
    if (id.x >= count) return;
    uint c = id.x & 3u;
    InterlockedAdd(_Entries[id.x].atomicCounts.x, 1u);
    InterlockedAdd(_Entries[id.x].atomicCounts[c], 2u);
    // Direct non-atomic sibling uint4 field load & store:
    uint4 p = _Entries[id.x].plainData;
    _Entries[id.x].plainData = p + uint4(1u, 2u, 3u, 4u);
    // Whole-struct load & store mixing the rewritten atomic field and untouched sibling field:
    Entry e = _Entries[id.x];
    e.plainData.w += e.atomicCounts.x;
    _Entries[id.x] = e;
}"#
        .into(),
    };
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let compiled = compiler
        .compile_kernel(&program, "UpdateEntries", &[], &[])
        .expect("struct with atomic uint4 + non-atomic sibling uint4 must compile cleanly");
    assert!(compiled.wgsl.contains("atomicAdd"));
    assert!(compiled.wgsl.contains("atomic<u32>"));
    assert!(compiled.wgsl.contains("vec4<u32>"));
}

#[test]
fn compute_shader_with_leading_utf8_bom_compiles_all_kernels_and_bom_includes() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-shaders-compute-bom-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // Included header ALSO starts with UTF-8 BOM before a preprocessor directive.
    std::fs::write(dir.join("Leaf.hlsl"), "\u{feff}#define LEAF_BIAS 5u\n").unwrap();
    std::fs::write(
        dir.join("Helper.cginc"),
        "\u{feff}#include \"Leaf.hlsl\"\nuint helper_offset(uint x) { return x + LEAF_BIAS; }\n",
    )
    .unwrap();

    // Case 1: `.compute` file starts directly with `\u{FEFF}#pragma kernel K1\n#pragma kernel K2`.
    let multi_kernel = ComputeProgram {
        file: dir.join("BomKernels.compute"),
        source: concat!(
            "\u{feff}#pragma kernel K1\n",
            "#pragma kernel K2\n",
            "RWStructuredBuffer<uint> _Out;\n",
            "[numthreads(4, 1, 1)]\n",
            "void K1(uint3 id : SV_DispatchThreadID) { _Out[id.x] = id.x + 1u; }\n",
            "[numthreads(8, 1, 1)]\n",
            "void K2(uint3 id : SV_DispatchThreadID) { _Out[id.x] = id.x + 2u; }\n",
        )
        .into(),
    };

    // Case 2: `.compute` file starts directly with `\u{FEFF}#include "Helper.cginc"`.
    let bom_include = ComputeProgram {
        file: dir.join("BomInclude.compute"),
        source: concat!(
            "\u{feff}#include \"Helper.cginc\"\n",
            "#pragma kernel RunWithHelper\n",
            "RWStructuredBuffer<uint> _Out;\n",
            "[numthreads(4, 1, 1)]\n",
            "void RunWithHelper(uint3 id : SV_DispatchThreadID) {\n",
            "    _Out[id.x] = helper_offset(id.x);\n",
            "}\n",
        )
        .into(),
    };

    let mut settings = Settings::default();
    settings.cache_dir = None;
    settings.includes.project = dir.clone();
    let mut compiler = ShaderCompiler::new(settings).unwrap();

    let pragmas = compiler
        .compute_pragmas(&multi_kernel)
        .expect("BOM compute pragmas");
    let kernel_names: Vec<&str> = pragmas.kernels.iter().map(|k| k.name.as_str()).collect();
    assert_eq!(kernel_names, vec!["K1", "K2"]);

    let k1 = compiler
        .compile_kernel(&multi_kernel, "K1", &[], &[])
        .expect("K1 on line 1 after UTF-8 BOM must compile");
    let k2 = compiler
        .compile_kernel(&multi_kernel, "K2", &[], &[])
        .expect("K2 on line 2 must compile");
    assert_eq!(k1.workgroup_size, [4, 1, 1]);
    assert_eq!(k2.workgroup_size, [8, 1, 1]);

    let helper_compiled = compiler
        .compile_kernel(&bom_include, "RunWithHelper", &[], &[])
        .expect("compute shader starting with BOM #include -> BOM Helper.cginc must compile");
    assert_eq!(helper_compiled.workgroup_size, [4, 1, 1]);
    assert!(helper_compiled.wgsl.contains("5u"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn compute_shader_unsigned_int_and_signed_int_syntax_compiles_cleanly() {
    let program = ComputeProgram {
        file: PathBuf::from("UnsignedInt.compute"),
        source: r#"#pragma kernel CSMain
struct CounterItem {
    unsigned int idx;
    unsigned int2 pair;
    unsigned flags;
    signed int delta;
};

RWStructuredBuffer<CounterItem> _Items;
RWBuffer<unsigned int> _TypedOut;
unsigned int _BaseCount;

// Comment mentioning unsigned int and signed int must stay harmless.
/* Block comment: unsigned int foo = 0; */
unsigned int add_values(unsigned int a, inout unsigned int accum, signed int delta) {
    const unsigned int n = 4u;
    unsigned int unsigned_flag = 1u;
    uint my_unsigned = 2u;
    int unsigned alt = 3u;
    accum += a + n + unsigned_flag + my_unsigned + alt + (unsigned int)delta;
    return accum;
}

[numthreads(8, 1, 1)]
void CSMain(uint3 id : SV_DispatchThreadID) {
    unsigned int i = id.x;
    unsigned int count = _BaseCount;
    unsigned int total = add_values(i, count, (signed int)1);
    CounterItem item;
    item.idx = total;
    item.pair = unsigned int2(i, count);
    item.flags = (unsigned)i;
    item.delta = (signed int)i - 1;
    _Items[i] = item;
    _TypedOut[i] = total;
}
"#
        .into(),
    };
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let compiled = compiler
        .compile_kernel(&program, "CSMain", &[], &[])
        .expect("compute shader using unsigned int / signed int constructs must compile");
    assert_eq!(compiled.workgroup_size, [8, 1, 1]);
    assert!(compiled.wgsl.contains("u32"));
    assert!(compiled.wgsl.contains("vec2<u32>"));
    assert!(
        compiled.resources.iter().any(|r| r.name == "_TypedOut"
            && matches!(r.kind, ResourceKind::Buffer { read_only: false })),
        "RWBuffer<unsigned int> must lower to RWStructuredBuffer<uint>"
    );
}

#[test]
fn struct_member_functions_self_referential_overloaded_chained_and_groupshared_compile() {
    let program = ComputeProgram {
        file: PathBuf::from("StructMethods.compute"),
        source: r#"#pragma kernel Simulate

struct transform
{
    float4 translation;
    float4 scale;
    float4 rotation;

    transform Transform(float4 t, float4 r, float4 s)
    {
        transform tr;
        tr.translation = t;
        tr.rotation = r;
        tr.scale = s;
        return tr;
    }

    transform Inverse()
    {
        return Transform(-translation, rotation, 1.0 / scale);
    }

    transform Interpolate(transform other, float mu)
    {
        return Transform(
            lerp(translation, other.translation, mu),
            rotation,
            lerp(scale, other.scale, mu)
        );
    }

    float4 TransformPoint(float4 p)
    {
        return p * scale + translation;
    }
};

struct pathFrame
{
    float3 position;
    float3 tangent;
    float3 normal;
    float3 binormal;

    void Initialize(float3 position)
    {
        this.position = position;
        this.tangent = float3(0, 1, 0);
        this.normal = float3(1, 0, 0);
        this.binormal = float3(0, 0, 1);
    }

    void Transport(pathFrame frame, float twist)
    {
        this.position = frame.position;
        this.tangent = frame.tangent;
        this.normal = frame.normal * cos(twist) + frame.binormal * sin(twist);
        this.binormal = cross(this.tangent, this.normal);
    }

    void Transport(float3 newPos, float3 newTan, float twist)
    {
        pathFrame next;
        next.position = newPos;
        next.tangent = normalize(newTan);
        next.normal = this.normal;
        next.binormal = this.binormal;
        Transport(next, twist);
    }
};

struct aabb
{
    float4 min_;
    float4 max_;

    bool IntersectsAabb(in aabb b, bool in2D = false)
    {
        if (in2D)
            return all(min_.xy <= b.max_.xy) && all(max_.xy >= b.min_.xy);
        return all(min_.xyz <= b.max_.xyz) && all(max_.xyz >= b.min_.xyz);
    }

    void EncapsulateBounds(in aabb bounds)
    {
        min_ = min(min_, bounds.min_);
        max_ = max(max_, bounds.max_);
    }

    void EncapsulateParticle(float4 pos, float radius)
    {
        min_ = min(min_, pos - radius);
        max_ = max(max_, pos + radius);
    }

    void Transform(in transform transform)
    {
        min_ = transform.TransformPoint(min_);
        max_ = transform.TransformPoint(max_);
    }
};

struct inertialFrame
{
    transform frame;
    transform prevFrame;
    float4 velocity;
    float4 angularVelocity;

    float4 velocityAtPoint(float4 pnt)
    {
        return velocity + float4(cross(angularVelocity.xyz, (pnt - frame.translation).xyz), 0);
    }
};

StructuredBuffer<inertialFrame> inertialSolverFrame;
StructuredBuffer<float4> positions;
RWStructuredBuffer<float4> outVel;
RWStructuredBuffer<aabb> outBounds;
groupshared aabb sdata[128];

[numthreads(128, 1, 1)]
void Simulate(uint3 id : SV_DispatchThreadID, uint tid : SV_GroupIndex)
{
    float4 wsPos = inertialSolverFrame[0].frame.TransformPoint(positions[id.x]);
    float4 vel = inertialSolverFrame[0].velocityAtPoint(wsPos);
    float4 localBack = inertialSolverFrame[0].frame.Inverse().TransformPoint(wsPos);
    transform mid = inertialSolverFrame[0].prevFrame.Interpolate(inertialSolverFrame[0].frame, 0.5);

    pathFrame pf;
    pf.Initialize(wsPos.xyz);
    pf.Transport(localBack.xyz, float3(0, 1, 0), 0.25);

    aabb sxBounds;
    sxBounds.min_ = wsPos;
    sxBounds.max_ = wsPos;
    sxBounds.EncapsulateParticle(mid.TransformPoint(float4(pf.position, 1.0)), 0.1);
    sxBounds.Transform(inertialSolverFrame[0].frame.Inverse());

    aabb query;
    query.min_ = float4(-1, -1, -1, 0);
    query.max_ = float4(1, 1, 1, 0);
    float hit = sxBounds.IntersectsAabb(query) ? 1.0 : 0.0;
    float hit2D = sxBounds.IntersectsAabb(query, true) ? 1.0 : 0.0;

    sdata[tid] = sxBounds;
    GroupMemoryBarrierWithGroupSync();
    for (unsigned int s = 64; s > 0; s >>= 1)
    {
        if (tid < s)
            sdata[tid].EncapsulateBounds(sdata[tid + s]);
        GroupMemoryBarrierWithGroupSync();
    }

    if (tid == 0)
        outBounds[0] = sdata[0];
    outVel[id.x] = vel + float4(pf.normal, hit + hit2D);
}
"#
        .into(),
    };
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let compiled = compiler
        .compile_kernel(&program, "Simulate", &[], &[])
        .expect("compute shader with self-referential/overloaded/chained/groupshared struct methods must compile");
    assert_eq!(compiled.workgroup_size, [128, 1, 1]);
    assert!(compiled.wgsl.contains("@compute"));
}

#[test]
fn pragma_kernel_defines_groupshared_reduction_and_append_consume_compile() {
    let program = ComputeProgram {
        file: PathBuf::from("BoundsReduction.compute"),
        source: r#"#pragma kernel RuntimeSimplexBounds SIMPLEX_BOUNDS=RuntimeSimplexBounds USE_COLLISION_MAT
#pragma kernel EditSimplexBounds SIMPLEX_BOUNDS=EditSimplexBounds
#pragma kernel Reduce

struct aabb
{
    float4 min_;
    float4 max_;

    void EncapsulateBounds(in aabb bounds)
    {
        min_ = min(min_, bounds.min_);
        max_ = max(max_, bounds.max_);
    }

    void Expand(float amount)
    {
        min_ -= amount;
        max_ += amount;
    }
};

StructuredBuffer<float4> positions;
RWStructuredBuffer<aabb> simplexBounds;
AppendStructuredBuffer<uint> activeList;
ConsumeStructuredBuffer<uint> pendingList;
RWStructuredBuffer<uint> counterBuf;
groupshared aabb sdata[128];
uint simplexCount;

[numthreads(128, 1, 1)]
void SIMPLEX_BOUNDS(uint3 id : SV_DispatchThreadID)
{
    unsigned int i = id.x;
    if (i >= simplexCount) return;

    aabb b;
    b.min_ = positions[i];
    b.max_ = positions[i];
#ifdef USE_COLLISION_MAT
    b.Expand(0.25);
    [allow_uav_condition]
    if (b.max_.x > 0.0)
    {
        activeList.Append(i);
        uint c = counterBuf.IncrementCounter();
        counterBuf[0] = c;
    }
#else
    b.Expand(0.05);
    uint popped = pendingList.Consume();
    uint c = counterBuf.DecrementCounter();
    counterBuf[0] = popped + c;
#endif
    simplexBounds[i] = b;
}

[numthreads(128, 1, 1)]
void Reduce(uint3 id : SV_DispatchThreadID, uint tid : SV_GroupIndex)
{
    aabb localBounds = simplexBounds[id.x];
    sdata[tid] = localBounds;
    GroupMemoryBarrierWithGroupSync();
    for (unsigned int s = 64; s > 0; s >>= 1)
    {
        if (tid < s)
            sdata[tid].EncapsulateBounds(sdata[tid + s]);
        GroupMemoryBarrierWithGroupSync();
    }
    if (tid == 0)
        simplexBounds[0] = sdata[0];
}
"#
        .into(),
    };

    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let pragmas = compiler
        .compute_pragmas(&program)
        .expect("compute pragmas must parse");
    assert_eq!(pragmas.kernels.len(), 3);
    assert_eq!(pragmas.kernels[0].name, "RuntimeSimplexBounds");
    assert_eq!(
        pragmas.kernels[0].defines,
        vec![
            ("SIMPLEX_BOUNDS".into(), "RuntimeSimplexBounds".into()),
            ("USE_COLLISION_MAT".into(), "1".into()),
        ]
    );
    assert_eq!(pragmas.kernels[1].name, "EditSimplexBounds");
    assert_eq!(
        pragmas.kernels[1].defines,
        vec![("SIMPLEX_BOUNDS".into(), "EditSimplexBounds".into())]
    );
    assert_eq!(pragmas.kernels[2].name, "Reduce");
    assert!(pragmas.kernels[2].defines.is_empty());

    for kernel_name in ["RuntimeSimplexBounds", "EditSimplexBounds", "Reduce"] {
        let compiled = compiler
            .compile_kernel(&program, kernel_name, &[], &[])
            .unwrap_or_else(|e| panic!("kernel `{kernel_name}` must compile: {e:#}"));
        assert_eq!(compiled.workgroup_size, [128, 1, 1]);
        assert_eq!(compiled.entry, kernel_name);
    }
}

#[test]
fn compute_interlocked_float_buffer_overloads_and_entrypoint_collision_compile() {
    let program = ComputeProgram {
        file: PathBuf::from("ConstraintProject.compute"),
        source: r#"#pragma kernel Project
#pragma kernel Apply

globallycoherent RWStructuredBuffer<uint4> deltasAsInt;
RWStructuredBuffer<uint> scalarDeltasAsInt;
RWStructuredBuffer<uint> positionConstraintCounts;
StructuredBuffer<int> particleIndices;
StructuredBuffer<float> restLengths;
StructuredBuffer<float2> stiffnesses;
RWStructuredBuffer<float> lambdas;
RWStructuredBuffer<float4> positions;
StructuredBuffer<float> invMasses;

uint activeConstraintCount;
float deltaTime;
float sorFactor;

void InterlockedAddFloat(globallycoherent RWStructuredBuffer<uint4> buffer, int index, int axis, float value)
{
    uint i_val = asuint(value);
    uint tmp0 = 0;
    uint tmp1;
    [allow_uav_condition]
    while (true)
    {
        InterlockedCompareExchange(buffer[index][axis], tmp0, i_val, tmp1);
        if (tmp1 == tmp0) break;
        tmp0 = tmp1;
        i_val = asuint(value + asfloat(tmp1));
    }
}

void InterlockedAddFloat(RWStructuredBuffer<uint> buffer, int index, int unusedAxis, float value)
{
    uint i_val = asuint(value);
    uint tmp0 = 0;
    uint tmp1;
    [allow_uav_condition]
    while (true)
    {
        InterlockedCompareExchange(buffer[index + unusedAxis * 0], tmp0, i_val, tmp1);
        if (tmp1 == tmp0) break;
        tmp0 = tmp1;
        i_val = asuint(value + asfloat(tmp1));
    }
}

void AtomicAddPositionDelta(in int index, in float4 delta)
{
    InterlockedAddFloat(deltasAsInt, index, 0, delta.x);
    InterlockedAddFloat(deltasAsInt, index, 1, delta.y);
    InterlockedAddFloat(deltasAsInt, index, 2, delta.z);
    InterlockedAddFloat(scalarDeltasAsInt, index, 0, delta.w);
    InterlockedAdd(positionConstraintCounts[index], 1);
}

// Helper sharing bare name `Project` with the compute kernel entry point, plus an `inout` helper
// (exercises both glslang entry-point disambiguation and inout-split fallback paths).
float4 Project(float4 a, float4 b)
{
    return dot(a, b) * b;
}

void AdjustWeight(inout float w)
{
    w = max(w, 0.0);
}

void ApplyPositionDelta(RWStructuredBuffer<float4> posBuf, in int index, in float SOR)
{
    int count = positionConstraintCounts[index];
    if (count > 0)
    {
        float4 sum = asfloat(deltasAsInt[index]);
        posBuf[index].xyz += sum.xyz * SOR / count;
        deltasAsInt[index] = asuint(float4(0, 0, 0, 0));
        positionConstraintCounts[index] = 0;
    }
}

[numthreads(128, 1, 1)]
void Project(uint3 id : SV_DispatchThreadID)
{
    unsigned int i = id.x;
    if (i >= activeConstraintCount) return;

    int p1 = particleIndices[i * 2];
    int p2 = particleIndices[i * 2 + 1];
    float w1 = invMasses[p1];
    float w2 = invMasses[p2];
    AdjustWeight(w1);
    AdjustWeight(w2);

    float compliance = stiffnesses[i].x / (deltaTime * deltaTime);
    float4 dist = positions[p1] - positions[p2];
    float4 proj = Project(dist, float4(0, 1, 0, 0));
    float d = length(dist + proj * 0.001);
    float constraint = d - restLengths[i];
    float dlambda = (-constraint - compliance * lambdas[i]) / (w1 + w2 + compliance + 1e-6);
    float4 delta = dlambda * dist / (d + 1e-6);
    lambdas[i] += dlambda;
    AtomicAddPositionDelta(p1, delta * w1);
    AtomicAddPositionDelta(p2, -delta * w2);
}

[numthreads(128, 1, 1)]
void Apply(uint3 id : SV_DispatchThreadID)
{
    unsigned int i = id.x;
    if (i >= activeConstraintCount) return;
    int p1 = particleIndices[i * 2];
    int p2 = particleIndices[i * 2 + 1];
    ApplyPositionDelta(positions, p1, sorFactor);
    ApplyPositionDelta(positions, p2, sorFactor);
}
"#
        .into(),
    };
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let project = compiler
        .compile_kernel(&program, "Project", &[], &[])
        .expect("Project kernel with InterlockedAddFloat + overloaded Project helper must compile");
    let apply = compiler
        .compile_kernel(&program, "Apply", &[], &[])
        .expect("Apply kernel must compile");
    assert_eq!(project.workgroup_size, [128, 1, 1]);
    assert_eq!(project.entry, "Project");
    assert_eq!(apply.workgroup_size, [128, 1, 1]);
    assert_eq!(apply.entry, "Apply");
}

#[test]
fn compute_error_diagnostics_never_report_bare_zero_compilation_errors() {
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();

    // Negative control 1: missing entry point (previously emitted bare `0 compilation errors`
    // because glslang only emitted a suppressed warning before mapIO() returned false).
    let missing_entry = ComputeProgram {
        file: PathBuf::from("MissingEntry.compute"),
        source: r#"#pragma kernel MissingKernel
RWStructuredBuffer<float4> outBuf;
void Touch(inout float v) { v += 1.0; }
[numthreads(8, 1, 1)]
void ActualKernel(uint3 id : SV_DispatchThreadID)
{
    float v = 1.0;
    Touch(v);
    outBuf[id.x] = v;
}
"#
        .into(),
    };
    let missing_err = compiler
        .compile_kernel(&missing_entry, "MissingKernel", &[], &[])
        .expect_err("missing kernel entry point must fail");
    let missing_msg = format!("{missing_err:#}");
    assert!(
        !missing_msg.contains("0 compilation errors"),
        "missing entry point must not report bare `0 compilation errors`, got: {missing_msg}"
    );
    assert!(
        missing_msg.contains("MissingKernel") && missing_msg.contains("Entry point not found"),
        "missing entry point error should name the kernel and reason, got: {missing_msg}"
    );

    // Negative control 2: genuine HLSL syntax error reports real compiler diagnostic.
    let syntax_err_prog = ComputeProgram {
        file: PathBuf::from("BrokenSyntax.compute"),
        source: r#"#pragma kernel Broken
RWStructuredBuffer<float4> outBuf;
[numthreads(8, 1, 1)]
void Broken(uint3 id : SV_DispatchThreadID)
{
    outBuf[id.x] = @@@invalid_token_here;
}
"#
        .into(),
    };
    let syntax_err = compiler
        .compile_kernel(&syntax_err_prog, "Broken", &[], &[])
        .expect_err("genuine HLSL syntax error must fail");
    let syntax_msg = format!("{syntax_err:#}");
    assert!(
        !syntax_msg.contains("0 compilation errors") && syntax_msg.contains("error"),
        "syntax error should preserve glslang's diagnostic, got: {syntax_msg}"
    );
}
