#![cfg(feature = "compile")]

use std::path::PathBuf;

use unbound_shaders::compute::ComputeProgram;
use unbound_shaders::{Program, Settings, ShaderCompiler};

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

/// Checks that no `mix(...)` call in GLSL ES 3.00 passes an integer or boolean vector
/// (`mix(ivecN, ...)`, `mix(uvecN, ...)`, `mix(bvecN, ...)`), which GLSL ES 3.00 lacks.
fn assert_no_nonfloat_vector_mix_in_gles300(glsl: &str) {
    for (idx, line) in glsl.lines().enumerate() {
        let mut rest = line;
        while let Some(pos) = rest.find("mix(") {
            let after = &rest[pos + 4..];
            // Inspect the first argument prefix of this `mix(` call.
            let trimmed = after.trim_start();
            assert!(
                !(trimmed.starts_with("ivec")
                    || trimmed.starts_with("uvec")
                    || trimmed.starts_with("bvec")),
                "invalid GLSL ES 3.00 non-float vector mix on line {}: {line}\nfull GLSL:\n{glsl}",
                idx + 1,
            );
            rest = after;
        }
    }
}

/// Checks that a compiled WGSL module has zero vector-condition `Expression::Select` on
/// non-float (`Sint`, `Uint`, `Bool`) vector types.
fn assert_no_nonfloat_vector_select_in_wgsl(wgsl: &str) {
    let module = naga::front::wgsl::parse_str(wgsl)
        .unwrap_or_else(|e| panic!("wgsl parse failed: {}", e.emit_to_string(wgsl)));
    let check_fn = |name: &str, f: &naga::Function| {
        let mut typifier = naga::front::Typifier::new();
        let ctx =
            naga::proc::ResolveContext::with_locals(&module, &f.local_variables, &f.arguments);
        if let Some((last, _)) = f.expressions.iter().next_back() {
            typifier.grow(last, &f.expressions, &ctx).unwrap();
        }
        for (_, expr) in f.expressions.iter() {
            if let naga::Expression::Select {
                condition, accept, ..
            } = *expr
                && matches!(
                    *typifier.get(condition, &module.types),
                    naga::TypeInner::Vector { .. }
                )
                && let naga::TypeInner::Vector { scalar, .. } = *typifier.get(accept, &module.types)
            {
                assert_eq!(
                    scalar.kind,
                    naga::ScalarKind::Float,
                    "function `{name}` still contains non-float vector select ({scalar:?}) in WGSL:\n{wgsl}"
                );
            }
        }
    };
    for (_, f) in module.functions.iter() {
        check_fn(f.name.as_deref().unwrap_or("<anon>"), f);
    }
    for ep in &module.entry_points {
        check_fn(&ep.name, &ep.function);
    }
}

fn compile_hlsl(source: &str) -> std::sync::Arc<unbound_shaders::Compiled> {
    let mut compiler = ShaderCompiler::new(Settings {
        device: unbound_graphics::GraphicsDevice::OpenGLCore,
        opengl_shading_language: false,
        ..Settings::default()
    })
    .unwrap();
    let prog = Program {
        file: PathBuf::from("synthetic.shader"),
        source: source.to_string(),
        cg: false,
        light_mode: None,
    };
    compiler
        .compile(&prog, &[], false)
        .expect("synthetic HLSL must compile")
}

