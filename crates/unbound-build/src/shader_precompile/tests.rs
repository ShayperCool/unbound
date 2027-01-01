use super::{
    PrecompileTarget,
    compile::{
        compile_single_compute_kernel, compile_single_job_variant, hash_collected_shader_includes,
    },
    compile_compute_files_parallel, compile_jobs_parallel,
    discovery::*,
    precompile_project_shaders,
    profile::{UNBOUND_URP_SSAO_SCRIPT_GUID, UNITY_URP_SSAO_SCRIPT_GUID, UrpPrecompileProfile},
    shader_define_group,
    variants::{
        self, PassCompileJob, build_candidate_keyword_sets,
        build_candidate_keyword_sets_with_profile, is_project_or_generated_shader,
        prepare_compute_file, resolve_job_selected_variants,
    },
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};
use unbound_graphics::GraphicsDevice;
use unbound_project::Project;
use unbound_shaders::{
    Program, Settings, ShaderCompiler, SharedShaderCache,
    bundle::{
        PackedShaderEntry, PrecompiledComputeKernel, PrecompiledShaderBundle, PrecompiledVariant,
        program_key, qualify_program_key, strip_shaderlab_for_bundle,
    },
    shaderlab::{SelectionRules, ShaderIndex, ShaderLab},
};

fn test_compile_jobs(
    sources: &[(String, PathBuf, Option<String>, String)],
    materials: &BTreeMap<String, BTreeSet<Vec<String>>>,
    device: GraphicsDevice,
    linear: bool,
    rules: Option<SelectionRules>,
) -> (Vec<PackedShaderEntry>, Vec<PassCompileJob>) {
    let shaders: Vec<_> = sources
        .iter()
        .map(|(name, path, guid, text)| {
            ShaderSource::new(
                name.clone(),
                path.clone(),
                guid.clone(),
                text.as_bytes(),
                materials,
                &BTreeSet::new(),
            )
        })
        .collect();
    variants::build_compile_jobs(
        &shaders,
        &BuildProfile {
            device,
            linear,
            rules,
            active_pipeline: String::new(),
            has_urp: false,
            urp_profile: UrpPrecompileProfile::default(),
        },
    )
}

fn compile_job_variants(
    compiler: &mut ShaderCompiler,
    job: &PassCompileJob,
    project_assets_root: &Path,
    generated_shaders_root: &Path,
) -> Vec<PrecompiledVariant> {
    let is_project_shader = is_project_or_generated_shader(
        &job.program.file,
        project_assets_root,
        generated_shaders_root,
    );
    let unique_selected = resolve_job_selected_variants(compiler, job, is_project_shader);
    let attempted_variants = unique_selected.len();
    let mut first_error: Option<(Vec<String>, String)> = None;
    let mut out = Vec::new();
    for selected in unique_selected {
        match compile_single_job_variant(compiler, job, selected, is_project_shader) {
            Ok(variants) => out.extend(variants),
            Err(err_info) => {
                if is_project_shader && first_error.is_none() {
                    first_error = Some(err_info);
                }
            }
        }
    }
    if is_project_shader
        && out.is_empty()
        && attempted_variants > 0
        && let Some((sample_keywords, sample_err)) = first_error
    {
        tracing::warn!(
            "precompile: project shader `{}` ({}) produced 0 compiled variants ({attempted_variants} attempted, linear={}, sample keywords={sample_keywords:?}): {sample_err}",
            job.shader_name,
            job.program.file.display(),
            job.linear
        );
    }
    out
}

fn compile_compute_file_kernels(
    compiler: &mut ShaderCompiler,
    rel_key: &str,
    path: &Path,
    bytes: &[u8],
) -> Vec<PrecompiledComputeKernel> {
    let Some(file) = prepare_compute_file(compiler, rel_key, path, bytes) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for kernel_name in &file.kernels {
        for keywords in &file.keyword_sets {
            if let Some(k) = compile_single_compute_kernel(
                compiler,
                rel_key,
                &file.program,
                kernel_name,
                keywords,
            ) {
                out.push(k);
            }
        }
    }
    out
}

