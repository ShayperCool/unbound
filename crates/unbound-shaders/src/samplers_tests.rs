use super::*;

fn spirv(source: &str, entry: &str, kind: shaderc::ShaderKind) -> Vec<u32> {
    let compiler = shaderc::Compiler::new().unwrap();
    let mut o = shaderc::CompileOptions::new().unwrap();
    o.set_source_language(shaderc::SourceLanguage::HLSL);
    o.set_auto_bind_uniforms(true);
    o.set_optimization_level(shaderc::OptimizationLevel::Zero);
    o.set_target_env(
        shaderc::TargetEnv::Vulkan,
        shaderc::EnvVersion::Vulkan1_1 as u32,
    );
    compiler
        .compile_into_spirv(source, kind, "t", entry, Some(&o))
        .unwrap()
        .as_binary()
        .to_vec()
}

/// For every sample of the module: the texture and the sampler (their names). The module
/// validates but for glslang's bindings (the renderer rebinds by name).
fn sampled(words: &[u32]) -> Vec<(String, String)> {
    let module = crate::fit::parse(words, crate::fit::ClipSpace::OpenGl).unwrap();
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all() - naga::valid::ValidationFlags::BINDINGS,
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap();
    let mut pairs = Vec::new();
    let functions = module
        .functions
        .iter()
        .map(|(_, f)| f)
        .chain(module.entry_points.iter().map(|e| &e.function));
    for f in functions {
        let name = |h: naga::Handle<naga::Expression>| match &f.expressions[h] {
            naga::Expression::GlobalVariable(g) => {
                module.global_variables[*g].name.clone().unwrap_or_default()
            }
            naga::Expression::FunctionArgument(i) => format!("arg{i}"),
            other => format!("{other:?}"),
        };
        for (_, e) in f.expressions.iter() {
            if let naga::Expression::ImageSample { image, sampler, .. } = e {
                pairs.push((name(*image), name(*sampler)));
            }
        }
    }
    pairs.sort();
    pairs
}

#[test]
fn inline_samplers_become_the_textures_own() {
    let source = r#"
Texture2D _BlitTexture;
Texture2D _Other;
SamplerState sampler_Other;
SamplerState sampler_PointClamp;
SamplerState sampler_LinearRepeat;
Texture2D _ShadowMap;
SamplerComparisonState sampler_LinearClampCompare;
Texture2D<uint> _Ids;
float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_Target
{
return _BlitTexture.Sample(sampler_PointClamp, uv)
    + _Other.Sample(sampler_LinearRepeat, uv)
    + _Other.Sample(sampler_Other, uv)
    + _BlitTexture.SampleLevel(sampler_LinearRepeat, uv, 0)
    + _ShadowMap.SampleCmpLevelZero(sampler_LinearClampCompare, uv, 0.5)
    + _Ids.GatherRed(sampler_PointClamp, uv).x;
}
"#;
    let words = spirv(source, "main", shaderc::ShaderKind::Fragment);
    let fixed = own_samplers(&words).unwrap();
    let pairs = sampled(&fixed);
    assert_eq!(
        pairs,
        [
            ("_BlitTexture", "sampler_BlitTexture"),
            ("_BlitTexture", "sampler_BlitTexture"),
            ("_Ids", "sampler_PointClamp"),
            ("_Other", "sampler_Other"),
            ("_Other", "sampler_Other"),
            ("_ShadowMap", "sampler_ShadowMap"),
        ]
        .map(|(a, b)| (a.to_string(), b.to_string()))
    );
}

/// Through function parameters (the render pipelines' `TEXTURE2D_PARAM`), one inline
/// sampler for two textures: each sample takes its own texture's sampler.
#[test]
fn parameters_sample_with_the_textures_own_sampler() {
    let source = r#"
Texture2D _A;
Texture2D _B;
SamplerState s_linear_clamp_sampler;
float4 Fetch(Texture2D t, SamplerState s, float2 uv) { return t.SampleLevel(s, uv, 0); }
float4 Twice(Texture2D t, SamplerState s, float2 uv) { return Fetch(t, s, uv) * 2; }
float4 Both(SamplerState s, float2 uv) { return _A.SampleLevel(s, uv, 0) + _B.SampleLevel(s, uv, 0); }
float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_Target
{
return Twice(_A, s_linear_clamp_sampler, uv) + Fetch(_B, s_linear_clamp_sampler, uv)
    + Both(s_linear_clamp_sampler, uv);
}
"#;
    let words = spirv(source, "main", shaderc::ShaderKind::Fragment);
    let pairs = sampled(&own_samplers(&words).unwrap());
    assert!(!pairs.is_empty());
    assert!(
        pairs.iter().all(|(t, s)| *s == format!("sampler{t}")),
        "{pairs:?}"
    );
}