#[test]
fn bool_vector_int_arithmetic_lowers_cleanly_for_gles300() {
    // Reproduces HLSL `(1 - b) * v` with `bool4 b`, which glslang lowers to
    // `OpSelect %v4int %b %v4int_1 %v4int_0` followed by `OpISub` and `OpConvertSToF`.
    // Without vector-select lowering, Naga's GLSL backend emits
    // `ivec4(1, 1, 1, 1) - mix(ivec4(0, 0, 0, 0), ivec4(1, 1, 1, 1), b)`,
    // which fails compilation on GLSL ES 3.00.
    let hlsl = r#"
#pragma vertex vert
#pragma fragment frag

float4 _Radius;
float2 _Size;

struct v2f {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD0;
};

v2f vert(float4 pos : POSITION, float2 uv : TEXCOORD0) {
    v2f o;
    o.pos = pos;
    o.uv = uv;
    return o;
}

float eval_mask(float2 pos, float4 r, float2 wh) {
    float4 p = float4(pos, wh.x - pos.x, wh.y - pos.y);
    float v = min(min(min(p.x, p.y), p.z), p.w);
    bool4 b = bool4(all(p.xw < r.x), all(p.zw < r.y), all(p.zy < r.z), all(p.xy < r.w));
    float4 vis = r - float4(length(p.xw - r.x), length(p.zw - r.y), length(p.zy - r.z), length(p.xy - r.w));
    float4 foo = min(b * max(vis, 0.0), v) + (1 - b) * v;
    return min(min(min(foo.x, foo.y), foo.z), foo.w);
}

float4 frag(v2f i) : SV_Target {
    float v = eval_mask(i.uv * _Size, _Radius, _Size);
    return float4(v, v, v, 1.0);
}
"#;
    let compiled = compile_hlsl(hlsl);
    assert_no_nonfloat_vector_select_in_wgsl(&compiled.fragment);
    let glsl = wgsl_to_gles300(
        &compiled.fragment,
        naga::ShaderStage::Fragment,
        &compiled.fragment_entry,
    )
    .expect("fragment WGSL must emit GLSL ES 3.00");
    assert_no_nonfloat_vector_mix_in_gles300(&glsl);
    assert!(
        glsl.contains("ivec4(("),
        "expected component-wise scalar ternary inside ivec4 constructor:\n{glsl}"
    );
}

#[test]
fn int_uint_bool_vector_ternary_all_widths_lower_for_gles300() {
    // Covers int2/3/4, uint2/3/4, bool2/3/4 vector-condition selects and nested vector selects,
    // in both a helper function and the fragment entry point.
    let hlsl = r#"
#pragma vertex vert
#pragma fragment frag

int4 _IA;
int4 _IB;
int4 _IC;
uint4 _UA;
uint4 _UB;
float4 _Thresh;

struct v2f {
    float4 pos : SV_POSITION;
    float4 uv  : TEXCOORD0;
};

v2f vert(float4 pos : POSITION, float4 uv : TEXCOORD0) {
    v2f o;
    o.pos = pos;
    o.uv = uv;
    return o;
}

int4 nested_int_select(bool4 c1, bool4 c2, int4 a, int4 b, int4 d) {
    return c1 ? (c2 ? a : b) : d;
}

float4 frag(v2f i) : SV_Target {
    bool2 c2 = i.uv.xy < _Thresh.xy;
    bool3 c3 = i.uv.xyz < _Thresh.xyz;
    bool4 c4 = i.uv < _Thresh;
    bool4 c4b = i.uv > _Thresh * 0.5;

    int2 i2 = c2 ? _IA.xy : _IB.xy;
    int3 i3 = c3 ? _IA.xyz : _IB.xyz;
    int4 i4 = nested_int_select(c4, c4b, _IA, _IB, _IC);

    uint2 u2 = c2 ? _UA.xy : _UB.xy;
    uint3 u3 = c3 ? _UA.xyz : _UB.xyz;
    uint4 u4 = c4 ? _UA : _UB;

    bool2 b2 = c2 ? (i2 > int2(0, 0)) : (i2 < int2(0, 0));
    bool3 b3 = c3 ? (i3 > int3(0, 0, 0)) : (i3 < int3(0, 0, 0));
    bool4 b4 = c4 ? (i4 > int4(0, 0, 0, 0)) : (i4 < int4(0, 0, 0, 0));

    float4 acc = float4(i4) + float4(u4) + float4(b4);
    acc.xy += float2(i2) + float2(u2) + float2(b2);
    acc.xyz += float3(i3) + float3(u3) + float3(b3);
    return acc;
}
"#;
    let compiled = compile_hlsl(hlsl);
    assert_no_nonfloat_vector_select_in_wgsl(&compiled.fragment);
    let glsl = wgsl_to_gles300(
        &compiled.fragment,
        naga::ShaderStage::Fragment,
        &compiled.fragment_entry,
    )
    .expect("fragment WGSL must emit GLSL ES 3.00");
    assert_no_nonfloat_vector_mix_in_gles300(&glsl);
}