#[test]
fn host_precompile_compiles_shader_and_round_trips_bundle() {
    let tmp = std::env::temp_dir().join(format!("unbound_precompile_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    let shader_path = tmp.join("SimpleUnlit.shader");
    let source = r#"Shader "Test/HostPrecompileUnlit" {
            Properties {
                _Color ("Color", Color) = (1, 1, 1, 1)
            }
            SubShader {
                Tags { "RenderType"="Opaque" }
                Pass {
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma multi_compile _ TINT_HALF
                    float4 _Color;
                    struct appdata { float4 vertex : POSITION; };
                    struct v2f { float4 pos : SV_POSITION; };
                    v2f vert(appdata v) {
                        v2f o;
                        o.pos = v.vertex;
                        return o;
                    }
                    float4 frag(v2f i) : SV_Target {
                        #ifdef TINT_HALF
                        return _Color * 0.5;
                        #else
                        return _Color;
                        #endif
                    }
                    ENDHLSL
                }
            }
        }"#;
    fs::write(&shader_path, source).unwrap();

    let mut mat_usage = BTreeMap::new();
    let mut kws = BTreeSet::new();
    kws.insert(vec!["TINT_HALF".to_string()]);
    mat_usage.insert("Test/HostPrecompileUnlit".to_string(), kws);

    let sources = vec![(
        "Test/HostPrecompileUnlit".to_string(),
        shader_path.clone(),
        Some("deadbeef".to_string()),
        source.to_string(),
    )];
    let (entries, jobs) = test_compile_jobs(
        &sources,
        &mat_usage,
        GraphicsDevice::Metal,
        true,
        Some(SelectionRules::Unity6000_0),
    );
    assert_eq!(entries.len(), 1);
    assert_eq!(jobs.len(), 1);

    let settings = Settings {
        unity_version: 6000071,
        device: GraphicsDevice::Metal,
        ..Default::default()
    };
    let mut compiler = ShaderCompiler::new(settings).unwrap();
    let variants = compile_job_variants(
        &mut compiler,
        &jobs[0],
        &tmp.join("Assets"),
        &unbound_runtime::shader_declarations::generated_shaders(&tmp),
    );
    assert_eq!(variants.len(), 2, "expected base and TINT_HALF variants");

    let bundle = PrecompiledShaderBundle {
        device: "Metal".to_string(),
        unity_version: "6000.0.71f1".to_string(),
        shaders: entries,
        variants,
        compute_kernels: Vec::new(),
    };
    let encoded = bundle.encode().unwrap();
    let decoded = PrecompiledShaderBundle::decode(&encoded).unwrap();
    assert_eq!(decoded.shaders.len(), 1);
    assert_eq!(decoded.variants.len(), 2);

    let mut idx = decoded.build_shader_index(Some(SelectionRules::Unity6000_0));
    let lab = idx.get("Test/HostPrecompileUnlit").unwrap();
    let prog = Program {
        file: PathBuf::from("precompiled/0000_Test_HostPrecompileUnlit.shader"),
        source: lab.passes[0].program.as_ref().unwrap().code.clone(),
        cg: lab.passes[0].program.as_ref().unwrap().cg,
        light_mode: None,
    };
    let lookup = unbound_shaders::bundle::PrecompiledShaderIndex::from_bundle(decoded);
    let base = lookup
        .lookup_graphics("Test/HostPrecompileUnlit", &prog, &[], true, &[])
        .unwrap();
    let half = lookup
        .lookup_graphics(
            "Test/HostPrecompileUnlit",
            &prog,
            &["TINT_HALF".to_string()],
            true,
            &[],
        )
        .unwrap();
    assert_ne!(base.fragment, half.fragment);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn shadergraph_guids_quality_pipeline_and_include_hash_work() {
    let tmp = std::env::temp_dir().join(format!(
        "unbound_precompile_meta_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    let assets = tmp.join("Assets");
    let ps = tmp.join("ProjectSettings");
    fs::create_dir_all(&assets).unwrap();
    fs::create_dir_all(&ps).unwrap();
    fs::create_dir_all(tmp.join("Packages")).unwrap();
    fs::write(
        ps.join("ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    fs::write(tmp.join("Packages/manifest.json"), "{}\n").unwrap();

    // 1. `.shadergraph` `.meta` GUIDs resolve to `"Shader Graphs/<stem>"` or `"<m_Path>/<stem>"`.
    let sg_default = assets.join("Triplanar.shadergraph");
    fs::write(&sg_default, r#"{"m_SGVersion":3,"m_Path":"Shader Graphs"}"#).unwrap();
    fs::write(
        format!("{}.meta", sg_default.display()),
        "fileFormatVersion: 2\nguid: aaaa1111bbbb2222cccc3333dddd4444\n",
    )
    .unwrap();
    let sg_custom = assets.join("Water.shadergraph");
    fs::write(&sg_custom, r#"{"m_SGVersion":3,"m_Path":"Custom/Env"}"#).unwrap();
    fs::write(
        format!("{}.meta", sg_custom.display()),
        "fileFormatVersion: 2\nguid: 11112222333344445555666677778888\n",
    )
    .unwrap();

    let project = Project::open(&tmp).expect("open temp project");
    let scan1 = ProjectShaderScan::scan(&project, &[], &[], None, &[], false);
    assert_eq!(
        scan1
            .guid_to_shader_name
            .get("aaaa1111bbbb2222cccc3333dddd4444")
            .map(String::as_str),
        Some("Shader Graphs/Triplanar")
    );
    assert_eq!(
        scan1
            .guid_to_shader_name
            .get("11112222333344445555666677778888")
            .map(String::as_str),
        Some("Custom/Env/Water")
    );

    // 2. QualitySettings-only URP project detects `UniversalPipeline`.
    fs::write(
        ps.join("GraphicsSettings.asset"),
        "m_CustomRenderPipeline: {fileID: 0}\n",
    )
    .unwrap();
    fs::write(
        ps.join("QualitySettings.asset"),
        "  - name: High\n    customRenderPipeline: {fileID: 11400000, guid: deadbeef, type: 2}\n",
    )
    .unwrap();
    assert_eq!(
        detect_active_pipeline_in_root(&tmp, true),
        "UniversalPipeline"
    );
    assert_eq!(detect_active_pipeline_in_root(&tmp, false), "");

    // 3. Editing an `.hlsl` include file changes the include hash.
    let inc = assets.join("Common.hlsl");
    fs::write(&inc, "float foo() { return 1.0; }\n").unwrap();
    let mut h1 = blake3::Hasher::new();
    hash_collected_shader_includes(
        &mut h1,
        &ProjectShaderScan::scan(&project, &[], &[], None, &[], false).include_files,
    );
    fs::write(&inc, "float foo() { return 2.0; }\n").unwrap();
    let mut h2 = blake3::Hasher::new();
    hash_collected_shader_includes(
        &mut h2,
        &ProjectShaderScan::scan(&project, &[], &[], None, &[], false).include_files,
    );
    assert_ne!(h1.finalize(), h2.finalize());

    // 4. Editing a project-root-relative include under `Modules/` also invalidates the hash.
    let mod_inc = tmp.join("Modules/Sub/Common.cginc");
    fs::create_dir_all(mod_inc.parent().unwrap()).unwrap();
    fs::write(&mod_inc, "#define MOD_A 1\n").unwrap();
    let mut h3 = blake3::Hasher::new();
    hash_collected_shader_includes(
        &mut h3,
        &ProjectShaderScan::scan(&project, &[], &[], None, &[], false).include_files,
    );
    assert_ne!(h2.finalize(), h3.finalize());
    fs::write(&mod_inc, "#define MOD_A 2\n").unwrap();
    let mut h4 = blake3::Hasher::new();
    hash_collected_shader_includes(
        &mut h4,
        &ProjectShaderScan::scan(&project, &[], &[], None, &[], false).include_files,
    );
    assert_ne!(h3.finalize(), h4.finalize());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn fixed_function_particle_shader_generates_matching_precompile_job() {
    let ff_shader = r#"Shader "Mobile/Particles/Alpha Blended" {
Properties {
    _MainTex ("Particle Texture", 2D) = "white" {}
}
Category {
    Tags { "Queue"="Transparent" "IgnoreProjector"="True" "RenderType"="Transparent" }
    Blend SrcAlpha OneMinusSrcAlpha
    Cull Off Lighting Off ZWrite Off
    BindChannels {
        Bind "Color", color
        Bind "Vertex", vertex
        Bind "TexCoord", texcoord
    }
    SubShader {
        Pass {
            SetTexture [_MainTex] {
                combine texture * primary
            }
        }
    }
}
}"#;
    let grab_only_shader = r#"Shader "Custom/GrabOnly" {
SubShader {
    GrabPass { "_GrabTex" }
}
}"#;
    let sources = vec![
        (
            "Mobile/Particles/Alpha Blended".to_string(),
            PathBuf::from("Mobile-Particle-Alpha.shader"),
            None,
            ff_shader.to_string(),
        ),
        (
            "Custom/GrabOnly".to_string(),
            PathBuf::from("GrabOnly.shader"),
            None,
            grab_only_shader.to_string(),
        ),
    ];
    let (entries, jobs) = test_compile_jobs(
        &sources,
        &BTreeMap::new(),
        GraphicsDevice::Metal,
        false,
        Some(SelectionRules::Unity6000_0),
    );
    assert_eq!(entries.len(), 2);
    assert_eq!(
        jobs.len(),
        1,
        "fixed-function pass must produce a compile job while GrabPass must be skipped"
    );
    let job = &jobs[0];
    assert_eq!(job.shader_name, "Mobile/Particles/Alpha Blended");
    assert!(job.program.cg);

    // Verify the runtime parser produces the exact same program_key from stripped_shaderlab.
    let mut parsed = ShaderLab::parse_file_for_rules(
        &entries[0].stripped_shaderlab,
        Path::new(&entries[0].virtual_path),
        GraphicsDevice::Metal.pragma_renderer(),
        Some(SelectionRules::Unity6000_0),
    )
    .expect("stripped fixed-function shader should parse");
    parsed.select("");
    let generated = unbound_shaders::fixed::generate(&parsed.passes[0].states.fixed_function())
        .expect("fixed-function codegen should succeed");
    assert_eq!(program_key(true, &generated), job.program_key);
}

#[test]
fn surface_shader_forward_base_and_forward_add_get_distinct_compile_jobs() {
    let surf_shader = r#"Shader "Test/SurfaceMultiPass" {
            Properties { _MainTex ("Base", 2D) = "white" {} }
            SubShader {
                Tags { "RenderType"="Opaque" }
                CGPROGRAM
                #pragma surface surf Lambert
                sampler2D _MainTex;
                struct Input { float2 uv_MainTex; };
                void surf(Input IN, inout SurfaceOutput o) {
                    o.Albedo = tex2D(_MainTex, IN.uv_MainTex).rgb;
                }
                ENDCG
            }
        }"#;
    let sources = vec![(
        "Test/SurfaceMultiPass".to_string(),
        PathBuf::from("Assets/Shaders/SurfaceMultiPass.shader"),
        None,
        surf_shader.to_string(),
    )];
    let (_entries, jobs) = test_compile_jobs(
        &sources,
        &BTreeMap::new(),
        GraphicsDevice::Metal,
        false,
        Some(SelectionRules::Unity6000_0),
    );
    let base_job = jobs
        .iter()
        .find(|j| j.program.light_mode.as_deref() == Some("ForwardBase"))
        .expect("ForwardBase job must exist");
    let add_job = jobs
        .iter()
        .find(|j| j.program.light_mode.as_deref() == Some("ForwardAdd"))
        .expect("ForwardAdd job must exist separately from ForwardBase");
    assert_ne!(
        base_job.program_key, add_job.program_key,
        "ForwardBase and ForwardAdd must not share one program_key"
    );
    assert!(add_job.program_key.ends_with(":forwardadd"));
    assert!(
        base_job.candidate_keyword_sets.contains(&vec![
            "DIRECTIONAL".to_string(),
            "FOG_LINEAR".to_string(),
            "LIGHTMAP_ON".to_string(),
            "LIGHTMAP_SHADOW_MIXING".to_string(),
            "SHADOWS_SCREEN".to_string(),
        ]),
        "ForwardBase must precompile Subtractive LIGHTMAP_SHADOW_MIXING variant"
    );
    assert!(
        base_job.candidate_keyword_sets.contains(&vec![
            "DIRECTIONAL".to_string(),
            "LIGHTMAP_SHADOW_MIXING".to_string(),
        ]),
        "ForwardBase must precompile dynamic Shadowmask LIGHTMAP_SHADOW_MIXING variant without LIGHTMAP_ON"
    );
    assert!(
        base_job.candidate_keyword_sets.contains(&vec![
            "DIRECTIONAL".to_string(),
            "LIGHTMAP_SHADOW_MIXING".to_string(),
            "SHADOWS_SCREEN".to_string(),
        ]),
        "ForwardBase must precompile dynamic Shadowmask LIGHTMAP_SHADOW_MIXING + SHADOWS_SCREEN variant"
    );
    assert!(
        base_job.candidate_keyword_sets.contains(&vec![
            "DIRECTIONAL".to_string(),
            "LIGHTMAP_ON".to_string(),
            "SHADOWS_SHADOWMASK".to_string(),
        ]),
        "ForwardBase must precompile lightmapped DistanceShadowmask SHADOWS_SHADOWMASK variant"
    );
    assert!(
        base_job.candidate_keyword_sets.contains(&vec![
            "DIRECTIONAL".to_string(),
            "LIGHTMAP_ON".to_string(),
            "LIGHTMAP_SHADOW_MIXING".to_string(),
            "SHADOWS_SCREEN".to_string(),
            "SHADOWS_SHADOWMASK".to_string(),
        ]),
        "ForwardBase must precompile lightmapped Shadowmask LIGHTMAP_SHADOW_MIXING + SHADOWS_SHADOWMASK variant"
    );
    assert!(
        add_job
            .candidate_keyword_sets
            .contains(&vec!["FOG_LINEAR".to_string(), "SPOT".to_string()])
    );
}

#[test]
fn collects_package_resources_and_always_included_shaders() {
    let tmp = std::env::temp_dir().join(format!("unbound-pkg-res-shaders-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let pkg = tmp.join("Packages").join("com.example.effects");
    let ps = tmp.join("ProjectSettings");
    fs::create_dir_all(pkg.join("Resources/Sub")).unwrap();
    fs::create_dir_all(pkg.join("Shaders")).unwrap();
    fs::create_dir_all(pkg.join("Editor/Resources")).unwrap();
    fs::create_dir_all(pkg.join("Tests/Resources")).unwrap();
    fs::create_dir_all(pkg.join("Samples~/Demo/Resources")).unwrap();
    fs::create_dir_all(&ps).unwrap();

    fs::create_dir_all(tmp.join("Assets")).unwrap();
    fs::write(
        ps.join("ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    fs::write(
        pkg.join("package.json"),
        r#"{"name":"com.example.effects","version":"1.0.0"}"#,
    )
    .unwrap();
    fs::write(
        tmp.join("Packages/manifest.json"),
        r#"{"dependencies":{"com.example.effects":"file:com.example.effects"}}"#,
    )
    .unwrap();

    let runtime_res = pkg.join("Resources/Sub/Effect.shader");
    fs::write(&runtime_res, "Shader \"Hidden/Example/Effect\" {}").unwrap();
    fs::write(
        pkg.join("Shaders/Unused.shader"),
        "Shader \"Example/Unused\" {}",
    )
    .unwrap();
    fs::write(
        pkg.join("Editor/Resources/Ed.shader"),
        "Shader \"Example/Ed\" {}",
    )
    .unwrap();
    fs::write(
        pkg.join("Tests/Resources/Test.shader"),
        "Shader \"Example/Test\" {}",
    )
    .unwrap();
    fs::write(
        pkg.join("Samples~/Demo/Resources/Sample.shader"),
        "Shader \"Example/Sample\" {}",
    )
    .unwrap();

    let project = Project::open_with_options(
        &tmp,
        &unbound_project::OpenOptions {
            allow_unreplaced_unity: true,
            ..Default::default()
        },
    )
    .unwrap();
    let scan = ProjectShaderScan::scan(&project, &[], &[], None, &[], false);
    assert_eq!(
        scan.wanted_shader_names,
        BTreeSet::from(["Hidden/Example/Effect".to_string()])
    );

    // Also test GraphicsSettings.asset `m_AlwaysIncludedShaders`.
    fs::write(
        ps.join("GraphicsSettings.asset"),
        r#"%YAML 1.1
--- !u!30 &1
GraphicsSettings:
  m_AlwaysIncludedShaders:
  - {fileID: 4800000, guid: aabbccdd11223344556677889900aabb, type: 3}
  - {fileID: 4800000, guid: 0000000000000000f000000000000000, type: 0}
  m_PreloadedShaders: []
"#,
    )
    .unwrap();
    let mut guids = HashMap::new();
    guids.insert(
        "aabbccdd11223344556677889900aabb".to_string(),
        "Custom/AlwaysIncluded".to_string(),
    );
    let mut builtins = HashMap::new();
    builtins.insert(
        (BUILTIN_EXTRA_GUID.to_string(), 202),
        "Legacy Shaders/Particles/Additive (Soft)".to_string(),
    );
    builtins.insert(
        (BUILTIN_EXTRA_GUID.to_string(), 200),
        "Legacy Shaders/Particles/Additive".to_string(),
    );
    let always = collect_always_included_shaders(&tmp, &guids, &builtins);
    assert_eq!(always, vec!["Custom/AlwaysIncluded".to_string()]);

    // Verify built-in archive lookup resolves fileIDs beyond the static fallback table
    // and takes precedence over fallback IDs for the active Unity release.
    let mat_ref =
        unbound_yaml::parse_value("{fileID: 202, guid: 0000000000000000f000000000000000, type: 0}")
            .unwrap();
    assert_eq!(
        resolve_material_shader_name(&mat_ref, &guids, &builtins).as_deref(),
        Some("Legacy Shaders/Particles/Additive (Soft)")
    );
    let mat_ref_200 =
        unbound_yaml::parse_value("{fileID: 200, guid: 0000000000000000f000000000000000, type: 0}")
            .unwrap();
    assert_eq!(
        resolve_material_shader_name(&mat_ref_200, &guids, &builtins).as_deref(),
        Some("Legacy Shaders/Particles/Additive")
    );
    // Missing directory returns empty map without failing.
    assert!(collect_builtin_shader_file_ids(&tmp.join("nonexistent")).is_empty());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn urp_post_processing_and_copy_depth_precompile_coverage() {
    let urp_default_essentials = collect_essential_shaders(
        "UniversalPipeline",
        true,
        false,
        UrpPrecompileProfile::default(),
    );
    for required in [
        "Hidden/Universal Render Pipeline/UberPost",
        "Hidden/Universal Render Pipeline/FinalPost",
        "Hidden/Universal Render Pipeline/CameraMotionVectors",
        "Hidden/Universal Render Pipeline/GaussianDepthOfField",
        "Hidden/Universal Render Pipeline/BokehDepthOfField",
        "Hidden/Universal Render Pipeline/PaniniProjection",
        "Hidden/Universal Render Pipeline/CameraMotionBlur",
        "Hidden/Universal Render Pipeline/SubpixelMorphologicalAntialiasing",
        "Hidden/Universal Render Pipeline/Edge Adaptive Spatial Upsampling",
        "Hidden/Universal Render Pipeline/TemporalAA",
        "Hidden/Universal Render Pipeline/LensFlareScreenSpace",
        "Hidden/Universal Render Pipeline/LensFlareDataDriven",
    ] {
        assert!(
            urp_default_essentials.contains(&required),
            "missing essential URP post-processing shader in conservative default profile: {required}"
        );
    }

    let copy_depth = build_candidate_keyword_sets(
        "Hidden/Universal Render Pipeline/CopyDepth",
        None,
        &[],
        true,
    );
    assert!(copy_depth.contains(&vec!["_DEPTH_MSAA_4".to_string()]));
    assert!(copy_depth.contains(&vec![
        "_DEPTH_MSAA_4".to_string(),
        "_OUTPUT_DEPTH".to_string()
    ]));

    let dof = build_candidate_keyword_sets(
        "Hidden/Universal Render Pipeline/GaussianDepthOfField",
        None,
        &[],
        true,
    );
    assert!(dof.contains(&vec!["_HIGH_QUALITY_SAMPLING".to_string()]));
    assert!(dof.contains(&vec!["_ENABLE_ALPHA_OUTPUT".to_string()]));

    let panini = build_candidate_keyword_sets(
        "Hidden/Universal Render Pipeline/PaniniProjection",
        None,
        &[],
        true,
    );
    assert!(panini.contains(&vec!["_GENERIC".to_string()]));
    assert!(panini.contains(&vec!["_UNIT_DISTANCE".to_string()]));

    let urp_lit = build_candidate_keyword_sets(
        "Universal Render Pipeline/Lit",
        Some("UniversalForward"),
        &[],
        true,
    );
    assert!(urp_lit.contains(&vec![
        "FOG_LINEAR".to_string(),
        "_ADDITIONAL_LIGHTS".to_string(),
        "_MAIN_LIGHT_SHADOWS_CASCADE".to_string(),
    ]));
    assert!(urp_lit.contains(&vec![
        "FOG_EXP2".to_string(),
        "_MAIN_LIGHT_SHADOWS_CASCADE".to_string(),
    ]));

    let skybox = build_candidate_keyword_sets("Skybox/Procedural", None, &[], false);
    assert!(skybox.contains(&vec!["_SUNDISK_NONE".to_string()]));
    assert!(skybox.contains(&vec!["_SUNDISK_SIMPLE".to_string()]));
    assert!(skybox.contains(&vec!["_SUNDISK_HIGH_QUALITY".to_string()]));
}

#[test]
fn tmp_shaders_include_outline_and_underlay_candidate_keywords() {
    let tmp_sets =
        build_candidate_keyword_sets("TextMeshPro/Mobile/Distance Field", None, &[], false);
    assert!(tmp_sets.contains(&vec!["OUTLINE_ON".to_string()]));
    assert!(tmp_sets.contains(&vec!["UNDERLAY_ON".to_string()]));
    assert!(tmp_sets.contains(&vec!["OUTLINE_ON".to_string(), "UNDERLAY_ON".to_string()]));
    assert!(tmp_sets.contains(&vec!["UNITY_UI_CLIP_RECT".to_string()]));

    // Non-TMP UI shaders must not pick up TMP-specific keywords.
    let ui_sets = build_candidate_keyword_sets("UI/Default", None, &[], false);
    assert!(!ui_sets.contains(&vec!["UNDERLAY_ON".to_string()]));
    assert!(!ui_sets.contains(&vec!["OUTLINE_ON".to_string()]));
}

#[test]
fn fog_shadows_ui_tmp_and_custom_sprite_variants_are_collected_without_blowup() {
    // Built-in RP Standard: ShadowCaster and ForwardBase with FOG_LINEAR + shadows + material keywords.
    let std_mats = vec![vec![
        "_GLOSSYREFLECTIONS_OFF".to_string(),
        "_SMOOTHNESS_TEXTURE_ALBEDO_CHANNEL_A".to_string(),
    ]];
    let std_shadow =
        build_candidate_keyword_sets("Standard", Some("ShadowCaster"), &std_mats, false);
    assert!(std_shadow.contains(&vec!["FOG_LINEAR".to_string(), "SHADOWS_DEPTH".to_string(),]));
    assert!(std_shadow.contains(&vec![
        "FOG_LINEAR".to_string(),
        "SHADOWS_DEPTH".to_string(),
        "_GLOSSYREFLECTIONS_OFF".to_string(),
        "_SMOOTHNESS_TEXTURE_ALBEDO_CHANNEL_A".to_string(),
    ]));
    assert!(
        std_shadow.len() < 64,
        "ShadowCaster candidate count blew up: {}",
        std_shadow.len()
    );

    let std_fwd = build_candidate_keyword_sets("Standard", Some("ForwardBase"), &std_mats, false);
    assert!(std_fwd.contains(&vec![
        "FOG_LINEAR".to_string(),
        "SHADOWS_SCREEN".to_string(),
    ]));

    // UI/Default & TextMeshPro/Distance Field with FOG_LINEAR.
    let ui_sets = build_candidate_keyword_sets("UI/Default", None, &[], false);
    assert!(ui_sets.contains(&vec!["FOG_LINEAR".to_string()]));

    let tmp_sets = build_candidate_keyword_sets("TextMeshPro/Distance Field", None, &[], false);
    assert!(tmp_sets.contains(&vec!["FOG_LINEAR".to_string(), "UNDERLAY_ON".to_string(),]));

    // Custom URP shader with SRPDefaultUnlit + material keywords + FOG_LINEAR.
    let custom_mats = vec![
        vec!["_DISABLE_DEPTH_TEX".to_string()],
        vec![
            "_DISABLE_DEPTH_TEX".to_string(),
            "_SHARP_INERSECTION".to_string(),
        ],
        vec![
            "_SHARP_INERSECTION".to_string(),
            "_SMOOTH_INTERSECTION".to_string(),
        ],
    ];
    let custom_urp = build_candidate_keyword_sets(
        "Custom/WaterEffect",
        Some("SRPDefaultUnlit"),
        &custom_mats,
        true,
    );
    assert!(custom_urp.contains(&vec!["FOG_LINEAR".to_string()]));
    assert!(custom_urp.contains(&vec!["_DISABLE_DEPTH_TEX".to_string()]));
    assert!(custom_urp.contains(&vec![
        "_DISABLE_DEPTH_TEX".to_string(),
        "_SHARP_INERSECTION".to_string(),
    ]));
    assert!(custom_urp.contains(&vec![
        "_SHARP_INERSECTION".to_string(),
        "_SMOOTH_INTERSECTION".to_string(),
    ]));
    assert!(custom_urp.contains(&vec![
        "FOG_LINEAR".to_string(),
        "_DISABLE_DEPTH_TEX".to_string(),
    ]));
    assert!(
        custom_urp.len() < 64,
        "Custom URP candidate count blew up: {}",
        custom_urp.len()
    );

    // Custom Sprite shader (untagged pass or Universal2D) gets PIXELSNAP_ON.
    let custom_sprite = build_candidate_keyword_sets("Custom/MySprite", None, &[], false);
    assert!(custom_sprite.contains(&vec!["PIXELSNAP_ON".to_string()]));
    let custom_sprite_2d =
        build_candidate_keyword_sets("Custom/MySprite", Some("Universal2D"), &[], true);
    assert!(custom_sprite_2d.contains(&vec!["PIXELSNAP_ON".to_string()]));
}

#[test]
fn deferred_and_postprocessing_shaders_include_hdr_and_effect_variants() {
    let builtin_essentials =
        collect_essential_shaders("", false, true, UrpPrecompileProfile::default());
    assert!(builtin_essentials.contains(&"Hidden/Internal-DeferredShading"));
    assert!(builtin_essentials.contains(&"Hidden/Internal-DeferredReflections"));
    assert!(ESSENTIAL_POSTPROCESSING_SHADERS.contains(&"Hidden/PostProcessing/CopyStd"));
    assert!(ESSENTIAL_POSTPROCESSING_SHADERS.contains(&"Hidden/PostProcessing/Uber"));
    assert!(ESSENTIAL_POSTPROCESSING_SHADERS.contains(&"Hidden/PostProcessing/FinalPass"));

    let sss = build_candidate_keyword_sets("Hidden/Internal-ScreenSpaceShadows", None, &[], false);
    assert!(sss.contains(&vec![
        "SHADOWS_SPLIT_SPHERES".to_string(),
        "UNITY_HDR_ON".to_string()
    ]));

    let def = build_candidate_keyword_sets("Hidden/Internal-DeferredShading", None, &[], false);
    assert!(def.contains(&vec![
        "DIRECTIONAL".to_string(),
        "SHADOWS_SCREEN".to_string(),
        "UNITY_HDR_ON".to_string()
    ]));

    let final_pass =
        build_candidate_keyword_sets("Hidden/PostProcessing/FinalPass", None, &[], false);
    assert!(final_pass.contains(&vec!["FXAA_LOW".to_string()]));

    let uber = build_candidate_keyword_sets("Hidden/PostProcessing/Uber", None, &[], false);
    assert!(uber.contains(&vec![
        "BLOOM_LOW".to_string(),
        "COLOR_GRADING_LDR_2D".to_string(),
        "FINALPASS".to_string()
    ]));
}

#[test]
fn compute_shaders_precompile_for_android_vulkan_and_ios_metal() {
    let dir = std::env::temp_dir().join(format!(
        "unbound_precompile_compute_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let compute_dir = dir.join("Assets/Shaders");
    fs::create_dir_all(&compute_dir).unwrap();
    let compute_src = r#"
#pragma kernel CSMain
#pragma multi_compile _ DOUBLE_SCALE

RWStructuredBuffer<float> Result;
float _Factor;

[numthreads(8, 4, 1)]
void CSMain(uint3 id : SV_DispatchThreadID)
{
    float v = float(id.x) * _Factor;
#ifdef DOUBLE_SCALE
    v *= 2.0;
#endif
    Result[id.x] = v;
}
"#;
    let compute_path = compute_dir.join("Scale.compute");
    fs::write(&compute_path, compute_src).unwrap();

    for (target_name, device) in [
        ("android", GraphicsDevice::Vulkan),
        ("ios", GraphicsDevice::Metal),
    ] {
        let settings = Settings {
            includes: unbound_shaders::Includes {
                project: dir.clone(),
                packages: Vec::new(),
                cg_includes: None,
            },
            unity_version: 6000071,
            cache_dir: None,
            platform_defines: Vec::new(),
            device,
            opengl_shading_language: false,
        };
        let mut compiler = ShaderCompiler::new(settings).expect("compiler");
        let kernels = compile_compute_file_kernels(
            &mut compiler,
            "Assets/Shaders/Scale.compute",
            &compute_path,
            compute_src.as_bytes(),
        );
        assert!(
            kernels.len() >= 2,
            "{target_name}: expected base + DOUBLE_SCALE compute kernels, got {}",
            kernels.len()
        );
        let bundle = PrecompiledShaderBundle {
            device: format!("{device:?}"),
            unity_version: "6000.0.71f1".to_string(),
            shaders: Vec::new(),
            variants: Vec::new(),
            compute_kernels: kernels,
        };
        let encoded = bundle.encode().expect("encode bundle");
        let decoded = PrecompiledShaderBundle::decode(&encoded).expect("decode bundle");
        let index = unbound_shaders::bundle::PrecompiledShaderIndex::from_bundle(decoded);
        assert!(index.compute_kernel_count() >= 2);
        // Lookup must work both by Unity-relative path and by absolute device path!
        let base = index
            .lookup_compute(
                "/data/app/unbound/assets/Assets/Shaders/Scale.compute",
                "CSMain",
                &[],
            )
            .expect("base compute kernel");
        assert_eq!(base.workgroup_size, [8, 4, 1]);
        assert!(!base.wgsl.is_empty());
        let scaled = index
            .lookup_compute(
                "Assets/Shaders/Scale.compute",
                "CSMain",
                &["DOUBLE_SCALE".to_string()],
            )
            .expect("DOUBLE_SCALE compute kernel");
        assert_eq!(scaled.workgroup_size, [8, 4, 1]);
        assert_eq!(
            index.compute_kernel_threads("Assets/Shaders/Scale.compute", "CSMain", &[]),
            Some([8, 4, 1])
        );
        let kws = index
            .compute_keywords_for_file("/tmp/Assets/Shaders/Scale.compute")
            .expect("compute keywords");
        assert!(kws.iter().any(|k| k == "DOUBLE_SCALE"));
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn candidate_keyword_sets_do_not_synthesize_unused_shader_feature_subsets() {
    let mat_sets = vec![vec!["FEATURE_A".to_string(), "FEATURE_B".to_string()]];
    let cands =
        build_candidate_keyword_sets("Custom/TestShader", Some("ForwardBase"), &mat_sets, false);
    assert!(cands.contains(&vec![]), "base variant `[]` must be present");
    assert!(
        cands.contains(&vec!["FEATURE_A".to_string(), "FEATURE_B".to_string()]),
        "exact material keyword set must be present"
    );
    assert!(
        !cands.contains(&vec!["FEATURE_A".to_string()]),
        "unreferenced single-keyword subset [FEATURE_A] must not be synthesized"
    );
    assert!(
        !cands.contains(&vec!["FEATURE_B".to_string()]),
        "unreferenced single-keyword subset [FEATURE_B] must not be synthesized"
    );
    assert!(
        !cands.contains(&vec![
            "DIRECTIONAL".to_string(),
            "FEATURE_B".to_string(),
            "SHADOWS_SCREEN".to_string(),
        ]),
        "unreferenced single-keyword subset must not be crossed with ForwardBase dynamic keywords"
    );

    // Unsorted / duplicate input keywords are normalized without synthesizing subsets.
    let dup_mat_sets = vec![vec![
        "KW_B".to_string(),
        "KW_A".to_string(),
        "KW_B".to_string(),
    ]];
    let dup_cands =
        build_candidate_keyword_sets("Custom/TestShader", Some("Always"), &dup_mat_sets, false);
    assert_eq!(dup_cands.len(), 2);
    assert!(dup_cands.contains(&vec![]));
    assert!(dup_cands.contains(&vec!["KW_A".to_string(), "KW_B".to_string()]));

    // Explicit second material / ShaderVariantCollection entry [FEATURE_B] is preserved.
    let with_svc = vec![
        vec!["FEATURE_A".to_string(), "FEATURE_B".to_string()],
        vec!["FEATURE_B".to_string()],
    ];
    let svc_cands =
        build_candidate_keyword_sets("Custom/TestShader", Some("Always"), &with_svc, false);
    assert_eq!(svc_cands.len(), 3);
    assert!(svc_cands.contains(&vec![]));
    assert!(svc_cands.contains(&vec!["FEATURE_A".to_string(), "FEATURE_B".to_string()]));
    assert!(svc_cands.contains(&vec!["FEATURE_B".to_string()]));
}

#[test]
fn shader_feature_stripping_omits_unreferenced_subsets_while_preserving_multi_compile_and_svc() {
    use unbound_shaders::bundle::{
        PackedShaderEntry, PrecompiledShaderBundle, PrecompiledShaderIndex, PrecompiledVariant,
        lookup_key_for_program, strip_shaderlab_for_bundle,
    };

    let sf_shader = r#"Shader "Custom/TwoShaderFeatures" {
            SubShader {
                Pass {
                    Tags { "LightMode"="ForwardBase" }
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma shader_feature RIM_ON
                    #pragma shader_feature RTT_ON
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target {
                        #ifdef RIM_ON
                            return float4(0.8, 0.8, 0.8, 1.0);
                        #else
                            return float4(0.25, 0.23, 0.22, 1.0);
                        #endif
                    }
                    ENDHLSL
                }
            }
        }"#;
    let mc_shader = r#"Shader "Custom/FeaturePlusMultiCompile" {
            SubShader {
                Pass {
                    Tags { "LightMode"="ForwardBase" }
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma shader_feature RIM_ON
                    #pragma multi_compile _ RTT_ON
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target {
                        #ifdef RIM_ON
                            return float4(0.8, 0.8, 0.8, 1.0);
                        #else
                            return float4(0.25, 0.23, 0.22, 1.0);
                        #endif
                    }
                    ENDHLSL
                }
            }
        }"#;
    let big_mc_shader = r#"Shader "Custom/LargeMultiCompileBudget" {
            SubShader {
                Pass {
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma shader_feature FEAT_A
                    #pragma multi_compile _ M1
                    #pragma multi_compile _ M2
                    #pragma multi_compile _ M3
                    #pragma multi_compile _ M4
                    #pragma multi_compile _ M5
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 1; }
                    ENDHLSL
                }
            }
        }"#;

    let sources = vec![
        (
            "Custom/TwoShaderFeatures".to_string(),
            PathBuf::from("Assets/Shaders/TwoShaderFeatures.shader"),
            None,
            sf_shader.to_string(),
        ),
        (
            "Custom/FeaturePlusMultiCompile".to_string(),
            PathBuf::from("Assets/Shaders/FeaturePlusMultiCompile.shader"),
            None,
            mc_shader.to_string(),
        ),
        (
            "Custom/LargeMultiCompileBudget".to_string(),
            PathBuf::from("Assets/Shaders/LargeMultiCompileBudget.shader"),
            None,
            big_mc_shader.to_string(),
        ),
    ];
    let mut material_keywords = BTreeMap::new();
    material_keywords.insert(
        "Custom/TwoShaderFeatures".to_string(),
        BTreeSet::from([vec!["RIM_ON".to_string(), "RTT_ON".to_string()]]),
    );
    material_keywords.insert(
        "Custom/FeaturePlusMultiCompile".to_string(),
        BTreeSet::from([vec!["RIM_ON".to_string(), "RTT_ON".to_string()]]),
    );
    material_keywords.insert(
        "Custom/LargeMultiCompileBudget".to_string(),
        BTreeSet::from([vec![
            "FEAT_A".to_string(),
            "M1".to_string(),
            "M2".to_string(),
        ]]),
    );

    let (_entries, jobs) = test_compile_jobs(
        &sources,
        &material_keywords,
        GraphicsDevice::Vulkan,
        false,
        Some(SelectionRules::Unity6000_0),
    );
    let mut compiler = ShaderCompiler::new(Settings {
        includes: unbound_shaders::Includes::default(),
        unity_version: 6000071,
        cache_dir: None,
        platform_defines: Vec::new(),
        device: GraphicsDevice::Vulkan,
        opengl_shading_language: false,
    })
    .expect("shader compiler");

    let sf_job = jobs
        .iter()
        .find(|j| j.shader_name == "Custom/TwoShaderFeatures")
        .expect("TwoShaderFeatures job");
    let sf_selected = resolve_job_selected_variants(&mut compiler, sf_job, true);
    assert!(sf_selected.contains(&vec![]));
    assert!(sf_selected.contains(&vec!["RIM_ON".to_string(), "RTT_ON".to_string()]));
    assert!(
        !sf_selected.contains(&vec!["RIM_ON".to_string()]),
        "unreferenced #pragma shader_feature subset [RIM_ON] must be stripped; got {sf_selected:?}"
    );
    assert!(
        !sf_selected.contains(&vec!["RTT_ON".to_string()]),
        "unreferenced #pragma shader_feature subset [RTT_ON] must be stripped; got {sf_selected:?}"
    );

    // Compile the selected variants into a real PrecompiledShaderIndex and verify runtime
    // lookup after DisableKeyword("RTT_ON") falls back to `[]` (not `[RIM_ON, RTT_ON]`).
    let mut variants = Vec::new();
    for kw in &sf_selected {
        let compiled = compiler
            .compile(&sf_job.program, kw, sf_job.linear)
            .expect("compile TwoShaderFeatures variant");
        variants.push(PrecompiledVariant {
            shader_name: sf_job.shader_name.clone(),
            program_key: lookup_key_for_program(&sf_job.program),
            keywords: kw.clone(),
            linear: sf_job.linear,
            uav_formats: Vec::new(),
            compiled: (*compiled).clone(),
        });
    }
    let bundle = PrecompiledShaderBundle {
        device: "vulkan".to_string(),
        unity_version: "6000.0.71f1".to_string(),
        shaders: vec![PackedShaderEntry {
            name: sf_job.shader_name.clone(),
            guid: None,
            virtual_path: "Assets/Shaders/TwoShaderFeatures.shader".to_string(),
            stripped_shaderlab: strip_shaderlab_for_bundle(sf_shader),
        }],
        variants,
        compute_kernels: Vec::new(),
    };
    let index = PrecompiledShaderIndex::from_bundle(bundle);
    let live = index
        .lookup_graphics(
            &sf_job.shader_name,
            &sf_job.program,
            &["RIM_ON".to_string(), "RTT_ON".to_string()],
            false,
            &[],
        )
        .expect("live [RIM_ON, RTT_ON] variant");
    assert_eq!(live.keywords, vec!["RIM_ON", "RTT_ON"]);
    let disabled_rtt = index
        .lookup_graphics(
            &sf_job.shader_name,
            &sf_job.program,
            &["RIM_ON".to_string()],
            false,
            &[],
        )
        .expect("fallback variant when RTT_ON is disabled");
    assert!(
        disabled_rtt.keywords.is_empty(),
        "disabling RTT_ON when [RIM_ON] is stripped must fall back to base `[]`, got {:?}",
        disabled_rtt.keywords
    );

    // Control 1: `#pragma multi_compile _ RTT_ON` DOES preserve `[RIM_ON]`.
    let mc_job = jobs
        .iter()
        .find(|j| j.shader_name == "Custom/FeaturePlusMultiCompile")
        .expect("FeaturePlusMultiCompile job");
    let mc_selected = resolve_job_selected_variants(&mut compiler, mc_job, true);
    assert!(
        mc_selected.contains(&vec!["RIM_ON".to_string()]),
        "#pragma multi_compile _ RTT_ON must keep [RIM_ON] when RTT_ON is disabled; got {mc_selected:?}"
    );
    assert!(mc_selected.contains(&vec!["RIM_ON".to_string(), "RTT_ON".to_string()]));

    // Control 2: Large multi_compile product (> MAX_CUSTOM_PRODUCT=16) fallback still emits
    // both single-disabled (`[FEAT_A, M2]`) and all-disabled (`[FEAT_A]`) variants.
    let big_job = jobs
        .iter()
        .find(|j| j.shader_name == "Custom/LargeMultiCompileBudget")
        .expect("LargeMultiCompileBudget job");
    let big_selected = resolve_job_selected_variants(&mut compiler, big_job, true);
    assert!(
        big_selected.contains(&vec!["FEAT_A".to_string(), "M2".to_string()]),
        "large multi_compile fallback must emit [FEAT_A, M2] for DisableKeyword(M1); got {big_selected:?}"
    );
    assert!(
        big_selected.contains(&vec!["FEAT_A".to_string()]),
        "large multi_compile fallback must emit [FEAT_A] when all optional multi_compile keywords are disabled; got {big_selected:?}"
    );

    // Control 3: Explicit ShaderVariantCollection / second material referencing `[RIM_ON]`
    // causes `[RIM_ON]` to be compiled even for `#pragma shader_feature`.
    let mut svc_keywords = BTreeMap::new();
    svc_keywords.insert(
        "Custom/TwoShaderFeatures".to_string(),
        BTreeSet::from([
            vec!["RIM_ON".to_string(), "RTT_ON".to_string()],
            vec!["RIM_ON".to_string()],
        ]),
    );
    let (_e2, svc_jobs) = test_compile_jobs(
        &sources[..1],
        &svc_keywords,
        GraphicsDevice::Vulkan,
        false,
        Some(SelectionRules::Unity6000_0),
    );
    let svc_selected = resolve_job_selected_variants(&mut compiler, &svc_jobs[0], true);
    assert!(
        svc_selected.contains(&vec!["RIM_ON".to_string()]),
        "explicit SVC/material [RIM_ON] entry must be compiled; got {svc_selected:?}"
    );

    // Control 4: Non-project (package/built-in) shader with `#pragma shader_feature` +
    // `#pragma multi_compile _ MC_B` + `#pragma multi_compile MC_DEFAULT MC_ALT`, plus a
    // material-toggleable engine keyword (`PIXELSNAP_ON`) serialized on a `.mat`: disabling
    // any `multi_compile` keyword still preserves `FEAT_A`, while an unreferenced
    // `shader_feature` subset remains stripped.
    let pkg_shader = r#"Shader "Package/MultiCompileControls" {
            SubShader {
                Pass {
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma shader_feature FEAT_A
                    #pragma shader_feature FEAT_B
                    #pragma multi_compile _ MC_B
                    #pragma multi_compile MC_DEFAULT MC_ALT
                    #pragma multi_compile _ PIXELSNAP_ON
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 1; }
                    ENDHLSL
                }
            }
        }"#;
    let pkg_sources = vec![(
        "Package/MultiCompileControls".to_string(),
        PathBuf::from("Packages/com.example.pkg/Shaders/MultiCompileControls.shader"),
        None,
        pkg_shader.to_string(),
    )];
    let mut pkg_keywords = BTreeMap::new();
    pkg_keywords.insert(
        "Package/MultiCompileControls".to_string(),
        BTreeSet::from([vec![
            "FEAT_A".to_string(),
            "FEAT_B".to_string(),
            "MC_B".to_string(),
            "MC_ALT".to_string(),
            "PIXELSNAP_ON".to_string(),
        ]]),
    );
    let (_e3, pkg_jobs) = test_compile_jobs(
        &pkg_sources,
        &pkg_keywords,
        GraphicsDevice::Vulkan,
        false,
        Some(SelectionRules::Unity6000_0),
    );
    let pkg_selected = resolve_job_selected_variants(&mut compiler, &pkg_jobs[0], false);
    assert!(
        pkg_selected.contains(&vec![
            "FEAT_A".to_string(),
            "FEAT_B".to_string(),
            "MC_ALT".to_string(),
            "PIXELSNAP_ON".to_string(),
        ]),
        "non-project shader must keep variant when optional multi_compile MC_B is disabled; got {pkg_selected:?}"
    );
    assert!(
        pkg_selected.contains(&vec![
            "FEAT_A".to_string(),
            "FEAT_B".to_string(),
            "MC_B".to_string(),
            "MC_DEFAULT".to_string(),
            "PIXELSNAP_ON".to_string(),
        ]),
        "non-project shader must fall back to MC_DEFAULT when MC_ALT is disabled; got {pkg_selected:?}"
    );
    assert!(
        pkg_selected.contains(&vec![
            "FEAT_A".to_string(),
            "FEAT_B".to_string(),
            "MC_ALT".to_string(),
            "MC_B".to_string(),
        ]),
        "material-toggleable engine multi_compile PIXELSNAP_ON must keep variant when disabled; got {pkg_selected:?}"
    );
    assert!(
        !pkg_selected
            .iter()
            .any(|v| v.contains(&"FEAT_A".to_string()) && !v.contains(&"FEAT_B".to_string())),
        "unreferenced #pragma shader_feature subset (FEAT_A without FEAT_B) must remain stripped on non-project shader; got {pkg_selected:?}"
    );

    // Regression test: URP Terrain / 2D Light engine-managed multi_compile keywords must NOT
    // be treated as user material toggles by package-shader strip expansion.
    let urp_pkg_shader = r#"Shader "Package/UrpEngineKeywords" {
            SubShader {
                Pass {
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma multi_compile _ _TERRAIN_INSTANCED_PERPIXEL_NORMAL
                    #pragma multi_compile _ USE_SHAPE_LIGHT_TYPE_0 USE_SHAPE_LIGHT_TYPE_1
                    #pragma multi_compile _ USER_PACKAGE_TOGGLE
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 1; }
                    ENDHLSL
                }
            }
        }"#;
    let urp_pkg_sources = vec![(
        "Package/UrpEngineKeywords".to_string(),
        PathBuf::from(
            "Packages/com.unity.render-pipelines.universal/Shaders/UrpEngineKeywords.shader",
        ),
        None,
        urp_pkg_shader.to_string(),
    )];
    let mut urp_pkg_keywords = BTreeMap::new();
    urp_pkg_keywords.insert(
        "Package/UrpEngineKeywords".to_string(),
        BTreeSet::from([vec![
            "USER_PACKAGE_TOGGLE".to_string(),
            "USE_SHAPE_LIGHT_TYPE_0".to_string(),
            "_TERRAIN_INSTANCED_PERPIXEL_NORMAL".to_string(),
        ]]),
    );
    let (_e4, urp_pkg_jobs) = test_compile_jobs(
        &urp_pkg_sources,
        &urp_pkg_keywords,
        GraphicsDevice::Vulkan,
        false,
        Some(SelectionRules::Unity6000_0),
    );
    let urp_pkg_selected = resolve_job_selected_variants(&mut compiler, &urp_pkg_jobs[0], false);
    // Control: optional non-engine toggle `USER_PACKAGE_TOGGLE` IS stripped.
    assert!(
        urp_pkg_selected.contains(&vec![
            "USE_SHAPE_LIGHT_TYPE_0".to_string(),
            "_TERRAIN_INSTANCED_PERPIXEL_NORMAL".to_string(),
        ]),
        "non-engine package multi_compile USER_PACKAGE_TOGGLE must still preserve stripped variant; got {urp_pkg_selected:?}"
    );
    // Engine-managed URP Terrain & 2D shape-light keywords must NOT spawn stripped variants.
    assert!(
        !urp_pkg_selected.contains(&vec![
            "USER_PACKAGE_TOGGLE".to_string(),
            "USE_SHAPE_LIGHT_TYPE_0".to_string(),
        ]),
        "engine-managed _TERRAIN_INSTANCED_PERPIXEL_NORMAL must not spawn stripped variants; got {urp_pkg_selected:?}"
    );
    assert!(
        !urp_pkg_selected.contains(&vec![
            "USER_PACKAGE_TOGGLE".to_string(),
            "_TERRAIN_INSTANCED_PERPIXEL_NORMAL".to_string(),
        ]),
        "engine-managed USE_SHAPE_LIGHT_TYPE_0 must not spawn stripped variants; got {urp_pkg_selected:?}"
    );
}

#[test]
fn urp_forward_and_gbuffer_passes_include_lightmap_forward_plus_and_skybox_variants() {
    let normal_base = vec![vec!["_NORMALMAP".to_string()]];
    let urp_fwd = build_candidate_keyword_sets(
        "Custom/BakedLit",
        Some("UniversalForwardOnly"),
        &normal_base,
        true,
    );
    assert!(urp_fwd.contains(&vec![
        "DIRLIGHTMAP_COMBINED".to_string(),
        "FOG_LINEAR".to_string(),
        "LIGHTMAP_ON".to_string(),
        "_FORWARD_PLUS".to_string(),
        "_NORMALMAP".to_string(),
    ]));
    assert!(urp_fwd.contains(&vec![
        "DIRLIGHTMAP_COMBINED".to_string(),
        "FOG_LINEAR".to_string(),
        "LIGHTMAP_ON".to_string(),
        "_FORWARD_PLUS".to_string(),
    ]));
    assert!(urp_fwd.contains(&vec!["LIGHTMAP_ON".to_string()]));
    assert!(urp_fwd.contains(&vec![
        "DIRLIGHTMAP_COMBINED".to_string(),
        "LIGHTMAP_ON".to_string(),
        "SHADOWS_SHADOWMASK".to_string(),
    ]));

    let urp_gbuf = build_candidate_keyword_sets(
        "Universal Render Pipeline/Lit",
        Some("UniversalGBuffer"),
        &[],
        true,
    );
    assert!(urp_gbuf.contains(&vec![
        "DIRLIGHTMAP_COMBINED".to_string(),
        "LIGHTMAP_ON".to_string(),
        "_RENDER_PASS_ENABLED".to_string(),
    ]));

    // Control: non-URP projects do not receive URP UniversalForwardOnly extras.
    let non_urp =
        build_candidate_keyword_sets("Custom/BakedLit", Some("UniversalForwardOnly"), &[], false);
    assert!(!non_urp.contains(&vec![
        "DIRLIGHTMAP_COMBINED".to_string(),
        "LIGHTMAP_ON".to_string(),
        "_FORWARD_PLUS".to_string(),
    ]));

    let panoramic = build_candidate_keyword_sets("Skybox/Panoramic", None, &[], true);
    assert!(panoramic.contains(&vec!["_MAPPING_LATITUDE_LONGITUDE_LAYOUT".to_string()]));
    assert!(panoramic.contains(&vec!["_MAPPING_6_FRAMES_LAYOUT".to_string()]));

    let core_blit = build_candidate_keyword_sets("Hidden/Universal/CoreBlit", None, &[], true);
    assert!(core_blit.contains(&vec!["BLIT_DECODE_HDR".to_string()]));
    assert!(core_blit.contains(&vec![
        "BLIT_DECODE_HDR".to_string(),
        "_LINEAR_TO_SRGB_CONVERSION".to_string(),
    ]));
}

#[test]
fn android_precompile_target_resolves_mobile_and_lightmap_shader_defines() {
    let dir = std::env::temp_dir().join(format!(
        "unbound_precompile_android_defines_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ProjectSettings")).unwrap();
    fs::write(
        dir.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    fs::write(
            dir.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: Demo\n",
        )
        .unwrap();
    let settings = unbound_project::Settings::read(&dir).unwrap();

    // Both lowercase "android" and canonical "Android" must resolve Android mobile defines
    // (SHADER_API_MOBILE, UNITY_NO_DXT5nm, UNITY_LIGHTMAP_DLDR_ENCODING) rather than falling
    // back to desktop Standalone defines.
    for tag in ["android", "Android"] {
        let defines = settings.shader_defines(shader_define_group(tag), GraphicsDevice::Vulkan);
        assert!(defines.contains(&"SHADER_API_MOBILE"), "{tag}: {defines:?}");
        assert!(defines.contains(&"UNITY_NO_DXT5nm"), "{tag}: {defines:?}");
        assert!(
            defines.contains(&"UNITY_LIGHTMAP_DLDR_ENCODING"),
            "{tag}: {defines:?}"
        );
        assert!(
            !defines.contains(&"SHADER_API_DESKTOP"),
            "{tag}: {defines:?}"
        );
    }

    // Control: High lightmap encoding quality on Android selects UNITY_LIGHTMAP_FULL_HDR.
    fs::write(
            dir.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: Demo\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - serializedVersion: 2\n    m_BuildTarget: Android\n    m_EncodingQuality: 2\n",
        )
        .unwrap();
    let high_settings = unbound_project::Settings::read(&dir).unwrap();
    let high_defines =
        high_settings.shader_defines(shader_define_group("android"), GraphicsDevice::Vulkan);
    assert!(high_defines.contains(&"UNITY_LIGHTMAP_FULL_HDR"));
    assert!(!high_defines.contains(&"UNITY_LIGHTMAP_DLDR_ENCODING"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ios_shader_define_group_matches_lightmap_encoding_quality() {
    let dir = std::env::temp_dir().join(format!(
        "unbound_ios_shader_define_group_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ProjectSettings")).unwrap();
    fs::write(
        dir.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    fs::write(
            dir.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: Demo\n",
        )
        .unwrap();
    let settings = unbound_project::Settings::read(&dir).unwrap();

    // Default iOS (Low) lightmap encoding on 6000.0 must select DoubleLDR to match
    // `build_ios_assets.rs` `encode_lighting` output, and must not inherit macOS Standalone's
    // `UNITY_NEEDS_RENDERPASS_FBFETCH_FALLBACK`.
    for tag in ["ios", "iOS", "iPhone"] {
        let defines = settings.shader_defines(shader_define_group(tag), GraphicsDevice::Metal);
        assert!(
            defines.contains(&"UNITY_LIGHTMAP_DLDR_ENCODING"),
            "{tag}: {defines:?}"
        );
        assert!(
            !defines.contains(&"UNITY_LIGHTMAP_FULL_HDR"),
            "{tag}: {defines:?}"
        );
        assert!(
            defines.contains(&"UNITY_FRAMEBUFFER_FETCH_AVAILABLE"),
            "{tag}: {defines:?}"
        );
        assert!(
            !defines.contains(&"UNITY_NEEDS_RENDERPASS_FBFETCH_FALLBACK"),
            "{tag}: {defines:?}"
        );
    }

    // Normal quality (1) on iOS selects RGBM.
    fs::write(
            dir.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: Demo\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - serializedVersion: 2\n    m_BuildTarget: iPhone\n    m_EncodingQuality: 1\n",
        )
        .unwrap();
    let normal_settings = unbound_project::Settings::read(&dir).unwrap();
    let normal_defines =
        normal_settings.shader_defines(shader_define_group("ios"), GraphicsDevice::Metal);
    assert!(
        normal_defines.contains(&"UNITY_LIGHTMAP_RGBM_ENCODING"),
        "{normal_defines:?}"
    );
    assert!(!normal_defines.contains(&"UNITY_LIGHTMAP_DLDR_ENCODING"));
    assert!(!normal_defines.contains(&"UNITY_LIGHTMAP_FULL_HDR"));

    // Control: High quality (2) on iOS selects UNITY_LIGHTMAP_FULL_HDR.
    fs::write(
            dir.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: Demo\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - serializedVersion: 2\n    m_BuildTarget: iPhone\n    m_EncodingQuality: 2\n",
        )
        .unwrap();
    let high_settings = unbound_project::Settings::read(&dir).unwrap();
    let high_defines =
        high_settings.shader_defines(shader_define_group("ios"), GraphicsDevice::Metal);
    assert!(
        high_defines.contains(&"UNITY_LIGHTMAP_FULL_HDR"),
        "{high_defines:?}"
    );
    assert!(!high_defines.contains(&"UNITY_LIGHTMAP_DLDR_ENCODING"));
    assert!(!high_defines.contains(&"UNITY_LIGHTMAP_RGBM_ENCODING"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn urp_precompile_profile_adds_grd_forward_plus_apv_and_instancing_variants() {
    let mut profile = UrpPrecompileProfile::default();
    profile.scan_yaml_text(
            "  m_GPUResidentDrawerMode: 1\n  m_RenderingMode: 2\n  m_LightProbeSystem: 1\n  m_ProbeVolumeSHBands: 1\n  m_ReflectionProbeBlending: 1\n  m_SoftShadowsSupported: 1\n  m_SoftShadowQuality: 3\n  m_Name: ScreenSpaceAmbientOcclusion\n",
        );
    assert!(profile.gpu_resident_drawer);
    assert!(profile.forward_plus);
    assert!(profile.probe_volumes_l1);
    assert!(!profile.probe_volumes_l2);
    assert!(profile.reflection_probe_blending);
    assert!(profile.soft_shadows_high);
    assert!(profile.ssao);

    let lit_fwd = build_candidate_keyword_sets_with_profile(
        "Universal Render Pipeline/Lit",
        Some("UniversalForward"),
        &[vec!["_NORMALMAP".to_string()]],
        true,
        profile,
        true,
    );
    // Active Desktop URP Forward+ + APV + SSAO + SoftHigh + GRD + LegacyLightmaps combo.
    assert!(lit_fwd.contains(&vec![
        "DOTS_INSTANCING_ON".to_string(),
        "PROBE_VOLUMES_L1".to_string(),
        "USE_LEGACY_LIGHTMAPS".to_string(),
        "_FORWARD_PLUS".to_string(),
        "_MAIN_LIGHT_SHADOWS_CASCADE".to_string(),
        "_NORMALMAP".to_string(),
        "_REFLECTION_PROBE_BLENDING".to_string(),
        "_SCREEN_SPACE_OCCLUSION".to_string(),
        "_SHADOWS_SOFT_HIGH".to_string(),
    ]));
    // ShadowCaster gets DOTS_INSTANCING_ON without USE_LEGACY_LIGHTMAPS.
    let lit_shadow = build_candidate_keyword_sets_with_profile(
        "Universal Render Pipeline/Lit",
        Some("ShadowCaster"),
        &[],
        true,
        profile,
        false,
    );
    assert!(lit_shadow.contains(&vec!["DOTS_INSTANCING_ON".to_string()]));
    assert!(
        !lit_shadow
            .iter()
            .any(|set| set.iter().any(|k| k == "USE_LEGACY_LIGHTMAPS"))
    );
    // Material with m_EnableInstancingVariants: 1 gets hardware GPU instancing batch keywords.
    assert!(lit_fwd.contains(&vec![
        "INSTANCING_ON".to_string(),
        unbound_shaders::GPU_INSTANCING_BATCH.to_string(),
        "_NORMALMAP".to_string(),
    ]));

    // Deferred UniversalGBuffer with reflection probe blending includes `_RENDER_PASS_ENABLED`
    // and baked directional lightmap keywords so GBuffer stays in sync with `StencilDeferred`.
    let mut deferred_profile = UrpPrecompileProfile::default();
    deferred_profile.reflection_probe_blending = true;
    let lit_gbuf = build_candidate_keyword_sets_with_profile(
        "Universal Render Pipeline/Lit",
        Some("UniversalGBuffer"),
        &[vec!["_NORMALMAP".to_string()]],
        true,
        deferred_profile,
        false,
    );
    assert!(lit_gbuf.contains(&vec![
        "DIRLIGHTMAP_COMBINED".to_string(),
        "LIGHTMAP_ON".to_string(),
        "_MAIN_LIGHT_SHADOWS".to_string(),
        "_NORMALMAP".to_string(),
        "_REFLECTION_PROBE_BLENDING".to_string(),
        "_RENDER_PASS_ENABLED".to_string(),
        "_SHADOWS_SOFT".to_string(),
    ]));

    // URP 2D Universal2D includes all 4 Light2D blend-style channel combinations, and
    // Hidden/Light2D includes non-normal-map additive/shadow combinations.
    let sprite_2d = build_candidate_keyword_sets_with_profile(
        "Universal Render Pipeline/2D/Sprite-Lit-Default",
        Some("Universal2D"),
        &[vec![]],
        true,
        UrpPrecompileProfile::default(),
        false,
    );
    assert!(sprite_2d.contains(&vec![
        "USE_SHAPE_LIGHT_TYPE_0".to_string(),
        "USE_SHAPE_LIGHT_TYPE_2".to_string(),
        "USE_SHAPE_LIGHT_TYPE_3".to_string(),
    ]));
    let light_2d = build_candidate_keyword_sets_with_profile(
        "Hidden/Light2D",
        None,
        &[vec![]],
        true,
        UrpPrecompileProfile::default(),
        false,
    );
    assert!(light_2d.contains(&vec![
        "USE_ADDITIVE_BLENDING".to_string(),
        "USE_SHAPE_LIGHT_TYPE_2".to_string(),
    ]));

    // Control: default profile without GRD/APV/instancing does not emit DOTS or APV variants.
    let plain_fwd = build_candidate_keyword_sets_with_profile(
        "Universal Render Pipeline/Lit",
        Some("UniversalForward"),
        &[vec!["_NORMALMAP".to_string()]],
        true,
        UrpPrecompileProfile::default(),
        false,
    );
    assert!(
        !plain_fwd.iter().any(|set| set
            .iter()
            .any(|k| k == "DOTS_INSTANCING_ON" || k == "PROBE_VOLUMES_L1" || k == "INSTANCING_ON"))
    );
}

#[test]
fn active_urp_pipeline_guid_and_profile_scope_to_active_quality_tier() {
    let dir = std::env::temp_dir().join(format!(
        "unbound_precompile_urp_quality_tier_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ProjectSettings")).unwrap();
    fs::create_dir_all(dir.join("Assets/Settings")).unwrap();
    fs::create_dir_all(dir.join("Packages")).unwrap();
    fs::write(
        dir.join("Packages/manifest.json"),
        "{\"dependencies\":{}}\n",
    )
    .unwrap();
    fs::write(
        dir.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    fs::write(
            dir.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: TierTest\n",
        )
        .unwrap();

    let pipe_mobile_guid = "11111111111111111111111111111111";
    let pipe_desktop_guid = "22222222222222222222222222222222";
    let pipe_fallback_guid = "33333333333333333333333333333333";
    let renderer_desktop_guid = "44444444444444444444444444444444";
    let renderer_mobile_guid = "55555555555555555555555555555555";

    // Tier 0 (Android default): GRD + APV L2 + soft shadows low, Forward renderer.
    fs::write(
            dir.join("Assets/Settings/URP_Mobile.asset"),
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_GPUResidentDrawerMode: 1\n  m_LightProbeSystem: 1\n  m_ProbeVolumeSHBands: 2\n  m_SoftShadowsSupported: 1\n  m_SoftShadowQuality: 1\n  m_RendererDataList:\n  - {{fileID: 11400000, guid: {renderer_mobile_guid}, type: 2}}\n"
            ),
        )
        .unwrap();
    fs::write(
        dir.join("Assets/Settings/URP_Mobile.asset.meta"),
        format!("fileFormatVersion: 2\nguid: {pipe_mobile_guid}\n"),
    )
    .unwrap();
    fs::write(
            dir.join("Assets/Settings/Renderer_Mobile.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_RenderingMode: 0\n",
        )
        .unwrap();
    fs::write(
        dir.join("Assets/Settings/Renderer_Mobile.asset.meta"),
        format!("fileFormatVersion: 2\nguid: {renderer_mobile_guid}\n"),
    )
    .unwrap();

    // Tier 1 (Standalone default): NO GRD, NO APV, Forward+ + SSAO renderer.
    fs::write(
            dir.join("Assets/Settings/URP_Desktop.asset"),
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_GPUResidentDrawerMode: 0\n  m_ReflectionProbeBlending: 1\n  m_SoftShadowsSupported: 1\n  m_SoftShadowQuality: 3\n  m_RendererDataList:\n  - {{fileID: 11400000, guid: {renderer_desktop_guid}, type: 2}}\n"
            ),
        )
        .unwrap();
    fs::write(
        dir.join("Assets/Settings/URP_Desktop.asset.meta"),
        format!("fileFormatVersion: 2\nguid: {pipe_desktop_guid}\n"),
    )
    .unwrap();
    fs::write(
            dir.join("Assets/Settings/Renderer_Desktop.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_RenderingMode: 2\n--- !u!114 &2\nMonoBehaviour:\n  m_Name: ScreenSpaceAmbientOcclusion\n",
        )
        .unwrap();
    fs::write(
        dir.join("Assets/Settings/Renderer_Desktop.asset.meta"),
        format!("fileFormatVersion: 2\nguid: {renderer_desktop_guid}\n"),
    )
    .unwrap();

    // Fallback pipeline referenced only by GraphicsSettings.asset.
    fs::write(
            dir.join("Assets/Settings/URP_Fallback.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_ReflectionProbeBoxProjection: 1\n",
        )
        .unwrap();
    fs::write(
        dir.join("Assets/Settings/URP_Fallback.asset.meta"),
        format!("fileFormatVersion: 2\nguid: {pipe_fallback_guid}\n"),
    )
    .unwrap();

    fs::write(
            dir.join("ProjectSettings/GraphicsSettings.asset"),
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!30 &1\nGraphicsSettings:\n  m_CustomRenderPipeline: {{fileID: 11400000, guid: {pipe_fallback_guid}, type: 2}}\n"
            ),
        )
        .unwrap();
    fs::write(
            dir.join("ProjectSettings/QualitySettings.asset"),
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!47 &1\nQualitySettings:\n  m_CurrentQuality: 1\n  m_QualitySettings:\n  - serializedVersion: 4\n    name: Mobile\n    customRenderPipeline: {{fileID: 11400000, guid: {pipe_mobile_guid}, type: 2}}\n  - serializedVersion: 4\n    name: Desktop\n    customRenderPipeline: {{fileID: 11400000, guid: {pipe_desktop_guid}, type: 2}}\n  - serializedVersion: 4\n    name: FallbackTier\n    customRenderPipeline: {{fileID: 0}}\n  m_PerPlatformDefaultQuality:\n    Android: 0\n    Standalone: 1\n    WebGL: 2\n"
            ),
        )
        .unwrap();

    let project = Project::open(&dir).expect("open temp project");
    let scan = ProjectShaderScan::scan(&project, &[], &[], None, &[], true);

    // Active Standalone tier picks Desktop pipeline + renderer and excludes inactive Mobile GRD/APV.
    assert_eq!(
        active_urp_pipeline_guid(&dir, "desktop").as_deref(),
        Some(pipe_desktop_guid)
    );
    let desktop_profile = detect_urp_precompile_profile_from_assets(
        &project,
        "desktop",
        true,
        &scan.urp_asset_guids,
        &scan.urp_fallback_assets,
    );
    assert!(desktop_profile.forward_plus);
    assert!(desktop_profile.ssao);
    assert!(desktop_profile.reflection_probe_blending);
    assert!(desktop_profile.soft_shadows_high);
    assert!(
        !desktop_profile.gpu_resident_drawer,
        "inactive quality tier GRD must not leak into active Standalone profile"
    );
    assert!(
        !desktop_profile.probe_volumes_l2,
        "inactive quality tier APV L2 must not leak into active Standalone profile"
    );
    assert!(!desktop_profile.reflection_probe_box_projection);

    // Control 1: Android target selects tier 0 (GRD + APV L2 + low soft shadows, no Forward+/SSAO).
    assert_eq!(
        active_urp_pipeline_guid(&dir, "android").as_deref(),
        Some(pipe_mobile_guid)
    );
    let android_profile = detect_urp_precompile_profile_from_assets(
        &project,
        "android",
        true,
        &scan.urp_asset_guids,
        &scan.urp_fallback_assets,
    );
    assert!(android_profile.gpu_resident_drawer);
    assert!(android_profile.probe_volumes_l2);
    assert!(android_profile.soft_shadows_low);
    assert!(!android_profile.forward_plus);
    assert!(!android_profile.ssao);

    // Control 2: Tier with `{fileID: 0}` falls back to GraphicsSettings `m_CustomRenderPipeline`.
    assert_eq!(
        active_urp_pipeline_guid(&dir, "webgl").as_deref(),
        Some(pipe_fallback_guid)
    );
    let webgl_profile = detect_urp_precompile_profile_from_assets(
        &project,
        "webgl",
        true,
        &scan.urp_asset_guids,
        &scan.urp_fallback_assets,
    );
    assert!(webgl_profile.reflection_probe_box_projection);
    assert!(!webgl_profile.gpu_resident_drawer);
    assert!(!webgl_profile.forward_plus);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn urp_2d_light2d_and_universal2d_precompile_variants() {
    let sprite_2d = build_candidate_keyword_sets(
        "Universal Render Pipeline/2D/Sprite-Lit-Default",
        Some("Universal2D"),
        &[vec![]],
        true,
    );
    assert!(sprite_2d.contains(&vec![
        "USE_SHAPE_LIGHT_TYPE_1".to_string(),
        "USE_SHAPE_LIGHT_TYPE_2".to_string(),
        "USE_SHAPE_LIGHT_TYPE_3".to_string(),
    ]));
    assert!(sprite_2d.contains(&vec![
        "USE_SHAPE_LIGHT_TYPE_0".to_string(),
        "USE_SHAPE_LIGHT_TYPE_1".to_string(),
        "USE_SHAPE_LIGHT_TYPE_2".to_string(),
        "USE_SHAPE_LIGHT_TYPE_3".to_string(),
    ]));

    let light_2d = build_candidate_keyword_sets("Hidden/Light2D", None, &[vec![]], true);
    assert!(light_2d.contains(&vec![
        "USE_ADDITIVE_BLENDING".to_string(),
        "USE_SHAPE_LIGHT_TYPE_1".to_string(),
    ]));
    assert!(light_2d.contains(&vec![
        "USE_ADDITIVE_BLENDING".to_string(),
        "USE_SHADOW_MAP".to_string(),
        "USE_SHAPE_LIGHT_TYPE_2".to_string(),
    ]));
    assert!(light_2d.contains(&vec!["USE_VOLUMETRIC".to_string()]));
    assert!(light_2d.contains(&vec![
        "USE_SHADOW_MAP".to_string(),
        "USE_VOLUMETRIC".to_string(),
    ]));
    assert!(light_2d.contains(&vec![
        "USE_NORMAL_MAP".to_string(),
        "USE_SHADOW_MAP".to_string(),
        "USE_VOLUMETRIC".to_string(),
    ]));

    // Control: 3D UniversalForward pass does not receive Universal2D shape-light variants.
    let lit_3d = build_candidate_keyword_sets(
        "Universal Render Pipeline/Lit",
        Some("UniversalForward"),
        &[vec![]],
        true,
    );
    assert!(!lit_3d.contains(&vec!["USE_SHAPE_LIGHT_TYPE_0".to_string()]));
}

#[test]
fn collect_compute_shader_files_includes_generated_shaders_compute() {
    let dir = std::env::temp_dir().join(format!(
        "unbound_precompile_gen_compute_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let assets = dir.join("Assets");
    let gen_dir = dir.join("Library/Unbound/GeneratedShaders");
    fs::create_dir_all(&assets).unwrap();
    fs::create_dir_all(&gen_dir).unwrap();
    fs::create_dir_all(dir.join("Packages")).unwrap();
    fs::write(dir.join("Packages/manifest.json"), "{}\n").unwrap();
    fs::write(
        dir.join("ProjectSettings/ProjectVersion.txt")
            .parent()
            .map(|p| {
                fs::create_dir_all(p).unwrap();
                dir.join("ProjectSettings/ProjectVersion.txt")
            })
            .unwrap(),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();

    let comp_path = gen_dir.join("vfx_sim_01.compute");
    let shader_path = gen_dir.join("vfx_out_01.shader");
    fs::write(
        &comp_path,
        "#pragma kernel CSMain\n[numthreads(64,1,1)] void CSMain() {}\n",
    )
    .unwrap();
    fs::write(&shader_path, "Shader \"Hidden/VFX/Test\" {}\n").unwrap();

    let project = Project::open(&dir).expect("open temp project");

    let scan = ProjectShaderScan::scan(&project, &[gen_dir], &[], None, &[], false);
    assert_eq!(scan.compute_files.len(), 1);
    assert_eq!(
        scan.compute_files[0].rel_key,
        "GeneratedShaders/vfx_sim_01.compute"
    );
    assert_eq!(scan.compute_files[0].path, comp_path);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn terrain_shaders_precompile_instanced_variants_and_follow_dependencies() {
    let terrain_fwd = build_candidate_keyword_sets(
        "Universal Render Pipeline/Terrain/Lit",
        Some("UniversalForward"),
        &[],
        true,
    );
    assert!(terrain_fwd.contains(&vec![
        "INSTANCING_ON".to_string(),
        unbound_shaders::GPU_INSTANCING_BATCH.to_string(),
        "_FORWARD_PLUS".to_string(),
        "_MAIN_LIGHT_SHADOWS".to_string(),
        "_MASKMAP".to_string(),
        "_NORMALMAP".to_string(),
        "_REFLECTION_PROBE_BLENDING".to_string(),
        "_SHADOWS_SOFT".to_string(),
        "_TERRAIN_INSTANCED_PERPIXEL_NORMAL".to_string(),
    ]));
    assert!(terrain_fwd.contains(&vec![
        "INSTANCING_ON".to_string(),
        unbound_shaders::MESH_INSTANCE_REPLAY.to_string(),
        "_NORMALMAP".to_string(),
        "_TERRAIN_INSTANCED_PERPIXEL_NORMAL".to_string(),
    ]));
    assert!(terrain_fwd.contains(&vec![
        "INSTANCING_ON".to_string(),
        unbound_shaders::GPU_INSTANCING_BATCH.to_string(),
        "_ALPHATEST_ON".to_string(),
    ]));
    assert!(terrain_fwd.contains(&vec![
        "INSTANCING_ON".to_string(),
        unbound_shaders::GPU_INSTANCING_BATCH.to_string(),
        "_ALPHATEST_ON".to_string(),
        "_TERRAIN_INSTANCED_PERPIXEL_NORMAL".to_string(),
    ]));
    let terrain_shadow = build_candidate_keyword_sets(
        "Universal Render Pipeline/Terrain/Lit",
        Some("ShadowCaster"),
        &[],
        true,
    );
    assert!(terrain_shadow.contains(&vec![
        "INSTANCING_ON".to_string(),
        unbound_shaders::GPU_INSTANCING_BATCH.to_string(),
    ]));
    assert!(terrain_shadow.contains(&vec![
        "INSTANCING_ON".to_string(),
        unbound_shaders::MESH_INSTANCE_REPLAY.to_string(),
    ]));

    // Negative control: non-terrain shaders do not receive terrain feature bases or instanced
    // terrain keyword cross-products.
    let unlit = build_candidate_keyword_sets(
        "Universal Render Pipeline/Unlit",
        Some("UniversalForward"),
        &[],
        true,
    );
    assert!(!unlit.iter().any(|s| {
        s.iter()
            .any(|k| k == "_TERRAIN_INSTANCED_PERPIXEL_NORMAL" || k == "INSTANCING_ON")
    }));

    // Dependency closure follows AddPassShader / BaseMapShader / BaseMapGenShader.
    let dir = std::env::temp_dir().join(format!(
        "unbound_terrain_dep_closure_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("Main.shader"),
        r#"Shader "Test/TerrainMain" {
                SubShader { Pass { } }
                Dependency "AddPassShader" = "Hidden/Test/TerrainAdd"
                Dependency "BaseMapShader" = "Hidden/Test/TerrainBase"
            }"#,
    )
    .unwrap();
    fs::write(
        dir.join("Add.shader"),
        r#"Shader "Hidden/Test/TerrainAdd" { SubShader { Pass { } } }"#,
    )
    .unwrap();
    fs::write(
        dir.join("Base.shader"),
        r#"Shader "Hidden/Test/TerrainBase" { SubShader { Pass { } } }"#,
    )
    .unwrap();

    let mut index = ShaderIndex::scan_for(&[dir.clone()], Some(SelectionRules::Unity6000_0));
    let seed: BTreeSet<String> = ["Test/TerrainMain".to_string()].into_iter().collect();
    let closed = expand_shader_closure(
        &mut index,
        &seed,
        "",
        GraphicsDevice::Vulkan,
        Some(SelectionRules::Unity6000_0),
    );
    assert!(closed.contains("Test/TerrainMain"));
    assert!(closed.contains("Hidden/Test/TerrainAdd"));
    assert!(closed.contains("Hidden/Test/TerrainBase"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn urp_forward_transparent_precompiles_additional_lights_lightmaps_and_renamed_ssao() {
    // Detect per-pixel additional lights, additional light shadows, and renamed SSAO features
    // (both by feature name substring and by URP's SSAO script GUID / AOMethod settings).
    let mut profile = UrpPrecompileProfile::default();
    profile.scan_yaml_text(
        "m_AdditionalLightsRenderingMode: 1\n\
             m_AdditionalLightShadowsSupported: 1\n\
             m_ReflectionProbeBlending: 1\n\
             m_SoftShadowsSupported: 1\n\
             m_SoftShadowQuality: 3\n\
             m_RenderingMode: 1\n\
             m_Name: NewScreenSpaceAmbientOcclusion\n",
    );
    assert!(profile.additional_lights);
    assert!(profile.additional_light_shadows);
    assert!(profile.deferred);
    assert!(profile.reflection_probe_blending);
    assert!(profile.soft_shadows_high);
    assert!(profile.ssao);
    assert!(!profile.forward_plus);

    // Control: renamed feature without "ScreenSpaceAmbientOcclusion" in m_Name is still
    // detected via Unity or Unbound URP's ScreenSpaceAmbientOcclusion script GUID.
    for guid in [UNITY_URP_SSAO_SCRIPT_GUID, UNBOUND_URP_SSAO_SCRIPT_GUID] {
        let mut guid_profile = UrpPrecompileProfile::default();
        guid_profile.scan_yaml_text(&format!(
            "m_Script: {{fileID: 11500000, guid: {guid}, type: 3}}\n\
                 m_Name: CustomAmbientOcclusion\n"
        ));
        assert!(guid_profile.ssao, "expected SSAO detection for guid {guid}");
    }

    // Negative control: disabled additional lights & unrelated renderer feature stay false.
    let mut disabled_profile = UrpPrecompileProfile::default();
    disabled_profile.scan_yaml_text(
        "m_AdditionalLightsRenderingMode: 0\n\
             m_AdditionalLightShadowsSupported: 0\n\
             m_Name: RenderObjectsFeature\n",
    );
    assert!(!disabled_profile.additional_lights);
    assert!(!disabled_profile.additional_light_shadows);
    assert!(!disabled_profile.ssao);

    // Transparent URP/Lit rendered in UniversalForward on a Deferred + SSAO + ReflectionProbe
    // pipeline must precompile the exact combination including LIGHTMAP_ON,
    // DIRLIGHTMAP_COMBINED, _ADDITIONAL_LIGHTS, _ADDITIONAL_LIGHT_SHADOWS, and
    // _SCREEN_SPACE_OCCLUSION so punctual lights & emissive/lit transparent halos are never
    // dropped by variant fallback.
    let transparent_glass = vec![
        "_ALPHAPREMULTIPLY_ON".to_string(),
        "_METALLICSPECGLOSSMAP".to_string(),
        "_NORMALMAP".to_string(),
        "_OCCLUSIONMAP".to_string(),
        "_SURFACE_TYPE_TRANSPARENT".to_string(),
    ];
    let candidates = build_candidate_keyword_sets_with_profile(
        "Universal Render Pipeline/Lit",
        Some("UniversalForward"),
        std::slice::from_ref(&transparent_glass),
        true,
        profile,
        false,
    );
    let mut expected = vec![
        "DIRLIGHTMAP_COMBINED".to_string(),
        "LIGHTMAP_ON".to_string(),
        "_ADDITIONAL_LIGHTS".to_string(),
        "_ADDITIONAL_LIGHT_SHADOWS".to_string(),
        "_ALPHAPREMULTIPLY_ON".to_string(),
        "_MAIN_LIGHT_SHADOWS".to_string(),
        "_METALLICSPECGLOSSMAP".to_string(),
        "_NORMALMAP".to_string(),
        "_OCCLUSIONMAP".to_string(),
        "_REFLECTION_PROBE_BLENDING".to_string(),
        "_SCREEN_SPACE_OCCLUSION".to_string(),
        "_SHADOWS_SOFT".to_string(),
        "_SURFACE_TYPE_TRANSPARENT".to_string(),
    ];
    expected.sort();
    assert!(
        candidates.contains(&expected),
        "expected exact UniversalForward transparent additional-light + lightmap + SSAO variant"
    );

    // SSAO-off control: when SSAO is present in the asset but inactive at runtime,
    // transparent UniversalForward must still match additional lights + lightmaps without
    // `_SCREEN_SPACE_OCCLUSION`.
    let mut expected_no_ssao: Vec<String> = expected
        .iter()
        .filter(|k| k.as_str() != "_SCREEN_SPACE_OCCLUSION")
        .cloned()
        .collect();
    expected_no_ssao.sort();
    assert!(
        candidates.contains(&expected_no_ssao),
        "expected SSAO-off UniversalForward transparent additional-light + lightmap variant"
    );

    // GBuffer SSAO control: UniversalGBuffer retains `_SCREEN_SPACE_OCCLUSION` candidates for
    // shaders whose GBuffer pass samples SSAO directly.
    let opaque_lit = vec!["_NORMALMAP".to_string()];
    let gbuffer_candidates = build_candidate_keyword_sets_with_profile(
        "Universal Render Pipeline/Lit",
        Some("UniversalGBuffer"),
        std::slice::from_ref(&opaque_lit),
        true,
        profile,
        false,
    );
    assert!(
        gbuffer_candidates
            .iter()
            .any(|set| set.iter().any(|k| k == "_SCREEN_SPACE_OCCLUSION")),
        "UniversalGBuffer must retain _SCREEN_SPACE_OCCLUSION candidates when profile.ssao is true"
    );

    // Control: Opaque URP/Lit in a deferred-only profile renders via UniversalGBuffer rather
    // than UniversalForward, so opaque UniversalForward does not get the profile-driven
    // directional-lightmap + SSAO + additional-light-shadow cross-product.
    let opaque_candidates = build_candidate_keyword_sets_with_profile(
        "Universal Render Pipeline/Lit",
        Some("UniversalForward"),
        std::slice::from_ref(&opaque_lit),
        true,
        profile,
        false,
    );
    assert!(
        !opaque_candidates.iter().any(|set| {
            set.iter().any(|k| k == "DIRLIGHTMAP_COMBINED")
                && set.iter().any(|k| k == "_ADDITIONAL_LIGHT_SHADOWS")
                && set.iter().any(|k| k == "_SCREEN_SPACE_OCCLUSION")
        }),
        "Deferred-only opaque UniversalForward must not emit DIRLIGHTMAP_COMBINED + SSAO + _ADDITIONAL_LIGHT_SHADOWS bloat"
    );

    // Mixed renderer control: a pipeline with both Deferred and Forward renderers must retain
    // opaque UniversalForward SSAO + additional-light + lightmap variants.
    let mut mixed_profile = profile;
    mixed_profile.scan_yaml_text("m_RenderingMode: 0\n");
    assert!(mixed_profile.forward && mixed_profile.deferred);
    let mixed_opaque = build_candidate_keyword_sets_with_profile(
        "Universal Render Pipeline/Lit",
        Some("UniversalForward"),
        std::slice::from_ref(&opaque_lit),
        true,
        mixed_profile,
        false,
    );
    assert!(
        mixed_opaque.iter().any(|set| {
            set.iter().any(|k| k == "DIRLIGHTMAP_COMBINED")
                && set.iter().any(|k| k == "_ADDITIONAL_LIGHT_SHADOWS")
                && set.iter().any(|k| k == "_SCREEN_SPACE_OCCLUSION")
        }),
        "Mixed Deferred+Forward profile must retain opaque UniversalForward SSAO + additional-light + lightmap variants"
    );

    // Control: Forward+ pipelines evaluate punctual lights via `_FORWARD_PLUS` rather than
    // `_ADDITIONAL_LIGHTS`, so active_profile_extras must not emit `_FORWARD_PLUS` +
    // `_ADDITIONAL_LIGHT_SHADOWS` bloat.
    let mut fplus_profile = profile;
    fplus_profile.deferred = false;
    fplus_profile.forward_plus = true;
    let fplus_candidates = build_candidate_keyword_sets_with_profile(
        "Universal Render Pipeline/Lit",
        Some("UniversalForward"),
        std::slice::from_ref(&transparent_glass),
        true,
        fplus_profile,
        false,
    );
    assert!(
        !fplus_candidates.iter().any(|set| {
            set.iter().any(|k| k == "_FORWARD_PLUS")
                && set.iter().any(|k| k == "_ADDITIONAL_LIGHT_SHADOWS")
        }),
        "Forward+ profile must not cross-product _FORWARD_PLUS with _ADDITIONAL_LIGHT_SHADOWS"
    );
}

#[test]
fn player_release_profile_optimizes_runtime_shader_translation_crates() {
    // Standalone `unbound-player` translates precompiled WGSL and VFX compute kernels to
    // native GPU shaders at runtime via wgpu + naga. Leaving those crates on global
    // `opt-level = "z"` causes 15x-50x shader creation stalls across consecutive frames,
    // stalling time-bounded startup fades and transitions.
    let manifest_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .join("Cargo.toml");
    let text = fs::read_to_string(&manifest_path).expect("read workspace Cargo.toml");

    let mut sections: HashMap<String, String> = HashMap::new();
    let mut current: Option<String> = None;
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            current = Some(line[1..line.len() - 1].trim().to_string());
        } else if let Some(sec) = &current
            && let Some((k, v)) = line.split_once('=')
            && k.trim() == "opt-level"
        {
            let value = v.split('#').next().unwrap_or(v).trim().trim_matches('"');
            sections.insert(sec.clone(), value.to_string());
        }
    }

    for pkg in [
        "naga",
        "naga-types",
        "wgpu",
        "wgpu-core",
        "wgpu-hal",
        "wgpu-naga-bridge",
        "unbound-shaders",
    ] {
        let section = format!("profile.player-release.package.{pkg}");
        let opt = sections.get(&section).map(String::as_str);
        assert!(
            matches!(opt, Some("2" | "3")),
            "[{section}] must set opt-level = 2 or 3 (got {opt:?}) so standalone runtime shader/compute compilation does not stall frame loops"
        );
    }
}

/// Global fallback subscriber for unit tests that capture thread-local tracing events:
/// returning `Interest::sometimes()` prevents parallel test threads running without a
/// subscriber from caching `Interest::never()` on newly registered callsites.
struct AlwaysSometimesNoop;

impl tracing::Subscriber for AlwaysSometimesNoop {
    fn register_callsite(
        &self,
        _metadata: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        tracing::subscriber::Interest::sometimes()
    }

    fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
        false
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, _event: &tracing::Event<'_>) {}

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

#[derive(Clone, Default)]
struct CapturedTracingEvents(std::sync::Arc<std::sync::Mutex<Vec<(tracing::Level, String)>>>);

impl CapturedTracingEvents {
    fn capture<R>(f: impl FnOnce() -> R) -> (Self, R) {
        static INIT_GLOBAL: std::sync::Once = std::sync::Once::new();
        INIT_GLOBAL.call_once(|| {
            let _ = tracing::subscriber::set_global_default(AlwaysSometimesNoop);
        });
        let events = Self::default();
        let result = tracing::subscriber::with_default(events.clone(), || {
            tracing::callsite::rebuild_interest_cache();
            f()
        });
        (events, result)
    }

    fn at_level(&self, level: tracing::Level) -> Vec<String> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|(lvl, _)| *lvl == level)
            .map(|(_, msg)| msg.clone())
            .collect()
    }
}

struct TracingMessageVisitor(String);

impl tracing::field::Visit for TracingMessageVisitor {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.0 = value.to_string();
        }
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

impl tracing::Subscriber for CapturedTracingEvents {
    fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let mut visitor = TracingMessageVisitor(String::new());
        event.record(&mut visitor);
        self.0
            .lock()
            .unwrap()
            .push((*event.metadata().level(), visitor.0));
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

#[test]
fn is_project_or_generated_shader_matches_assets_and_generated_shaders_only() {
    let tmp = std::env::temp_dir().join(format!(
        "unbound_precompile_classify_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    let project_root = tmp.join("Project");
    let assets_root = project_root.join("Assets");
    let default_unbound_dir = unbound_project::unbound_dir_at(&project_root, None);
    let default_generated_root =
        unbound_shaders::shaderlab::generated_shaders_in(&default_unbound_dir);

    assert!(is_project_or_generated_shader(
        &assets_root.join("Shaders/Custom.shader"),
        &assets_root,
        &default_generated_root,
    ));
    assert!(is_project_or_generated_shader(
        &default_generated_root.join("Graph_01.shader"),
        &assets_root,
        &default_generated_root,
    ));
    assert!(is_project_or_generated_shader(
        &default_generated_root.join("Sub/Graph_02.shader"),
        &assets_root,
        &default_generated_root,
    ));
    assert!(!is_project_or_generated_shader(
        &project_root.join("Packages/com.unity.render-pipelines.universal/Shaders/Lit.shader"),
        &assets_root,
        &default_generated_root,
    ));
    assert!(!is_project_or_generated_shader(
        &project_root.join("Packages/com.unbound.render-pipelines.universal/Shaders/Lit.shader"),
        &assets_root,
        &default_generated_root,
    ));
    assert!(!is_project_or_generated_shader(
        &default_unbound_dir.join("Imports/Other.shader"),
        &assets_root,
        &default_generated_root,
    ));
    assert!(!is_project_or_generated_shader(
        &project_root.join("AssetsExtra/Custom.shader"),
        &assets_root,
        &default_generated_root,
    ));
    assert!(!is_project_or_generated_shader(
        &default_unbound_dir.join("GeneratedShadersExtra/Graph.shader"),
        &assets_root,
        &default_generated_root,
    ));
    assert!(!is_project_or_generated_shader(
        &assets_root.join("Shaders/Custom.shader"),
        Path::new(""),
        Path::new(""),
    ));

    // Custom relative `--project-data` path.
    let rel_unbound_dir =
        unbound_project::unbound_dir_at(&project_root, Some(Path::new("CustomProjectData")));
    let rel_generated_root = unbound_shaders::shaderlab::generated_shaders_in(&rel_unbound_dir);
    assert!(is_project_or_generated_shader(
        &rel_generated_root.join("CustomGraph.shader"),
        &assets_root,
        &rel_generated_root,
    ));
    assert!(!is_project_or_generated_shader(
        &default_generated_root.join("CustomGraph.shader"),
        &assets_root,
        &rel_generated_root,
    ));
    assert!(!is_project_or_generated_shader(
        &project_root.join("Packages/com.unity.test/Pkg.shader"),
        &assets_root,
        &rel_generated_root,
    ));

    // Custom absolute `--project-data` path.
    let abs_data = tmp.join("ExternalProjectData");
    let abs_unbound_dir = unbound_project::unbound_dir_at(&project_root, Some(abs_data.as_path()));
    let abs_generated_root = unbound_shaders::shaderlab::generated_shaders_in(&abs_unbound_dir);
    assert!(is_project_or_generated_shader(
        &abs_generated_root.join("ExternalGraph.shader"),
        &assets_root,
        &abs_generated_root,
    ));
    assert!(!is_project_or_generated_shader(
        &default_generated_root.join("ExternalGraph.shader"),
        &assets_root,
        &abs_generated_root,
    ));
    assert!(!is_project_or_generated_shader(
        &project_root.join("Packages/com.unity.test/Pkg.shader"),
        &assets_root,
        &abs_generated_root,
    ));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn compile_job_variants_warns_for_generated_shaders_and_zero_variant_failures_but_not_packages() {
    let tmp = std::env::temp_dir().join(format!(
        "unbound_precompile_warn_diag_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    let project_root = tmp.join("Project");
    let assets_root = project_root.join("Assets");
    let pkg_root = project_root.join("Packages/com.unity.test");
    let custom_unbound_dir =
        unbound_project::unbound_dir_at(&project_root, Some(Path::new("CustomData")));
    let generated_root = unbound_shaders::shaderlab::generated_shaders_in(&custom_unbound_dir);
    fs::create_dir_all(&assets_root).unwrap();
    fs::create_dir_all(&pkg_root).unwrap();
    fs::create_dir_all(&generated_root).unwrap();

    let settings = Settings {
        unity_version: 6000071,
        device: GraphicsDevice::Metal,
        ..Default::default()
    };
    let mut compiler = ShaderCompiler::new(settings).unwrap();

    let make_job =
        |name: &str, file: PathBuf, source: &str, candidates: Vec<Vec<String>>| PassCompileJob {
            shader_name: name.to_string(),
            program_key: program_key(false, source),
            program: Program {
                file,
                source: source.to_string(),
                cg: false,
                light_mode: None,
            },
            linear: true,
            candidate_keyword_sets: candidates,
        };

    // 1. Pragma read failure (missing #include): WARN for GeneratedShaders, no WARN for Packages.
    let pragma_fail_src = r#"
            #pragma vertex vert
            #pragma fragment frag
            #include "DefinitelyMissingInclude_ShaderPrecompileTest.hlsl"
            float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
            float4 frag() : SV_Target { return float4(1, 0, 1, 1); }
        "#;
    let gen_pragma_path = generated_root.join("BrokenPragma.shader");
    let gen_pragma_job = make_job(
        "Shader Graphs/BrokenPragma",
        gen_pragma_path.clone(),
        pragma_fail_src,
        vec![Vec::new()],
    );
    let (gen_pragma_events, gen_pragma_variants) = CapturedTracingEvents::capture(|| {
        compile_job_variants(
            &mut compiler,
            &gen_pragma_job,
            &assets_root,
            &generated_root,
        )
    });
    assert!(gen_pragma_variants.is_empty());
    let gen_pragma_warns = gen_pragma_events.at_level(tracing::Level::WARN);
    assert!(
        gen_pragma_warns.iter().any(|w| {
            w.contains("failed reading pragmas for project shader")
                && w.contains("Shader Graphs/BrokenPragma")
                && w.contains(&gen_pragma_path.display().to_string())
        }),
        "expected pragma WARN for GeneratedShaders shader, got: {gen_pragma_warns:?}"
    );

    let pkg_pragma_job = make_job(
        "Hidden/Pkg/BrokenPragma",
        pkg_root.join("BrokenPragma.shader"),
        pragma_fail_src,
        vec![Vec::new()],
    );
    let (pkg_pragma_events, pkg_pragma_variants) = CapturedTracingEvents::capture(|| {
        compile_job_variants(
            &mut compiler,
            &pkg_pragma_job,
            &assets_root,
            &generated_root,
        )
    });
    assert!(pkg_pragma_variants.is_empty());
    assert!(
        pkg_pragma_events.at_level(tracing::Level::WARN).is_empty(),
        "package shader pragma failure must not emit WARN, got: {:?}",
        pkg_pragma_events.at_level(tracing::Level::WARN)
    );
    assert!(
        pkg_pragma_events
            .at_level(tracing::Level::DEBUG)
            .iter()
            .any(|d| d.contains("failed reading pragmas") && d.contains("Hidden/Pkg/BrokenPragma")),
        "expected package shader pragma failure at DEBUG"
    );

    // 2. Unsupported pragma (#pragma raytracing): WARN for GeneratedShaders, no WARN for Packages.
    let unsupported_src = r#"
            #pragma vertex vert
            #pragma raytracing test
            #pragma fragment frag
            float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
            float4 frag() : SV_Target { return float4(1, 1, 1, 1); }
        "#;
    let gen_unsup_path = generated_root.join("UnsupportedRaytracing.shader");
    let gen_unsup_job = make_job(
        "Shader Graphs/UnsupportedRaytracing",
        gen_unsup_path.clone(),
        unsupported_src,
        vec![Vec::new()],
    );
    let (gen_unsup_events, gen_unsup_variants) = CapturedTracingEvents::capture(|| {
        compile_job_variants(&mut compiler, &gen_unsup_job, &assets_root, &generated_root)
    });
    assert!(gen_unsup_variants.is_empty());
    let gen_unsup_warns = gen_unsup_events.at_level(tracing::Level::WARN);
    assert!(
        gen_unsup_warns.iter().any(|w| {
            w.contains("skipping unsupported project shader")
                && w.contains("Shader Graphs/UnsupportedRaytracing")
                && w.contains(&gen_unsup_path.display().to_string())
                && w.contains("#pragma raytracing")
        }),
        "expected unsupported WARN for GeneratedShaders shader, got: {gen_unsup_warns:?}"
    );

    let pkg_unsup_job = make_job(
        "Hidden/Pkg/UnsupportedRaytracing",
        pkg_root.join("UnsupportedRaytracing.shader"),
        unsupported_src,
        vec![Vec::new()],
    );
    let (pkg_unsup_events, pkg_unsup_variants) = CapturedTracingEvents::capture(|| {
        compile_job_variants(&mut compiler, &pkg_unsup_job, &assets_root, &generated_root)
    });
    assert!(pkg_unsup_variants.is_empty());
    assert!(
        pkg_unsup_events.at_level(tracing::Level::WARN).is_empty(),
        "package shader unsupported pragma must not emit WARN, got: {:?}",
        pkg_unsup_events.at_level(tracing::Level::WARN)
    );
    assert!(
        pkg_unsup_events
            .at_level(tracing::Level::DEBUG)
            .iter()
            .any(|d| d.contains("skipping unsupported shader")
                && d.contains("Hidden/Pkg/UnsupportedRaytracing")),
        "expected package shader unsupported pragma at DEBUG"
    );

    // 3. Base variant compile failure (selected.is_empty()) in GeneratedShaders vs Packages.
    let broken_base_src = r#"
            #pragma vertex vert
            #pragma fragment frag
            struct appdata { float4 vertex : POSITION; };
            struct v2f { float4 pos : SV_POSITION; };
            v2f vert(appdata v) { v2f o; o.pos = v.vertex; return o; }
            float4 frag(v2f i) : SV_Target { return undefined_base_compile_symbol; }
        "#;
    let gen_base_path = generated_root.join("BrokenBase.shader");
    let gen_base_job = make_job(
        "Shader Graphs/BrokenBase",
        gen_base_path.clone(),
        broken_base_src,
        vec![Vec::new()],
    );
    let (gen_base_events, gen_base_variants) = CapturedTracingEvents::capture(|| {
        compile_job_variants(&mut compiler, &gen_base_job, &assets_root, &generated_root)
    });
    assert!(gen_base_variants.is_empty());
    let gen_base_warns = gen_base_events.at_level(tracing::Level::WARN);
    assert!(
        gen_base_warns.iter().any(|w| {
            w.contains("base variant")
                && w.contains("Shader Graphs/BrokenBase")
                && w.contains(&gen_base_path.display().to_string())
        }),
        "expected base-variant WARN for GeneratedShaders shader, got: {gen_base_warns:?}"
    );
    assert!(
        gen_base_warns.iter().any(|w| {
            w.contains("produced 0 compiled variants")
                && w.contains("1 attempted")
                && w.contains("Shader Graphs/BrokenBase")
                && w.contains(&gen_base_path.display().to_string())
        }),
        "expected zero-variant WARN for GeneratedShaders base failure, got: {gen_base_warns:?}"
    );

    let pkg_base_job = make_job(
        "Hidden/Pkg/BrokenBase",
        pkg_root.join("BrokenBase.shader"),
        broken_base_src,
        vec![Vec::new()],
    );
    let (pkg_base_events, pkg_base_variants) = CapturedTracingEvents::capture(|| {
        compile_job_variants(&mut compiler, &pkg_base_job, &assets_root, &generated_root)
    });
    assert!(pkg_base_variants.is_empty());
    assert!(
        pkg_base_events.at_level(tracing::Level::WARN).is_empty(),
        "package shader compile failure must not emit WARN, got: {:?}",
        pkg_base_events.at_level(tracing::Level::WARN)
    );
    assert!(
        pkg_base_events
            .at_level(tracing::Level::DEBUG)
            .iter()
            .any(|d| d.contains("precompile skip") && d.contains("Hidden/Pkg/BrokenBase")),
        "expected package shader compile failure at DEBUG"
    );

    // 4. Mandatory non-empty keyword variants all fail (selected is never empty -> 0 variants).
    let broken_mandatory_kw_src = r#"
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile MODE_ALPHA MODE_BETA
            struct appdata { float4 vertex : POSITION; };
            struct v2f { float4 pos : SV_POSITION; };
            v2f vert(appdata v) { v2f o; o.pos = v.vertex; return o; }
            float4 frag(v2f i) : SV_Target { return undefined_mandatory_kw_symbol; }
        "#;
    let gen_kw_path = generated_root.join("BrokenMandatoryKw.shader");
    let gen_kw_job = make_job(
        "Shader Graphs/BrokenMandatoryKw",
        gen_kw_path.clone(),
        broken_mandatory_kw_src,
        vec![Vec::new(), vec!["MODE_BETA".to_string()]],
    );
    let (gen_kw_events, gen_kw_variants) = CapturedTracingEvents::capture(|| {
        compile_job_variants(&mut compiler, &gen_kw_job, &assets_root, &generated_root)
    });
    assert!(gen_kw_variants.is_empty());
    let gen_kw_warns = gen_kw_events.at_level(tracing::Level::WARN);
    assert!(
        gen_kw_warns.iter().any(|w| {
            w.contains("produced 0 compiled variants")
                && w.contains("2 attempted")
                && w.contains("Shader Graphs/BrokenMandatoryKw")
                && w.contains(&gen_kw_path.display().to_string())
                && w.contains("MODE_ALPHA")
        }),
        "expected zero-variant WARN for mandatory-keyword GeneratedShaders failure, got: {gen_kw_warns:?}"
    );
    assert!(
        !gen_kw_warns.iter().any(|w| w.contains("base variant")),
        "mandatory-keyword shader has no empty keyword variant, should not emit base-variant WARN: {gen_kw_warns:?}"
    );

    // Same mandatory-keyword zero-variant failure under Assets/ must also emit WARN.
    let asset_kw_path = assets_root.join("Shaders/BrokenMandatoryKw.shader");
    let asset_kw_job = make_job(
        "Custom/BrokenMandatoryKw",
        asset_kw_path.clone(),
        broken_mandatory_kw_src,
        vec![Vec::new(), vec!["MODE_BETA".to_string()]],
    );
    let (asset_kw_events, asset_kw_variants) = CapturedTracingEvents::capture(|| {
        compile_job_variants(&mut compiler, &asset_kw_job, &assets_root, &generated_root)
    });
    assert!(asset_kw_variants.is_empty());
    let asset_kw_warns = asset_kw_events.at_level(tracing::Level::WARN);
    assert!(
        asset_kw_warns.iter().any(|w| {
            w.contains("produced 0 compiled variants")
                && w.contains("2 attempted")
                && w.contains("Custom/BrokenMandatoryKw")
                && w.contains(&asset_kw_path.display().to_string())
        }),
        "expected zero-variant WARN for Assets mandatory-keyword failure, got: {asset_kw_warns:?}"
    );

    // Control: same mandatory-keyword failure under Packages/ must stay silent at WARN.
    let pkg_kw_job = make_job(
        "Hidden/Pkg/BrokenMandatoryKw",
        pkg_root.join("BrokenMandatoryKw.shader"),
        broken_mandatory_kw_src,
        vec![Vec::new(), vec!["MODE_BETA".to_string()]],
    );
    let (pkg_kw_events, pkg_kw_variants) = CapturedTracingEvents::capture(|| {
        compile_job_variants(&mut compiler, &pkg_kw_job, &assets_root, &generated_root)
    });
    assert!(pkg_kw_variants.is_empty());
    assert!(
        pkg_kw_events.at_level(tracing::Level::WARN).is_empty(),
        "package shader zero-variant failure must not emit WARN, got: {:?}",
        pkg_kw_events.at_level(tracing::Level::WARN)
    );

    // 5. Control: partial success on mandatory non-empty keywords compiles 1 variant with no WARN.
    let partial_ok_src = r#"
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile MODE_OK MODE_BROKEN
            struct appdata { float4 vertex : POSITION; };
            struct v2f { float4 pos : SV_POSITION; };
            v2f vert(appdata v) { v2f o; o.pos = v.vertex; return o; }
            float4 frag(v2f i) : SV_Target {
                #ifdef MODE_BROKEN
                return undefined_broken_branch_symbol;
                #else
                return float4(0.25, 0.5, 0.75, 1.0);
                #endif
            }
        "#;
    let partial_job = make_job(
        "Shader Graphs/PartialOk",
        generated_root.join("PartialOk.shader"),
        partial_ok_src,
        vec![Vec::new(), vec!["MODE_BROKEN".to_string()]],
    );
    let (partial_events, partial_variants) = CapturedTracingEvents::capture(|| {
        compile_job_variants(&mut compiler, &partial_job, &assets_root, &generated_root)
    });
    assert_eq!(
        partial_variants.len(),
        1,
        "expected MODE_OK variant to compile"
    );
    assert!(
        partial_events.at_level(tracing::Level::WARN).is_empty(),
        "partial success with non-empty keywords must not emit WARN, got: {:?}",
        partial_events.at_level(tracing::Level::WARN)
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn unity_version_macro_and_selection_rules_match_compat_family() {
    use unbound_compat::UnityVersion;

    assert_eq!(
        unbound_runtime::shader_declarations::unity_version_macro(UnityVersion::new(2022, 3, 40)),
        202_239
    );
    assert_eq!(
        unbound_runtime::shader_declarations::unity_version_macro(UnityVersion::new(6000, 0, 5)),
        60_000_005
    );
    assert_eq!(
        unbound_runtime::shader_declarations::unity_version_macro(UnityVersion::new(6000, 0, 71)),
        60_000_071
    );
    assert_eq!(
        unbound_runtime::shader_declarations::unity_version_macro(UnityVersion::new(6000, 1, 0)),
        60_010_000
    );

    assert_eq!(
        selection_rules_for_release(UnityVersion::new(6000, 0, 71)),
        Some(SelectionRules::Unity6000_0)
    );
    assert_eq!(
        selection_rules_for_release(UnityVersion::new(6000, 0, 5)),
        Some(SelectionRules::Unity6000_0)
    );
    assert_eq!(
        selection_rules_for_release(UnityVersion::new(6000, 3, 0)),
        None
    );
}

#[test]
fn single_walk_project_shader_scan_matches_individual_collectors() {
    let tmp = std::env::temp_dir().join(format!(
        "unbound_single_walk_shader_scan_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("Assets/Shaders")).unwrap();
    fs::create_dir_all(tmp.join("Assets/Editor")).unwrap();
    fs::create_dir_all(tmp.join("Assets/Materials")).unwrap();
    fs::create_dir_all(tmp.join("Packages/com.example.pkg/Resources")).unwrap();
    fs::create_dir_all(tmp.join("Packages/com.example.pkg/Editor/Resources")).unwrap();
    fs::create_dir_all(tmp.join("Modules")).unwrap();
    fs::create_dir_all(tmp.join("ProjectSettings")).unwrap();
    fs::write(
        tmp.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    fs::write(
        tmp.join("Packages/com.example.pkg/package.json"),
        r#"{"name":"com.example.pkg","version":"1.0.0"}"#,
    )
    .unwrap();
    fs::write(
        tmp.join("Packages/manifest.json"),
        r#"{"dependencies":{"com.example.pkg":"file:com.example.pkg"}}"#,
    )
    .unwrap();

    fs::write(
        tmp.join("Assets/Shaders/Custom.shader"),
        r#"Shader "Custom/TestOne" { SubShader { Pass {} } }"#,
    )
    .unwrap();
    fs::write(
        tmp.join("Assets/Shaders/Custom.shader.meta"),
        "fileFormatVersion: 2\nguid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n",
    )
    .unwrap();
    fs::write(tmp.join("Assets/Shaders/Common.hlsl"), "// include\n").unwrap();
    fs::write(tmp.join("Modules/Extra.cginc"), "// project root include\n").unwrap();
    fs::write(
        tmp.join("Assets/Shaders/Sim.compute"),
        "#pragma kernel CSMain\n[numthreads(1,1,1)] void CSMain() {}\n",
    )
    .unwrap();
    fs::write(
        tmp.join("Assets/Editor/Ignored.compute"),
        "#pragma kernel CSMain\n",
    )
    .unwrap();
    fs::write(
        tmp.join("Packages/com.example.pkg/Resources/PkgRes.shader"),
        r#"Shader "Pkg/RuntimeRes" { SubShader { Pass {} } }"#,
    )
    .unwrap();
    fs::write(
        tmp.join("Packages/com.example.pkg/Resources/PkgRes.shader.meta"),
        "fileFormatVersion: 2\nguid: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\n",
    )
    .unwrap();
    fs::write(
        tmp.join("Packages/com.example.pkg/Editor/Resources/EdOnly.shader"),
        r#"Shader "Pkg/EditorOnly" { SubShader { Pass {} } }"#,
    )
    .unwrap();
    fs::write(
            tmp.join("Assets/Materials/M.mat"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!21 &2100000\nMaterial:\n  m_Name: M\n  m_Shader: {fileID: 4800000, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}\n  m_ValidKeywords: [_FOO]\n  m_EnableInstancingVariants: 1\n",
        )
        .unwrap();

    let project = Project::open_with_options(
        &tmp,
        &unbound_project::OpenOptions {
            allow_unreplaced_unity: true,
            ..Default::default()
        },
    )
    .unwrap();
    let gen_dir = tmp.join("Library/Unbound/GeneratedShaders");
    fs::create_dir_all(&gen_dir).unwrap();
    fs::write(gen_dir.join("Gen.compute"), "#pragma kernel CSGen\n").unwrap();

    let scan = ProjectShaderScan::scan(
        &project,
        std::slice::from_ref(&gen_dir),
        &[],
        None,
        &[],
        false,
    );

    assert_eq!(
        scan.guid_to_shader_name
            .get("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
            .map(String::as_str),
        Some("Custom/TestOne")
    );
    assert_eq!(
        scan.guid_to_shader_name
            .get("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
            .map(String::as_str),
        Some("Pkg/RuntimeRes")
    );
    assert!(scan.wanted_shader_names.contains("Custom/TestOne"));
    assert!(scan.wanted_shader_names.contains("Pkg/RuntimeRes"));
    assert!(!scan.wanted_shader_names.contains("Pkg/EditorOnly"));

    let expected_common = fs::canonicalize(tmp.join("Assets/Shaders/Common.hlsl"))
        .unwrap_or_else(|_| tmp.join("Assets/Shaders/Common.hlsl"));
    let expected_extra = fs::canonicalize(tmp.join("Modules/Extra.cginc"))
        .unwrap_or_else(|_| tmp.join("Modules/Extra.cginc"));
    assert!(scan.include_files.values().any(|p| p == &expected_common));
    assert!(scan.include_files.values().any(|p| p == &expected_extra));

    let compute_keys: Vec<&str> = scan
        .compute_files
        .iter()
        .map(|file| file.rel_key.as_str())
        .collect();
    assert_eq!(
        compute_keys,
        vec!["Assets/Shaders/Sim.compute", "GeneratedShaders/Gen.compute"],
        "Editor/Ignored.compute must be excluded while Assets and GeneratedShaders compute files are kept"
    );

    let (mat_usage, instanced) = harvest_material_keywords_from_paths(
        &scan.material_files,
        &scan.guid_to_shader_name,
        &HashMap::new(),
    );
    assert!(mat_usage.contains_key("Custom/TestOne"));
    assert!(instanced.contains("Custom/TestOne"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn project_shader_scan_direct_unbound_virtual_alias_and_controls() {
    let tmp = std::env::temp_dir().join(format!(
        "unbound-shader-scan-direct-alias-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    let root = tmp.join("Project");
    let unbound_core = tmp.join("store/com.unbound.render-pipelines.core");
    let unity_core = tmp.join("cache/com.unity.render-pipelines.core");
    fs::create_dir_all(root.join("Assets")).unwrap();
    fs::create_dir_all(unbound_core.join("Shaders")).unwrap();
    fs::create_dir_all(unity_core.join("Shaders")).unwrap();
    fs::write(
        unbound_core.join("Shaders/CoreHelper.compute"),
        "// unbound\n#pragma kernel CSMain\n",
    )
    .unwrap();
    fs::write(
        unbound_core.join("Shaders/OnlyInUnbound.compute"),
        "// only-unbound\n#pragma kernel CSMain\n",
    )
    .unwrap();
    fs::write(
        unity_core.join("Shaders/CoreHelper.compute"),
        "// unity\n#pragma kernel CSMain\n",
    )
    .unwrap();

    let version = unbound_compat::UnityVersion::new(6000, 0, 71);
    let make_project = |packages: Vec<unbound_project::Package>| Project {
        root: root.clone(),
        assets: root.join("Assets"),
        packages_root: root.clone(),
        library_redirect: None,
        open_options: unbound_project::OpenOptions::default(),
        version,
        profile: unbound_compat::Profile::for_version(version).unwrap(),
        install: unbound_project::UnityInstall {
            data: tmp.join("install/Data"),
            version,
        },
        settings: unbound_project::Settings::default(),
        packages,
        missing_packages: Vec::new(),
        inexact_packages: Vec::new(),
        package_policy: unbound_project::PackagePolicy::default(),
        unreplaced_unity_packages: Vec::new(),
        package_version_upgrades: Vec::new(),
        replaced_package_aliases: BTreeMap::new(),
        package_feature_lock: Default::default(),
    };

    let direct_unbound = unbound_project::Package {
        name: "com.unbound.render-pipelines.core".into(),
        version: "17.0.3".into(),
        source: unbound_project::PackageSource::Unbound,
        root: unbound_core.clone(),
        testable: false,
        replaces: None,
        replaced_requested_version: None,
        compat_version: Some("17.0.3".into()),
        compat: Some(unbound_project::UnboundCompat {
            schema_version: 1,
            replaces: "com.unity.render-pipelines.core".into(),
            compat_version: "17.0.3".into(),
            supported_versions: ">=17.0.0 <18.0.0".into(),
            virtual_path_alias: true,
            asmdef_guid_map: BTreeMap::new(),
            guid_map: BTreeMap::new(),
        }),
    };

    // Main case: direct com.unbound.* dep registers compute shader virtual alias.
    let scan = ProjectShaderScan::scan(
        &make_project(vec![direct_unbound.clone()]),
        &[],
        &[],
        None,
        &[],
        false,
    );
    let aliased = scan
        .compute_files
        .iter()
        .find(|file| {
            file.rel_key == "Packages/com.unity.render-pipelines.core/Shaders/CoreHelper.compute"
        })
        .expect("compute shader virtual alias must be registered for direct com.unbound.* dep");
    assert_eq!(
        aliased.path,
        unbound_core.join("Shaders/CoreHelper.compute")
    );

    // Control 1: actual com.unity.* package wins even when listed AFTER direct com.unbound.*.
    let actual_unity = unbound_project::Package {
        name: "com.unity.render-pipelines.core".into(),
        version: "17.0.1".into(),
        source: unbound_project::PackageSource::Registry,
        root: unity_core.clone(),
        testable: false,
        replaces: None,
        replaced_requested_version: None,
        compat_version: None,
        compat: None,
    };
    let scan_col = ProjectShaderScan::scan(
        &make_project(vec![direct_unbound.clone(), actual_unity]),
        &[],
        &[],
        None,
        &[],
        false,
    );
    let unity_entry = scan_col
        .compute_files
        .iter()
        .find(|file| {
            file.rel_key == "Packages/com.unity.render-pipelines.core/Shaders/CoreHelper.compute"
        })
        .expect("actual unity package compute shader must exist");
    assert_eq!(
        unity_entry.path,
        unity_core.join("Shaders/CoreHelper.compute")
    );
    assert!(
        !scan_col.compute_files.iter().any(|file| {
            file.rel_key == "Packages/com.unity.render-pipelines.core/Shaders/OnlyInUnbound.compute"
        }),
        "direct com.unbound.* package must not emit compute aliases when actual com.unity.* package is present"
    );

    // Control 2: virtualPathAlias: false does not register compute shader virtual alias.
    let mut no_alias = direct_unbound;
    no_alias.compat.as_mut().unwrap().virtual_path_alias = false;
    let scan_no_alias =
        ProjectShaderScan::scan(&make_project(vec![no_alias]), &[], &[], None, &[], false);
    assert!(scan_no_alias.compute_files.iter().any(|file| {
        file.rel_key == "Packages/com.unbound.render-pipelines.core/Shaders/CoreHelper.compute"
    }));
    assert!(
        !scan_no_alias.compute_files.iter().any(|file| {
            file.rel_key == "Packages/com.unity.render-pipelines.core/Shaders/CoreHelper.compute"
        }),
        "virtualPathAlias: false must not register compute shader virtual alias"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn forward_base_precompiles_non_directional_shadows_and_fog_variants() {
    let mat_sets = vec![vec!["_STYLIZED_RIM".to_string()]];
    let cands = build_candidate_keyword_sets_with_profile(
        "Custom/StylizedLit",
        Some("ForwardBase"),
        &mat_sets,
        false,
        UrpPrecompileProfile::default(),
        true,
    );

    assert!(
        cands.contains(&Vec::new()),
        "base empty variant must be precompiled"
    );
    assert!(
        cands.contains(&vec!["SHADOWS_SCREEN".to_string()]),
        "SHADOWS_SCREEN without DIRECTIONAL or FOG_LINEAR must be precompiled"
    );
    assert!(
        cands.contains(&vec![
            "SHADOWS_SCREEN".to_string(),
            "_STYLIZED_RIM".to_string(),
        ]),
        "material keywords + SHADOWS_SCREEN without DIRECTIONAL must be precompiled"
    );
    assert!(
        cands.contains(&vec!["FOG_EXP2".to_string(), "SHADOWS_SCREEN".to_string()]),
        "FOG_EXP2 + SHADOWS_SCREEN without DIRECTIONAL must be precompiled"
    );
    assert!(
        cands.contains(&vec!["LIGHTMAP_ON".to_string()]),
        "LIGHTMAP_ON without DIRECTIONAL must be precompiled"
    );
    assert!(
        cands.contains(&vec![
            "INSTANCING_ON".to_string(),
            "SHADOWS_SCREEN".to_string(),
            unbound_shaders::GPU_INSTANCING_BATCH.to_string(),
        ]),
        "instanced SHADOWS_SCREEN without DIRECTIONAL must be precompiled"
    );

    // End-to-end pragma selection check: a ForwardBase pass with optional DIRECTIONAL,
    // optional LIGHTPROBE_SH, optional SHADOWS_SCREEN, and multi_compile_fog must yield
    // exact `[]` and `["SHADOWS_SCREEN"]` variants rather than only `DIRECTIONAL` / `FOG_LINEAR`.
    let shader_src = r#"Shader "Custom/OptionalForward" {
            SubShader {
                Pass {
                    Tags { "LightMode"="ForwardBase" }
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma multi_compile _ DIRECTIONAL
                    #pragma multi_compile _ LIGHTPROBE_SH
                    #pragma multi_compile _ SHADOWS_SCREEN
                    #pragma multi_compile_fog
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 1; }
                    ENDHLSL
                }
            }
        }"#;
    let sources = vec![(
        "Custom/OptionalForward".to_string(),
        PathBuf::from("Assets/Shaders/OptionalForward.shader"),
        None,
        shader_src.to_string(),
    )];
    let (_entries, jobs) = test_compile_jobs(
        &sources,
        &BTreeMap::new(),
        GraphicsDevice::Vulkan,
        false,
        Some(SelectionRules::Unity6000_0),
    );
    let job = jobs.first().expect("ForwardBase compile job");
    let mut compiler = ShaderCompiler::new(Settings {
        includes: unbound_shaders::Includes::default(),
        unity_version: 6000071,
        cache_dir: None,
        platform_defines: Vec::new(),
        device: GraphicsDevice::Vulkan,
        opengl_shading_language: false,
    })
    .expect("shader compiler");
    let pragmas = compiler
        .pragmas(&job.program, false)
        .expect("parse pragmas");
    let selected: HashSet<Vec<String>> = job
        .candidate_keyword_sets
        .iter()
        .map(|c| pragmas.select(c))
        .collect();
    assert!(
        selected.contains(&Vec::new()),
        "base `[]` variant must be selected without DIRECTIONAL or LIGHTPROBE_SH"
    );
    assert!(
        selected.contains(&vec!["SHADOWS_SCREEN".to_string()]),
        "exact `[\"SHADOWS_SCREEN\"]` variant must be selected without injecting DIRECTIONAL/LIGHTPROBE_SH/FOG_LINEAR"
    );
}

#[test]
fn parallel_precompile_deduplicates_unused_keywords_preserves_include_control_and_is_deterministic()
{
    let tmp = std::env::temp_dir().join(format!(
        "unbound_precompile_parallel_dedup_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    let assets = tmp.join("Assets");
    let shaders_dir = assets.join("Shaders");
    fs::create_dir_all(&shaders_dir).unwrap();

    // Keyword `_INC_BRANCH` is referenced ONLY inside an `#include`d header so any
    // optimization MUST still produce distinct WGSL when `_INC_BRANCH` is toggled.
    fs::write(
        shaders_dir.join("BranchHelper.hlsl"),
        "#ifdef _INC_BRANCH\n\
             float4 EvalBranch(float4 c) { return c * float4(0.2, 0.8, 0.4, 1.0); }\n\
             #else\n\
             float4 EvalBranch(float4 c) { return c * float4(0.9, 0.1, 0.2, 1.0); }\n\
             #endif\n",
    )
    .unwrap();

    let shader_path = shaders_dir.join("MultiVariant.shader");
    let shader_src = r#"Shader "Custom/MultiVariant" {
            SubShader {
                Pass {
                    Tags { "LightMode"="ForwardBase" }
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma multi_compile _ _INC_BRANCH
                    #pragma multi_compile _ _FRAG_TINT
                    #pragma multi_compile _ _UNUSED_A _UNUSED_B _UNUSED_C
                    #pragma multi_compile _ _UNUSED_X _UNUSED_Y
                    #include "BranchHelper.hlsl"
                    struct appdata { float4 pos : POSITION; float2 uv : TEXCOORD0; };
                    struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
                    v2f vert(appdata v) {
                        v2f o;
                        o.pos = v.pos;
                        o.uv = v.uv;
                        return o;
                    }
                    float4 frag(v2f i) : SV_Target {
                        float4 base = float4(i.uv.x, i.uv.y, 0.5, 1.0);
                    #if defined(SHADER_STAGE_FRAGMENT) && defined(_FRAG_TINT)
                        base *= float4(0.5, 0.5, 1.0, 1.0);
                    #endif
                        return EvalBranch(base);
                    }
                    ENDHLSL
                }
            }
        }"#;
    fs::write(&shader_path, shader_src).unwrap();

    // Build 48 keyword combinations = 2 (_INC_BRANCH) * 2 (_FRAG_TINT) * 4 (_UNUSED_A/B/C) * 3 (_UNUSED_X/Y),
    // which have only 4 distinct effective compiled programs!
    let mut candidates = Vec::new();
    for inc in ["", "_INC_BRANCH"] {
        for tint in ["", "_FRAG_TINT"] {
            for ua in ["", "_UNUSED_A", "_UNUSED_B", "_UNUSED_C"] {
                for ux in ["", "_UNUSED_X", "_UNUSED_Y"] {
                    let mut kws = Vec::new();
                    for k in [inc, tint, ua, ux] {
                        if !k.is_empty() {
                            kws.push(k.to_string());
                        }
                    }
                    candidates.push(kws);
                }
            }
        }
    }
    let parsed = ShaderLab::parse_file(shader_src, &shader_path).expect("parse shader");
    let pass_prog = parsed.passes[0].program.as_ref().expect("pass program");
    let job = PassCompileJob {
        shader_name: "Custom/MultiVariant".into(),
        program_key: qualify_program_key(
            &program_key(pass_prog.cg, &pass_prog.code),
            Some("ForwardBase"),
        ),
        program: Program {
            file: shader_path.clone(),
            source: pass_prog.code.clone(),
            cg: pass_prog.cg,
            light_mode: Some("ForwardBase".into()),
        },
        linear: true,
        candidate_keyword_sets: candidates,
    };

    let settings = Settings {
        includes: unbound_shaders::Includes {
            project: tmp.clone(),
            packages: Vec::new(),
            cg_includes: None,
        },
        unity_version: 6000071,
        cache_dir: None,
        platform_defines: Vec::new(),
        device: GraphicsDevice::Vulkan,
        opengl_shading_language: false,
    };

    // Verify exact content-addressed deduplication (48 keyword variants -> 4 effective
    // programs) deterministically on a 1-thread pool so the assertion is core-count invariant.
    let exact_cache = SharedShaderCache::new();
    let seq_pool = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    let exact_variants = seq_pool.install(|| {
        compile_jobs_parallel(
            std::slice::from_ref(&job),
            &settings,
            &exact_cache,
            &assets,
            &tmp,
        )
    });
    assert_eq!(exact_variants.len(), 48);
    assert_eq!(
        exact_cache.fit_runs(),
        4,
        "expected 48 variants with only 2 referenced keywords to fit exactly 4 effective programs"
    );

    let cache1 = SharedShaderCache::new();
    let variants1 = compile_jobs_parallel(
        std::slice::from_ref(&job),
        &settings,
        &cache1,
        &assets,
        &tmp,
    );
    assert_eq!(
        variants1.len(),
        48,
        "all 48 keyword variants must be emitted"
    );
    let fits_before_repeat = cache1.fit_runs();
    let variants1_cached = compile_jobs_parallel(
        std::slice::from_ref(&job),
        &settings,
        &cache1,
        &assets,
        &tmp,
    );
    assert_eq!(variants1_cached.len(), 48);
    assert_eq!(
        cache1.fit_runs(),
        fits_before_repeat,
        "expected warmed SharedShaderCache to execute 0 additional graphics fits"
    );

    let bundle1 = PrecompiledShaderBundle {
        device: "Vulkan".into(),
        unity_version: "6000.0.71f1".into(),
        shaders: vec![PackedShaderEntry {
            name: "Custom/MultiVariant".into(),
            guid: None,
            virtual_path: "precompiled/MultiVariant.shader".into(),
            stripped_shaderlab: strip_shaderlab_for_bundle(shader_src),
        }],
        variants: variants1,
        compute_kernels: Vec::new(),
    };
    let encoded1 = bundle1.encode().expect("encode bundle 1");

    // Second independent parallel run must produce byte-identical `shaders.ushader`.
    let cache2 = SharedShaderCache::new();
    let variants2 = compile_jobs_parallel(
        std::slice::from_ref(&job),
        &settings,
        &cache2,
        &assets,
        &tmp,
    );
    let bundle2 = PrecompiledShaderBundle {
        variants: variants2,
        ..bundle1.clone()
    };
    let encoded2 = bundle2.encode().expect("encode bundle 2");
    assert_eq!(
        encoded1, encoded2,
        "parallel shader precompile must produce deterministic byte-identical .ushader output"
    );

    let decoded = PrecompiledShaderBundle::decode(&encoded1).expect("decode bundle");
    assert_eq!(decoded.variants.len(), 48);
    let find_var = |kws: &[&str]| {
        let mut want: Vec<String> = kws.iter().map(|s| (*s).to_string()).collect();
        want.sort();
        decoded
            .variants
            .iter()
            .find(|v| v.keywords == want)
            .unwrap_or_else(|| panic!("missing variant {want:?}"))
    };
    let v_base = find_var(&[]);
    let v_unused = find_var(&["_UNUSED_A", "_UNUSED_X"]);
    let v_inc = find_var(&["_INC_BRANCH"]);
    let v_tint = find_var(&["_FRAG_TINT"]);
    assert_eq!(v_base.compiled.keywords, Vec::<String>::new());
    assert_eq!(v_unused.compiled.keywords, vec!["_UNUSED_A", "_UNUSED_X"]);
    assert_eq!(v_base.compiled.fragment, v_unused.compiled.fragment);
    assert_ne!(
        v_base.compiled.fragment, v_inc.compiled.fragment,
        "keyword referenced only inside #include must produce distinct compiled fragment WGSL"
    );
    assert_ne!(
        v_base.compiled.fragment, v_tint.compiled.fragment,
        "referenced fragment keyword must produce distinct compiled fragment WGSL"
    );

    // Verify v6 bundle size is much smaller than the raw sum of variant WGSL strings.
    let raw_wgsl_bytes: usize = decoded
        .variants
        .iter()
        .map(|v| v.compiled.vertex.len() + v.compiled.fragment.len())
        .sum();
    assert!(
        encoded1.len() * 4 < raw_wgsl_bytes,
        "expected v6 bundle ({} bytes) to be >4x smaller than raw WGSL ({} bytes)",
        encoded1.len(),
        raw_wgsl_bytes
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn parallel_compute_precompile_compiles_atomic_vector_kernel_without_naga_panic() {
    let tmp = std::env::temp_dir().join(format!(
        "unbound_precompile_compute_atomic_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();

    let compute_src = br#"
#pragma kernel KWaveformGather
#pragma multi_compile _ GAMMA_MODE
#pragma multi_compile _ UNUSED_CK_A UNUSED_CK_B

RWStructuredBuffer<uint4> _WaveformBuffer;
groupshared uint4 gs_waveform[16];

[numthreads(16, 1, 1)]
void KWaveformGather(uint3 dispatchThreadId : SV_DispatchThreadID, uint groupIndex : SV_GroupIndex)
{
    gs_waveform[groupIndex] = uint4(0, 0, 0, 0);
    GroupMemoryBarrierWithGroupSync();
    uint c = dispatchThreadId.x & 3u;
#ifdef GAMMA_MODE
    InterlockedAdd(gs_waveform[groupIndex].x, 2u);
#else
    InterlockedAdd(gs_waveform[groupIndex].x, 1u);
#endif
    InterlockedAdd(gs_waveform[groupIndex][c], 1u);
    GroupMemoryBarrierWithGroupSync();
    uint4 v = gs_waveform[groupIndex];
    InterlockedAdd(_WaveformBuffer[dispatchThreadId.x].x, v.x);
    InterlockedAdd(_WaveformBuffer[dispatchThreadId.x][c], v.y);
}
"#;
    let compute_path = tmp.join("Waveform.compute");
    fs::write(&compute_path, compute_src).unwrap();

    let settings = Settings {
        includes: unbound_shaders::Includes {
            project: tmp.clone(),
            packages: Vec::new(),
            cg_includes: None,
        },
        unity_version: 6000071,
        cache_dir: None,
        platform_defines: Vec::new(),
        device: GraphicsDevice::Vulkan,
        opengl_shading_language: false,
    };
    let compute_files = vec![ComputeSource {
        rel_key: "assets/shaders/waveform.compute".to_string(),
        path: compute_path.clone(),
        bytes: compute_src.to_vec(),
    }];

    // 1. Sequential pass with SharedShaderCache proves exact content-addressed deduplication
    //    (6 keyword combinations -> exactly 2 effective programs, independent of core count).
    let seq_cache = SharedShaderCache::new();
    let mut seq_compiler =
        ShaderCompiler::with_shared_cache(settings.clone(), seq_cache.clone()).unwrap();
    let seq_kernels = compile_compute_file_kernels(
        &mut seq_compiler,
        "assets/shaders/waveform.compute",
        &compute_path,
        compute_src,
    );
    assert_eq!(seq_kernels.len(), 6);
    assert_eq!(
        seq_cache.fit_runs(),
        2,
        "expected 6 compute keyword combinations with only GAMMA_MODE referenced to fit exactly 2 programs"
    );

    // 2. Parallel pass compiles all 6 variants without Naga panic and matches sequential
    //    output deterministically; a second parallel pass sharing the cache hits 100% (0 new fits).
    let par_cache = SharedShaderCache::new();
    let kernels = compile_compute_files_parallel(&compute_files, &settings, &par_cache);
    assert_eq!(
        kernels.len(),
        6,
        "expected all 6 keyword combinations of KWaveformGather to compile cleanly without panic"
    );
    assert_eq!(kernels, seq_kernels);
    let fits_after_first = par_cache.fit_runs();
    let kernels_cached = compile_compute_files_parallel(&compute_files, &settings, &par_cache);
    assert_eq!(kernels_cached, kernels);
    assert_eq!(
        par_cache.fit_runs(),
        fits_after_first,
        "expected warmed SharedShaderCache to execute 0 additional compute fits"
    );
    for k in &kernels {
        assert!(k.compiled.wgsl.contains("atomicAdd"));
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn precompile_preserves_custom_keywords_across_many_material_sets_invalid_keywords_variants_collections_and_multi_compile()
 {
    let tmp = std::env::temp_dir().join(format!(
        "unbound_precompile_custom_kw_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();

    // 1. Regression: >24 distinct material keyword sets must NOT drop set #25+ (`CUSTOM_SPEC`)
    //    from `base_sets`, so `["CUSTOM_SPEC", "SHADOWS_SCREEN"]` is generated.
    let mut many_sets: Vec<Vec<String>> =
        (0..30).map(|i| vec![format!("AAA_FEAT_{i:02}")]).collect();
    many_sets.push(vec!["CUSTOM_SPEC".to_string()]);
    let cands = build_candidate_keyword_sets(
        "Hidden/Stylized/Variants/Mobile Specular",
        Some("ForwardBase"),
        &many_sets,
        false,
    );
    assert!(
        cands.contains(&vec![
            "CUSTOM_SPEC".to_string(),
            "SHADOWS_SCREEN".to_string()
        ]),
        "expected material keyword set past index 24 to be crossed with SHADOWS_SCREEN"
    );

    // 2. Regression: `harvest_material_keywords_from_paths` reads `m_InvalidKeywords` (matching
    //    runtime `Material.ReadSerialized`) and resolves `m_Parent` Material Variant chains.
    let shader_guid = "11111111111111111111111111111111";
    let parent_mat_guid = "22222222222222222222222222222222";
    let parent_mat = tmp.join("Parent.mat");
    let child_mat = tmp.join("ChildVariant.mat");
    let invalid_kw_mat = tmp.join("InvalidKw.mat");
    fs::write(
            &parent_mat,
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!21 &2100000\nMaterial:\n  m_Name: Parent\n  m_Shader: {{fileID: 4800000, guid: {shader_guid}, type: 3}}\n  m_ValidKeywords: [PARENT_KW]\n  m_EnableInstancingVariants: 1\n"
            ),
        )
        .unwrap();
    fs::write(
        tmp.join("Parent.mat.meta"),
        format!("fileFormatVersion: 2\nguid: {parent_mat_guid}\n"),
    )
    .unwrap();
    fs::write(
            &child_mat,
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!21 &2100000\nMaterial:\n  m_Name: ChildVariant\n  m_Shader: {{fileID: 0}}\n  m_Parent: {{fileID: 2100000, guid: {parent_mat_guid}, type: 2}}\n  m_ValidKeywords: [VARIANT_SPEC]\n"
            ),
        )
        .unwrap();
    fs::write(
            &invalid_kw_mat,
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!21 &2100000\nMaterial:\n  m_Name: InvalidKw\n  m_Shader: {{fileID: 4800000, guid: {shader_guid}, type: 3}}\n  m_ValidKeywords: []\n  m_InvalidKeywords: [CUSTOM_SPEC]\n"
            ),
        )
        .unwrap();

    let mut guid_to_name = HashMap::new();
    guid_to_name.insert(
        shader_guid.to_string(),
        "Hidden/Stylized/Variants/Mobile Specular".to_string(),
    );
    let (mut mat_usage, instanced) = harvest_material_keywords_from_paths(
        &[parent_mat, child_mat, invalid_kw_mat],
        &guid_to_name,
        &HashMap::new(),
    );
    let harvested = mat_usage
        .get("Hidden/Stylized/Variants/Mobile Specular")
        .expect("harvested material sets");
    assert!(harvested.contains(&vec!["PARENT_KW".to_string()]));
    assert!(
        harvested.contains(&vec!["VARIANT_SPEC".to_string()]),
        "Material Variant inheriting m_Shader via m_Parent must keep its keywords"
    );
    assert!(
        harvested.contains(&vec!["CUSTOM_SPEC".to_string()]),
        "m_InvalidKeywords must be harvested to match runtime Material.ReadSerialized"
    );
    assert!(instanced.contains("Hidden/Stylized/Variants/Mobile Specular"));

    // 3. Regression: `.shadervariants` (`ShaderVariantCollection`) keywords are harvested.
    let svc_path = tmp.join("Warmup.shadervariants");
    fs::write(
            &svc_path,
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!200 &20000000\nShaderVariantCollection:\n  m_Name: Warmup\n  m_Shaders:\n  - first: {{fileID: 4800000, guid: {shader_guid}, type: 3}}\n    second:\n      variants:\n      - keywords: SVC_RIM_ON\n        passType: 4\n"
            ),
        )
        .unwrap();
    harvest_shader_variant_collections(
        &BTreeSet::from([svc_path]),
        &guid_to_name,
        &HashMap::new(),
        &mut mat_usage,
    );
    assert!(
        mat_usage["Hidden/Stylized/Variants/Mobile Specular"]
            .contains(&vec!["SVC_RIM_ON".to_string()])
    );

    // 4. Regression: project `Hidden/` shader declaring custom `#pragma multi_compile` and
    //    `#pragma dynamic_branch` compiles and resolves `[SHADOWS_SCREEN, CUSTOM_SPEC]` and
    //    `[SHADOWS_SCREEN, _USE_OFFSET_ON]` in the precompiled bundle even with empty `.mat`
    //    keyword usage (runtime script toggles).
    let assets_dir = tmp.join("Assets");
    fs::create_dir_all(&assets_dir).unwrap();
    let shader_path = assets_dir.join("MobileSpecular.shader");
    let shader_src = r#"Shader "Hidden/Stylized/Variants/Mobile Specular" {
            SubShader {
                Pass {
                    Tags { "LightMode" = "ForwardBase" }
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma multi_compile_fwdbase
                    #pragma multi_compile _ CUSTOM_SPEC
                    #pragma dynamic_branch _USE_OFFSET_ON
                    float4 vert(float4 p : POSITION) : SV_POSITION {
                        if (_USE_OFFSET_ON) {
                            p.y += 0.25;
                        }
                        return p;
                    }
                    float4 frag() : SV_Target {
                        float4 c = float4(0.2, 0.2, 0.2, 1.0);
                        #ifdef CUSTOM_SPEC
                        c.rgb += float3(0.5, 0.5, 0.5);
                        #endif
                        #ifdef SHADOWS_SCREEN
                        c.rgb *= 0.8;
                        #endif
                        return c;
                    }
                    ENDHLSL
                }
            }
        }"#;
    fs::write(&shader_path, shader_src).unwrap();

    let sources = vec![(
        "Hidden/Stylized/Variants/Mobile Specular".to_string(),
        shader_path.clone(),
        Some(shader_guid.to_string()),
        shader_src.to_string(),
    )];
    let (entries, jobs) = test_compile_jobs(
        &sources,
        &BTreeMap::new(),
        GraphicsDevice::Vulkan,
        false,
        None,
    );
    let settings = Settings {
        includes: unbound_shaders::Includes {
            project: tmp.clone(),
            packages: Vec::new(),
            cg_includes: None,
        },
        unity_version: 6000071,
        cache_dir: None,
        platform_defines: Vec::new(),
        device: GraphicsDevice::Vulkan,
        opengl_shading_language: false,
    };
    let shared = SharedShaderCache::new();
    let variants = compile_jobs_parallel(&jobs, &settings, &shared, &assets_dir, Path::new(""));
    let bundle = PrecompiledShaderBundle {
        device: "Vulkan".to_string(),
        unity_version: "6000.0.71f1".to_string(),
        shaders: entries,
        variants,
        compute_kernels: Vec::new(),
    };
    let index = unbound_shaders::bundle::PrecompiledShaderIndex::from_bundle(bundle);
    let prog = &jobs[0].program;

    let spec_hit = index
        .lookup_graphics(
            "Hidden/Stylized/Variants/Mobile Specular",
            prog,
            &["SHADOWS_SCREEN".into(), "CUSTOM_SPEC".into()],
            false,
            &[],
        )
        .expect("specular variant must resolve");
    assert!(
        spec_hit.keywords.contains(&"CUSTOM_SPEC".to_string())
            && spec_hit.keywords.contains(&"SHADOWS_SCREEN".to_string()),
        "expected bundle to resolve CUSTOM_SPEC + SHADOWS_SCREEN without dropping CUSTOM_SPEC, got {:?}",
        spec_hit.keywords
    );

    let dyn_hit = index
        .lookup_graphics(
            "Hidden/Stylized/Variants/Mobile Specular",
            prog,
            &["SHADOWS_SCREEN".into(), "_USE_OFFSET_ON".into()],
            false,
            &[],
        )
        .expect("dynamic_branch variant must resolve");
    assert!(
        dyn_hit.keywords.contains(&"_USE_OFFSET_ON".to_string())
            && dyn_hit.keywords.contains(&"SHADOWS_SCREEN".to_string()),
        "expected bundle to resolve _USE_OFFSET_ON + SHADOWS_SCREEN, got {:?}",
        dyn_hit.keywords
    );

    // 5. Regression (P1 #1 + P2 #2): non-default keywords in multi-keyword sets without `_`
    //    (`#pragma multi_compile MODE_A MODE_B`, `#pragma dynamic_branch ALT_X ALT_Y`) must
    //    NOT be shadowed by the default first keyword (`MODE_A` / `ALT_X`), AND when
    //    `existing_snapshot` exceeds `MAX_ADDED_VARIANTS` (64), every custom keyword must
    //    still compile on the primary base without starvation.
    let multi_kw_path = assets_dir.join("MultiModeAndBudget.shader");
    let multi_kw_src = r#"Shader "Hidden/Stylized/MultiMode" {
            SubShader {
                Pass {
                    Tags { "LightMode" = "ForwardBase" }
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma multi_compile MODE_A MODE_B
                    #pragma dynamic_branch ALT_X ALT_Y
                    #pragma shader_feature _ S0
                    #pragma shader_feature _ S1
                    #pragma shader_feature _ S2
                    #pragma shader_feature _ S3
                    #pragma shader_feature _ S4
                    #pragma shader_feature _ S5
                    #pragma shader_feature _ S6
                    float4 vert(float4 p : POSITION) : SV_POSITION {
                        if (ALT_Y) { p.x += 1.0; }
                        return p;
                    }
                    float4 frag() : SV_Target {
                        #ifdef MODE_B
                        return float4(0, 1, 0, 1);
                        #else
                        return float4(1, 0, 0, 1);
                        #endif
                    }
                    ENDHLSL
                }
            }
        }"#;
    fs::write(&multi_kw_path, multi_kw_src).unwrap();

    // Generate 80 distinct material combinations (> 64 budget) across S0..S6.
    let mut many_mat_usage = BTreeMap::new();
    let mut mat_set = BTreeSet::new();
    for mask in 0u32..80 {
        let mut kws = Vec::new();
        for bit in 0..7 {
            if (mask & (1 << bit)) != 0 {
                kws.push(format!("S{bit}"));
            }
        }
        mat_set.insert(kws);
    }
    many_mat_usage.insert("Hidden/Stylized/MultiMode".to_string(), mat_set);

    let multi_sources = vec![(
        "Hidden/Stylized/MultiMode".to_string(),
        multi_kw_path.clone(),
        Some("33333333333333333333333333333333".to_string()),
        multi_kw_src.to_string(),
    )];
    let (multi_entries, multi_jobs) = test_compile_jobs(
        &multi_sources,
        &many_mat_usage,
        GraphicsDevice::Vulkan,
        false,
        None,
    );
    let multi_variants =
        compile_jobs_parallel(&multi_jobs, &settings, &shared, &assets_dir, Path::new(""));
    let multi_bundle = PrecompiledShaderBundle {
        device: "Vulkan".to_string(),
        unity_version: "6000.0.71f1".to_string(),
        shaders: multi_entries,
        variants: multi_variants,
        compute_kernels: Vec::new(),
    };
    let multi_index = unbound_shaders::bundle::PrecompiledShaderIndex::from_bundle(multi_bundle);
    let multi_prog = &multi_jobs[0].program;

    let mode_b_hit = multi_index
        .lookup_graphics(
            "Hidden/Stylized/MultiMode",
            multi_prog,
            &["MODE_B".into(), "ALT_X".into()],
            false,
            &[],
        )
        .expect("MODE_B + ALT_X must resolve");
    assert_eq!(
        mode_b_hit.keywords,
        vec!["ALT_X".to_string(), "MODE_B".to_string()],
        "non-first multi_compile keyword MODE_B must not be shadowed by MODE_A"
    );

    let alt_y_hit = multi_index
        .lookup_graphics(
            "Hidden/Stylized/MultiMode",
            multi_prog,
            &["MODE_A".into(), "ALT_Y".into()],
            false,
            &[],
        )
        .expect("MODE_A + ALT_Y must resolve");
    assert_eq!(
        alt_y_hit.keywords,
        vec!["ALT_Y".to_string(), "MODE_A".to_string()],
        "non-first dynamic_branch keyword ALT_Y must not be shadowed or starved"
    );

    let both_non_default = multi_index
        .lookup_graphics(
            "Hidden/Stylized/MultiMode",
            multi_prog,
            &["MODE_B".into(), "ALT_Y".into()],
            false,
            &[],
        )
        .expect("MODE_B + ALT_Y must resolve");
    assert_eq!(
        both_non_default.keywords,
        vec!["ALT_Y".to_string(), "MODE_B".to_string()],
        "combined non-default MODE_B + ALT_Y must compile on primary base even with >64 material sets"
    );

    let _ = fs::remove_dir_all(&tmp);
}

/// Writes a `.shader` file and its `.meta` with `guid` under `path`.
fn write_test_shader(path: &Path, guid: &str, source: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, source).unwrap();
    fs::write(
        PathBuf::from(format!("{}.meta", path.display())),
        format!("fileFormatVersion: 2\nguid: {guid}\n"),
    )
    .unwrap();
}

fn minimal_hlsl_pass(light_mode: Option<&str>, pragmas: &str, body_extra: &str) -> String {
    let tag_line = match light_mode {
        Some(lm) => format!(r#"Tags {{ "LightMode"="{lm}" }}"#),
        None => String::new(),
    };
    format!(
        r#"Pass {{
                {tag_line}
                HLSLPROGRAM
                #pragma vertex vert
                #pragma fragment frag
                {pragmas}
                float4 vert(float4 p : POSITION) : SV_POSITION {{ return p; }}
                float4 frag() : SV_Target {{
                    float4 c = float4(1.0, 1.0, 1.0, 1.0);
                    {body_extra}
                    return c;
                }}
                ENDHLSL
            }}"#
    )
}

fn minimal_shader(
    name: &str,
    pipeline_tag: Option<&str>,
    passes: &[String],
    fallback: Option<&str>,
) -> String {
    let sub_tag = match pipeline_tag {
        Some(p) => format!(r#"Tags {{ "RenderPipeline"="{p}" }}"#),
        None => String::new(),
    };
    let fb = match fallback {
        Some(f) => format!(r#"Fallback "{f}""#),
        None => String::new(),
    };
    format!(
        "Shader \"{name}\" {{\n  SubShader {{\n    {sub_tag}\n    {}\n  }}\n  {fb}\n}}\n",
        passes.join("\n")
    )
}

/// Builds a mock Unity 6000.0 URP project on disk with real compilable HLSL shaders for core
/// URP, URP optional subsystems, Built-in RP shaders, a dual-RP shader, and an unreferenced
/// demo shader.
fn create_mock_urp_project(
    tmp: &Path,
    urp_asset_yaml: &str,
    renderer_asset_yaml: &str,
    include_urp_package: bool,
) -> (Project, BTreeSet<PathBuf>) {
    let root = tmp.join("Project");
    let assets = root.join("Assets");
    let ps = root.join("ProjectSettings");
    let urp_pkg_root = root.join("Packages/com.unity.render-pipelines.universal");
    fs::create_dir_all(assets.join("Settings")).unwrap();
    fs::create_dir_all(assets.join("Scenes")).unwrap();
    fs::create_dir_all(assets.join("Materials")).unwrap();
    fs::create_dir_all(assets.join("Shaders")).unwrap();
    fs::create_dir_all(assets.join("UnusedDemo")).unwrap();
    fs::create_dir_all(&ps).unwrap();
    if include_urp_package {
        fs::create_dir_all(urp_pkg_root.join("Shaders")).unwrap();
    }

    // Mock URP package shaders (each with real `#pragma multi_compile` keywords referenced in
    // fragment code so variants are genuinely distinct).
    let urp_lit_fwd = minimal_hlsl_pass(
        Some("UniversalForward"),
        concat!(
            "#pragma multi_compile _ _MAIN_LIGHT_SHADOWS _MAIN_LIGHT_SHADOWS_CASCADE\n",
            "#pragma multi_compile _ _ADDITIONAL_LIGHTS _ADDITIONAL_LIGHTS_VERTEX\n",
            "#pragma multi_compile _ _SHADOWS_SOFT\n",
            "#pragma multi_compile _ _FORWARD_PLUS\n",
            "#pragma multi_compile _ _SCREEN_SPACE_OCCLUSION\n",
            "#pragma multi_compile _ _REFLECTION_PROBE_BLENDING\n",
            "#pragma multi_compile_fog\n",
            "#pragma multi_compile _ LIGHTMAP_ON\n",
        ),
        concat!(
            "#ifdef _MAIN_LIGHT_SHADOWS\n c.r *= 0.9;\n #endif\n",
            "#ifdef _MAIN_LIGHT_SHADOWS_CASCADE\n c.r *= 0.8;\n #endif\n",
            "#ifdef _ADDITIONAL_LIGHTS\n c.g *= 0.7;\n #endif\n",
            "#ifdef _SHADOWS_SOFT\n c.b *= 0.6;\n #endif\n",
            "#ifdef _FORWARD_PLUS\n c.r += 0.1;\n #endif\n",
            "#ifdef _SCREEN_SPACE_OCCLUSION\n c.g += 0.1;\n #endif\n",
            "#ifdef _REFLECTION_PROBE_BLENDING\n c.b += 0.1;\n #endif\n",
            "#ifdef FOG_LINEAR\n c.rgb *= 0.5;\n #endif\n",
            "#ifdef LIGHTMAP_ON\n c.rgb += 0.2;\n #endif\n",
        ),
    );
    let urp_lit_shadow = minimal_hlsl_pass(
        Some("ShadowCaster"),
        "#pragma multi_compile_vertex _ _CASTING_PUNCTUAL_LIGHT_SHADOW\n",
        "#ifdef _CASTING_PUNCTUAL_LIGHT_SHADOW\n c.r = 0.25;\n #endif\n",
    );
    let urp_lit_gbuffer = minimal_hlsl_pass(
        Some("UniversalGBuffer"),
        "#pragma multi_compile _ _RENDER_PASS_ENABLED\n#pragma multi_compile _ LIGHTMAP_ON\n",
        "#ifdef _RENDER_PASS_ENABLED\n c.g = 0.5;\n #endif\n",
    );
    let urp_lit_meta = minimal_hlsl_pass(Some("Meta"), "", "");
    let urp_lit_src = minimal_shader(
        "Universal Render Pipeline/Lit",
        Some("UniversalPipeline"),
        &[urp_lit_fwd, urp_lit_shadow, urp_lit_gbuffer, urp_lit_meta],
        Some("Hidden/Universal Render Pipeline/FallbackError"),
    );

    let urp_simple_src = minimal_shader(
        "Universal Render Pipeline/Simple Lit",
        Some("UniversalPipeline"),
        &[minimal_hlsl_pass(
            Some("UniversalForward"),
            "#pragma multi_compile _ _MAIN_LIGHT_SHADOWS\n#pragma multi_compile_fog\n",
            "#ifdef _MAIN_LIGHT_SHADOWS\n c.r = 0.5;\n #endif\n",
        )],
        None,
    );
    let urp_unlit_src = minimal_shader(
        "Universal Render Pipeline/Unlit",
        Some("UniversalPipeline"),
        &[minimal_hlsl_pass(
            Some("UniversalForward"),
            "#pragma multi_compile_fog\n",
            "",
        )],
        None,
    );
    let urp_blit_src = minimal_shader(
        "Hidden/Universal Render Pipeline/Blit",
        Some("UniversalPipeline"),
        &[minimal_hlsl_pass(
            None,
            "#pragma multi_compile _ _LINEAR_TO_SRGB_CONVERSION\n#pragma multi_compile _ BLIT_DECODE_HDR\n",
            "#ifdef BLIT_DECODE_HDR\n c.r = 0.3;\n #endif\n",
        )],
        None,
    );
    let urp_copy_depth_src = minimal_shader(
        "Hidden/Universal Render Pipeline/CopyDepth",
        Some("UniversalPipeline"),
        &[minimal_hlsl_pass(
            None,
            "#pragma multi_compile _ _DEPTH_MSAA_2 _DEPTH_MSAA_4 _DEPTH_MSAA_8\n#pragma multi_compile _ _OUTPUT_DEPTH\n",
            "#ifdef _DEPTH_MSAA_2\n c.r = 0.2;\n #endif\n#ifdef _DEPTH_MSAA_4\n c.r = 0.4;\n #endif\n#ifdef _DEPTH_MSAA_8\n c.r = 0.8;\n #endif\n",
        )],
        None,
    );
    let urp_fallback_err_src = minimal_shader(
        "Hidden/Universal Render Pipeline/FallbackError",
        Some("UniversalPipeline"),
        &[minimal_hlsl_pass(None, "", "")],
        None,
    );
    let urp_stencil_deferred_src = minimal_shader(
        "Hidden/Universal Render Pipeline/StencilDeferred",
        Some("UniversalPipeline"),
        &[minimal_hlsl_pass(
            None,
            concat!(
                "#pragma multi_compile _ _POINT _SPOT _DIRECTIONAL\n",
                "#pragma multi_compile _ _DEFERRED_MAIN_LIGHT\n",
                "#pragma multi_compile _ _MAIN_LIGHT_SHADOWS _MAIN_LIGHT_SHADOWS_CASCADE\n",
                "#pragma multi_compile _ _SHADOWS_SOFT\n",
                "#pragma multi_compile _ _SCREEN_SPACE_OCCLUSION\n",
                "#pragma multi_compile _ _RENDER_PASS_ENABLED\n",
            ),
            "#ifdef _DIRECTIONAL\n c.r = 0.4;\n #endif\n#ifdef _POINT\n c.g = 0.4;\n #endif\n#ifdef _SCREEN_SPACE_OCCLUSION\n c.b = 0.4;\n #endif\n",
        )],
        None,
    );
    let urp_ssao_src = minimal_shader(
        "Hidden/Universal Render Pipeline/ScreenSpaceAmbientOcclusion",
        Some("UniversalPipeline"),
        &[minimal_hlsl_pass(
            None,
            "#pragma multi_compile _INTERLEAVED_GRADIENT _BLUE_NOISE\n#pragma multi_compile _SAMPLE_COUNT_LOW _SAMPLE_COUNT_MEDIUM\n#pragma multi_compile _SOURCE_DEPTH_LOW _SOURCE_DEPTH_MEDIUM _SOURCE_DEPTH_HIGH _SOURCE_DEPTH_NORMALS\n",
            "#ifdef _BLUE_NOISE\n c.r = 0.5;\n #endif\n",
        )],
        None,
    );
    let urp_ss_shadows_src = minimal_shader(
        "Hidden/Universal Render Pipeline/ScreenSpaceShadows",
        Some("UniversalPipeline"),
        &[minimal_hlsl_pass(None, "", "")],
        None,
    );
    let urp_uber_post_src = minimal_shader(
        "Hidden/Universal Render Pipeline/UberPost",
        Some("UniversalPipeline"),
        &[minimal_hlsl_pass(
            None,
            concat!(
                "#pragma multi_compile_local _ _BLOOM_LQ _BLOOM_HQ _BLOOM_LQ_DIRT _BLOOM_HQ_DIRT\n",
                "#pragma multi_compile_local _ _HDR_GRADING _TONEMAP_ACES _TONEMAP_NEUTRAL\n",
                "#pragma multi_compile_local _ _DISTORTION\n",
                "#pragma multi_compile_local _ _CHROMATIC_ABERRATION\n",
                "#pragma multi_compile_local _ _FILM_GRAIN\n",
                "#pragma multi_compile_local _ _DITHERING\n",
                "#pragma multi_compile_local _ _LINEAR_TO_SRGB_CONVERSION\n",
                "#pragma multi_compile_local _ _USE_FAST_SRGB_LINEAR_CONVERSION\n",
            ),
            "#ifdef _BLOOM_HQ\n c.r = 0.7;\n #endif\n#ifdef _DITHERING\n c.g = 0.2;\n #endif\n",
        )],
        None,
    );
    let urp_final_post_src = minimal_shader(
        "Hidden/Universal Render Pipeline/FinalPost",
        Some("UniversalPipeline"),
        &[minimal_hlsl_pass(
            None,
            concat!(
                "#pragma multi_compile_local _ _POINT_SAMPLING _RCAS _EASU_RCAS_AND_HDR_INPUT\n",
                "#pragma multi_compile_local _ _FXAA\n",
                "#pragma multi_compile_local _ _FILM_GRAIN\n",
                "#pragma multi_compile_local _ _DITHERING\n",
                "#pragma multi_compile_local _ _LINEAR_TO_SRGB_CONVERSION\n",
                "#pragma multi_compile_local _ _ENABLE_ALPHA_OUTPUT\n",
            ),
            "#ifdef _FXAA\n c.r = 0.3;\n #endif\n#ifdef _RCAS\n c.g = 0.3;\n #endif\n",
        )],
        None,
    );
    let urp_bloom_src = minimal_shader(
        "Hidden/Universal Render Pipeline/Bloom",
        Some("UniversalPipeline"),
        &[minimal_hlsl_pass(
            None,
            "#pragma multi_compile _ _BLOOM_HQ\n#pragma multi_compile _ _ENABLE_ALPHA_OUTPUT\n",
            "#ifdef _BLOOM_HQ\n c.r = 0.8;\n #endif\n",
        )],
        None,
    );
    let urp_gaussian_dof_src = minimal_shader(
        "Hidden/Universal Render Pipeline/GaussianDepthOfField",
        Some("UniversalPipeline"),
        &[minimal_hlsl_pass(
            None,
            "#pragma multi_compile _ _HIGH_QUALITY_SAMPLING\n",
            "",
        )],
        None,
    );
    let urp_bokeh_dof_src = minimal_shader(
        "Hidden/Universal Render Pipeline/BokehDepthOfField",
        Some("UniversalPipeline"),
        &[minimal_hlsl_pass(
            None,
            "#pragma multi_compile _ _ENABLE_ALPHA_OUTPUT\n",
            "",
        )],
        None,
    );
    let urp_camera_motion_vectors_src = minimal_shader(
        "Hidden/Universal Render Pipeline/CameraMotionVectors",
        Some("UniversalPipeline"),
        &[minimal_hlsl_pass(None, "", "")],
        None,
    );
    let urp_taa_src = minimal_shader(
        "Hidden/Universal Render Pipeline/TemporalAA",
        Some("UniversalPipeline"),
        &[minimal_hlsl_pass(
            None,
            "#pragma multi_compile _ _ENABLE_ALPHA_OUTPUT\n",
            "",
        )],
        None,
    );
    let urp_terrain_src = minimal_shader(
        "Universal Render Pipeline/Terrain/Lit",
        Some("UniversalPipeline"),
        &[minimal_hlsl_pass(
            Some("UniversalForward"),
            "#pragma multi_compile _ _NORMALMAP\n#pragma multi_compile _ _ALPHATEST_ON\n#pragma multi_compile _ _MAIN_LIGHT_SHADOWS\n",
            "#ifdef _NORMALMAP\n c.g = 0.6;\n #endif\n",
        )],
        None,
    );
    let urp_sprite2d_src = minimal_shader(
        "Universal Render Pipeline/2D/Sprite-Lit-Default",
        Some("UniversalPipeline"),
        &[minimal_hlsl_pass(
            Some("Universal2D"),
            "#pragma multi_compile _ USE_SHAPE_LIGHT_TYPE_0\n#pragma multi_compile _ USE_SHAPE_LIGHT_TYPE_1\n",
            "#ifdef USE_SHAPE_LIGHT_TYPE_0\n c.r = 0.6;\n #endif\n",
        )],
        None,
    );
    let urp_light2d_src = minimal_shader(
        "Hidden/Light2D",
        Some("UniversalPipeline"),
        &[minimal_hlsl_pass(
            None,
            "#pragma multi_compile _ USE_SHAPE_LIGHT_TYPE_0 USE_SHAPE_LIGHT_TYPE_1 USE_SHAPE_LIGHT_TYPE_2 USE_SHAPE_LIGHT_TYPE_3\n#pragma multi_compile _ USE_ADDITIVE_BLENDING\n#pragma multi_compile _ USE_SHADOW_MAP\n#pragma multi_compile _ USE_NORMAL_MAP\n",
            "#ifdef USE_SHADOW_MAP\n c.b = 0.6;\n #endif\n",
        )],
        None,
    );

    if include_urp_package {
        write_test_shader(
            &urp_pkg_root.join("Shaders/Lit.shader"),
            "11111111111111111111111111111101",
            &urp_lit_src,
        );
        write_test_shader(
            &urp_pkg_root.join("Shaders/SimpleLit.shader"),
            "11111111111111111111111111111102",
            &urp_simple_src,
        );
        write_test_shader(
            &urp_pkg_root.join("Shaders/Unlit.shader"),
            "11111111111111111111111111111103",
            &urp_unlit_src,
        );
        write_test_shader(
            &urp_pkg_root.join("Shaders/Blit.shader"),
            "11111111111111111111111111111104",
            &urp_blit_src,
        );
        write_test_shader(
            &urp_pkg_root.join("Shaders/CopyDepth.shader"),
            "11111111111111111111111111111105",
            &urp_copy_depth_src,
        );
        write_test_shader(
            &urp_pkg_root.join("Shaders/FallbackError.shader"),
            "11111111111111111111111111111106",
            &urp_fallback_err_src,
        );
        write_test_shader(
            &urp_pkg_root.join("Shaders/StencilDeferred.shader"),
            "11111111111111111111111111111107",
            &urp_stencil_deferred_src,
        );
        write_test_shader(
            &urp_pkg_root.join("Shaders/SSAO.shader"),
            "11111111111111111111111111111108",
            &urp_ssao_src,
        );
        write_test_shader(
            &urp_pkg_root.join("Shaders/ScreenSpaceShadows.shader"),
            "11111111111111111111111111111109",
            &urp_ss_shadows_src,
        );
        write_test_shader(
            &urp_pkg_root.join("Shaders/UberPost.shader"),
            "11111111111111111111111111111110",
            &urp_uber_post_src,
        );
        write_test_shader(
            &urp_pkg_root.join("Shaders/FinalPost.shader"),
            "11111111111111111111111111111115",
            &urp_final_post_src,
        );
        write_test_shader(
            &urp_pkg_root.join("Shaders/Bloom.shader"),
            "11111111111111111111111111111116",
            &urp_bloom_src,
        );
        write_test_shader(
            &urp_pkg_root.join("Shaders/GaussianDOF.shader"),
            "11111111111111111111111111111117",
            &urp_gaussian_dof_src,
        );
        write_test_shader(
            &urp_pkg_root.join("Shaders/BokehDOF.shader"),
            "11111111111111111111111111111111",
            &urp_bokeh_dof_src,
        );
        write_test_shader(
            &urp_pkg_root.join("Shaders/CameraMotionVectors.shader"),
            "11111111111111111111111111111118",
            &urp_camera_motion_vectors_src,
        );
        write_test_shader(
            &urp_pkg_root.join("Shaders/TemporalAA.shader"),
            "11111111111111111111111111111119",
            &urp_taa_src,
        );
        write_test_shader(
            &urp_pkg_root.join("Shaders/TerrainLit.shader"),
            "11111111111111111111111111111112",
            &urp_terrain_src,
        );
        write_test_shader(
            &urp_pkg_root.join("Shaders/Sprite2DLit.shader"),
            "11111111111111111111111111111113",
            &urp_sprite2d_src,
        );
        write_test_shader(
            &urp_pkg_root.join("Shaders/Light2D.shader"),
            "11111111111111111111111111111114",
            &urp_light2d_src,
        );
    }

    // Mock Built-in RP shaders in a sibling package (so they're in `ShaderIndex` like Unity's
    // built-in shader roots, without being in `Assets/`).
    let builtin_pkg_root = root.join("Packages/com.mock.builtin-shaders");
    fs::create_dir_all(builtin_pkg_root.join("Shaders")).unwrap();
    write_test_shader(
        &builtin_pkg_root.join("Shaders/Standard.shader"),
        "22222222222222222222222222222201",
        &minimal_shader(
            "Standard",
            None,
            &[minimal_hlsl_pass(
                Some("ForwardBase"),
                "#pragma multi_compile _ DIRECTIONAL\n#pragma multi_compile _ SHADOWS_SCREEN\n#pragma multi_compile_fog\n",
                "#ifdef DIRECTIONAL\n c.r = 0.5;\n #endif\n",
            )],
            Some("Legacy Shaders/Diffuse"),
        ),
    );
    write_test_shader(
        &builtin_pkg_root.join("Shaders/InternalDeferred.shader"),
        "22222222222222222222222222222202",
        &minimal_shader(
            "Hidden/Internal-DeferredShading",
            None,
            &[minimal_hlsl_pass(
                None,
                "#pragma multi_compile _ UNITY_HDR_ON\n#pragma multi_compile _ DIRECTIONAL POINT SPOT\n",
                "#ifdef UNITY_HDR_ON\n c.g = 0.5;\n #endif\n",
            )],
            None,
        ),
    );
    write_test_shader(
        &builtin_pkg_root.join("Shaders/LegacyDiffuse.shader"),
        "22222222222222222222222222222203",
        &minimal_shader(
            "Legacy Shaders/Diffuse",
            None,
            &[minimal_hlsl_pass(
                Some("ForwardBase"),
                "#pragma multi_compile _ DIRECTIONAL\n",
                "",
            )],
            None,
        ),
    );
    write_test_shader(
        &builtin_pkg_root.join("Shaders/UIDefault.shader"),
        "22222222222222222222222222222204",
        &minimal_shader(
            "UI/Default",
            None,
            &[minimal_hlsl_pass(
                None,
                "#pragma multi_compile _ UNITY_UI_CLIP_RECT\n#pragma multi_compile _ UNITY_UI_ALPHACLIP\n#pragma multi_compile_fog\n",
                "#ifdef UNITY_UI_CLIP_RECT\n c.a *= 0.5;\n #endif\n",
            )],
            None,
        ),
    );
    write_test_shader(
        &builtin_pkg_root.join("Shaders/BlitCopy.shader"),
        "22222222222222222222222222222205",
        &minimal_shader(
            "Hidden/BlitCopy",
            None,
            &[minimal_hlsl_pass(None, "", "")],
            None,
        ),
    );

    // Dual-RP project shader: has BOTH a URP SubShader AND an untagged Built-in fallback
    // SubShader + `Fallback "Legacy Shaders/Diffuse"`.
    let dual_rp_src = format!(
        "Shader \"Custom/DualRP\" {{\n\
             SubShader {{\n  Tags {{ \"RenderPipeline\"=\"UniversalPipeline\" }}\n  {}\n}}\n\
             SubShader {{\n  {}\n}}\n\
             Fallback \"Legacy Shaders/Diffuse\"\n}}\n",
        minimal_hlsl_pass(
            Some("UniversalForward"),
            "#pragma multi_compile _ _MAIN_LIGHT_SHADOWS\n#pragma multi_compile _ _CUSTOM_TINT\n",
            "#ifdef _CUSTOM_TINT\n c.r = 0.2;\n #endif\n",
        ),
        minimal_hlsl_pass(
            Some("ForwardBase"),
            "#pragma multi_compile _ DIRECTIONAL\n#pragma multi_compile _ SHADOWS_SCREEN\n",
            "#ifdef DIRECTIONAL\n c.b = 0.2;\n #endif\n",
        ),
    );
    let dual_rp_path = assets.join("Shaders/DualRP.shader");
    write_test_shader(
        &dual_rp_path,
        "33333333333333333333333333333301",
        &dual_rp_src,
    );

    // Unreferenced AssetStore/demo shader + material (NOT in `reachable_files`).
    let demo_shader_path = assets.join("UnusedDemo/Demo.shader");
    write_test_shader(
        &demo_shader_path,
        "33333333333333333333333333333302",
        &minimal_shader(
            "Custom/UnusedDemo",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(Some("UniversalForward"), "", "")],
            None,
        ),
    );
    let demo_mat_path = assets.join("UnusedDemo/Demo.mat");
    fs::write(
            &demo_mat_path,
            "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: Demo\n  m_Shader: {fileID: 4800000, guid: 33333333333333333333333333333302, type: 3}\n",
        )
        .unwrap();

    // Reachable materials (`Hero.mat` -> `Custom/DualRP`, `UrpLit.mat` -> `URP/Lit`).
    let hero_mat_path = assets.join("Materials/Hero.mat");
    fs::write(
            &hero_mat_path,
            "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: Hero\n  m_Shader: {fileID: 4800000, guid: 33333333333333333333333333333301, type: 3}\n  m_ValidKeywords: [_CUSTOM_TINT]\n",
        )
        .unwrap();
    let urp_lit_mat_path = assets.join("Materials/UrpLit.mat");
    fs::write(
            &urp_lit_mat_path,
            "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: UrpLit\n  m_Shader: {fileID: 4800000, guid: 11111111111111111111111111111101, type: 3}\n",
        )
        .unwrap();

    // Reachable scene with fog=0, post-processing=0, no lightmaps, no terrain.
    let scene_path = assets.join("Scenes/Main.unity");
    fs::write(
            &scene_path,
            "%YAML 1.1\n--- !u!104 &2\nRenderSettings:\n  m_Fog: 0\n  m_LightingDataAsset: {fileID: 0}\n--- !u!114 &10\nMonoBehaviour:\n  m_RenderPostProcessing: 0\n  m_Antialiasing: 0\n",
        )
        .unwrap();

    // URP pipeline + renderer assets + GlobalSettings (referencing StencilDeferred &
    // DefaultVolumeProfile to verify config-asset filtering).
    let urp_asset_path = assets.join("Settings/TestURP.asset");
    fs::write(&urp_asset_path, urp_asset_yaml).unwrap();
    fs::write(
        assets.join("Settings/TestURP.asset.meta"),
        "fileFormatVersion: 2\nguid: 44444444444444444444444444444401\n",
    )
    .unwrap();
    let renderer_asset_path = assets.join("Settings/TestRenderer.asset");
    fs::write(&renderer_asset_path, renderer_asset_yaml).unwrap();
    fs::write(
        assets.join("Settings/TestRenderer.asset.meta"),
        "fileFormatVersion: 2\nguid: 44444444444444444444444444444402\n",
    )
    .unwrap();
    let global_settings_path = assets.join("Settings/UniversalRenderPipelineGlobalSettings.asset");
    fs::write(
            &global_settings_path,
            "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: UniversalRenderPipelineGlobalSettings\n  m_SettingsList:\n    - m_StencilDeferred: {fileID: 4800000, guid: 11111111111111111111111111111107, type: 3}\n    - m_VolumeProfile: {fileID: 11400000, guid: 99999999999999999999999999999999, type: 2}\n",
        )
        .unwrap();

    let gs_path = ps.join("GraphicsSettings.asset");
    let custom_rp = if include_urp_package {
        "{fileID: 11400000, guid: 44444444444444444444444444444401, type: 2}"
    } else {
        "{fileID: 0}"
    };
    fs::write(
            &gs_path,
            format!(
                "%YAML 1.1\n--- !u!30 &1\nGraphicsSettings:\n  m_AlwaysIncludedShaders: []\n  m_PreloadedShaders: []\n  m_CustomRenderPipeline: {custom_rp}\n"
            ),
        )
        .unwrap();
    let qs_path = ps.join("QualitySettings.asset");
    fs::write(
            &qs_path,
            format!(
                "%YAML 1.1\n--- !u!47 &1\nQualitySettings:\n  m_CurrentQuality: 0\n  m_PerPlatformDefaultQuality:\n    Android: 0\n  m_QualitySettings:\n  - name: Mobile\n    customRenderPipeline: {custom_rp}\n"
            ),
        )
        .unwrap();

    let version = unbound_compat::UnityVersion::new(6000, 0, 71);
    let mut packages = vec![unbound_project::Package {
        name: "com.mock.builtin-shaders".into(),
        version: "1.0.0".into(),
        source: unbound_project::PackageSource::Local,
        root: builtin_pkg_root,
        testable: false,
        replaces: None,
        replaced_requested_version: None,
        compat_version: None,
        compat: None,
    }];
    if include_urp_package {
        packages.push(unbound_project::Package {
            name: "com.unity.render-pipelines.universal".into(),
            version: "17.0.3".into(),
            source: unbound_project::PackageSource::Registry,
            root: urp_pkg_root,
            testable: false,
            replaces: None,
            replaced_requested_version: None,
            compat_version: None,
            compat: None,
        });
    }

    let project = Project {
        root: root.clone(),
        assets: assets.clone(),
        packages_root: root.clone(),
        library_redirect: None,
        open_options: unbound_project::OpenOptions::default(),
        version,
        profile: unbound_compat::Profile::for_version(version).unwrap(),
        install: unbound_project::UnityInstall {
            data: tmp.join("missing-install/Data"),
            version,
        },
        settings: unbound_project::Settings::default(),
        packages,
        missing_packages: Vec::new(),
        inexact_packages: Vec::new(),
        package_policy: unbound_project::PackagePolicy::default(),
        unreplaced_unity_packages: Vec::new(),
        package_version_upgrades: Vec::new(),
        replaced_package_aliases: BTreeMap::new(),
        package_feature_lock: Default::default(),
    };

    let mut reachable = BTreeSet::new();
    reachable.insert(scene_path);
    reachable.insert(hero_mat_path);
    reachable.insert(urp_lit_mat_path);
    reachable.insert(urp_asset_path);
    reachable.insert(renderer_asset_path);
    reachable.insert(global_settings_path);
    reachable.insert(gs_path);
    reachable.insert(qs_path);
    // Simulate `build_android.rs` `seed_shaders: true` putting all `.shader` paths into
    // `reachable_files`: `Demo.shader` being in `reachable_files` must NOT force it into
    // the compiled bundle when no reachable material/asset references it.
    reachable.insert(dual_rp_path);
    reachable.insert(demo_shader_path);

    (project, reachable)
}

const FORWARD_ONLY_URP_YAML: &str = "\
%YAML 1.1
--- !u!114 &11400000
MonoBehaviour:
  m_Name: ForwardURP
  m_RendererDataList:
  - {fileID: 11400000, guid: 44444444444444444444444444444402, type: 2}
  m_RendererType: 1
  m_MainLightShadowsSupported: 0
  m_AdditionalLightsRenderingMode: 0
  m_AdditionalLightShadowsSupported: 0
  m_SoftShadowsSupported: 0
  m_SupportsHDR: 0
  m_MSAA: 1
  m_RenderScale: 1
  m_UpscalingFilter: 0
  m_ReflectionProbeBlending: 0
  m_ReflectionProbeBoxProjection: 0
  m_SupportScreenSpaceLensFlare: 0
  m_SupportDataDrivenLensFlare: 0
";

const FORWARD_ONLY_RENDERER_YAML: &str = "\
%YAML 1.1
--- !u!114 &11400000
MonoBehaviour:
  m_Name: ForwardRenderer
  m_RenderingMode: 0
  m_RendererFeatures: []
  debugShaders:
    m_DebugStencil: {fileID: 4800000, guid: 11111111111111111111111111111107, type: 3}
";

#[test]
fn urp_forward_only_stripping_eliminates_unused_subsystems_builtin_and_unreachable_shaders() {
    let tmp = std::env::temp_dir().join(format!(
        "unbound_urp_forward_strip_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = fs::remove_dir_all(&tmp);

    let (project, reachable) = create_mock_urp_project(
        &tmp,
        FORWARD_ONLY_URP_YAML,
        FORWARD_ONLY_RENDERER_YAML,
        true,
    );

    let stripped_path = tmp.join("stripped.ushader");
    let stripped_summary = precompile_project_shaders(
        &project,
        &PrecompileTarget {
            target_name: "Android",
            device: GraphicsDevice::Vulkan,
            extra_shader_files: Vec::new(),
            reachable_files: Some(reachable),
        },
        &stripped_path,
    )
    .expect("stripped precompile");
    let stripped_bytes = fs::read(&stripped_path).unwrap();
    let stripped_bundle = PrecompiledShaderBundle::decode(&stripped_bytes).unwrap();
    let stripped_names: BTreeSet<&str> = stripped_bundle
        .shaders
        .iter()
        .map(|s| s.name.as_str())
        .collect();

    // 1. Disabled URP subsystems, Built-in-only shaders, and unreferenced Assets shaders must
    //    all be stripped.
    for must_strip in [
        "Hidden/Universal Render Pipeline/StencilDeferred",
        "Hidden/Universal Render Pipeline/ScreenSpaceAmbientOcclusion",
        "Hidden/Universal Render Pipeline/ScreenSpaceShadows",
        "Hidden/Universal Render Pipeline/Bloom",
        "Hidden/Universal Render Pipeline/GaussianDepthOfField",
        "Hidden/Universal Render Pipeline/BokehDepthOfField",
        "Hidden/Universal Render Pipeline/CameraMotionVectors",
        "Hidden/Universal Render Pipeline/TemporalAA",
        "Universal Render Pipeline/Terrain/Lit",
        "Universal Render Pipeline/2D/Sprite-Lit-Default",
        "Hidden/Light2D",
        "Standard",
        "Hidden/Internal-DeferredShading",
        "Legacy Shaders/Diffuse",
        "Custom/UnusedDemo",
    ] {
        assert!(
            !stripped_names.contains(must_strip),
            "expected `{must_strip}` to be stripped on Forward-only 3D URP fixture; got {stripped_names:?}"
        );
    }

    // 2. Reachable & core shaders (including `UberPost` and `FinalPost`, which URP always uses
    //    for intermediate-RT -> final-target blits even when `m_RenderPostProcessing == 0`)
    //    must remain present.
    for must_keep in [
        "Universal Render Pipeline/Lit",
        "Universal Render Pipeline/Simple Lit",
        "Universal Render Pipeline/Unlit",
        "Hidden/Universal Render Pipeline/Blit",
        "Hidden/Universal Render Pipeline/CopyDepth",
        "Hidden/Universal Render Pipeline/UberPost",
        "Hidden/Universal Render Pipeline/FinalPost",
        "Hidden/Universal Render Pipeline/FallbackError",
        "UI/Default",
        "Hidden/BlitCopy",
        "Custom/DualRP",
    ] {
        assert!(
            stripped_names.contains(must_keep),
            "expected `{must_keep}` to be kept; got {stripped_names:?}"
        );
    }

    // 2b. With `m_RenderPostProcessing == 0`, `UberPost` must retain its passthrough/no-stack
    //     variants (`[]`, `_DITHERING`, `_USE_FAST_SRGB_LINEAR_CONVERSION`,
    //     `_LINEAR_TO_SRGB_CONVERSION`) while stripping all heavy post-processing keyword
    //     variants (`_BLOOM_*`, `_TONEMAP_*`, `_HDR_GRADING`, `_DISTORTION`).
    let uber_variants: Vec<&PrecompiledVariant> = stripped_bundle
        .variants
        .iter()
        .filter(|v| v.shader_name == "Hidden/Universal Render Pipeline/UberPost")
        .collect();
    assert!(
        uber_variants.iter().any(|v| v.keywords.is_empty()),
        "UberPost must keep base passthrough variant when m_RenderPostProcessing == 0"
    );
    assert!(
        uber_variants
            .iter()
            .any(|v| v.keywords == vec!["_DITHERING".to_string()]),
        "UberPost must keep _DITHERING passthrough variant when m_RenderPostProcessing == 0"
    );
    assert!(
        uber_variants
            .iter()
            .any(|v| v.keywords == vec!["_USE_FAST_SRGB_LINEAR_CONVERSION".to_string()]),
        "UberPost must keep _USE_FAST_SRGB_LINEAR_CONVERSION passthrough variant"
    );
    assert!(
        uber_variants
            .iter()
            .any(|v| v.keywords == vec!["_LINEAR_TO_SRGB_CONVERSION".to_string()]),
        "UberPost must keep _LINEAR_TO_SRGB_CONVERSION passthrough variant"
    );
    assert!(
        uber_variants.iter().any(|v| {
            v.keywords
                == vec![
                    "_LINEAR_TO_SRGB_CONVERSION".to_string(),
                    "_USE_FAST_SRGB_LINEAR_CONVERSION".to_string(),
                ]
        }),
        "UberPost must keep combined _LINEAR_TO_SRGB_CONVERSION + _USE_FAST_SRGB_LINEAR_CONVERSION passthrough variant"
    );
    for heavy_kw in [
        "_BLOOM_LQ",
        "_BLOOM_HQ",
        "_BLOOM_LQ_DIRT",
        "_BLOOM_HQ_DIRT",
        "_CHROMATIC_ABERRATION",
        "_FILM_GRAIN",
        "_HDR_GRADING",
        "_TONEMAP_ACES",
        "_TONEMAP_NEUTRAL",
        "_DISTORTION",
    ] {
        assert!(
            uber_variants
                .iter()
                .all(|v| !v.keywords.iter().any(|k| k == heavy_kw)),
            "UberPost must strip heavy post-processing keyword `{heavy_kw}` when m_RenderPostProcessing == 0"
        );
    }

    // 2c. `FinalPost` must retain its base/dither/alpha/sRGB variants while stripping FXAA,
    //     RCAS, FilmGrain, and PointSampling when disabled.
    let final_variants: Vec<&PrecompiledVariant> = stripped_bundle
        .variants
        .iter()
        .filter(|v| v.shader_name == "Hidden/Universal Render Pipeline/FinalPost")
        .collect();
    assert!(
        final_variants.iter().any(|v| v.keywords.is_empty()),
        "FinalPost must keep base variant"
    );
    assert!(
        final_variants
            .iter()
            .any(|v| v.keywords == vec!["_ENABLE_ALPHA_OUTPUT".to_string()]),
        "FinalPost must keep _ENABLE_ALPHA_OUTPUT variant"
    );
    for disabled_kw in ["_FXAA", "_RCAS", "_FILM_GRAIN", "_POINT_SAMPLING"] {
        assert!(
            final_variants
                .iter()
                .all(|v| !v.keywords.iter().any(|k| k == disabled_kw)),
            "FinalPost must strip disabled keyword `{disabled_kw}` on Forward-only fixture"
        );
    }

    // 3. Dual-RP shader compiled ONLY its URP `UniversalForward` pass (never Built-in
    //    `ForwardBase`), with its material keyword `_CUSTOM_TINT` preserved.
    let dual_variants: Vec<&PrecompiledVariant> = stripped_bundle
        .variants
        .iter()
        .filter(|v| v.shader_name == "Custom/DualRP")
        .collect();
    assert!(!dual_variants.is_empty());
    assert!(
        dual_variants
            .iter()
            .all(|v| !v.program_key.ends_with(":forwardbase")
                && !v
                    .keywords
                    .iter()
                    .any(|k| k == "DIRECTIONAL" || k == "SHADOWS_SCREEN")),
        "dual-RP shader must not compile Built-in ForwardBase SubShader under URP: {dual_variants:?}"
    );
    assert!(
        dual_variants
            .iter()
            .any(|v| v.keywords == vec!["_CUSTOM_TINT".to_string()]),
        "reachable Hero.mat `_CUSTOM_TINT` keyword must be preserved on Custom/DualRP"
    );

    // 4. `Universal Render Pipeline/Lit` must skip ShadowCaster, UniversalGBuffer, Meta,
    //    shadows, additional lights, soft shadows, fog, and lightmaps.
    let lit_variants: Vec<&PrecompiledVariant> = stripped_bundle
        .variants
        .iter()
        .filter(|v| v.shader_name == "Universal Render Pipeline/Lit")
        .collect();
    assert_eq!(
        lit_variants.len(),
        1,
        "Forward-only shadowless/fogless/lightmapless URP/Lit should compile only the base variant, got: {:?}",
        lit_variants
            .iter()
            .map(|v| (&v.program_key, &v.keywords))
            .collect::<Vec<_>>()
    );
    assert!(lit_variants[0].keywords.is_empty());

    // 5. `CopyDepth` must not emit `_DEPTH_MSAA_*` when `m_MSAA: 1`.
    let copy_depth_variants: Vec<&PrecompiledVariant> = stripped_bundle
        .variants
        .iter()
        .filter(|v| v.shader_name == "Hidden/Universal Render Pipeline/CopyDepth")
        .collect();
    assert!(
        copy_depth_variants
            .iter()
            .all(|v| !v.keywords.iter().any(|k| k.starts_with("_DEPTH_MSAA_"))),
        "CopyDepth must strip MSAA variants when m_MSAA == 1"
    );

    // 6. Compare against unparsed/unfiltered baseline on the exact same project (simulating
    //    unparsed URP profile + unfiltered project scan).
    let tmp_base = tmp.join("baseline");
    let (base_project, _) = create_mock_urp_project(
        &tmp_base,
        "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: Unparsed\n",
        "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: UnparsedRenderer\n",
        true,
    );
    let base_path = tmp.join("baseline.ushader");
    let base_summary = precompile_project_shaders(
        &base_project,
        &PrecompileTarget {
            target_name: "Android",
            device: GraphicsDevice::Vulkan,
            extra_shader_files: Vec::new(),
            reachable_files: None,
        },
        &base_path,
    )
    .expect("baseline precompile");

    let reduction_pct =
        100.0 * (1.0 - (stripped_summary.variant_count as f64 / base_summary.variant_count as f64));
    println!(
        "URP Forward-only fixture: shaders {} -> {}, variants {} -> {} ({:.1}% drop), bundle {} B -> {} B ({:.1}% drop)",
        base_summary.shader_count,
        stripped_summary.shader_count,
        base_summary.variant_count,
        stripped_summary.variant_count,
        reduction_pct,
        base_summary.bundle_bytes,
        stripped_summary.bundle_bytes,
        100.0 * (1.0 - (stripped_summary.bundle_bytes as f64 / base_summary.bundle_bytes as f64)),
    );
    assert!(
        reduction_pct >= 65.0,
        "expected >= 65% variant reduction on Forward-only 3D URP fixture, got {:.1}% ({} -> {} variants, {} -> {} bytes, {} -> {} shaders)",
        reduction_pct,
        base_summary.variant_count,
        stripped_summary.variant_count,
        base_summary.bundle_bytes,
        stripped_summary.bundle_bytes,
        base_summary.shader_count,
        stripped_summary.shader_count,
    );
    assert!(
        stripped_summary.bundle_bytes < base_summary.bundle_bytes,
        "expected stripped bundle ({} B) to be smaller than baseline ({} B)",
        stripped_summary.bundle_bytes,
        base_summary.bundle_bytes
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn urp_feature_positive_controls_preserve_deferred_ssao_2d_shadows_and_unparsed_fallback() {
    let tmp = std::env::temp_dir().join(format!(
        "unbound_urp_pos_controls_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = fs::remove_dir_all(&tmp);

    // Control 1: Deferred (`m_RenderingMode: 1`) preserves `StencilDeferred` and GBuffer pass.
    {
        let dir = tmp.join("deferred");
        let renderer_yaml = "\
%YAML 1.1
--- !u!114 &11400000
MonoBehaviour:
  m_Name: DeferredRenderer
  m_RenderingMode: 1
  m_RendererFeatures: []
";
        let (proj, reach) =
            create_mock_urp_project(&dir, FORWARD_ONLY_URP_YAML, renderer_yaml, true);
        let out = dir.join("out.ushader");
        precompile_project_shaders(
            &proj,
            &PrecompileTarget {
                target_name: "Android",
                device: GraphicsDevice::Vulkan,
                extra_shader_files: Vec::new(),
                reachable_files: Some(reach),
            },
            &out,
        )
        .unwrap();
        let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
        assert!(
            bundle
                .shaders
                .iter()
                .any(|s| s.name == "Hidden/Universal Render Pipeline/StencilDeferred"),
            "Deferred control must preserve StencilDeferred"
        );
        assert!(
            bundle
                .variants
                .iter()
                .any(|v| v.shader_name == "Universal Render Pipeline/Lit"
                    && v.program_key.ends_with(":universalgbuffer")),
            "Deferred control must preserve UniversalGBuffer pass on URP/Lit"
        );
    }

    // Control 2: SSAO renderer feature preserves SSAO shader and `_SCREEN_SPACE_OCCLUSION`.
    {
        let dir = tmp.join("ssao");
        let renderer_yaml = format!(
            "\
%YAML 1.1
--- !u!114 &11400000
MonoBehaviour:
  m_Name: ForwardRenderer
  m_RenderingMode: 0
  m_RendererFeatures:
  - {{fileID: 11400000, guid: {UNITY_URP_SSAO_SCRIPT_GUID}, type: 3}}
"
        );
        let (proj, reach) =
            create_mock_urp_project(&dir, FORWARD_ONLY_URP_YAML, &renderer_yaml, true);
        let out = dir.join("out.ushader");
        precompile_project_shaders(
            &proj,
            &PrecompileTarget {
                target_name: "Android",
                device: GraphicsDevice::Vulkan,
                extra_shader_files: Vec::new(),
                reachable_files: Some(reach),
            },
            &out,
        )
        .unwrap();
        let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
        assert!(
            bundle
                .shaders
                .iter()
                .any(|s| s.name == "Hidden/Universal Render Pipeline/ScreenSpaceAmbientOcclusion"),
            "SSAO control must preserve ScreenSpaceAmbientOcclusion"
        );
        assert!(
            bundle.variants.iter().any(|v| {
                v.shader_name == "Universal Render Pipeline/Lit"
                    && v.keywords.iter().any(|k| k == "_SCREEN_SPACE_OCCLUSION")
            }),
            "SSAO control must preserve _SCREEN_SPACE_OCCLUSION variant on URP/Lit"
        );
    }

    // Control 3: 2D Renderer via Unity 6000.0 `m_RendererType: 1` + `Renderer2DData`
    // (`m_LightBlendStyles:`) preserves `Hidden/Light2D`, `2D/Sprite-Lit-Default`, and
    // `Universal2D` variants.
    {
        let dir = tmp.join("urp2d");
        let renderer_2d_yaml = "\
%YAML 1.1
--- !u!114 &11400000
MonoBehaviour:
  m_Name: Renderer2D
  m_LightBlendStyles:
  - name: Multiply
";
        let (proj, reach) =
            create_mock_urp_project(&dir, FORWARD_ONLY_URP_YAML, renderer_2d_yaml, true);
        let out = dir.join("out.ushader");
        precompile_project_shaders(
            &proj,
            &PrecompileTarget {
                target_name: "Android",
                device: GraphicsDevice::Vulkan,
                extra_shader_files: Vec::new(),
                reachable_files: Some(reach),
            },
            &out,
        )
        .unwrap();
        let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
        assert!(
            bundle.shaders.iter().any(|s| s.name == "Hidden/Light2D"),
            "2D Renderer control must preserve Hidden/Light2D"
        );
        assert!(
            bundle
                .shaders
                .iter()
                .any(|s| s.name == "Universal Render Pipeline/2D/Sprite-Lit-Default"),
            "2D Renderer control must preserve 2D/Sprite-Lit-Default"
        );
        assert!(
            bundle.variants.iter().any(|v| {
                v.shader_name == "Universal Render Pipeline/2D/Sprite-Lit-Default"
                    && v.keywords.iter().any(|k| k == "USE_SHAPE_LIGHT_TYPE_0")
            }),
            "2D Renderer control must preserve Universal2D shape-light variants"
        );
    }

    // Control 4: Main-light shadows (`m_MainLightShadowsSupported: 1`, `m_SoftShadowsSupported: 1`)
    // preserves `ScreenSpaceShadows`, `ShadowCaster` pass, and shadow variants.
    {
        let dir = tmp.join("shadows");
        let shadows_urp_yaml = FORWARD_ONLY_URP_YAML
            .replace(
                "m_MainLightShadowsSupported: 0",
                "m_MainLightShadowsSupported: 1",
            )
            .replace("m_SoftShadowsSupported: 0", "m_SoftShadowsSupported: 1");
        let (proj, reach) =
            create_mock_urp_project(&dir, &shadows_urp_yaml, FORWARD_ONLY_RENDERER_YAML, true);
        let out = dir.join("out.ushader");
        precompile_project_shaders(
            &proj,
            &PrecompileTarget {
                target_name: "Android",
                device: GraphicsDevice::Vulkan,
                extra_shader_files: Vec::new(),
                reachable_files: Some(reach),
            },
            &out,
        )
        .unwrap();
        let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
        assert!(
            bundle
                .shaders
                .iter()
                .any(|s| s.name == "Hidden/Universal Render Pipeline/ScreenSpaceShadows"),
            "Shadows control must preserve ScreenSpaceShadows"
        );
        assert!(
            bundle
                .variants
                .iter()
                .any(|v| v.shader_name == "Universal Render Pipeline/Lit"
                    && v.program_key.ends_with(":shadowcaster")),
            "Shadows control must preserve ShadowCaster pass"
        );
        assert!(
            bundle.variants.iter().any(|v| {
                v.shader_name == "Universal Render Pipeline/Lit"
                    && v.keywords
                        .iter()
                        .any(|k| k == "_MAIN_LIGHT_SHADOWS_CASCADE")
                    && v.keywords.iter().any(|k| k == "_SHADOWS_SOFT")
            }),
            "Shadows control must preserve _MAIN_LIGHT_SHADOWS_CASCADE + _SHADOWS_SOFT variants"
        );
    }

    // Control 5: Missing/unresolvable URP asset falls back conservatively (`parsed == false`),
    // and missing scene reachability (`scene_signals_scanned == false`) conservatively retains
    // scene-gated URP subsystems too.
    {
        let dir = tmp.join("unparsed_fallback");
        let (proj, mut reach) = create_mock_urp_project(
            &dir,
            "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: Empty\n",
            "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: EmptyR\n",
            true,
        );
        let out = dir.join("out.ushader");
        precompile_project_shaders(
            &proj,
            &PrecompileTarget {
                target_name: "Android",
                device: GraphicsDevice::Vulkan,
                extra_shader_files: Vec::new(),
                reachable_files: Some(reach.clone()),
            },
            &out,
        )
        .unwrap();
        let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
        for expected in [
            "Hidden/Universal Render Pipeline/StencilDeferred",
            "Hidden/Universal Render Pipeline/ScreenSpaceAmbientOcclusion",
            "Hidden/Universal Render Pipeline/ScreenSpaceShadows",
            "Hidden/Light2D",
            "Universal Render Pipeline/2D/Sprite-Lit-Default",
        ] {
            assert!(
                bundle.shaders.iter().any(|s| s.name == expected),
                "unparsed URP profile fallback must conservatively keep `{expected}`"
            );
        }

        // Without any scanned scene (`scene_signals_scanned == false`), scene-gated URP
        // subsystems (`Terrain/Lit`, `Bloom`, `BokehDepthOfField`, `CameraMotionVectors`, and
        // `UberPost` heavy post-processing variants) must also be conservatively retained.
        reach.retain(|p| p.extension().and_then(|e| e.to_str()) != Some("unity"));
        let out_no_scene = dir.join("out_no_scene.ushader");
        precompile_project_shaders(
            &proj,
            &PrecompileTarget {
                target_name: "Android",
                device: GraphicsDevice::Vulkan,
                extra_shader_files: Vec::new(),
                reachable_files: Some(reach),
            },
            &out_no_scene,
        )
        .unwrap();
        let bundle_no_scene =
            PrecompiledShaderBundle::decode(&fs::read(&out_no_scene).unwrap()).unwrap();
        for expected in [
            "Universal Render Pipeline/Terrain/Lit",
            "Hidden/Universal Render Pipeline/UberPost",
            "Hidden/Universal Render Pipeline/FinalPost",
            "Hidden/Universal Render Pipeline/Bloom",
            "Hidden/Universal Render Pipeline/BokehDepthOfField",
            "Hidden/Universal Render Pipeline/CameraMotionVectors",
        ] {
            assert!(
                bundle_no_scene.shaders.iter().any(|s| s.name == expected),
                "unscanned scene fallback must conservatively keep `{expected}`"
            );
        }
        assert!(
            bundle_no_scene.variants.iter().any(|v| {
                v.shader_name == "Hidden/Universal Render Pipeline/UberPost"
                    && v.keywords.iter().any(|k| k == "_BLOOM_HQ")
            }),
            "unscanned scene fallback must conservatively keep UberPost heavy post-processing variants"
        );
    }

    // Control 6: STP upscaling (`m_UpscalingFilter: 4`) preserves `CameraMotionVectors` even
    // when `m_RenderPostProcessing == 0`, while FSR (`m_UpscalingFilter: 3`) preserves
    // `FinalPost` `_RCAS`.
    {
        let dir = tmp.join("stp_upscaling");
        let stp_urp_yaml =
            FORWARD_ONLY_URP_YAML.replace("m_UpscalingFilter: 0", "m_UpscalingFilter: 4");
        let (proj, reach) =
            create_mock_urp_project(&dir, &stp_urp_yaml, FORWARD_ONLY_RENDERER_YAML, true);
        let out = dir.join("out.ushader");
        precompile_project_shaders(
            &proj,
            &PrecompileTarget {
                target_name: "Android",
                device: GraphicsDevice::Vulkan,
                extra_shader_files: Vec::new(),
                reachable_files: Some(reach),
            },
            &out,
        )
        .unwrap();
        let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
        assert!(
            bundle
                .shaders
                .iter()
                .any(|s| s.name == "Hidden/Universal Render Pipeline/CameraMotionVectors"),
            "STP upscaling (m_UpscalingFilter: 4) must preserve CameraMotionVectors"
        );
        assert!(
            !bundle
                .shaders
                .iter()
                .any(|s| s.name == "Hidden/Universal Render Pipeline/Bloom"),
            "STP upscaling alone must still strip Bloom when m_RenderPostProcessing == 0"
        );
    }
    {
        let dir = tmp.join("fsr_upscaling");
        let fsr_urp_yaml = FORWARD_ONLY_URP_YAML
            .replace("m_UpscalingFilter: 0", "m_UpscalingFilter: 3")
            .replace("m_SupportsHDR: 0", "m_SupportsHDR: 1");
        let (proj, reach) =
            create_mock_urp_project(&dir, &fsr_urp_yaml, FORWARD_ONLY_RENDERER_YAML, true);
        let out = dir.join("out.ushader");
        precompile_project_shaders(
            &proj,
            &PrecompileTarget {
                target_name: "Android",
                device: GraphicsDevice::Vulkan,
                extra_shader_files: Vec::new(),
                reachable_files: Some(reach),
            },
            &out,
        )
        .unwrap();
        let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
        assert!(
            bundle.variants.iter().any(|v| {
                v.shader_name == "Hidden/Universal Render Pipeline/FinalPost"
                    && v.keywords.iter().any(|k| k == "_RCAS")
            }),
            "FSR upscaling (m_UpscalingFilter: 3) must preserve FinalPost _RCAS variant"
        );
        assert!(
            bundle.variants.iter().any(|v| {
                v.shader_name == "Hidden/Universal Render Pipeline/FinalPost"
                    && v.keywords.iter().any(|k| k == "_EASU_RCAS_AND_HDR_INPUT")
            }),
            "FSR + HDR must preserve FinalPost _EASU_RCAS_AND_HDR_INPUT variant"
        );
    }
    {
        let dir = tmp.join("point_fxaa");
        let point_urp_yaml =
            FORWARD_ONLY_URP_YAML.replace("m_RenderScale: 1", "m_RenderScale: 0.5");
        let (proj, reach) =
            create_mock_urp_project(&dir, &point_urp_yaml, FORWARD_ONLY_RENDERER_YAML, true);
        fs::write(
                proj.assets.join("Scenes/Main.unity"),
                "%YAML 1.1\n--- !u!104 &2\nRenderSettings:\n  m_Fog: 0\n--- !u!114 &10\nMonoBehaviour:\n  m_RenderPostProcessing: 0\n  m_Antialiasing: 1\n",
            )
            .unwrap();
        let out = dir.join("out.ushader");
        precompile_project_shaders(
            &proj,
            &PrecompileTarget {
                target_name: "Android",
                device: GraphicsDevice::Vulkan,
                extra_shader_files: Vec::new(),
                reachable_files: Some(reach),
            },
            &out,
        )
        .unwrap();
        let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
        assert!(
            bundle.variants.iter().any(|v| {
                v.shader_name == "Hidden/Universal Render Pipeline/FinalPost"
                    && v.keywords.iter().any(|k| k == "_POINT_SAMPLING")
                    && v.keywords.iter().any(|k| k == "_FXAA")
            }),
            "renderScale != 1 + FXAA must preserve FinalPost _POINT_SAMPLING + _FXAA variants"
        );
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn urp_prefab_instance_modifications_override_scene_signals() {
    let tmp = std::env::temp_dir().join(format!(
        "unbound_urp_prefab_mod_overrides_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = fs::remove_dir_all(&tmp);

    // 1. Positive control: scene with `PrefabInstance` `m_Modifications` overriding
    //    `m_RenderPostProcessing` to `1` must flip `has_post_processing = true` and bundle
    //    full post-processing shaders and UberPost/FinalPost post-processing variants.
    {
        let dir = tmp.join("post_on");
        let (proj, reach) = create_mock_urp_project(
            &dir,
            FORWARD_ONLY_URP_YAML,
            FORWARD_ONLY_RENDERER_YAML,
            true,
        );
        fs::write(
            proj.assets.join("Scenes/Main.unity"),
            "\
%YAML 1.1
--- !u!104 &2
RenderSettings:
  m_Fog: 0
  m_LightingDataAsset: {fileID: 0}
--- !u!1001 &100
PrefabInstance:
  m_Modification:
    m_Modifications:
    - target: {fileID: 11400000, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_RenderPostProcessing
      value: 1
      objectReference: {fileID: 0}
",
        )
        .unwrap();
        let out = dir.join("out.ushader");
        precompile_project_shaders(
            &proj,
            &PrecompileTarget {
                target_name: "Android",
                device: GraphicsDevice::Vulkan,
                extra_shader_files: Vec::new(),
                reachable_files: Some(reach),
            },
            &out,
        )
        .unwrap();
        let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
        let names: BTreeSet<&str> = bundle.shaders.iter().map(|s| s.name.as_str()).collect();
        for expected in [
            "Hidden/Universal Render Pipeline/UberPost",
            "Hidden/Universal Render Pipeline/FinalPost",
            "Hidden/Universal Render Pipeline/Bloom",
            "Hidden/Universal Render Pipeline/GaussianDepthOfField",
            "Hidden/Universal Render Pipeline/BokehDepthOfField",
            "Hidden/Universal Render Pipeline/CameraMotionVectors",
        ] {
            assert!(
                names.contains(expected),
                "PrefabInstance m_RenderPostProcessing=1 override must bundle `{expected}`; got {names:?}"
            );
        }
        assert!(
            bundle.variants.iter().any(|v| {
                v.shader_name == "Hidden/Universal Render Pipeline/UberPost"
                    && v.keywords.iter().any(|k| k == "_BLOOM_HQ")
                    && v.keywords.iter().any(|k| k == "_DITHERING")
            }),
            "PrefabInstance m_RenderPostProcessing=1 override must bundle UberPost _BLOOM_HQ + _DITHERING"
        );
        for expected_kw in [
            "_BLOOM_HQ_DIRT",
            "_CHROMATIC_ABERRATION",
            "_FILM_GRAIN",
            "_TONEMAP_ACES",
        ] {
            assert!(
                bundle.variants.iter().any(|v| {
                    v.shader_name == "Hidden/Universal Render Pipeline/UberPost"
                        && v.keywords.iter().any(|k| k == expected_kw)
                }),
                "PrefabInstance m_RenderPostProcessing=1 override must bundle UberPost `{expected_kw}`"
            );
        }
        assert!(
            bundle.variants.iter().any(|v| {
                v.shader_name == "Hidden/Universal Render Pipeline/FinalPost"
                    && v.keywords.iter().any(|k| k == "_FILM_GRAIN")
            }),
            "PrefabInstance m_RenderPostProcessing=1 override must bundle FinalPost _FILM_GRAIN"
        );
    }

    // 2. Negative control: `PrefabInstance` `m_Modifications` with `m_RenderPostProcessing`
    //    set to `0` keeps `has_post_processing = false` — still bundling `UberPost`/`FinalPost`
    //    passthrough variants while stripping `Bloom`, `GaussianDepthOfField`, `BokehDepthOfField`,
    //    and UberPost's heavy post-processing variants.
    {
        let dir = tmp.join("post_off");
        let (proj, reach) = create_mock_urp_project(
            &dir,
            FORWARD_ONLY_URP_YAML,
            FORWARD_ONLY_RENDERER_YAML,
            true,
        );
        fs::write(
            proj.assets.join("Scenes/Main.unity"),
            "\
%YAML 1.1
--- !u!104 &2
RenderSettings:
  m_Fog: 0
  m_LightingDataAsset: {fileID: 0}
--- !u!1001 &100
PrefabInstance:
  m_Modification:
    m_Modifications:
    - target: {fileID: 11400000, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_RenderPostProcessing
      value: 0
      objectReference: {fileID: 0}
",
        )
        .unwrap();
        let out = dir.join("out.ushader");
        precompile_project_shaders(
            &proj,
            &PrecompileTarget {
                target_name: "Android",
                device: GraphicsDevice::Vulkan,
                extra_shader_files: Vec::new(),
                reachable_files: Some(reach),
            },
            &out,
        )
        .unwrap();
        let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
        let names: BTreeSet<&str> = bundle.shaders.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains("Hidden/Universal Render Pipeline/UberPost"));
        assert!(names.contains("Hidden/Universal Render Pipeline/FinalPost"));
        for stripped in [
            "Hidden/Universal Render Pipeline/Bloom",
            "Hidden/Universal Render Pipeline/GaussianDepthOfField",
            "Hidden/Universal Render Pipeline/BokehDepthOfField",
        ] {
            assert!(
                !names.contains(stripped),
                "PrefabInstance m_RenderPostProcessing=0 negative control must strip `{stripped}`"
            );
        }
        assert!(
            bundle
                .variants
                .iter()
                .filter(|v| v.shader_name == "Hidden/Universal Render Pipeline/UberPost")
                .all(|v| !v.keywords.iter().any(|k| k == "_BLOOM_HQ")),
            "PrefabInstance m_RenderPostProcessing=0 negative control must strip UberPost heavy variants"
        );
    }

    // 3. Direct signal-scanner unit checks for all PrefabInstance `m_Modifications` properties
    //    (`m_Antialiasing`, `m_Fog`, `sharedProfile`, `m_VolumeProfile`, `m_LensFlareData`,
    //    `m_TerrainData`) plus zero/null negative controls.
    {
        let dir = tmp.join("all_mod_props");
        fs::create_dir_all(&dir).unwrap();
        let zero_scene = dir.join("Zero.unity");
        fs::write(
            &zero_scene,
            "\
%YAML 1.1
--- !u!1001 &1
PrefabInstance:
  m_Modification:
    m_Modifications:
    - target: {fileID: 1, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_RenderPostProcessing
      value: 0
      objectReference: {fileID: 0}
    - target: {fileID: 2, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_Antialiasing
      value: 0
      objectReference: {fileID: 0}
    - target: {fileID: 3, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_Fog
      value: 0
      objectReference: {fileID: 0}
    - target: {fileID: 4, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: sharedProfile
      value:
      objectReference: {fileID: 0}
    - target: {fileID: 5, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_VolumeProfile
      value:
      objectReference: {fileID: 11400000, guid: 00000000000000000000000000000000, type: 2}
    - target: {fileID: 6, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_LensFlareData
      value:
      objectReference: {fileID: 0}
    - target: {fileID: 7, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_TerrainData
      value:
      objectReference: {fileID: 0}
    - target: {fileID: 8, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_TerrainData
      value:
      objectReference: {fileID:0}
    - target: {fileID: 9, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_TerrainData
      value:
      objectReference: {fileID: 15600000, guid: 00000000000000000000000000000000, type: 2}
",
        )
        .unwrap();
        let mut zero_prof = UrpPrecompileProfile::default();
        let mut direct = BTreeSet::new();
        let mut mat_usage = BTreeMap::new();
        let mut svcs = BTreeSet::new();
        let empty_builtin_shaders = HashMap::new();
        let empty_builtin_mats = HashMap::new();
        scan_reachable_scene_and_asset_signals(
            &[zero_scene],
            &HashMap::new(),
            &empty_builtin_shaders,
            &empty_builtin_mats,
            &mut zero_prof,
            &mut direct,
            &mut mat_usage,
            &mut svcs,
        );
        assert!(zero_prof.scene_signals_scanned);
        assert!(!zero_prof.has_post_processing);
        assert!(!zero_prof.has_fxaa);
        assert!(!zero_prof.has_smaa);
        assert!(!zero_prof.has_taa);
        assert!(!zero_prof.has_fog);
        assert!(!zero_prof.has_lens_flare);
        assert!(!zero_prof.has_terrain);

        let pos_scene = dir.join("Positive.unity");
        fs::write(
            &pos_scene,
            "\
%YAML 1.1
--- !u!1001 &1
PrefabInstance:
  m_Modification:
    m_Modifications:
    - target: {fileID: 1, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_Antialiasing
      value: 1
      objectReference: {fileID: 0}
    - target: {fileID: 2, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_Antialiasing
      value: 2
      objectReference: {fileID: 0}
    - target: {fileID: 3, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_Antialiasing
      value: 3
      objectReference: {fileID: 0}
    - target: {fileID: 4, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_Fog
      value: 1
      objectReference: {fileID: 0}
    - target: {fileID: 5, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: sharedProfile
      value:
      objectReference: {fileID: 11400000, guid: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb, type: 2}
    - target: {fileID: 6, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_LensFlareData
      value:
      objectReference: {fileID: 11400000, guid: cccccccccccccccccccccccccccccccc, type: 2}
    - target: {fileID: 7, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: m_TerrainData
      value:
      objectReference: {fileID: 15600000, guid: dddddddddddddddddddddddddddddddd, type: 2}
",
        )
        .unwrap();
        let mut pos_prof = UrpPrecompileProfile::default();
        scan_reachable_scene_and_asset_signals(
            &[pos_scene],
            &HashMap::new(),
            &empty_builtin_shaders,
            &empty_builtin_mats,
            &mut pos_prof,
            &mut direct,
            &mut mat_usage,
            &mut svcs,
        );
        assert!(pos_prof.has_fxaa);
        assert!(pos_prof.has_smaa);
        assert!(pos_prof.has_taa);
        assert!(pos_prof.has_fog);
        assert!(pos_prof.has_post_processing);
        assert!(pos_prof.has_lens_flare);
        assert!(pos_prof.has_terrain);

        let vol_prefab = dir.join("VolumeOverride.prefab");
        fs::write(
            &vol_prefab,
            "\
%YAML 1.1
--- !u!1001 &2
PrefabInstance:
  m_Modification:
    m_Modifications:
    - target: {fileID: 8, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: 'm_VolumeProfile'
      value:
      objectReference: {fileID: 11400000, guid: eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee, type: 2}
",
        )
        .unwrap();
        let mut vol_prof = UrpPrecompileProfile::default();
        scan_reachable_scene_and_asset_signals(
            &[vol_prefab],
            &HashMap::new(),
            &empty_builtin_shaders,
            &empty_builtin_mats,
            &mut vol_prof,
            &mut direct,
            &mut mat_usage,
            &mut svcs,
        );
        assert!(
            vol_prof.has_post_processing,
            "m_VolumeProfile PrefabInstance override must set has_post_processing"
        );

        // Dotted propertyPath + quoted/boolean scalar values must also be recognized.
        let dotted_prefab = dir.join("DottedOverride.prefab");
        fs::write(
            &dotted_prefab,
            "\
%YAML 1.1
--- !u!1001 &3
PrefabInstance:
  m_Modification:
    m_Modifications:
    - target: {fileID: 9, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}
      propertyPath: \"m_Settings.m_RenderPostProcessing\"
      value: \"true\"
      objectReference: {fileID: 0}
",
        )
        .unwrap();
        let mut dotted_prof = UrpPrecompileProfile::default();
        scan_reachable_scene_and_asset_signals(
            &[dotted_prefab],
            &HashMap::new(),
            &empty_builtin_shaders,
            &empty_builtin_mats,
            &mut dotted_prof,
            &mut direct,
            &mut mat_usage,
            &mut svcs,
        );
        assert!(
            dotted_prof.has_post_processing,
            "dotted/quoted PrefabInstance override must set has_post_processing"
        );
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn reachability_controls_preserve_graphics_settings_resources_addressables_shader_find_and_renderer_features()
 {
    let tmp = std::env::temp_dir().join(format!(
        "unbound_reach_controls_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = fs::remove_dir_all(&tmp);

    let renderer_with_custom_fx = "\
%YAML 1.1
--- !u!114 &11400000
MonoBehaviour:
  m_Name: ForwardRenderer
  m_RenderingMode: 0
  m_RendererFeatures:
  - {fileID: 11400000, guid: 55555555555555555555555555555507, type: 3}
  debugShaders:
    m_DebugStencil: {fileID: 4800000, guid: 11111111111111111111111111111107, type: 3}
";
    let (proj, reachable) =
        create_mock_urp_project(&tmp, FORWARD_ONLY_URP_YAML, renderer_with_custom_fx, true);
    let assets = &proj.assets;

    // 1. `m_AlwaysIncludedShaders` target
    write_test_shader(
        &assets.join("Extra/AlwaysInc.shader"),
        "55555555555555555555555555555501",
        &minimal_shader(
            "Custom/AlwaysIncluded",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(Some("UniversalForward"), "", "")],
            None,
        ),
    );
    // 2. `m_PreloadedShaders` `.shadervariants` target with custom keyword `_SVC_SPECIAL`
    write_test_shader(
        &assets.join("Extra/PreloadedSvc.shader"),
        "55555555555555555555555555555502",
        &minimal_shader(
            "Custom/PreloadedSvc",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(
                Some("UniversalForward"),
                "#pragma multi_compile _ _SVC_SPECIAL\n",
                "#ifdef _SVC_SPECIAL\n c.r = 0.33;\n #endif\n",
            )],
            None,
        ),
    );
    fs::write(
            assets.join("Extra/Preloaded.shadervariants"),
            "%YAML 1.1\n--- !u!200 &20000000\nShaderVariantCollection:\n  m_Name: Preloaded\n  m_Shaders:\n  - first: {fileID: 4800000, guid: 55555555555555555555555555555502, type: 3}\n    second:\n      variants:\n      - keywords: _SVC_SPECIAL\n        passType: 0\n",
        )
        .unwrap();
    fs::write(
        assets.join("Extra/Preloaded.shadervariants.meta"),
        "fileFormatVersion: 2\nguid: 66666666666666666666666666666601\n",
    )
    .unwrap();
    fs::write(
            proj.root.join("ProjectSettings/GraphicsSettings.asset"),
            "%YAML 1.1\n--- !u!30 &1\nGraphicsSettings:\n  m_AlwaysIncludedShaders:\n  - {fileID: 4800000, guid: 55555555555555555555555555555501, type: 3}\n  m_PreloadedShaders:\n  - {fileID: 20000000, guid: 66666666666666666666666666666601, type: 2}\n  m_CustomRenderPipeline: {fileID: 11400000, guid: 44444444444444444444444444444401, type: 2}\n",
        )
        .unwrap();

    // 3. `Resources/` shader
    write_test_shader(
        &assets.join("Resources/RuntimeRes.shader"),
        "55555555555555555555555555555503",
        &minimal_shader(
            "Custom/ResourcesOnly",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(Some("UniversalForward"), "", "")],
            None,
        ),
    );

    // 4. Addressables group entries: direct material GUID + folder GUID containing prefab -> mat -> shader
    write_test_shader(
        &assets.join("Addr/AddrDirect.shader"),
        "55555555555555555555555555555504",
        &minimal_shader(
            "Custom/AddrDirect",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(Some("UniversalForward"), "", "")],
            None,
        ),
    );
    fs::write(
            assets.join("Addr/AddrDirect.mat"),
            "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: AddrDirect\n  m_Shader: {fileID: 4800000, guid: 55555555555555555555555555555504, type: 3}\n",
        )
        .unwrap();
    fs::write(
        assets.join("Addr/AddrDirect.mat.meta"),
        "fileFormatVersion: 2\nguid: 66666666666666666666666666666602\n",
    )
    .unwrap();

    fs::create_dir_all(assets.join("AddrFolder")).unwrap();
    fs::write(
        assets.join("AddrFolder.meta"),
        "fileFormatVersion: 2\nguid: 66666666666666666666666666666603\nfolderAsset: yes\n",
    )
    .unwrap();
    write_test_shader(
        &assets.join("Addr/AddrFolderShader.shader"),
        "55555555555555555555555555555505",
        &minimal_shader(
            "Custom/AddrFolderShader",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(Some("UniversalForward"), "", "")],
            None,
        ),
    );
    fs::write(
            assets.join("Addr/AddrFolderMat.mat"),
            "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: AddrFolderMat\n  m_Shader: {fileID: 4800000, guid: 55555555555555555555555555555505, type: 3}\n",
        )
        .unwrap();
    fs::write(
        assets.join("Addr/AddrFolderMat.mat.meta"),
        "fileFormatVersion: 2\nguid: 66666666666666666666666666666604\n",
    )
    .unwrap();
    fs::write(
            assets.join("AddrFolder/Enemy.prefab"),
            "%YAML 1.1\n--- !u!23 &2300000\nMeshRenderer:\n  m_Materials:\n  - {fileID: 2100000, guid: 66666666666666666666666666666604, type: 2}\n",
        )
        .unwrap();

    fs::create_dir_all(assets.join("AddressableAssetsData/AssetGroups")).unwrap();
    fs::write(
            assets.join("AddressableAssetsData/AssetGroups/DefaultGroup.asset"),
            "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_SerializeEntries:\n  - m_GUID: 66666666666666666666666666666602\n  - m_GUID: 66666666666666666666666666666603\n",
        )
        .unwrap();

    // 5. C# `Shader.Find` (literal + const + commented-out negative control + dynamic fog)
    write_test_shader(
        &assets.join("Extra/DynLiteral.shader"),
        "55555555555555555555555555555506",
        &minimal_shader(
            "Custom/DynLiteral",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(Some("UniversalForward"), "", "")],
            None,
        ),
    );
    write_test_shader(
        &assets.join("Extra/CustomRendererFx.shader"),
        "55555555555555555555555555555507",
        &minimal_shader(
            "Custom/CustomRendererFx",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(Some("UniversalForward"), "", "")],
            None,
        ),
    );
    write_test_shader(
        &assets.join("Extra/DynConst.shader"),
        "55555555555555555555555555555508",
        &minimal_shader(
            "Custom/DynConst",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(Some("UniversalForward"), "", "")],
            None,
        ),
    );
    write_test_shader(
        &assets.join("Extra/CommentedOut.shader"),
        "55555555555555555555555555555509",
        &minimal_shader(
            "Custom/CommentedOut",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(Some("UniversalForward"), "", "")],
            None,
        ),
    );
    write_test_shader(
        &assets.join("Extra/PluginShader.shader"),
        "55555555555555555555555555555510",
        &minimal_shader(
            "Custom/PluginShader",
            Some("UniversalPipeline"),
            &[minimal_hlsl_pass(Some("UniversalForward"), "", "")],
            None,
        ),
    );
    fs::create_dir_all(assets.join("Scripts")).unwrap();
    fs::write(
        assets.join("Scripts/ShaderLoader.cs"),
        r#"
using UnityEngine;
public class ShaderLoader : MonoBehaviour {
    private const string kDynConst = "Custom/DynConst";
    void Start() {
        var a = Shader.Find("Custom/DynLiteral");
        var b = Shader.Find(kDynConst);
        // var c = Shader.Find("Custom/CommentedOut");
        RenderSettings.fog = true;
    }
}
"#,
    )
    .unwrap();

    // 6. Managed plugin `.dll` containing UTF-16LE `"Custom/PluginShader"`
    fs::create_dir_all(assets.join("Plugins")).unwrap();
    let mut fake_dll = b"MZ".to_vec();
    fake_dll.resize(128, 0);
    fake_dll.extend(
        "Custom/PluginShader"
            .encode_utf16()
            .flat_map(u16::to_le_bytes),
    );
    fs::write(assets.join("Plugins/ThirdParty.dll"), &fake_dll).unwrap();

    let out = tmp.join("reach_controls.ushader");
    precompile_project_shaders(
        &proj,
        &PrecompileTarget {
            target_name: "Android",
            device: GraphicsDevice::Vulkan,
            extra_shader_files: Vec::new(),
            reachable_files: Some(reachable.clone()),
        },
        &out,
    )
    .unwrap();
    let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
    let names: BTreeSet<&str> = bundle.shaders.iter().map(|s| s.name.as_str()).collect();

    for must_keep in [
        "Custom/AlwaysIncluded",
        "Custom/PreloadedSvc",
        "Custom/ResourcesOnly",
        "Custom/AddrDirect",
        "Custom/AddrFolderShader",
        "Custom/DynLiteral",
        "Custom/DynConst",
        "Custom/PluginShader",
        "Custom/CustomRendererFx",
    ] {
        assert!(
            names.contains(must_keep),
            "reachability positive control failed: missing `{must_keep}` in {names:?}"
        );
    }
    assert!(
        !names.contains("Custom/CommentedOut"),
        "commented-out Shader.Find must not retain Custom/CommentedOut"
    );
    assert!(
        !names.contains("Custom/UnusedDemo"),
        "unreachable UnusedDemo must still be stripped when Addressables resolves cleanly"
    );
    assert!(
        !names.contains("Hidden/Universal Render Pipeline/StencilDeferred"),
        "URP-internal debugShaders ref on ForwardRenderer must not pull in StencilDeferred"
    );
    assert!(
        bundle.variants.iter().any(|v| {
            v.shader_name == "Custom/PreloadedSvc" && v.keywords == vec!["_SVC_SPECIAL".to_string()]
        }),
        "m_PreloadedShaders .shadervariants keywords must be compiled"
    );
    assert!(
        bundle.variants.iter().any(|v| {
            v.shader_name == "Universal Render Pipeline/Lit"
                && v.keywords.iter().any(|k| k == "FOG_LINEAR")
        }),
        "dynamic `RenderSettings.fog = true` in C# must retain FOG_LINEAR variants"
    );

    // 7. Malformed Addressables `catalog.json` must trigger `ConservativeFallback` and keep
    //    even `Custom/UnusedDemo`.
    fs::create_dir_all(assets.join("StreamingAssets/aa")).unwrap();
    fs::write(
        assets.join("StreamingAssets/aa/catalog_broken.json"),
        "{ invalid json",
    )
    .unwrap();
    let fallback_out = tmp.join("aa_fallback.ushader");
    precompile_project_shaders(
        &proj,
        &PrecompileTarget {
            target_name: "Android",
            device: GraphicsDevice::Vulkan,
            extra_shader_files: Vec::new(),
            reachable_files: Some(reachable),
        },
        &fallback_out,
    )
    .unwrap();
    let fallback_bundle =
        PrecompiledShaderBundle::decode(&fs::read(&fallback_out).unwrap()).unwrap();
    assert!(
        fallback_bundle
            .shaders
            .iter()
            .any(|s| s.name == "Custom/UnusedDemo"),
        "malformed Addressables catalog must conservatively keep all project shaders"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn builtin_rp_control_preserves_builtin_essentials_and_fallback_chains() {
    let tmp = std::env::temp_dir().join(format!(
        "unbound_builtin_rp_ctrl_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = fs::remove_dir_all(&tmp);

    let (proj, reachable) = create_mock_urp_project(
        &tmp,
        FORWARD_ONLY_URP_YAML,
        FORWARD_ONLY_RENDERER_YAML,
        false,
    );
    let out = tmp.join("builtin.ushader");
    precompile_project_shaders(
        &proj,
        &PrecompileTarget {
            target_name: "Android",
            device: GraphicsDevice::Vulkan,
            extra_shader_files: Vec::new(),
            reachable_files: Some(reachable),
        },
        &out,
    )
    .unwrap();
    let bundle = PrecompiledShaderBundle::decode(&fs::read(&out).unwrap()).unwrap();
    let names: BTreeSet<&str> = bundle.shaders.iter().map(|s| s.name.as_str()).collect();

    for must_keep in [
        "Standard",
        "Hidden/Internal-DeferredShading",
        "Legacy Shaders/Diffuse",
        "UI/Default",
        "Hidden/BlitCopy",
        "Custom/DualRP",
    ] {
        assert!(
            names.contains(must_keep),
            "Built-in RP control must keep `{must_keep}`; got {names:?}"
        );
    }
    assert!(
        !names.contains("Custom/UnusedDemo"),
        "unreachable UnusedDemo should still be stripped under Built-in RP reachability"
    );
    assert!(
        bundle
            .variants
            .iter()
            .any(|v| v.shader_name == "Custom/DualRP" && v.program_key.ends_with(":forwardbase")),
        "Built-in RP must compile the untagged ForwardBase SubShader of Custom/DualRP"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn hardcoded_builtin_shader_file_id_table_matches_unity_6000_reference() {
    let ref_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/projects/builtinresources/Reference/unity-6000.0.71f1/values.jsonl");
    let text = fs::read_to_string(&ref_path).expect("read builtinresources reference");
    let mut ref_extra: HashMap<i64, String> = HashMap::new();
    let mut ref_default: HashMap<i64, String> = HashMap::new();
    for line in text.lines() {
        let Ok(obj) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let Some(v) = obj.get("v").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(rest) = v.strip_prefix("Shader ") else {
            continue;
        };
        let (table, after_kind) = if let Some(r) = rest.strip_prefix("extra ") {
            (&mut ref_extra, r)
        } else if let Some(r) = rest.strip_prefix("default ") {
            (&mut ref_default, r)
        } else {
            continue;
        };
        let Some((id_str, tail)) = after_kind.split_once(" '") else {
            continue;
        };
        let Ok(fid) = id_str.parse::<i64>() else {
            continue;
        };
        let Some((name, _)) = tail.split_once('\'') else {
            continue;
        };
        table.insert(fid, name.to_string());
    }
    assert!(
        ref_extra.len() >= 100 && ref_default.len() >= 6,
        "unexpected reference sizes: extra={} default={}",
        ref_extra.len(),
        ref_default.len()
    );

    let mut checked_extra = 0usize;
    let mut checked_default = 0usize;
    for fid in 0..=11000i64 {
        if let Some(mapped) = builtin_shader_name_for_file_id(BUILTIN_EXTRA_GUID, fid) {
            checked_extra += 1;
            let expected = ref_extra.get(&fid).map(String::as_str);
            assert_eq!(
                Some(mapped),
                expected,
                "unity_builtin_extra fileID {fid} mismatch against Unity 6000.0.71f1 reference"
            );
        }
        if let Some(mapped) = builtin_shader_name_for_file_id(BUILTIN_DEFAULT_GUID, fid) {
            checked_default += 1;
            let expected = ref_default.get(&fid).map(String::as_str);
            assert_eq!(
                Some(mapped),
                expected,
                "unity default resources fileID {fid} mismatch against Unity 6000.0.71f1 reference"
            );
        }
    }
    assert!(checked_extra >= 80);
    assert_eq!(checked_default, ref_default.len());

    // Regression checks: extra 10755 is Unlit/Color (NOT Sprites/Mask), while default 10755
    // is Hidden/FrameDebuggerRenderTargetDisplay.
    let empty_guids = HashMap::new();
    let empty_builtins = HashMap::new();
    let extra_10755 = unbound_yaml::parse_documents(
            "--- !u!21 &1\nMaterial:\n  m_Shader: {fileID: 10755, guid: 0000000000000000f000000000000000, type: 0}\n",
        )
        .unwrap();
    let default_10755 = unbound_yaml::parse_documents(
            "--- !u!21 &1\nMaterial:\n  m_Shader: {fileID: 10755, guid: 0000000000000000e000000000000000, type: 0}\n",
        )
        .unwrap();
    assert_eq!(
        resolve_material_shader_name(
            extra_10755[0].body.get("m_Shader").unwrap(),
            &empty_guids,
            &empty_builtins,
        )
        .as_deref(),
        Some("Unlit/Color")
    );
    assert_eq!(
        resolve_material_shader_name(
            default_10755[0].body.get("m_Shader").unwrap(),
            &empty_guids,
            &empty_builtins,
        )
        .as_deref(),
        Some("Hidden/FrameDebuggerRenderTargetDisplay")
    );
}

#[test]
fn expand_shader_closure_canonicalizes_legacy_short_fallback_names() {
    let tmp = std::env::temp_dir().join(format!(
        "unbound_legacy_fb_closure_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();

    fs::write(
        tmp.join("CustomToon.shader"),
        r#"Shader "Custom/ToonMobile" {
                SubShader {
                    Pass {
                        Tags { "LightMode"="ForwardBase" }
                        CGPROGRAM
                        #pragma vertex vert
                        #pragma fragment frag
                        float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
                        float4 frag() : SV_Target { return 1; }
                        ENDCG
                    }
                }
                Fallback "Transparent/Cutout/Diffuse"
            }"#,
    )
    .unwrap();
    fs::write(
        tmp.join("CutoutDiffuse.shader"),
        r#"Shader "Legacy Shaders/Transparent/Cutout/Diffuse" {
                SubShader {
                    Pass {
                        Tags { "LightMode"="ForwardBase" }
                        CGPROGRAM
                        #pragma vertex vert
                        #pragma fragment frag
                        float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
                        float4 frag() : SV_Target { return 1; }
                        ENDCG
                    }
                }
                Fallback "Transparent/Cutout/VertexLit"
            }"#,
    )
    .unwrap();
    fs::write(
        tmp.join("CutoutVertexLit.shader"),
        r#"Shader "Legacy Shaders/Transparent/Cutout/VertexLit" {
                SubShader {
                    Pass {
                        Name "Caster"
                        Tags { "LightMode"="ShadowCaster" }
                        CGPROGRAM
                        #pragma vertex vert
                        #pragma fragment frag
                        float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
                        float4 frag() : SV_Target { return 0; }
                        ENDCG
                    }
                }
                Fallback Off
            }"#,
    )
    .unwrap();

    let mut index = ShaderIndex::scan(&[tmp.clone()]);
    let seed: BTreeSet<String> = ["Custom/ToonMobile".to_string()].into_iter().collect();
    let closed = expand_shader_closure(
        &mut index,
        &seed,
        "",
        GraphicsDevice::Vulkan,
        Some(SelectionRules::Unity6000_0),
    );

    assert!(closed.contains("Custom/ToonMobile"));
    assert!(
        closed.contains("Legacy Shaders/Transparent/Cutout/Diffuse"),
        "short fallback must canonicalize to Legacy Shaders/Transparent/Cutout/Diffuse; got {closed:?}"
    );
    assert!(
        closed.contains("Legacy Shaders/Transparent/Cutout/VertexLit"),
        "transitive short fallback must canonicalize to Legacy Shaders/Transparent/Cutout/VertexLit; got {closed:?}"
    );
    assert!(
        !closed.contains("Transparent/Cutout/Diffuse")
            && !closed.contains("Transparent/Cutout/VertexLit"),
        "raw unprefixed legacy fallback aliases must not leak into shader bundle closure; got {closed:?}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn builtin_shader_file_id_table_and_zero_guid_resolution_match_unity() {
    assert!(
        ESSENTIAL_BUILTIN_ONLY_SHADERS
            .contains(&"Legacy Shaders/Particles/Alpha Blended Premultiply"),
        "Default-Line / Default-Particle shader must be included in Built-in RP essentials"
    );
    for (file_id, expected) in [
        (7, "Legacy Shaders/Diffuse"),
        (12, "Legacy Shaders/Self-Illumin/Specular"),
        (14, "Legacy Shaders/Self-Illumin/VertexLit"),
        (15, "Legacy Shaders/Self-Illumin/Parallax Diffuse"),
        (22, "Legacy Shaders/Reflective/Specular"),
        (25, "Legacy Shaders/Reflective/Bumped Unlit"),
        (27, "Legacy Shaders/Reflective/Parallax Diffuse"),
        (32, "Legacy Shaders/Transparent/Specular"),
        (35, "Legacy Shaders/Transparent/Parallax Diffuse"),
        (40, "Legacy Shaders/Lightmapped/VertexLit"),
        (41, "Legacy Shaders/Lightmapped/Diffuse"),
        (45, "Standard (Specular setup)"),
        (46, "Standard"),
        (50, "Legacy Shaders/Transparent/Cutout/VertexLit"),
        (51, "Legacy Shaders/Transparent/Cutout/Diffuse"),
        (105, "Hidden/Internal-Halo"),
        (106, "Skybox/Procedural"),
        (108, "Skybox/Panoramic"),
        (200, "Legacy Shaders/Particles/Additive"),
        (203, "Legacy Shaders/Particles/Alpha Blended"),
        (207, "Legacy Shaders/Particles/Alpha Blended Premultiply"),
        (211, "Particles/Standard Unlit"),
        (10703, "Mobile/Diffuse"),
        (10721, "Mobile/Particles/Alpha Blended"),
        (10750, "Unlit/Transparent"),
        (10751, "Unlit/Transparent Cutout"),
        (10752, "Unlit/Texture"),
        (10753, "Sprites/Default"),
        (10755, "Unlit/Color"),
        (10757, "Sprites/Mask"),
        (10770, "UI/Default"),
        (10782, "UI/Default Font"),
        (10783, "UI/DefaultETC1"),
    ] {
        assert_eq!(
            builtin_shader_name_for_file_id(BUILTIN_EXTRA_GUID, file_id),
            Some(expected),
            "unity_builtin_extra shader fileID {file_id} must map to {expected}"
        );
    }

    // Legacy zero-GUID material reference (`guid: 00000000000000000000000000000000`) resolves
    // via builtin_file_ids first and falls back to the canonical fileID table.
    let docs = unbound_yaml::parse_documents(
            "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Shader: {fileID: 203, guid: 00000000000000000000000000000000, type: 0}\n",
        )
        .unwrap();
    let shader_ref = docs[0].body.get("m_Shader").unwrap();
    let empty_guids = HashMap::new();
    let mut builtin_ids = HashMap::new();
    assert_eq!(
        resolve_material_shader_name(shader_ref, &empty_guids, &builtin_ids).as_deref(),
        Some("Legacy Shaders/Particles/Alpha Blended")
    );
    builtin_ids.insert(
        (BUILTIN_EXTRA_GUID.to_string(), 203),
        "Legacy Shaders/Particles/Alpha Blended".to_string(),
    );
    assert_eq!(
        resolve_material_shader_name(shader_ref, &empty_guids, &builtin_ids).as_deref(),
        Some("Legacy Shaders/Particles/Alpha Blended")
    );
}

#[test]
fn resolve_platform_default_quality_index_ignores_editor_current_when_platform_absent() {
    let parse = |yaml: &str| {
        unbound_yaml::parse_documents(yaml)
            .unwrap()
            .into_iter()
            .next()
            .unwrap()
            .body
    };

    // Empty m_PerPlatformDefaultQuality with Editor m_CurrentQuality=2 -> first offered (0).
    let empty_defaults = parse(
        "%YAML 1.1\n--- !u!47 &1\nQualitySettings:\n  m_CurrentQuality: 2\n  m_QualitySettings:\n  - name: Very Low\n  - name: Medium\n  - name: Ultra\n  m_PerPlatformDefaultQuality: {}\n",
    );
    assert_eq!(
        resolve_platform_default_quality_index(&empty_defaults, "Android"),
        Some(0)
    );

    // Level 0 excludes Android and Android is absent from m_PerPlatformDefaultQuality -> level 1.
    let excl_first = parse(
        "%YAML 1.1\n--- !u!47 &1\nQualitySettings:\n  m_CurrentQuality: 2\n  m_QualitySettings:\n  - name: DesktopOnly\n    excludedTargetPlatforms:\n    - Android\n  - name: Low\n  - name: Ultra\n  m_PerPlatformDefaultQuality:\n    Standalone: 2\n",
    );
    assert_eq!(
        resolve_platform_default_quality_index(&excl_first, "Android"),
        Some(1)
    );
    assert_eq!(
        resolve_platform_default_quality_index(&excl_first, "Standalone"),
        Some(2)
    );

    // Explicit platform default pointing to an excluded level -> first non-excluded level (1).
    let excl_explicit = parse(
        "%YAML 1.1\n--- !u!47 &1\nQualitySettings:\n  m_CurrentQuality: 2\n  m_QualitySettings:\n  - name: DesktopOnly\n    excludedTargetPlatforms:\n    - Android\n  - name: Low\n  - name: Ultra\n  m_PerPlatformDefaultQuality:\n    Android: 0\n",
    );
    assert_eq!(
        resolve_platform_default_quality_index(&excl_explicit, "Android"),
        Some(1)
    );

    // Out-of-range explicit default clamps to last offered level.
    let out_of_range = parse(
        "%YAML 1.1\n--- !u!47 &1\nQualitySettings:\n  m_CurrentQuality: 0\n  m_QualitySettings:\n  - name: Low\n  - name: High\n  - name: DesktopOnly\n    excludedTargetPlatforms:\n    - Android\n  m_PerPlatformDefaultQuality:\n    Android: 99\n",
    );
    assert_eq!(
        resolve_platform_default_quality_index(&out_of_range, "Android"),
        Some(1)
    );
}

#[test]
fn forwardbase_precompiles_vertexlight_on_variants_with_unlit_control() {
    let mat_sets = vec![vec!["_EMISSION".to_string()]];
    let cands = build_candidate_keyword_sets_with_profile(
        "Standard",
        Some("ForwardBase"),
        &mat_sets,
        false,
        UrpPrecompileProfile::default(),
        true,
    );

    assert!(
        cands.contains(&vec!["VERTEXLIGHT_ON".to_string()]),
        "ForwardBase must precompile VERTEXLIGHT_ON variant"
    );
    assert!(
        cands.contains(&vec![
            "DIRECTIONAL".to_string(),
            "VERTEXLIGHT_ON".to_string(),
        ]),
        "ForwardBase must precompile DIRECTIONAL + VERTEXLIGHT_ON variant"
    );
    assert!(
        cands.contains(&vec![
            "DIRECTIONAL".to_string(),
            "SHADOWS_SCREEN".to_string(),
            "VERTEXLIGHT_ON".to_string(),
        ]),
        "ForwardBase must precompile DIRECTIONAL + SHADOWS_SCREEN + VERTEXLIGHT_ON variant"
    );
    assert!(
        cands.contains(&vec![
            "DIRECTIONAL".to_string(),
            "FOG_LINEAR".to_string(),
            "SHADOWS_SCREEN".to_string(),
            "VERTEXLIGHT_ON".to_string(),
        ]),
        "ForwardBase must precompile DIRECTIONAL + SHADOWS_SCREEN + FOG_LINEAR + VERTEXLIGHT_ON"
    );
    assert!(
        cands.contains(&vec![
            "DIRECTIONAL".to_string(),
            "VERTEXLIGHT_ON".to_string(),
            "_EMISSION".to_string(),
        ]),
        "ForwardBase must cross material keywords with DIRECTIONAL + VERTEXLIGHT_ON"
    );
    assert!(
        cands.contains(&vec![
            "DIRECTIONAL".to_string(),
            "INSTANCING_ON".to_string(),
            unbound_shaders::GPU_INSTANCING_BATCH.to_string(),
            "VERTEXLIGHT_ON".to_string(),
        ]),
        "ForwardBase instanced draws must precompile DIRECTIONAL + VERTEXLIGHT_ON"
    );

    let fwdbase_shader = r#"Shader "Custom/ForwardVertexLit" {
            SubShader {
                Pass {
                    Tags { "LightMode"="ForwardBase" }
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma multi_compile_fwdbase
                    #pragma multi_compile_fog
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 1; }
                    ENDHLSL
                }
            }
        }"#;
    let unlit_shader = r#"Shader "Custom/UnlitControl" {
            SubShader {
                Pass {
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 1; }
                    ENDHLSL
                }
            }
        }"#;
    let sources = vec![
        (
            "Custom/ForwardVertexLit".to_string(),
            PathBuf::from("Assets/Shaders/ForwardVertexLit.shader"),
            None,
            fwdbase_shader.to_string(),
        ),
        (
            "Custom/UnlitControl".to_string(),
            PathBuf::from("Assets/Shaders/UnlitControl.shader"),
            None,
            unlit_shader.to_string(),
        ),
    ];
    let (_entries, jobs) = test_compile_jobs(
        &sources,
        &BTreeMap::new(),
        GraphicsDevice::Vulkan,
        false,
        Some(SelectionRules::Unity6000_0),
    );
    let mut compiler = ShaderCompiler::new(Settings {
        includes: unbound_shaders::Includes::default(),
        unity_version: 6000071,
        cache_dir: None,
        platform_defines: Vec::new(),
        device: GraphicsDevice::Vulkan,
        opengl_shading_language: false,
    })
    .expect("shader compiler");

    let fwd_job = jobs
        .iter()
        .find(|j| j.shader_name == "Custom/ForwardVertexLit")
        .expect("ForwardBase compile job");
    let fwd_selected = resolve_job_selected_variants(&mut compiler, fwd_job, true);
    assert!(
        fwd_selected
            .iter()
            .any(|v| v.contains(&"DIRECTIONAL".to_string())
                && v.contains(&"VERTEXLIGHT_ON".to_string())),
        "multi_compile_fwdbase pass must select a DIRECTIONAL + VERTEXLIGHT_ON variant; got {fwd_selected:?}"
    );
    assert!(
        fwd_selected.iter().any(|v| {
            v.contains(&"DIRECTIONAL".to_string())
                && v.contains(&"SHADOWS_SCREEN".to_string())
                && v.contains(&"VERTEXLIGHT_ON".to_string())
        }),
        "multi_compile_fwdbase pass must select a DIRECTIONAL + SHADOWS_SCREEN + VERTEXLIGHT_ON variant"
    );

    // Negative control: an unlit shader without multi_compile_fwdbase selects zero
    // VERTEXLIGHT_ON variants (deduplicated cleanly by pragmas.select).
    let unlit_job = jobs
        .iter()
        .find(|j| j.shader_name == "Custom/UnlitControl")
        .expect("Unlit compile job");
    let unlit_selected = resolve_job_selected_variants(&mut compiler, unlit_job, true);
    assert!(
        !unlit_selected
            .iter()
            .any(|v| v.contains(&"VERTEXLIGHT_ON".to_string())),
        "unlit shader without VERTEXLIGHT_ON pragma must not select VERTEXLIGHT_ON variants"
    );
}

#[test]
fn builtin_material_refs_in_scenes_and_prefabs_discover_shaders_and_keywords() {
    let tmp = std::env::temp_dir().join(format!(
        "unbound_builtin_mat_scan_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();

    let prefab = tmp.join("VfxParticles.prefab");
    fs::write(
        &prefab,
        "\
%YAML 1.1
--- !u!199 &100
ParticleSystemRenderer:
  m_Materials:
  - {fileID: 10301, guid: 0000000000000000f000000000000000, type: 0}
  - {fileID: 10308, guid: 0000000000000000F000000000000000, type: 0}
  m_Mesh: {fileID: 10202, guid: 0000000000000000e000000000000000, type: 0}
",
    )
    .unwrap();

    let scene = tmp.join("Level.unity");
    fs::write(
        &scene,
        "\
%YAML 1.1
--- !u!104 &2
RenderSettings:
  m_SkyboxMaterial: {fileID: 10304, guid: 0000000000000000f000000000000000, type: 0}
--- !u!114 &3
MonoBehaviour:
  m_CustomShader: {fileID: 203, guid: 0000000000000000f000000000000000, type: 0}
  m_ZeroGuid: {fileID: 10302, guid: 00000000000000000000000000000000, type: 0}
",
    )
    .unwrap();

    // Control: URP config asset (`UniversalRendererData`) must NOT pull in built-in materials.
    let urp_cfg = tmp.join("UniversalRenderer.asset");
    fs::write(
        &urp_cfg,
        "\
%YAML 1.1
--- !u!114 &11400000
MonoBehaviour:
  m_Name: UniversalRenderer
  m_RenderingMode: 0
  m_RendererFeatures: []
  m_DefaultMaterial: {fileID: 10302, guid: 0000000000000000f000000000000000, type: 0}
",
    )
    .unwrap();

    let empty_shaders = HashMap::new();
    let empty_mats = HashMap::new();
    let mut prof = UrpPrecompileProfile::default();
    let mut direct = BTreeSet::new();
    let mut mat_usage = BTreeMap::new();
    let mut svcs = BTreeSet::new();
    scan_reachable_scene_and_asset_signals(
        &[prefab, scene, urp_cfg],
        &HashMap::new(),
        &empty_shaders,
        &empty_mats,
        &mut prof,
        &mut direct,
        &mut mat_usage,
        &mut svcs,
    );

    assert!(
        direct.contains("Legacy Shaders/Particles/Alpha Blended Premultiply"),
        "Default-Particle (10301) must discover Legacy Shaders/Particles/Alpha Blended Premultiply; got {direct:?}"
    );
    assert!(
        direct.contains("Particles/Standard Unlit"),
        "Default-ParticleSystem (10308) must discover Particles/Standard Unlit; got {direct:?}"
    );
    assert!(
        mat_usage
            .get("Particles/Standard Unlit")
            .is_some_and(|s| s.contains(&vec!["_ALPHABLEND_ON".to_string()])),
        "Default-ParticleSystem (10308) must record _ALPHABLEND_ON keyword; got {mat_usage:?}"
    );
    assert!(
        direct.contains("Skybox/Procedural"),
        "Default-Skybox (10304) must discover Skybox/Procedural; got {direct:?}"
    );
    assert!(
        mat_usage
            .get("Skybox/Procedural")
            .is_some_and(|s| s.contains(&vec!["_SUNDISK_SIMPLE".to_string()])),
        "Default-Skybox (10304) must record _SUNDISK_SIMPLE keyword; got {mat_usage:?}"
    );
    assert!(
        direct.contains("Legacy Shaders/Particles/Alpha Blended"),
        "direct built-in shader ref (203) must be discovered; got {direct:?}"
    );
    // Controls: URP config asset's Default-Diffuse (10302) and zero-GUID ref must NOT be added.
    assert!(
        !direct.contains("Legacy Shaders/Diffuse"),
        "URP config asset and zero-GUID refs must not pull Legacy Shaders/Diffuse; got {direct:?}"
    );

    // Verify against the installed Unity 6000.0.71f1 `unity_builtin_extra` archive when present.
    let unity_data = PathBuf::from(std::env::var("HOME").unwrap_or_default())
        .join("Unity/Hub/Editor/6000.0.71f1/Editor/Data");
    if unity_data.join("Resources/unity_builtin_extra").is_file() {
        let shader_ids = collect_builtin_shader_file_ids(&unity_data);
        let mat_shaders = collect_builtin_material_shaders(&unity_data, &shader_ids);
        let dp = mat_shaders
            .get(&(BUILTIN_EXTRA_GUID, 10301))
            .expect("Default-Particle (10301) in unity_builtin_extra");
        assert_eq!(
            dp.shader_name,
            "Legacy Shaders/Particles/Alpha Blended Premultiply"
        );
        let dps = mat_shaders
            .get(&(BUILTIN_EXTRA_GUID, 10308))
            .expect("Default-ParticleSystem (10308) in unity_builtin_extra");
        assert_eq!(dps.shader_name, "Particles/Standard Unlit");
        assert!(
            dps.keywords.iter().any(|k| k == "_ALPHABLEND_ON"),
            "Default-ParticleSystem in unity_builtin_extra must include _ALPHABLEND_ON; got {:?}",
            dps.keywords
        );
    }

    // Regression test (P1): multi-byte UTF-8 text (CJK, Cyrillic, 4-byte emoji) straddling
    // both `start - 96` (before a built-in ref) and `start + 32` (after a 16-zero run) must
    // never panic on char boundaries and must still discover the built-in ref.
    let utf8_scene = tmp.join("Utf8Multibyte.unity");
    let pad_cjk = "日本語Кириллица🧪".repeat(4); // multi-byte UTF-8 straddling byte offsets
    let utf8_yaml = format!(
        "%YAML 1.1\n\
             --- !u!114 &10\n\
             MonoBehaviour:\n\
               m_Label: \"{pad_cjk}0000000000000000🎉テスト\"\n\
               m_FakeSameLine: {{fileID: 10302}} unrelated 0000000000000000f000000000000000\n\
             --- !u!199 &11\n\
             ParticleSystemRenderer:\n\
               m_Name: \"{pad_cjk}\"\n\
               m_Materials:\n\
               - {{fileID: 10301, guid: 0000000000000000f000000000000000, type: 0}}\n"
    );
    // Sweep padding lengths 0..8 bytes so multi-byte characters definitely cross both
    // `start - 96` and `start + 32` on at least one iteration.
    for extra_pad in 0..8 {
        let shifted = format!("{}{utf8_yaml}", "a".repeat(extra_pad));
        fs::write(&utf8_scene, &shifted).unwrap();
        let mut u_prof = UrpPrecompileProfile::default();
        let mut u_direct = BTreeSet::new();
        let mut u_usage = BTreeMap::new();
        let mut u_svcs = BTreeSet::new();
        scan_reachable_scene_and_asset_signals(
            std::slice::from_ref(&utf8_scene),
            &HashMap::new(),
            &empty_shaders,
            &empty_mats,
            &mut u_prof,
            &mut u_direct,
            &mut u_usage,
            &mut u_svcs,
        );
        assert!(
            u_direct.contains("Legacy Shaders/Particles/Alpha Blended Premultiply"),
            "UTF-8 scene (pad={extra_pad}) must discover Default-Particle (10301); got {u_direct:?}"
        );
        assert!(
            !u_direct.contains("Legacy Shaders/Diffuse"),
            "same-line unrelated GUID outside {{fileID: 10302}} must not match; got {u_direct:?}"
        );
    }

    // Control (P2): when installation archives are populated (`!is_empty()`), unmapped IDs
    // must NOT fall back to the hardcoded Unity 6000.0 table.
    let mut populated_mats = HashMap::new();
    populated_mats.insert(
        (BUILTIN_EXTRA_GUID, 10301),
        BuiltinMaterialShaderInfo {
            shader_name: "Custom/ReleaseSpecificParticle".to_string(),
            keywords: vec!["RELEASE_KW".to_string()],
        },
    );
    let mut populated_shaders = HashMap::new();
    populated_shaders.insert(
        (BUILTIN_EXTRA_GUID.to_string(), 207),
        "Custom/ReleaseSpecificShader".to_string(),
    );
    assert_eq!(
        resolve_builtin_material_shader(BUILTIN_EXTRA_GUID, 10301, &populated_mats),
        Some((
            "Custom/ReleaseSpecificParticle".to_string(),
            vec!["RELEASE_KW".to_string()]
        ))
    );
    assert_eq!(
        resolve_builtin_material_shader(BUILTIN_EXTRA_GUID, 10308, &populated_mats),
        None,
        "populated built-in material archive must not leak hardcoded 6000.0 fallback for unmapped ID 10308"
    );
    assert_eq!(
        resolve_builtin_shader_by_file_id(BUILTIN_EXTRA_GUID, 207, &populated_shaders),
        Some("Custom/ReleaseSpecificShader".to_string())
    );
    assert_eq!(
        resolve_builtin_shader_by_file_id(BUILTIN_EXTRA_GUID, 203, &populated_shaders),
        None,
        "populated built-in shader archive must not leak hardcoded 6000.0 fallback for unmapped ID 203"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn forward_profile_variant_set_and_content_hashes_match_pre_split() {
    let tmp =
        std::env::temp_dir().join(format!("unbound_precompile_parity_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let (project, reachable) = create_mock_urp_project(
        &tmp,
        FORWARD_ONLY_URP_YAML,
        FORWARD_ONLY_RENDERER_YAML,
        true,
    );
    let target = PrecompileTarget {
        target_name: "Android",
        device: GraphicsDevice::Vulkan,
        extra_shader_files: Vec::new(),
        reachable_files: Some(reachable),
    };

    // Hero.mat enables _CUSTOM_TINT. Only the forward pass and its runtime toggle survive.
    let shaders = project.assets.join("Shaders");
    let include = shaders.join("Tint.hlslinc");
    fs::write(&include, "#define TINT 0.25\n").unwrap();
    fs::create_dir_all(project.root.join("Modules")).unwrap();
    fs::write(
        project.root.join("Modules/Common.HLSLINC"),
        "#define COMMON 1\n",
    )
    .unwrap();
    fs::write(
            shaders.join("DualRP.shader"),
            minimal_shader(
                "Custom/DualRP",
                Some("UniversalPipeline"),
                &[
                    minimal_hlsl_pass(
                        Some("UniversalForward"),
                        concat!(
                            "#pragma shader_feature _ _CUSTOM_TINT\n",
                            "#pragma multi_compile _ RUNTIME_TOGGLE\n",
                            "#include \"Tint.hlslinc\"\n",
                        ),
                        "#ifdef _CUSTOM_TINT\n c.r = TINT;\n #endif\n #ifdef RUNTIME_TOGGLE\n c.g = 0.5;\n #endif\n",
                    ),
                    minimal_hlsl_pass(Some("UniversalGBuffer"), "", ""),
                ],
                None,
            ),
        )
        .unwrap();

    // Exclude the host's built-in shader installation and absolute package roots from the oracle.
    let scan = ProjectShaderScan::scan(&project, &[], &[], None, &[], true);
    let mut hasher = blake3::Hasher::new();
    hash_collected_shader_includes(&mut hasher, &scan.include_files);
    let path = tmp.join("profile.ushader");
    precompile_project_shaders(&project, &target, &path).unwrap();
    let original = fs::read(&path).unwrap();
    let bundle = PrecompiledShaderBundle::decode(&original).unwrap();
    let variants: Vec<_> = bundle
        .variants
        .iter()
        .filter(|v| v.shader_name == "Custom/DualRP")
        .map(|v| (v.program_key.as_str(), v.keywords.join(" ")))
        .collect();
    // Recorded from the unsplit implementation at e34b6d73c4 for this build profile.
    const KEY: &str =
        "5cc51b8755faa972adb5563fbf9e574e00fa8c4b848c796341f99d6f735e4287:universalforward";
    assert_eq!(
        hasher.finalize().to_hex().as_str(),
        "4847a298d4fcc72400b598d1efb4917c4ee6525d7457fe4d97475e2714b29758"
    );
    assert_eq!(
        variants,
        [
            (KEY, String::new()),
            (KEY, "_CUSTOM_TINT".into()),
            (KEY, "RUNTIME_TOGGLE".into()),
            (KEY, "RUNTIME_TOGGLE _CUSTOM_TINT".into()),
        ]
    );

    // A warm hit must be byte-identical. Editing just the include must invalidate that hit.
    assert!(
        precompile_project_shaders(&project, &target, &path)
            .unwrap()
            .from_cache
    );
    assert_eq!(fs::read(&path).unwrap(), original);
    fs::write(&include, "#define TINT 0.75\n").unwrap();
    precompile_project_shaders(&project, &target, &path).unwrap();
    assert_ne!(fs::read(&path).unwrap(), original);
    let _ = fs::remove_dir_all(tmp);
}