/// For every sample of the module: the texture, the sampler, and whether the sampler
/// variable compares.
fn sampled_kinds(words: &[u32]) -> Vec<(String, String, bool)> {
    let module = crate::fit::parse(words, crate::fit::ClipSpace::OpenGl).unwrap();
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all() - naga::valid::ValidationFlags::BINDINGS,
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap();
    let mut found = Vec::new();
    let functions = module
        .functions
        .iter()
        .map(|(_, f)| f)
        .chain(module.entry_points.iter().map(|e| &e.function));
    for f in functions {
        let global = |h: naga::Handle<naga::Expression>| match &f.expressions[h] {
            naga::Expression::GlobalVariable(g) => &module.global_variables[*g],
            other => panic!("not a variable: {other:?}"),
        };
        for (_, e) in f.expressions.iter() {
            if let naga::Expression::ImageSample { image, sampler, .. } = e {
                let sampler = global(*sampler);
                let compares = matches!(
                    module.types[sampler.ty].inner,
                    naga::TypeInner::Sampler { comparison: true }
                );
                found.push((
                    global(*image).name.clone().unwrap(),
                    sampler.name.clone().unwrap(),
                    compares,
                ));
            }
        }
    }
    found.sort();
    found
}

fn kinds(list: &[(&str, &str, bool)]) -> Vec<(String, String, bool)> {
    list.iter()
        .map(|(t, s, c)| (t.to_string(), s.to_string(), *c))
        .collect()
}

/// A texture whose own sampler compares has an own sampler for its other samples too, of
/// the same name: a sample of it through an inline sampler goes through that one.
#[test]
fn a_compared_texture_has_an_own_sampler_of_each_kind() {
    let source = r#"
Texture2D _Shadow;
SamplerComparisonState sampler_Shadow;
SamplerState sampler_PointClamp;
float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_Target
{
return _Shadow.SampleCmpLevelZero(sampler_Shadow, uv, 0.5) + _Shadow.Sample(sampler_PointClamp, uv);
}
"#;
    let words = spirv(source, "main", shaderc::ShaderKind::Fragment);
    assert_eq!(
        sampled_kinds(&own_samplers(&words).unwrap()),
        kinds(&[
            ("_Shadow", "sampler_Shadow", false),
            ("_Shadow", "sampler_Shadow", true),
        ])
    );
}

/// A comparison goes through the texture's own comparing sampler whatever sampler it
/// names, declared when the program has none (its `sampler_Shadow` is the one the other
/// samples go through).
#[test]
fn comparisons_go_through_the_textures_own_comparing_sampler() {
    let source = r#"
Texture2D _Shadow; SamplerState sampler_Shadow;
Texture2D _Map; SamplerComparisonState sampler_Map;
SamplerComparisonState sampler_LinearClampCompare;
float4 frag(float2 uv : TEXCOORD0) : SV_Target {
return _Shadow.SampleCmpLevelZero(sampler_LinearClampCompare, uv, .5)
    + _Shadow.Sample(sampler_Shadow, uv)
    + _Map.SampleCmpLevelZero(sampler_Map, uv, .5)
    + _Map.SampleCmpLevelZero(sampler_LinearClampCompare, uv, .25);
}"#;
    let words = spirv(source, "frag", shaderc::ShaderKind::Fragment);
    assert_eq!(
        sampled_kinds(&words),
        kinds(&[
            ("_Map", "sampler_LinearClampCompare", true),
            ("_Map", "sampler_Map", true),
            ("_Shadow", "sampler_LinearClampCompare", true),
            ("_Shadow", "sampler_Shadow", false),
        ])
    );
    assert_eq!(
        sampled_kinds(&own_samplers(&words).unwrap()),
        kinds(&[
            ("_Map", "sampler_Map", true),
            ("_Map", "sampler_Map", true),
            ("_Shadow", "sampler_Shadow", false),
            ("_Shadow", "sampler_Shadow", true),
        ])
    );
}

const TWO_STATES: &str = r#"
Texture2D<float4> _Source;
Texture3D<float4> _Volume;
SamplerState sampler_Source;
SamplerState s_point_clamp_sampler;
SamplerState s_linear_repeat_sampler;
SamplerState sampler_Volume;
RWStructuredBuffer<float4> _Out;
float4 Twice(Texture2D<float4> t, SamplerState s, float2 uv) {
return t.SampleLevel(s, uv, 0) + t.SampleLevel(s, uv, 1);
}
[numthreads(1,1,1)] void Main(uint3 id : SV_DispatchThreadID) {
_Out[0] = _Source.SampleLevel(sampler_Source, float2(.5,.5), 0);
_Out[1] = Twice(_Source, s_point_clamp_sampler, float2(.5,.5));
_Out[2] = _Source.SampleLevel(s_linear_repeat_sampler, float2(.5,.5), 0)
    + _Source.SampleLevel(sampler_Source, float2(.25,.5), 0);
_Out[3] = _Volume.SampleLevel(sampler_Volume, float3(.5,.5,.5), 0)
    + _Volume.SampleLevel(s_point_clamp_sampler, float3(.5,.5,.5), 0);
_Out[4] = _Source.Load(int3(0, 0, 0));
}"#;