#[test]
fn float_vector_select_and_scalar_int_select_remain_intact_in_gles300() {
    // Control test: float vector selects (`mix(vec4, vec4, bvec4)`) and scalar-condition
    // integer vector selects (`cond ? ivec4 : ivec4`) are already valid GLSL ES 3.00 and
    // should remain clean without unnecessary expansion.
    let hlsl = r#"
#pragma vertex vert
#pragma fragment frag

float4 _FA;
float4 _FB;
int4 _IA;
int4 _IB;
float _Flag;

struct v2f {
    float4 pos : SV_POSITION;
    float4 uv  : TEXCOORD0;
};

v2f vert(float4 pos : POSITION, float4 uv : TEXCOORD0) {
    v2f o;
    o.pos = pos;
    o.uv = uv;
    return o;
}

float4 frag(v2f i) : SV_Target {
    bool4 vc = i.uv > float4(0.5, 0.5, 0.5, 0.5);
    float4 fv = vc ? _FA : _FB;
    int4 iv = (_Flag > 0.5) ? _IA : _IB;
    return fv + float4(iv);
}
"#;
    let compiled = compile_hlsl(hlsl);
    assert_no_nonfloat_vector_select_in_wgsl(&compiled.fragment);
    let glsl = wgsl_to_gles300(
        &compiled.fragment,
        naga::ShaderStage::Fragment,
        &compiled.fragment_entry,
    )
    .expect("fragment WGSL must emit GLSL ES 3.00");
    assert_no_nonfloat_vector_mix_in_gles300(&glsl);
    // Float vector select stays `mix(...)`, and scalar int4 select stays `(cond ? a : b)`.
    assert!(
        glsl.contains("mix("),
        "expected float vector select to emit GLSL mix():\n{glsl}"
    );
    assert!(
        !glsl.contains("ivec4(("),
        "scalar-condition int4 select should not be split component-wise:\n{glsl}"
    );
}

#[test]
fn compute_shader_nonfloat_vector_select_lowers_cleanly() {
    let hlsl = r#"
#pragma kernel CSMain
RWStructuredBuffer<int4> _Out;
int4 _A;
int4 _B;

[numthreads(1, 1, 1)]
void CSMain(uint3 id : SV_DispatchThreadID) {
    bool4 mask = bool4(id.x > 0u, id.y > 0u, id.z > 0u, (id.x + id.y) > 1u);
    _Out[id.x] = mask ? _A : _B;
}
"#;
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let prog = ComputeProgram {
        file: PathBuf::from("synthetic.compute"),
        source: hlsl.to_string(),
    };
    let compiled = compiler
        .compile_kernel(&prog, "CSMain", &[], &[])
        .expect("compute shader must compile");
    assert_no_nonfloat_vector_select_in_wgsl(&compiled.wgsl);
}

#[test]
fn vertex_shader_nonfloat_vector_select_lowers_for_gles300() {
    let hlsl = r#"
#pragma vertex vert
#pragma fragment frag

int4 _OffsetA;
int4 _OffsetB;

struct v2f {
    float4 pos : SV_POSITION;
    float4 col : COLOR0;
};

v2f vert(float4 pos : POSITION, float4 uv : TEXCOORD0) {
    v2f o;
    bool4 mask = uv > float4(0.5, 0.5, 0.5, 0.5);
    int4 chosen = mask ? _OffsetA : _OffsetB;
    o.pos = pos + float4(chosen) * 0.001;
    o.col = float4(1 - mask);
    return o;
}

float4 frag(v2f i) : SV_Target {
    return i.col;
}
"#;
    let compiled = compile_hlsl(hlsl);
    assert_no_nonfloat_vector_select_in_wgsl(&compiled.vertex);
    let glsl = wgsl_to_gles300(
        &compiled.vertex,
        naga::ShaderStage::Vertex,
        &compiled.vertex_entry,
    )
    .expect("vertex WGSL must emit GLSL ES 3.00");
    assert_no_nonfloat_vector_mix_in_gles300(&glsl);
    assert!(
        glsl.contains("ivec4(("),
        "expected lowered component-wise ivec4 ternary in vertex GLSL ES 3.00:\n{glsl}"
    );
}