/// For every sample: the texture variable (its handle's index and name) and the sampler.
fn sampled_variables(words: &[u32]) -> Vec<(usize, String, String)> {
    let module = crate::fit::parse(words, crate::fit::ClipSpace::OpenGl).unwrap();
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all() - naga::valid::ValidationFlags::BINDINGS,
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap();
    let mut out = Vec::new();
    let functions = module
        .functions
        .iter()
        .map(|(_, f)| f)
        .chain(module.entry_points.iter().map(|e| &e.function));
    for f in functions {
        let global = |h: naga::Handle<naga::Expression>| match &f.expressions[h] {
            naga::Expression::GlobalVariable(g) => *g,
            other => panic!("not a variable: {other:?}"),
        };
        for (_, e) in f.expressions.iter() {
            if let naga::Expression::ImageSample { image, sampler, .. } = e {
                let (image, sampler) = (global(*image), global(*sampler));
                out.push((
                    image.index(),
                    module.global_variables[image].name.clone().unwrap(),
                    module.global_variables[sampler].name.clone().unwrap(),
                ));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The rewrite of one stage alone (a kernel): its own pairs decide.
fn split(words: &[u32]) -> Vec<u32> {
    let primary = primary_samplers(&sampled_pairs(words).unwrap());
    one_sampler_per_texture(words, &primary).unwrap()
}

#[test]
fn a_texture_sampled_through_several_samplers_has_a_variable_for_each() {
    let words = spirv(TWO_STATES, "Main", shaderc::ShaderKind::Compute);
    // As compiled: each texture is one variable, whatever samples it.
    let before = sampled_variables(&words);
    let variables = |pairs: &[(usize, String, String)], texture: &str| {
        pairs
            .iter()
            .filter(|(_, t, _)| variable_texture(t) == texture)
            .map(|(v, ..)| *v)
            .collect::<HashSet<_>>()
            .len()
    };
    assert_eq!(variables(&before, "_Source"), 1);
    let after = sampled_variables(&split(&words));
    // The same samples, by texture and sampler...
    let named = |pairs: &[(usize, String, String)]| {
        let mut named: Vec<_> = pairs
            .iter()
            .map(|(_, t, s)| (variable_texture(t).to_string(), s.clone()))
            .collect();
        named.sort();
        named
    };
    assert_eq!(named(&after), named(&before));
    assert_eq!(after.len(), 5);
    // ...each texture variable sampled through one sampler only, through a function too.
    let mut samplers_of: HashMap<usize, HashSet<&str>> = HashMap::new();
    for (variable, _, sampler) in &after {
        samplers_of.entry(*variable).or_default().insert(sampler);
    }
    assert!(samplers_of.values().all(|s| s.len() == 1), "{after:?}");
    assert_eq!(variables(&after, "_Source"), 3);
    assert_eq!(variables(&after, "_Volume"), 2);
    // A texture's own variable stays with its own sampler; the others name theirs.
    let names: HashSet<(&str, &str)> = after
        .iter()
        .map(|(_, t, s)| (t.as_str(), s.as_str()))
        .collect();
    assert!(names.contains(&("_Source", "sampler_Source")));
    assert!(names.contains(&("_Source@s_point_clamp_sampler", "s_point_clamp_sampler")));
    assert!(names.contains(&("_Volume@s_point_clamp_sampler", "s_point_clamp_sampler")));
}

/// The stages of one program agree on the variable each sampler samples through: the
/// rule is the whole program's, whatever one stage alone samples.
#[test]
fn the_primary_sampler_is_the_whole_programs() {
    let pairs = |list: &[(&str, &str)]| -> BTreeSet<(Texture, String)> {
        list.iter()
            .map(|(t, s)| ((t.to_string(), false), s.to_string()))
            .collect()
    };
    // One stage samples `_A` through another texture's sampler only, the other through
    // its own: the own sampler keeps `_A`'s variable in both.
    let program = pairs(&[
        ("_A", "sampler_B"),
        ("_A", "sampler_A"),
        ("_B", "sampler_B"),
    ]);
    let primary = primary_samplers(&program);
    assert_eq!(primary.len(), 1);
    let a = ("_A".to_string(), false);
    assert_eq!(primary[&a], "sampler_A");
    // No own sampler among them: the first by name.
    let foreign = pairs(&[("_A", "sampler_C"), ("_A", "sampler_B")]);
    assert_eq!(primary_samplers(&foreign)[&a], "sampler_B");
    // The stage that samples `_A` through `sampler_B` alone still takes the further
    // variable.
    let source = r#"
Texture2D<float4> _A;
SamplerState sampler_B;
RWStructuredBuffer<float4> _Out;
[numthreads(1,1,1)] void Main(uint3 id : SV_DispatchThreadID) {
_Out[0] = _A.SampleLevel(sampler_B, float2(.5,.5), 0);
}"#;
    let words = spirv(source, "Main", shaderc::ShaderKind::Compute);
    let after = sampled_variables(&one_sampler_per_texture(&words, &primary).unwrap());
    assert_eq!(after.len(), 1);
    assert_eq!(
        (after[0].1.as_str(), after[0].2.as_str()),
        ("_A@sampler_B", "sampler_B")
    );
    // Alone, the stage is unchanged.
    assert_eq!(split(&words), words);
}

/// A texture sampled with and without comparisons is two variables of one name as
/// compiled, a depth image and a plain one, each sampled through its own sampler: neither
/// gets a further variable (the comparison is not another sampler of the plain one).
#[test]
fn a_texture_compared_and_sampled_keeps_its_two_variables() {
    let source = r#"
Texture2D _Shadow;
SamplerComparisonState sampler_Shadow;
SamplerState sampler_B;
RWStructuredBuffer<float4> _Out;
[numthreads(1,1,1)] void Main(uint3 id : SV_DispatchThreadID) {
_Out[0] = _Shadow.SampleCmpLevelZero(sampler_Shadow, float2(.5,.5), .5)
    + _Shadow.SampleLevel(sampler_B, float2(.5,.5), 0);
}"#;
    let words = spirv(source, "Main", shaderc::ShaderKind::Compute);
    let pairs = sampled_pairs(&words).unwrap();
    let kinds: Vec<_> = pairs
        .iter()
        .map(|((name, depth), sampler)| (name.as_str(), *depth, sampler.as_str()))
        .collect();
    assert_eq!(
        kinds,
        [
            ("_Shadow", false, "sampler_B"),
            ("_Shadow", true, "sampler_Shadow")
        ]
    );
    assert!(primary_samplers(&pairs).is_empty());
    assert_eq!(split(&words), words);
}

#[test]
fn programs_sampling_each_texture_through_one_sampler_are_unchanged() {
    let source = r#"
Texture2D<float4> _A;
Texture2D<float4> _B;
SamplerState sampler_A;
RWStructuredBuffer<float4> _Out;
[numthreads(1,1,1)] void Main(uint3 id : SV_DispatchThreadID) {
_Out[0] = _A.SampleLevel(sampler_A, float2(.5,.5), 0) + _B.SampleLevel(sampler_A, float2(.5,.5), 0);
_Out[1] = _B.Load(int3(0, 0, 0));
}"#;
    let words = spirv(source, "Main", shaderc::ShaderKind::Compute);
    assert_eq!(split(&words), words);
}

/// A sample through another texture's sampler uses the texture's own too, declared when
/// the program has none.
#[test]
fn another_textures_sampler_becomes_the_textures_own() {
    let source = r#"
Texture2D _A; SamplerState sampler_A;
Texture2D _B; SamplerState sampler_B;
Texture2D _C;
Texture2D _Shadow; SamplerComparisonState sampler_Shadow;
float4 frag(float2 uv : TEXCOORD0) : SV_Target {
return _A.Sample(sampler_A, uv) + _A.Sample(sampler_B, uv) + _B.Sample(sampler_B, uv)
    + _C.Sample(sampler_A, uv) + _Shadow.SampleCmpLevelZero(sampler_Shadow, uv, .5);
}"#;
    let words = spirv(source, "frag", shaderc::ShaderKind::Fragment);
    let named = |pairs: Vec<(String, String)>| -> Vec<(String, String)> { pairs };
    assert_eq!(
        named(sampled(&own_samplers(&words).unwrap())),
        [
            ("_A", "sampler_A"),
            ("_A", "sampler_A"),
            ("_B", "sampler_B"),
            ("_C", "sampler_C"),
            ("_Shadow", "sampler_Shadow"),
        ]
        .map(|(a, b)| (a.to_string(), b.to_string()))
    );
}

/// A program that samples each texture through its own sampler is returned as it was.
#[test]
fn programs_sampling_through_own_samplers_are_unchanged() {
    let source = r#"
Texture2D _MainTex;
SamplerState sampler_MainTex;
float4 main(float4 pos : SV_POSITION, float2 uv : TEXCOORD0) : SV_Target { return _MainTex.Sample(sampler_MainTex, uv); }
"#;
    let words = spirv(source, "main", shaderc::ShaderKind::Fragment);
    assert_eq!(own_samplers(&words).unwrap(), words);
}