fn wgsl_to_gles310_compute(wgsl: &str, entry_point: &str) -> Result<String, String> {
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
            version: 310,
            is_webgl: false,
        },
        writer_flags: naga::back::glsl::WriterFlags::empty(),
        ..Default::default()
    };
    let pipeline_options = naga::back::glsl::PipelineOptions {
        shader_stage: naga::ShaderStage::Compute,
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

#[test]
fn bom_and_unsigned_int_compute_and_graphics_compile_to_wgsl_and_gles() {
    let compute_hlsl = concat!(
        "\u{feff}#pragma kernel CSMain\n",
        "struct Entry { unsigned int idx; };\n",
        "RWStructuredBuffer<Entry> _Out;\n",
        "unsigned int mix_idx(unsigned int a) {\n",
        "    const unsigned int n = 3u;\n",
        "    uint unsigned_flag = 1u;\n",
        "    return a + n + unsigned_flag;\n",
        "}\n",
        "[numthreads(4, 1, 1)]\n",
        "void CSMain(uint3 id : SV_DispatchThreadID) {\n",
        "    unsigned int i = id.x;\n",
        "    Entry e;\n",
        "    e.idx = mix_idx((unsigned int)i);\n",
        "    _Out[i] = e;\n",
        "}\n",
    );
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();
    let prog = ComputeProgram {
        file: PathBuf::from("bom_unsigned.compute"),
        source: compute_hlsl.to_string(),
    };
    let compiled_cs = compiler
        .compile_kernel(&prog, "CSMain", &[], &[])
        .expect("BOM + unsigned int compute shader must compile to WGSL");
    let cs_glsl = wgsl_to_gles310_compute(&compiled_cs.wgsl, &compiled_cs.entry)
        .expect("compute WGSL must emit GLSL ES 3.10");
    assert!(
        cs_glsl.contains("uint"),
        "expected uint in GLSL ES 3.10:\n{cs_glsl}"
    );

    let gfx_hlsl = concat!(
        "\u{feff}#pragma vertex vert\n",
        "#pragma fragment frag\n",
        "struct v2f { float4 pos : SV_POSITION; float4 col : COLOR0; };\n",
        "v2f vert(float4 pos : POSITION) {\n",
        "    v2f o;\n",
        "    const unsigned int k = 2u;\n",
        "    unsigned int c = (unsigned int)(pos.x + 1.0) + k;\n",
        "    o.pos = pos;\n",
        "    o.col = float4(float(c) * 0.25, 0.5, 0.75, 1.0);\n",
        "    return o;\n",
        "}\n",
        "float4 frag(v2f i) : SV_Target { return i.col; }\n",
    );
    let compiled_gfx = compile_hlsl(gfx_hlsl);
    let v_glsl = wgsl_to_gles300(
        &compiled_gfx.vertex,
        naga::ShaderStage::Vertex,
        &compiled_gfx.vertex_entry,
    )
    .expect("graphics vertex WGSL with BOM + unsigned int must emit GLSL ES 3.00");
    let f_glsl = wgsl_to_gles300(
        &compiled_gfx.fragment,
        naga::ShaderStage::Fragment,
        &compiled_gfx.fragment_entry,
    )
    .expect("graphics fragment WGSL with BOM + unsigned int must emit GLSL ES 3.00");
    assert!(
        v_glsl.contains("uint"),
        "expected uint in vertex GLSL ES 3.00:\n{v_glsl}"
    );
    assert!(!f_glsl.is_empty());
}

#[test]
fn struct_methods_pragma_defines_and_interlocked_float_compile_to_wgsl_and_gles() {
    let mut compiler = ShaderCompiler::new(Settings::default()).unwrap();

    // 1. Compute shader combining HLSL struct member functions (self-referential, shadowed param
    //    type, chained StructuredBuffer calls, groupshared array mutation) + `#pragma kernel`
    //    macro defines + `unsigned int` reduction loop.
    let compute_structs = ComputeProgram {
        file: PathBuf::from("StructReduction.compute"),
        source: r#"#pragma kernel RuntimeBounds BOUNDS_KERNEL=RuntimeBounds EXPAND_BOUNDS
#pragma kernel Reduce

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

    float4 TransformPoint(float4 p)
    {
        return p * scale + translation;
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

    void Transform(in transform transform)
    {
        min_ = transform.TransformPoint(min_);
        max_ = transform.TransformPoint(max_);
    }
};

struct inertialFrame
{
    transform frame;
    float4 velocity;

    float4 velocityAtPoint(float4 pnt)
    {
        return velocity + (pnt - frame.translation);
    }
};

StructuredBuffer<inertialFrame> inertialSolverFrame;
StructuredBuffer<float4> positions;
RWStructuredBuffer<aabb> boundsBuf;
groupshared aabb sdata[64];

[numthreads(64, 1, 1)]
void BOUNDS_KERNEL(uint3 id : SV_DispatchThreadID)
{
    float4 ws = inertialSolverFrame[0].frame.TransformPoint(positions[id.x]);
    float4 v = inertialSolverFrame[0].velocityAtPoint(ws);
    aabb b;
    b.min_ = ws;
    b.max_ = ws + v * 0.01;
#ifdef EXPAND_BOUNDS
    b.Transform(inertialSolverFrame[0].frame.Inverse());
#endif
    boundsBuf[id.x] = b;
}

[numthreads(64, 1, 1)]
void Reduce(uint3 id : SV_DispatchThreadID, uint tid : SV_GroupIndex)
{
    sdata[tid] = boundsBuf[id.x];
    GroupMemoryBarrierWithGroupSync();
    for (unsigned int s = 32; s > 0; s >>= 1)
    {
        if (tid < s)
            sdata[tid].EncapsulateBounds(sdata[tid + s]);
        GroupMemoryBarrierWithGroupSync();
    }
    if (tid == 0)
        boundsBuf[0] = sdata[0];
}
"#
        .to_string(),
    };
    for kernel in ["RuntimeBounds", "Reduce"] {
        let compiled = compiler
            .compile_kernel(&compute_structs, kernel, &[], &[])
            .unwrap_or_else(|e| panic!("kernel `{kernel}` must compile to WGSL: {e:#}"));
        let glsl = wgsl_to_gles310_compute(&compiled.wgsl, &compiled.entry)
            .unwrap_or_else(|e| panic!("kernel `{kernel}` WGSL must emit GLSL ES 3.10: {e}"));
        assert!(glsl.contains("#version 310 es"), "{glsl}");
    }

    // 2. Compute shader with `InterlockedAddFloat(RWStructuredBuffer<uint4>, ...)` /
    //    `InterlockedCompareExchange(buffer[index][axis], ...)` / `[allow_uav_condition]` /
    //    `asuint(float4)` / `asfloat(uint4)` + top-level helper sharing name `Project`.
    let compute_atomics = ComputeProgram {
        file: PathBuf::from("AtomicProject.compute"),
        source: r#"#pragma kernel Project
#pragma kernel Apply

RWStructuredBuffer<uint4> deltasAsInt;
RWStructuredBuffer<uint> counts;
RWStructuredBuffer<float4> positions;

void InterlockedAddFloat(RWStructuredBuffer<uint4> buffer, int index, int axis, float value)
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

float4 Project(float4 a, float4 b)
{
    return dot(a, b) * b;
}

[numthreads(64, 1, 1)]
void Project(uint3 id : SV_DispatchThreadID)
{
    float4 d = Project(positions[id.x], float4(0, 1, 0, 0));
    InterlockedAddFloat(deltasAsInt, id.x, 0, d.x);
    InterlockedAddFloat(deltasAsInt, id.x, 1, d.y);
    InterlockedAddFloat(deltasAsInt, id.x, 2, d.z);
    InterlockedAdd(counts[id.x], 1);
}

[numthreads(64, 1, 1)]
void Apply(uint3 id : SV_DispatchThreadID)
{
    uint c = counts[id.x];
    if (c > 0)
    {
        positions[id.x] += asfloat(deltasAsInt[id.x]) / float(c);
        deltasAsInt[id.x] = asuint(float4(0, 0, 0, 0));
        counts[id.x] = 0;
    }
}
"#
        .to_string(),
    };
    for kernel in ["Project", "Apply"] {
        let compiled = compiler
            .compile_kernel(&compute_atomics, kernel, &[], &[])
            .unwrap_or_else(|e| panic!("kernel `{kernel}` must compile to WGSL: {e:#}"));
        let glsl = wgsl_to_gles310_compute(&compiled.wgsl, &compiled.entry)
            .unwrap_or_else(|e| panic!("kernel `{kernel}` WGSL must emit GLSL ES 3.10: {e}"));
        assert!(glsl.contains("#version 310 es"), "{glsl}");
    }

    // 3. Graphics shader using self-referential HLSL struct methods compiles to WGSL & GLES 3.00.
    let gfx_structs = r#"
#pragma vertex vert
#pragma fragment frag

struct transform
{
    float4 offset;
    float4 scale;

    transform Transform(float4 o, float4 s)
    {
        transform tr;
        tr.offset = o;
        tr.scale = s;
        return tr;
    }

    transform Inverse()
    {
        return Transform(-offset, 1.0 / scale);
    }

    float4 Apply(float4 p)
    {
        return p * scale + offset;
    }
};

struct v2f
{
    float4 pos : SV_POSITION;
    float4 col : COLOR0;
};

v2f vert(float4 pos : POSITION)
{
    transform tr;
    tr.offset = float4(0.1, 0.2, 0.0, 0.0);
    tr.scale = float4(1.0, 1.0, 1.0, 1.0);
    v2f o;
    o.pos = tr.Inverse().Apply(tr.Apply(pos));
    o.col = float4(0.5, 0.75, 1.0, 1.0);
    return o;
}

float4 frag(v2f i) : SV_Target
{
    return i.col;
}
"#;
    let compiled_gfx = compile_hlsl(gfx_structs);
    let v_glsl = wgsl_to_gles300(
        &compiled_gfx.vertex,
        naga::ShaderStage::Vertex,
        &compiled_gfx.vertex_entry,
    )
    .expect("graphics vertex WGSL with struct methods must emit GLSL ES 3.00");
    let f_glsl = wgsl_to_gles300(
        &compiled_gfx.fragment,
        naga::ShaderStage::Fragment,
        &compiled_gfx.fragment_entry,
    )
    .expect("graphics fragment WGSL with struct methods must emit GLSL ES 3.00");
    assert!(v_glsl.contains("#version 300 es"), "{v_glsl}");
    assert!(f_glsl.contains("#version 300 es"), "{f_glsl}");
}
