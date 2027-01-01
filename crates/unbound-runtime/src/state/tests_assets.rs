use super::tests::*;
use super::*;

#[test]
fn read_only_refresh_skips_new_meta_rescans_edits_and_preserves_guid_owner() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-readonly-refresh-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let assets = dir.join("Assets");
    std::fs::create_dir_all(&assets).unwrap();

    let orig_guid = "11111111111111111111111111111111";
    let orig_meta =
        format!("fileFormatVersion: 2\nguid: {orig_guid}\nTextScriptImporter:\n  userData: \n");
    std::fs::write(assets.join("Orig.txt"), "hello").unwrap();
    std::fs::write(assets.join("Orig.txt.meta"), &orig_meta).unwrap();

    let state = test_runtime_state(&dir, true);
    let parsed_orig = Guid::parse(orig_guid).unwrap();
    assert_eq!(
        state.db().by_guid(parsed_orig).map(|a| a.path.as_str()),
        Some("Assets/Orig.txt")
    );

    // 1. Untracked new file gets no .meta under read_only.
    std::fs::write(assets.join("Untracked.txt"), "new").unwrap();
    // 2. Edited .meta on an existing asset is still rescanned read-only.
    let edited_meta = format!(
        "fileFormatVersion: 2\nguid: {orig_guid}\nlabels:\n- Tagged\nTextScriptImporter:\n  userData: \n"
    );
    std::fs::write(assets.join("Orig.txt.meta"), &edited_meta).unwrap();
    // 3. Duplicate-GUID copy must neither rewrite Copy.txt.meta nor evict Orig.txt from db.
    std::fs::write(assets.join("Copy.txt"), "copy").unwrap();
    std::fs::write(assets.join("Copy.txt.meta"), &orig_meta).unwrap();

    let results = state.refresh_assets();
    assert!(
        !assets.join("Untracked.txt.meta").exists(),
        "read-only refresh must not write a new .meta for Untracked.txt"
    );
    assert_eq!(
        std::fs::read_to_string(assets.join("Copy.txt.meta")).unwrap(),
        orig_meta,
        "read-only refresh must not rewrite duplicate-GUID Copy.txt.meta"
    );
    let db = state.db();
    let owner = db
        .by_guid(parsed_orig)
        .expect("original GUID owner must stay in db");
    assert_eq!(owner.path, "Assets/Orig.txt");
    assert!(
        owner.labels.iter().any(|l| l == "Tagged"),
        "edited .meta labels must be rescanned under read-only"
    );
    assert!(
        db.by_path("Assets/Copy.txt").is_none(),
        "duplicate-GUID copy must not replace or enter db under read-only"
    );
    assert!(
        results.iter().any(|r| {
            r.get("path").and_then(|v| v.as_str()) == Some("Assets/Copy.txt")
                && r.get("error").is_some()
        }),
        "duplicate-GUID copy under read-only must report an error: {results:?}"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn import_and_refresh_mark_new_meta_only_when_created() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-new-meta-flag-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let assets = dir.join("Assets");
    std::fs::create_dir_all(&assets).unwrap();

    let existing_guid = "22222222222222222222222222222222";
    let existing_meta =
        format!("fileFormatVersion: 2\nguid: {existing_guid}\nTextScriptImporter:\n  userData: \n");
    std::fs::write(assets.join("Existing.txt"), "hello").unwrap();
    std::fs::write(assets.join("Existing.txt.meta"), &existing_meta).unwrap();

    let state = test_runtime_state(&dir, false);

    // 1. Direct import_paths: new file without .meta gets newMeta=true; existing file does not.
    std::fs::write(assets.join("DirectFresh.txt"), "fresh").unwrap();
    let direct = state.import_paths(&[
        ImportPath {
            path: "Assets/DirectFresh.txt".to_string(),
            main: None,
            baked: false,
        },
        ImportPath {
            path: "Assets/Existing.txt".to_string(),
            main: None,
            baked: false,
        },
    ]);
    assert_eq!(
        direct[0].get("newMeta").and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(direct[1].get("newMeta"), None);

    // 2. Re-importing DirectFresh.txt now that its .meta exists must NOT set newMeta.
    let reimport = state.import_paths(&[ImportPath {
        path: "Assets/DirectFresh.txt".to_string(),
        main: None,
        baked: false,
    }]);
    assert_eq!(reimport[0].get("newMeta"), None);

    // 3. refresh_assets: brand-new file gets newMeta=true, while externally edited existing .meta does not.
    std::fs::write(assets.join("RefreshFresh.txt"), "refreshed").unwrap();
    let edited_meta = format!(
        "fileFormatVersion: 2\nguid: {existing_guid}\nlabels:\n- Edited\nTextScriptImporter:\n  userData: \n"
    );
    std::fs::write(assets.join("Existing.txt.meta"), &edited_meta).unwrap();
    let refreshed = state.refresh_assets();
    let fresh_entry = refreshed
        .iter()
        .find(|r| r.get("path").and_then(|v| v.as_str()) == Some("Assets/RefreshFresh.txt"))
        .expect("RefreshFresh.txt must appear in refresh results");
    assert_eq!(
        fresh_entry.get("newMeta").and_then(|v| v.as_bool()),
        Some(true),
        "newly created .meta via refresh must carry newMeta=true: {fresh_entry:?}"
    );
    let edited_entry = refreshed
        .iter()
        .find(|r| r.get("path").and_then(|v| v.as_str()) == Some("Assets/Existing.txt"))
        .expect("edited Existing.txt must appear in refresh results");
    assert_eq!(
        edited_entry.get("newMeta"),
        None,
        "existing asset with edited .meta must not carry newMeta: {edited_entry:?}"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[cfg(feature = "runtime-shader-compile")]
#[test]
fn shader_passes_and_compute_kernel_threads_preserve_null_backend_and_reset_pipeline() {
    struct MockRenderer;
    impl RenderBackend for MockRenderer {
        fn upload_mesh(&self, _: u64, _: owned::Mesh) {}
        fn release_mesh(&self, _: u64) {}
        fn upload_texture(&self, _: u64, _: owned::Texture) {}
        fn release_texture(&self, _: u64) {}
        fn update_material(&self, _: u64, _: owned::Material) {}
        fn release_material(&self, _: u64) {}
        fn submit_commands(&self, _: crate::render_commands::CommandBatch) {}
        fn shader_passes(&self, shader: &str) -> std::result::Result<String, String> {
            Ok(format!("{{\"from\":\"backend\",\"shader\":\"{shader}\"}}"))
        }
        fn kernel_threads(
            &self,
            _file: &str,
            _kernel: &str,
            _keywords: &[String],
        ) -> std::result::Result<[u32; 3], String> {
            Ok([1, 1, 1])
        }
    }

    let dir = std::env::temp_dir().join(format!(
        "unbound-shader-dispatch-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let assets = dir.join("Assets");
    let cg_includes = dir.join("CGIncludes");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::create_dir_all(&cg_includes).unwrap();
    std::fs::write(cg_includes.join("UnityCG.cginc"), "").unwrap();
    std::fs::write(
        assets.join("Dispatch.shader"),
        r#"Shader "Tests/Dispatch" {
            SubShader {
                Tags { "RenderPipeline" = "UniversalPipeline" }
                Pass { Name "URPPass" Tags { "LightMode" = "UniversalForward" } }
            }
            SubShader {
                Pass { Name "BuiltinPass" Tags { "LightMode" = "ForwardBase" } }
            }
        }"#,
    )
    .unwrap();
    let compute_path = assets.join("Dispatch.compute");
    std::fs::write(
        &compute_path,
        "#pragma kernel CSMain\n[numthreads(8, 4, 2)]\nvoid CSMain(uint3 id : SV_DispatchThreadID) {}\n",
    )
    .unwrap();

    let state = test_runtime_state(&dir, true);
    // Without shader declarations configured, declaration requests fail with UNAVAILABLE.
    let err = state.shader_declarations_req().err().unwrap();
    assert!(format!("{err:#}").contains(crate::shader_declarations::UNAVAILABLE));

    let decls = Arc::new(crate::shader_declarations::ShaderDeclarations::new(
        crate::shader_declarations::Inputs {
            project_roots: vec![assets.clone()],
            settings: unbound_shaders::Settings {
                includes: unbound_shaders::Includes {
                    project: dir.clone(),
                    ..Default::default()
                },
                unity_version: 6000071,
                ..Default::default()
            },
            install_cg_includes: dir.join("CGIncludes"),
            unity_data: dir.join("UnityData"),
            cache_root: dir.join("cache"),
            declarations_cache_dir: None,
            rules: Some(unbound_compat::ShaderKeywordRules::Unity6000_0),
            release: "6000.0.71f1".into(),
            builtin_sources: Arc::new(|| anyhow::bail!("offline")),
        },
    ));
    assert!(decls.shader_request("{}").is_err());

    state.set_shader_declarations(Some(decls.clone()));
    state.set_render_pipeline_tag("UniversalPipeline");

    // Headless (`NullBackend`) must still return "no renderer" even when declarations are installed.
    let null = NullBackend;
    assert!(
        dispatch_shader_passes(&state, &null, "Tests/Dispatch")
            .unwrap_err()
            .to_string()
            .contains("no renderer")
    );
    assert!(
        dispatch_compute_kernel_threads(
            &state,
            &null,
            compute_path.to_str().unwrap(),
            "CSMain",
            &[]
        )
        .unwrap_err()
        .to_string()
        .contains("no renderer")
    );

    // Non-null renderer routes through ShaderDeclarations with tracked pipeline tag.
    let renderer = MockRenderer;
    let urp: serde_json::Value =
        serde_json::from_str(&dispatch_shader_passes(&state, &renderer, "Tests/Dispatch").unwrap())
            .unwrap();
    assert_eq!(urp["passes"][0]["name"], "URPPass");
    assert_eq!(
        dispatch_compute_kernel_threads(
            &state,
            &renderer,
            compute_path.to_str().unwrap(),
            "CSMain",
            &[]
        )
        .unwrap(),
        r#"{"x":8,"y":4,"z":2}"#
    );

    // Removing declarations falls back to backend.
    state.set_shader_declarations(None);
    assert_eq!(
        dispatch_shader_passes(&state, &renderer, "Tests/Dispatch").unwrap(),
        r#"{"from":"backend","shader":"Tests/Dispatch"}"#
    );
    assert_eq!(
        dispatch_compute_kernel_threads(
            &state,
            &renderer,
            compute_path.to_str().unwrap(),
            "CSMain",
            &[]
        )
        .unwrap(),
        r#"{"x":1,"y":1,"z":1}"#
    );

    // Resetting pipeline clears previous tag so built-in SubShader is selected.
    state.set_shader_declarations(Some(decls));
    state.set_render_pipeline_tag("HDRenderPipeline");
    state.set_render_pipeline_tag("");
    let builtin: serde_json::Value =
        serde_json::from_str(&dispatch_shader_passes(&state, &renderer, "Tests/Dispatch").unwrap())
            .unwrap();
    assert_eq!(builtin["passes"][0]["name"], "BuiltinPass");

    std::fs::remove_dir_all(&dir).ok();
}

#[cfg(feature = "runtime-shader-compile")]
fn live_declarations(dir: &Path) -> Arc<crate::shader_declarations::ShaderDeclarations> {
    Arc::new(crate::shader_declarations::ShaderDeclarations::new(
        crate::shader_declarations::Inputs {
            project_roots: vec![dir.join("Assets")],
            settings: unbound_shaders::Settings {
                includes: unbound_shaders::Includes {
                    project: dir.to_owned(),
                    ..Default::default()
                },
                unity_version: 6000071,
                ..Default::default()
            },
            install_cg_includes: dir.join("CGIncludes"),
            unity_data: dir.join("UnityData"),
            cache_root: dir.join("cache"),
            declarations_cache_dir: None,
            rules: Some(unbound_compat::ShaderKeywordRules::Unity6000_0),
            release: "6000.0.71f1".into(),
            builtin_sources: Arc::new(|| anyhow::bail!("offline")),
        },
    ))
}

#[test]
fn shader_source_classification() {
    for suffix in ["inc", "H", "hlslinc", "cginc", "hlsl", "glslinc"] {
        assert_eq!(
            shader_source(&format!("Assets/Nested.{suffix}")),
            Some(ShaderSource::Include)
        );
    }
    assert_eq!(
        shader_source("Assets/Root.Shader"),
        Some(ShaderSource::Root)
    );
    assert_eq!(shader_source("Assets/Nested.h.meta"), None);
    assert_eq!(shader_source("Assets/Nested.hpp"), None);
}

#[cfg(feature = "runtime-shader-compile")]
#[test]
fn pass_only_includes_track_missing_and_shadowed_paths() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-pass-includes-{}-{}",
        std::process::id(),
        unbound_project::assetdb::now_unix_ns()
    ));
    let assets = dir.join("Assets");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::write(
        assets.join("Tint.shader"),
        r#"Shader "Tests/Tint" {
SubShader { Pass {
    HLSLPROGRAM
    #pragma vertex V
    #pragma fragment F
    #include "Tint.hlsl"
    float4 V(float4 p : POSITION) : SV_POSITION { return p; }
    float4 F() : SV_Target { return 1; }
    ENDHLSL
} }
}"#,
    )
    .unwrap();
    let live = live_declarations(&dir);
    let state = test_runtime_state(&dir, false);
    state.set_shader_declarations(Some(live.clone()));
    state.refresh_for_managed();
    let uses_color = || {
        let json: serde_json::Value =
            serde_json::from_str(&live.shader_passes("Tests/Tint", "")).unwrap();
        assert_eq!(json["found"], true);
        json["uses_sprite_color"].as_bool().unwrap()
    };
    assert!(uses_color(), "missing files use conservative batching");
    let fallback = dir.join("Tint.hlsl");
    let local = assets.join("Tint.hlsl");
    std::fs::write(&fallback, "// no sprite tint").unwrap();
    assert!(state.refresh_with_shader_changes(false).1);
    assert!(!uses_color());
    std::fs::write(&local, "float4 unity_SpriteColor;").unwrap();
    assert!(state.refresh_with_shader_changes(false).1);
    assert!(uses_color());
    std::fs::write(&fallback, "// shadowed edit").unwrap();
    assert!(!state.refresh_with_shader_changes(false).1);
    std::fs::write(&local, "// no sprite tint").unwrap();
    // A native-only refresh consumes the event. The next managed one must still
    // invalidate its pass lookup once, even though no listing entries have changed.
    state.refresh_assets();
    assert!(state.refresh_for_managed().1);
    assert!(!state.refresh_for_managed().1);
    assert!(!uses_color());
    std::fs::remove_file(local).unwrap();
    assert!(state.refresh_with_shader_changes(false).1);
    assert!(!uses_color());
    assert_eq!(live.preprocess_runs(), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(feature = "runtime-shader-compile")]
fn write_live_shader_metas(paths: &[&Path]) {
    // These are already imported assets. Creating a new importer requires global host state.
    for (i, path) in paths.iter().enumerate() {
        std::fs::write(
            unbound_assets::new_meta::meta_path(path),
            format!(
                "fileFormatVersion: 2\nguid: {:032x}\nDefaultImporter:\n",
                i + 1
            ),
        )
        .unwrap();
    }
}

#[cfg(feature = "runtime-shader-compile")]
#[test]
fn compute_pragma_includes_refresh_before_dispatch() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-compute-pragmas-{}-{}",
        std::process::id(),
        unbound_project::assetdb::now_unix_ns()
    ));
    let assets = dir.join("Assets");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::create_dir_all(dir.join("CGIncludes")).unwrap();
    std::fs::write(dir.join("CGIncludes/UnityCG.cginc"), "").unwrap();
    let file = assets.join("Live.compute");
    let leaf = assets.join("Kernels.inc");
    std::fs::write(&file, "#include_with_pragmas \"Kernels.inc\"\n").unwrap();
    std::fs::write(&leaf, "#pragma kernel First\n").unwrap();
    write_live_shader_metas(&[&file, &leaf]);
    let live = live_declarations(&dir);
    let state = test_runtime_state(&dir, false);
    state.set_shader_declarations(Some(live.clone()));
    state.refresh_for_managed();
    live.observe_compute_pragmas(&file);
    assert!(!state.refresh_for_managed().1);
    std::fs::remove_file(&leaf).unwrap();
    assert!(state.refresh_for_managed().1);
    live.observe_compute_pragmas(&file);
    std::fs::write(&leaf, "#pragma kernel Second\n").unwrap();
    assert!(state.refresh_for_managed().1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(feature = "runtime-shader-compile")]
#[test]
fn nested_includes_reload_like_clean_compiles() {
    for ext in ["inc", "h", "hlslinc", "hlsl", "cginc", "custom"] {
        let dir = std::env::temp_dir().join(format!(
            "unbound-live-includes-{}-{}-{ext}",
            std::process::id(),
            unbound_project::assetdb::now_unix_ns()
        ));
        let assets = dir.join("Assets");
        std::fs::create_dir_all(assets.join("Nested")).unwrap();
        std::fs::create_dir_all(dir.join("CGIncludes")).unwrap();
        std::fs::write(dir.join("CGIncludes/UnityCG.cginc"), "").unwrap();
        let file = assets.join("Live.compute");
        let leaf = assets.join(format!("Nested/Width.{ext}"));
        let outer = assets.join("Outer.hlsl");
        let unused = assets.join("Unused.h");
        std::fs::write(
            &file,
            r#"#pragma kernel Run
#include "Outer.hlsl"
RWStructuredBuffer<float> Result;
[numthreads(WIDTH,1,1)]
void Run(uint3 id : SV_DispatchThreadID) { Result[id.x] = 1.0; }
"#,
        )
        .unwrap();
        std::fs::write(&outer, format!("#include \"Nested/Width.{ext}\"\n")).unwrap();
        std::fs::write(&leaf, "#define WIDTH 4\n").unwrap();
        std::fs::write(&unused, "// unrelated\n").unwrap();
        write_live_shader_metas(&[&file, &outer, &leaf, &unused]);
        let state = test_runtime_state(&dir, false);
        let live = live_declarations(&dir);
        state.set_shader_declarations(Some(live.clone()));
        state.refresh_assets();
        let query = |d: &crate::shader_declarations::ShaderDeclarations| {
            d.compute_kernel_threads(file.to_str().unwrap(), "Run", &[])
                .unwrap()
        };
        assert_eq!(query(&live), Ok([4, 1, 1]));
        let runs = live.preprocess_runs();
        std::fs::write(&unused, "// unrelated edit\n").unwrap();
        state.refresh_assets();
        assert_eq!(query(&live), Ok([4, 1, 1]));
        assert_eq!(live.preprocess_runs(), runs, "unused .h recompiled {ext}");
        for width in [Some(8), None, Some(2)] {
            if let Some(width) = width {
                std::fs::write(&leaf, format!("#define WIDTH {width}\n")).unwrap();
            } else {
                std::fs::remove_file(&leaf).unwrap();
            }
            assert!(
                state.refresh_with_shader_changes(false).1,
                "managed refresh signal: {ext} width={width:?}"
            );
            let clean = query(&live_declarations(&dir));
            assert_eq!(clean.as_ref().ok().copied(), width.map(|w| [w, 1, 1]));
            assert_eq!(query(&live), clean, "nested {ext} width={width:?}");
        }
        std::fs::write(&leaf, "#define WIDTH 6\n").unwrap();
        state.refresh_assets_impl(true);
        assert_eq!(query(&live), Ok([6, 1, 1]), "full refresh: {ext}");
        std::fs::write(&leaf, "#define WIDTH 3\n").unwrap();
        state.import_paths(&[ImportPath {
            path: state.asset_path_of(&leaf).unwrap(),
            main: None,
            baked: false,
        }]);
        assert_eq!(query(&live), Ok([3, 1, 1]), "direct import: {ext}");

        // Fall back to an include under the project root, outside the asset watcher.
        let fallback = dir.join("Nested").join(leaf.file_name().unwrap());
        std::fs::create_dir(dir.join("Nested")).unwrap();
        std::fs::write(&fallback, "#define WIDTH 5\n").unwrap();
        std::fs::remove_file(&leaf).unwrap();
        assert!(state.refresh_with_shader_changes(false).1);
        assert_eq!(query(&live), Ok([5, 1, 1]));
        for width in [Some(7), None, Some(7), Some(9)] {
            if let Some(width) = width {
                std::fs::write(&fallback, format!("#define WIDTH {width}\n")).unwrap();
            } else {
                std::fs::remove_file(&fallback).unwrap();
            }
            assert!(
                state.refresh_with_shader_changes(false).1,
                "outside watcher: {ext} width={width:?}"
            );
            assert_eq!(query(&live), query(&live_declarations(&dir)));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(feature = "runtime-shader-compile")]
#[test]
fn refresh_assets_hot_reloads_added_and_modified_shaders_and_invalidates_backend() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingBackend(Arc<AtomicUsize>);
    impl RenderBackend for CountingBackend {
        fn upload_mesh(&self, _: u64, _: owned::Mesh) {}
        fn release_mesh(&self, _: u64) {}
        fn upload_texture(&self, _: u64, _: owned::Texture) {}
        fn release_texture(&self, _: u64) {}
        fn update_material(&self, _: u64, _: owned::Material) {}
        fn release_material(&self, _: u64) {}
        fn submit_commands(&self, _: crate::render_commands::CommandBatch) {}
        fn invalidate_shaders(&self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    let dir = std::env::temp_dir().join(format!(
        "unbound-shader-hot-reload-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let assets = dir.join("Assets");
    std::fs::create_dir_all(&assets).unwrap();

    let state = test_runtime_state(&dir, false);
    let invalidations = Arc::new(AtomicUsize::new(0));
    *state.backend.write_or_recover() = Arc::new(CountingBackend(invalidations.clone()));

    let decls = live_declarations(&dir);
    state.set_shader_declarations(Some(decls.clone()));

    // Prime caches before any shader exists.
    assert_eq!(state.shader_guid("Tests/HotReload"), None);
    let initial_decl: serde_json::Value = serde_json::from_str(
        &decls
            .shader_request(r#"{"name":"Tests/HotReload"}"#)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(initial_decl["found"], false);

    // Control: adding an unrelated non-shader asset does NOT invalidate shader caches.
    std::fs::write(assets.join("Note.txt"), "hello").unwrap();
    let _ = state.refresh_assets();
    assert_eq!(invalidations.load(Ordering::SeqCst), 0);

    // 1. Adding a new .shader file + .meta and calling refresh_assets() makes it immediately
    //    resolvable via shader_guid and ShaderDeclarations and invalidates the RenderBackend.
    let shader_file = assets.join("Hot.shader");
    let shader_guid = Guid::parse("aaaa1111bbbb2222cccc3333dddd4444").unwrap();
    std::fs::write(
        &shader_file,
        r#"Shader "Tests/HotReload" { SubShader { Pass { Name "PASS_V1" } } }"#,
    )
    .unwrap();
    std::fs::write(
        assets.join("Hot.shader.meta"),
        format!(
            "fileFormatVersion: 2\nguid: {shader_guid}\nShaderImporter:\n  externalObjects: {{}}\n"
        ),
    )
    .unwrap();
    let _ = state.refresh_assets();
    assert_eq!(invalidations.load(Ordering::SeqCst), 1);
    assert_eq!(state.shader_guid("Tests/HotReload"), Some(shader_guid));
    let v1_decl: serde_json::Value = serde_json::from_str(
        &decls
            .shader_request(r#"{"name":"Tests/HotReload"}"#)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(v1_decl["found"], true);
    assert_eq!(v1_decl["subshaders"][0]["passes"][0]["name"], "PASS_V1");

    // 2. Modifying the .shader file in place WITHOUT touching its .meta still invalidates on
    //    refresh_assets() and exposes the updated shader name and passes.
    std::fs::write(
        &shader_file,
        r#"Shader "Tests/HotReloadV2" { SubShader { Pass { Name "PASS_V2" } } }"#,
    )
    .unwrap();
    let _ = state.refresh_assets();
    assert_eq!(invalidations.load(Ordering::SeqCst), 2);
    assert_eq!(state.shader_guid("Tests/HotReload"), None);
    assert_eq!(state.shader_guid("Tests/HotReloadV2"), Some(shader_guid));
    let v2_decl: serde_json::Value = serde_json::from_str(
        &decls
            .shader_request(r#"{"name":"Tests/HotReloadV2"}"#)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(v2_decl["found"], true);
    assert_eq!(v2_decl["subshaders"][0]["passes"][0]["name"], "PASS_V2");

    // Control: steady-state refresh with no changes does NOT spuriously invalidate shaders.
    let _ = state.refresh_assets();
    assert_eq!(invalidations.load(Ordering::SeqCst), 2);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn refresh_and_import_reuse_session_guids_when_recreated_and_avoid_conflicts() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-guid-reuse-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let assets = dir.join("Assets");
    let mod_dir = assets.join("ModFolder");
    std::fs::create_dir_all(&mod_dir).unwrap();

    let folder_guid = "aaaa1111bbbb2222cccc3333dddd4444";
    let manifest_guid = "1111aaaa2222bbbb3333cccc4444dddd";
    let del_guid = "3333aaaa4444bbbb5555cccc6666dddd";
    let create_guid = "4444aaaa5555bbbb6666cccc7777dddd";
    let moved_guid = "5555aaaa6666bbbb7777cccc8888dddd";

    std::fs::write(
        assets.join("ModFolder.meta"),
        format!("fileFormatVersion: 2\nguid: {folder_guid}\nfolderAsset: yes\nDefaultImporter:\n  externalObjects: {{}}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"),
    )
    .unwrap();
    std::fs::write(mod_dir.join("manifest.txt"), "v1\n").unwrap();
    std::fs::write(
        mod_dir.join("manifest.txt.meta"),
        format!("fileFormatVersion: 2\nguid: {manifest_guid}\nTextScriptImporter:\n  externalObjects: {{}}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"),
    )
    .unwrap();
    std::fs::write(assets.join("DelFile.txt"), "v1\n").unwrap();
    std::fs::write(
        assets.join("DelFile.txt.meta"),
        format!("fileFormatVersion: 2\nguid: {del_guid}\nTextScriptImporter:\n  externalObjects: {{}}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"),
    )
    .unwrap();
    std::fs::write(assets.join("Recreated.mat"), "%YAML 1.1\n").unwrap();
    std::fs::write(
        assets.join("Recreated.mat.meta"),
        format!("fileFormatVersion: 2\nguid: {create_guid}\nNativeFormatImporter:\n  mainObjectFileID: 2100000\n"),
    )
    .unwrap();
    std::fs::write(assets.join("MovedSrc.txt"), "src\n").unwrap();
    std::fs::write(
        assets.join("MovedSrc.txt.meta"),
        format!("fileFormatVersion: 2\nguid: {moved_guid}\nTextScriptImporter:\n  externalObjects: {{}}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"),
    )
    .unwrap();

    let state = test_runtime_state(&dir, false);

    // 1. Delete folder + recreate without .meta + refresh -> both folder & child reuse GUIDs
    // (matches Unity 6000.0.71f1 Editor).
    std::fs::remove_dir_all(&mod_dir).unwrap();
    std::fs::remove_file(assets.join("ModFolder.meta")).unwrap();
    std::fs::create_dir_all(&mod_dir).unwrap();
    std::fs::write(mod_dir.join("manifest.txt"), "v2\n").unwrap();
    let _ = state.refresh_assets();
    assert_eq!(
        state
            .db()
            .by_path("Assets/ModFolder")
            .map(|a| a.guid.to_string()),
        Some(folder_guid.to_string())
    );
    assert_eq!(
        state
            .db()
            .by_path("Assets/ModFolder/manifest.txt")
            .map(|a| a.guid.to_string()),
        Some(manifest_guid.to_string())
    );

    // 2. Delete .meta alone + refresh -> reuses GUID.
    std::fs::remove_file(mod_dir.join("manifest.txt.meta")).unwrap();
    let _ = state.refresh_assets();
    assert_eq!(
        state
            .db()
            .by_path("Assets/ModFolder/manifest.txt")
            .map(|a| a.guid.to_string()),
        Some(manifest_guid.to_string())
    );

    // 3. Delete asset + refresh (asset leaves DB) + recreate + refresh -> reuses GUID.
    std::fs::remove_file(assets.join("DelFile.txt")).unwrap();
    std::fs::remove_file(assets.join("DelFile.txt.meta")).unwrap();
    let _ = state.refresh_assets();
    assert!(state.db().by_path("Assets/DelFile.txt").is_none());
    std::fs::write(assets.join("DelFile.txt"), "v2\n").unwrap();
    let _ = state.refresh_assets();
    assert_eq!(
        state
            .db()
            .by_path("Assets/DelFile.txt")
            .map(|a| a.guid.to_string()),
        Some(del_guid.to_string())
    );

    // 4. Delete asset via import_paths + recreate via import_paths (CreateAsset path) -> reuses GUID.
    std::fs::remove_file(assets.join("Recreated.mat")).unwrap();
    std::fs::remove_file(assets.join("Recreated.mat.meta")).unwrap();
    let _ = state.import_paths(&[ImportPath {
        path: "Assets/Recreated.mat".into(),
        main: None,
        baked: false,
    }]);
    assert!(state.db().by_path("Assets/Recreated.mat").is_none());
    std::fs::write(assets.join("Recreated.mat"), "%YAML 1.1\n").unwrap();
    let _ = state.import_paths(&[ImportPath {
        path: "Assets/Recreated.mat".into(),
        main: Some(2100000),
        baked: false,
    }]);
    assert_eq!(
        state
            .db()
            .by_path("Assets/Recreated.mat")
            .map(|a| a.guid.to_string()),
        Some(create_guid.to_string())
    );

    // 5. Control: if another file on disk claims the old GUID during the same refresh (moved
    // outside AssetDatabase), the recreated original path gets a fresh GUID and never steals
    // the moved file's GUID.
    std::fs::rename(assets.join("MovedSrc.txt"), assets.join("ZzzMovedDst.txt")).unwrap();
    std::fs::rename(
        assets.join("MovedSrc.txt.meta"),
        assets.join("ZzzMovedDst.txt.meta"),
    )
    .unwrap();
    std::fs::write(assets.join("MovedSrc.txt"), "new content at old path\n").unwrap();
    let _ = state.refresh_assets();
    let dst_guid = state
        .db()
        .by_path("Assets/ZzzMovedDst.txt")
        .map(|a| a.guid.to_string())
        .unwrap();
    let src_new_guid = state
        .db()
        .by_path("Assets/MovedSrc.txt")
        .map(|a| a.guid.to_string())
        .unwrap();
    assert_eq!(dst_guid, moved_guid);
    assert_ne!(src_new_guid, moved_guid);

    // 6. Control: a fresh RuntimeState (new Editor session) does NOT reuse a GUID deleted in a
    // previous session.
    std::fs::remove_file(assets.join("DelFile.txt")).unwrap();
    std::fs::remove_file(assets.join("DelFile.txt.meta")).unwrap();
    let fresh_session = test_runtime_state(&dir, false);
    std::fs::write(assets.join("DelFile.txt"), "v3\n").unwrap();
    let _ = fresh_session.refresh_assets();
    let new_session_guid = fresh_session
        .db()
        .by_path("Assets/DelFile.txt")
        .map(|a| a.guid.to_string())
        .unwrap();
    assert_ne!(new_session_guid, del_guid);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn incremental_refresh_handles_add_edit_delete_rename_nested_dirs_symlinks_packages_and_fallback() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-incremental-refresh-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let assets = dir.join("Assets");
    let pkg_root = dir.join("Packages").join("com.local.demo");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::create_dir_all(&pkg_root).unwrap();

    let script_guid = "10101010101010101010101010101010";
    let meta_guid = "20202020202020202020202020202020";
    let pkg_guid = "30303030303030303030303030303030";
    std::fs::write(assets.join("Player.cs"), "class Player { int a = 1; }\n").unwrap();
    std::fs::write(
        assets.join("Player.cs.meta"),
        format!(
            "fileFormatVersion: 2\nguid: {script_guid}\nMonoImporter:\n  executionOrder: 0\n  userData: \n"
        ),
    )
    .unwrap();
    std::fs::write(assets.join("Labeled.txt"), "v1\n").unwrap();
    std::fs::write(
        assets.join("Labeled.txt.meta"),
        format!(
            "fileFormatVersion: 2\nguid: {meta_guid}\nlabels:\n- Alpha\nTextScriptImporter:\n  userData: \n"
        ),
    )
    .unwrap();
    std::fs::write(pkg_root.join("Pkg.txt"), "pkg-v1\n").unwrap();
    std::fs::write(
        pkg_root.join("Pkg.txt.meta"),
        format!("fileFormatVersion: 2\nguid: {pkg_guid}\nTextScriptImporter:\n  userData: \n"),
    )
    .unwrap();

    // Build a RuntimeState with BOTH `Assets` and an embedded package root in `scan_roots`.
    let db = Arc::new(AssetDb::scan(&[
        unbound_project::assetdb::Root {
            dir: &assets,
            virtual_path: "Assets".to_string(),
        },
        unbound_project::assetdb::Root {
            dir: &pkg_root,
            virtual_path: "Packages/com.local.demo".to_string(),
        },
    ]));
    let resources = resources_of(&db);
    let scan_roots = vec![assets.clone(), pkg_root.clone()];
    let asset_watcher = crate::asset_watch::AssetRefreshWatcher::new(
        &scan_roots,
        &unbound_project::unbound_dir(&dir),
    );
    let state = RuntimeState {
        project_root: dir.clone(),
        unity_data: dir.clone(),
        asset_roots: vec![
            (assets.clone(), "Assets".to_string()),
            (pkg_root.clone(), "Packages/com.local.demo".to_string()),
        ],
        scan_roots,
        editable_roots: vec![assets.clone(), pkg_root.clone()],
        read_only: false,
        new_meta_measured: true,
        guid_only_cubes: Default::default(),
        scripted_extensions: RwLock::new(None),
        player_import_ctx: RwLock::new(None),
        release: "6000.0.71f1".to_string(),
        unity_version: unbound_compat::UnityVersion::new(6000, 0, 71),
        lightmap_encoding_quality: std::collections::BTreeMap::new(),
        hdr_cubemap_encoding_quality: std::collections::BTreeMap::new(),
        startup_new_metas: Default::default(),
        font_colr_native_hinting: true,
        new_meta: unbound_assets::new_meta::MetaContext::default(),
        remembered_guids: seed_remembered_guids(&db),
        db: RwLock::new(db),
        db_fingerprint: RwLock::new(None),
        session_nonce: next_session_nonce(),
        session_yaml_epoch: AtomicU64::new(0),
        loader: DocumentLoader::new(Box::new(|_| None)),
        resources: RwLock::new(resources),
        texture_mip_biases: Default::default(),
        backend: RwLock::new(Arc::new(NullBackend)),
        imports: AssetCache::for_project(&dir),
        texture_importer: RwLock::new(TextureImporter::default()),
        model_importer: unbound_assets::ModelImporter::default(),
        textures: RwLock::new(HashMap::new()),
        texture_handles: RwLock::new(HashMap::new()),
        texture_sources: RwLock::new(HashMap::new()),
        texture_source_by_guid: RwLock::new(HashMap::new()),
        texture_importer_rev: AtomicU64::new(0),
        meta_summaries: RwLock::new(HashMap::new()),
        main_type_cache: RwLock::new(None),
        yaml_main_ids: RwLock::new(HashMap::new()),
        generated: RwLock::new(HashMap::new()),
        shaders: RwLock::new(None),
        startup_time: std::time::SystemTime::now(),
        shader_file_cache: RwLock::new(None),
        pending_managed_shader_refresh: AtomicBool::new(false),
        asset_watcher,
        has_symlinks: AtomicBool::new(false),
        builtin_shader_roots: Vec::new(),
        builtin_shaders: RwLock::new(None),
        audio_importer: RwLock::new(AudioImporter::default()),
        audio_meta: Mutex::new(AudioMetaCache::load(
            &unbound_project::unbound_dir(&dir).join("Imports"),
        )),
        loaded_audio_guids: Mutex::new(HashSet::new()),
        bundle_audio_sources: Mutex::new(HashMap::new()),
        scene_prefetch: Mutex::new(crate::scene_prefetch::ScenePrefetchCache::default()),
        yaml_guid_cache: crate::scene_prefetch::YamlGuidCache::default(),
        loaded_atlas_blobs: RwLock::new(HashSet::new()),
        models: Mutex::new(ModelCache::new(MODEL_CACHE_MAX_BYTES)),
        models_non_empty: AtomicBool::new(false),
        audio: crate::audio::Engine::new(crate::audio::ProjectAudioSettings::default(), true),
        play_mode_atlases: None,
        build_mode_atlases: None,
        sprite_packer_mode: 0,
        build_atlas_index: RwLock::new(None),
        atlas_index: RwLock::new(None),
        atlas_pack_lock: Mutex::new(()),
        atlases: RwLock::new(None),
        traced_texels: std::sync::Mutex::new(None),
        shader_declarations: RwLock::new(None),
        render_pipeline: RwLock::new(String::new()),
        standalone_pack: None,
    };

    // 1. Editing an existing `.cs` file in place without touching its `.meta` produces zero
    //    AssetDb changes AND preserves cached `db_fingerprint` without invalidating caches.
    let fp_initial = state.db_fingerprint();
    std::fs::write(assets.join("Player.cs"), "class Player { int a = 2; }\n").unwrap();
    let edit_cs_res = state.refresh_assets();
    assert!(
        edit_cs_res.is_empty(),
        "in-place .cs edit without .meta change should emit no AssetDb changes: {edit_cs_res:?}"
    );
    assert!(
        state.db_fingerprint.read_or_recover().is_some(),
        "no-op refresh must not clear db_fingerprint cache"
    );
    assert_eq!(state.db_fingerprint(), fp_initial);

    // 2. Same-second, same-length in-place `.meta` edit ("Alpha" -> "Brav0") is detected!
    std::fs::write(
        assets.join("Labeled.txt.meta"),
        format!(
            "fileFormatVersion: 2\nguid: {meta_guid}\nlabels:\n- Brav0\nTextScriptImporter:\n  userData: \n"
        ),
    )
    .unwrap();
    let meta_edit = state.refresh_assets();
    assert!(
        meta_edit
            .iter()
            .any(|r| r.get("path").and_then(|v| v.as_str()) == Some("Assets/Labeled.txt")),
        "same-length in-place .meta edit must be detected: {meta_edit:?}"
    );
    assert_eq!(
        state.db().by_path("Assets/Labeled.txt").unwrap().labels,
        vec!["Brav0".to_string()]
    );

    // 3. Nested newly created directory tree (`mkdir -p` + file) without `.meta` files gets
    //    `.meta`s and enters `AssetDb` even when created rapidly before new watches attach.
    let deep = assets.join("Deep/Nested/Sub");
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(deep.join("Leaf.txt"), "leaf\n").unwrap();
    let deep_res = state.refresh_assets();
    for expected in [
        "Assets/Deep",
        "Assets/Deep/Nested",
        "Assets/Deep/Nested/Sub",
        "Assets/Deep/Nested/Sub/Leaf.txt",
    ] {
        assert!(
            state.db().by_path(expected).is_some(),
            "{expected} must be imported by incremental refresh: {deep_res:?}"
        );
    }

    // 4. Subsequent edit inside the newly watched nested dir is caught incrementally.
    let leaf_guid = state
        .db()
        .by_path("Assets/Deep/Nested/Sub/Leaf.txt")
        .unwrap()
        .guid;
    std::fs::write(
        deep.join("Leaf.txt.meta"),
        format!(
            "fileFormatVersion: 2\nguid: {leaf_guid}\nlabels:\n- DeepTag\nTextScriptImporter:\n  userData: \n"
        ),
    )
    .unwrap();
    let _ = state.refresh_assets();
    assert_eq!(
        state
            .db()
            .by_path("Assets/Deep/Nested/Sub/Leaf.txt")
            .unwrap()
            .labels,
        vec!["DeepTag".to_string()]
    );

    // 5. Rename a directory and verify old descendants leave `db` and new paths enter `db`.
    std::fs::rename(assets.join("Deep"), assets.join("DeepRenamed")).unwrap();
    std::fs::rename(assets.join("Deep.meta"), assets.join("DeepRenamed.meta")).unwrap();
    let _ = state.refresh_assets();
    assert!(state.db().by_path("Assets/Deep").is_none());
    assert!(
        state
            .db()
            .by_path("Assets/Deep/Nested/Sub/Leaf.txt")
            .is_none()
    );
    assert_eq!(
        state
            .db()
            .by_path("Assets/DeepRenamed/Nested/Sub/Leaf.txt")
            .map(|a| a.guid),
        Some(leaf_guid)
    );

    // 6. Delete asset alone leaving an orphan `.meta` removes it from `db`.
    std::fs::remove_file(assets.join("Labeled.txt")).unwrap();
    let del_res = state.refresh_assets();
    assert!(state.db().by_path("Assets/Labeled.txt").is_none());
    assert!(
        del_res
            .iter()
            .any(|r| r.get("removed").and_then(|v| v.as_str()) == Some(meta_guid)),
        "deleted asset with orphan .meta must report removed GUID: {del_res:?}"
    );

    // 7. Embedded package changes under `scan_roots` are detected incrementally.
    std::fs::write(pkg_root.join("PkgNew.txt"), "new-pkg-file\n").unwrap();
    let _ = state.refresh_assets();
    assert!(
        state
            .db()
            .by_path("Packages/com.local.demo/PkgNew.txt")
            .is_some()
    );

    // 8. Forced overflow / Tier 2 fallback recovers cleanly and catches changes.
    if let Some(watcher) = &state.asset_watcher {
        watcher.mark_needs_full_scan();
    }
    std::fs::write(assets.join("AfterOverflow.txt"), "recovered\n").unwrap();
    let _ = state.refresh_assets();
    assert!(state.db().by_path("Assets/AfterOverflow.txt").is_some());

    // 9. Explicit full refresh produces clean empty diff when steady.
    assert!(state.refresh_assets_impl(true).is_empty());

    // 10. Creating `Assets/StreamingAssets/...` incrementally assigns `DefaultImporter`.
    let streaming = assets.join("StreamingAssets");
    std::fs::create_dir_all(&streaming).unwrap();
    std::fs::write(streaming.join("Data.txt"), "stream-payload\n").unwrap();
    let _ = state.refresh_assets();
    assert_eq!(
        state
            .db()
            .by_path("Assets/StreamingAssets/Data.txt")
            .and_then(|a| a.importer.as_deref()),
        Some("DefaultImporter"),
        "incrementally created files under Assets/StreamingAssets must use DefaultImporter"
    );

    // 11. Replacing a tracked directory with a regular file (while keeping its `.meta`)
    //     must drop all former descendants and update `is_folder` to `false`.
    let replaced_dir = assets.join("ReplacedDir");
    std::fs::create_dir_all(&replaced_dir).unwrap();
    std::fs::write(replaced_dir.join("Ghost.txt"), "child\n").unwrap();
    let _ = state.refresh_assets();
    assert!(state.db().by_path("Assets/ReplacedDir").unwrap().is_folder);
    assert!(state.db().by_path("Assets/ReplacedDir/Ghost.txt").is_some());
    std::fs::remove_dir_all(&replaced_dir).unwrap();
    std::fs::write(&replaced_dir, "now-a-file\n").unwrap();
    let _ = state.refresh_assets();
    assert!(
        state.db().by_path("Assets/ReplacedDir/Ghost.txt").is_none(),
        "replacing a tracked directory with a regular file must not leave ghost descendants"
    );
    assert!(
        !state.db().by_path("Assets/ReplacedDir").unwrap().is_folder,
        "replaced path must now be tracked as a regular file"
    );

    // 12. Moving a `.meta`-less directory with tracked children must drop old descendants
    //     without leaving ghosts or causing GUID collisions.
    let no_meta_dir = assets.join("NoMetaDir");
    let no_meta_child_guid = "40404040404040404040404040404040";
    std::fs::create_dir_all(&no_meta_dir).unwrap();
    std::fs::write(no_meta_dir.join("Child.txt"), "child-v1\n").unwrap();
    std::fs::write(
        no_meta_dir.join("Child.txt.meta"),
        format!(
            "fileFormatVersion: 2\nguid: {no_meta_child_guid}\nTextScriptImporter:\n  userData: \n"
        ),
    )
    .unwrap();
    let _ = state.refresh_assets();
    // Remove the directory's own `.meta` and db entry to simulate an untracked/unmeasured
    // parent folder whose children remain tracked in `AssetDb`.
    let _ = std::fs::remove_file(assets.join("NoMetaDir.meta"));
    {
        let mut db_clone = (*state.db()).clone();
        db_clone.remove_path("Assets/NoMetaDir");
        *state.db.write_or_recover() = Arc::new(db_clone);
    }
    assert!(state.db().by_path("Assets/NoMetaDir").is_none());
    assert!(state.db().by_path("Assets/NoMetaDir/Child.txt").is_some());
    std::fs::rename(&no_meta_dir, assets.join("MovedNoMetaDir")).unwrap();
    let _ = state.refresh_assets();
    assert!(
        state.db().by_path("Assets/NoMetaDir/Child.txt").is_none(),
        "moving a .meta-less directory must remove its old tracked children"
    );
    assert_eq!(
        state
            .db()
            .by_path("Assets/MovedNoMetaDir/Child.txt")
            .map(|a| a.guid.to_string()),
        Some(no_meta_child_guid.to_string()),
        "moved child must retain its GUID without collision"
    );

    // 13. External deletion of `watcher-fence-*` recovers on the next full resync and
    //     subsequent incremental drains succeed without timing out.
    #[cfg(target_os = "linux")]
    {
        let unbound_dir = unbound_project::unbound_dir(&dir);
        for entry in std::fs::read_dir(&unbound_dir).unwrap().flatten() {
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with("watcher-fence-")
            {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
        std::fs::write(assets.join("FenceRecover1.txt"), "r1\n").unwrap();
        let _ = state.refresh_assets();
        assert!(state.db().by_path("Assets/FenceRecover1.txt").is_some());

        // The watcher must now be healthy again with its fence re-watched.
        std::fs::write(assets.join("FenceRecover2.txt"), "r2\n").unwrap();
        let dirty = state
            .asset_watcher
            .as_ref()
            .expect("linux watcher")
            .drain_dirty();
        assert!(
            dirty
                .as_ref()
                .is_some_and(|d| d.contains(&assets.join("FenceRecover2.txt"))),
            "after fence recovery, drain_dirty must succeed incrementally without timeout: {dirty:?}"
        );
        // Force a full refresh to consume FenceRecover2.txt since we already drained it.
        let _ = state.refresh_assets_impl(true);
        assert!(state.db().by_path("Assets/FenceRecover2.txt").is_some());
    }

    // 14. Symlinked directory created at runtime falls back to Tier 2 and detects edits inside
    //     the external symlink target.
    #[cfg(unix)]
    {
        let ext_dir = dir.join("ExternalLinked");
        std::fs::create_dir_all(&ext_dir).unwrap();
        std::fs::write(ext_dir.join("Linked.txt"), "ext-v1\n").unwrap();
        std::os::unix::fs::symlink(&ext_dir, assets.join("LinkedDir")).unwrap();
        let _ = state.refresh_assets();
        assert!(
            state.has_symlinks.load(Ordering::Relaxed),
            "creating a symlink must flag has_symlinks"
        );
        assert!(state.db().by_path("Assets/LinkedDir/Linked.txt").is_some());
        let linked_guid = state
            .db()
            .by_path("Assets/LinkedDir/Linked.txt")
            .unwrap()
            .guid;
        std::fs::write(
            ext_dir.join("Linked.txt.meta"),
            format!(
                "fileFormatVersion: 2\nguid: {linked_guid}\nlabels:\n- ExternalEdit\nTextScriptImporter:\n  userData: \n"
            ),
        )
        .unwrap();
        let _ = state.refresh_assets();
        assert_eq!(
            state
                .db()
                .by_path("Assets/LinkedDir/Linked.txt")
                .unwrap()
                .labels,
            vec!["ExternalEdit".to_string()],
            "edits inside external symlink target must be detected via Tier 2 fallback"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn symlinked_assets_root_disables_watcher_and_detects_edits_via_fallback() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-symlink-root-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let real_assets = dir.join("RealAssets");
    let project_dir = dir.join("ProjectView");
    let assets_link = project_dir.join("Assets");
    std::fs::create_dir_all(&real_assets).unwrap();
    std::fs::create_dir_all(&project_dir).unwrap();
    std::os::unix::fs::symlink(&real_assets, &assets_link).unwrap();

    let guid = "50505050505050505050505050505050";
    std::fs::write(real_assets.join("Item.txt"), "v1\n").unwrap();
    std::fs::write(
        real_assets.join("Item.txt.meta"),
        format!("fileFormatVersion: 2\nguid: {guid}\nTextScriptImporter:\n  userData: \n"),
    )
    .unwrap();

    let db = AssetDb::scan(&[unbound_project::assetdb::Root {
        dir: &assets_link,
        virtual_path: "Assets".to_string(),
    }]);
    assert!(
        db.has_symlinks(),
        "scanning a symlinked Assets root must set has_symlinks"
    );
    assert!(
        crate::asset_watch::AssetRefreshWatcher::new(
            std::slice::from_ref(&assets_link),
            &unbound_project::unbound_dir(&project_dir),
        )
        .is_none(),
        "AssetRefreshWatcher::new must reject symlinked roots"
    );

    let delta = unbound_project::assetdb::scan_changes_and_missing(
        &db,
        &[unbound_project::assetdb::Root {
            dir: &assets_link,
            virtual_path: "Assets".to_string(),
        }],
        |_| true,
        unbound_assets::new_meta::is_folder_plugin,
    );
    assert!(
        delta.saw_symlinks,
        "scan_changes_and_missing must flag saw_symlinks for a symlinked root"
    );

    // Verify RuntimeState detects edits inside the symlinked root via Tier 2 fallback.
    let db = Arc::new(db);
    let resources = resources_of(&db);
    let state = RuntimeState {
        project_root: project_dir.clone(),
        unity_data: project_dir.clone(),
        asset_roots: vec![(assets_link.clone(), "Assets".to_string())],
        scan_roots: vec![assets_link.clone()],
        editable_roots: vec![assets_link.clone()],
        read_only: false,
        new_meta_measured: true,
        guid_only_cubes: Default::default(),
        scripted_extensions: RwLock::new(None),
        player_import_ctx: RwLock::new(None),
        release: "6000.0.71f1".to_string(),
        unity_version: unbound_compat::UnityVersion::new(6000, 0, 71),
        lightmap_encoding_quality: std::collections::BTreeMap::new(),
        hdr_cubemap_encoding_quality: std::collections::BTreeMap::new(),
        startup_new_metas: Default::default(),
        font_colr_native_hinting: true,
        new_meta: unbound_assets::new_meta::MetaContext::default(),
        remembered_guids: seed_remembered_guids(&db),
        db: RwLock::new(db),
        db_fingerprint: RwLock::new(None),
        session_nonce: next_session_nonce(),
        session_yaml_epoch: AtomicU64::new(0),
        loader: DocumentLoader::new(Box::new(|_| None)),
        resources: RwLock::new(resources),
        texture_mip_biases: Default::default(),
        backend: RwLock::new(Arc::new(NullBackend)),
        imports: AssetCache::for_project(&project_dir),
        texture_importer: RwLock::new(TextureImporter::default()),
        model_importer: unbound_assets::ModelImporter::default(),
        textures: RwLock::new(HashMap::new()),
        texture_handles: RwLock::new(HashMap::new()),
        texture_sources: RwLock::new(HashMap::new()),
        texture_source_by_guid: RwLock::new(HashMap::new()),
        texture_importer_rev: AtomicU64::new(0),
        meta_summaries: RwLock::new(HashMap::new()),
        main_type_cache: RwLock::new(None),
        yaml_main_ids: RwLock::new(HashMap::new()),
        generated: RwLock::new(HashMap::new()),
        shaders: RwLock::new(None),
        startup_time: std::time::SystemTime::now(),
        shader_file_cache: RwLock::new(None),
        pending_managed_shader_refresh: AtomicBool::new(false),
        asset_watcher: None,
        has_symlinks: AtomicBool::new(true),
        builtin_shader_roots: Vec::new(),
        builtin_shaders: RwLock::new(None),
        audio_importer: RwLock::new(AudioImporter::default()),
        audio_meta: Mutex::new(AudioMetaCache::load(
            &unbound_project::unbound_dir(&project_dir).join("Imports"),
        )),
        loaded_audio_guids: Mutex::new(HashSet::new()),
        bundle_audio_sources: Mutex::new(HashMap::new()),
        scene_prefetch: Mutex::new(crate::scene_prefetch::ScenePrefetchCache::default()),
        yaml_guid_cache: crate::scene_prefetch::YamlGuidCache::default(),
        loaded_atlas_blobs: RwLock::new(HashSet::new()),
        models: Mutex::new(ModelCache::new(MODEL_CACHE_MAX_BYTES)),
        models_non_empty: AtomicBool::new(false),
        audio: crate::audio::Engine::new(crate::audio::ProjectAudioSettings::default(), true),
        play_mode_atlases: None,
        build_mode_atlases: None,
        sprite_packer_mode: 0,
        build_atlas_index: RwLock::new(None),
        atlas_index: RwLock::new(None),
        atlas_pack_lock: Mutex::new(()),
        atlases: RwLock::new(None),
        traced_texels: std::sync::Mutex::new(None),
        shader_declarations: RwLock::new(None),
        render_pipeline: RwLock::new(String::new()),
        standalone_pack: None,
    };

    std::fs::write(real_assets.join("AddedUnderLink.txt"), "hello\n").unwrap();
    let _ = state.refresh_assets();
    assert!(
        state.db().by_path("Assets/AddedUnderLink.txt").is_some(),
        "edits inside a symlinked Assets root must be detected via Tier 2 fallback"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn asset_list_json_emits_package_guid_and_path_aliases_without_bloating_plain_assets() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-state-asset-list-aliases-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let assets = dir.join("Assets");
    let pkg_root = dir.join("UnboundPackages/com.unbound.sample");
    let prefabs = pkg_root.join("Prefabs");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::create_dir_all(&prefabs).unwrap();

    let plain_guid = "11111111111111111111111111111111";
    std::fs::write(assets.join("Note.txt"), "hello\n").unwrap();
    std::fs::write(
        assets.join("Note.txt.meta"),
        format!("fileFormatVersion: 2\nguid: {plain_guid}\nTextScriptImporter:\n"),
    )
    .unwrap();

    let prefab_guid = "22222222222222222222222222222222";
    let alias_guid = "c116b7497ab8ca34c9188965d4295e27";
    std::fs::write(
        prefabs.join("Rig.prefab"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &100\nGameObject:\n  m_Name: Rig\n",
    )
    .unwrap();
    std::fs::write(
        prefabs.join("Rig.prefab.meta"),
        format!("fileFormatVersion: 2\nguid: {prefab_guid}\nPrefabImporter:\n"),
    )
    .unwrap();
    std::fs::write(
        pkg_root.join("Prefabs.meta"),
        "fileFormatVersion: 2\nguid: 33333333333333333333333333333333\nfolderAsset: yes\nDefaultImporter:\n",
    )
    .unwrap();

    let state = test_runtime_state(&dir, false);
    let mut guid_map = std::collections::BTreeMap::new();
    guid_map.insert(alias_guid.to_string(), "Prefabs/Rig.prefab".to_string());
    let pkg = unbound_project::packages::Package {
        name: "com.unbound.sample".into(),
        version: "2.1.0".into(),
        source: unbound_project::packages::PackageSource::Unbound,
        root: pkg_root.clone(),
        testable: false,
        replaces: Some("com.unity.sample".into()),
        replaced_requested_version: Some("2.1.0".into()),
        compat_version: Some("2.1.0".into()),
        compat: Some(unbound_project::packages::UnboundCompat {
            schema_version: 1,
            replaces: "com.unity.sample".into(),
            compat_version: "2.1.0".into(),
            supported_versions: ">=2.1.0 <3.0.0".into(),
            virtual_path_alias: true,
            asmdef_guid_map: Default::default(),
            guid_map,
        }),
    };
    let mut combined_db = AssetDb::scan(&[
        unbound_project::assetdb::Root {
            dir: &assets,
            virtual_path: "Assets".into(),
        },
        unbound_project::assetdb::Root {
            dir: &pkg_root,
            virtual_path: "Packages/com.unbound.sample".into(),
        },
    ]);
    combined_db.apply_package_aliases(&[pkg]);
    state.update_db(true, |db| *db = combined_db);

    let list: Vec<serde_json::Value> =
        serde_json::from_str(&super::asset_list_json(&state).unwrap()).unwrap();

    // Plain Assets/ entry omits empty alias fields completely.
    let plain = list
        .iter()
        .find(|e| e["guid"].as_str() == Some(plain_guid))
        .expect("plain asset listed");
    assert!(plain.get("aliasGuids").is_none());
    assert!(plain.get("aliasPaths").is_none());

    // Replaced package prefab appears exactly once with both aliasGuids and aliasPaths.
    let prefab_entries: Vec<_> = list
        .iter()
        .filter(|e| e["guid"].as_str() == Some(prefab_guid))
        .collect();
    assert_eq!(prefab_entries.len(), 1);
    let prefab = prefab_entries[0];
    assert_eq!(
        prefab["path"].as_str(),
        Some("Packages/com.unbound.sample/Prefabs/Rig.prefab")
    );
    assert_eq!(prefab["aliasGuids"], serde_json::json!([alias_guid]));
    assert_eq!(
        prefab["aliasPaths"],
        serde_json::json!(["Packages/com.unity.sample/Prefabs/Rig.prefab"])
    );

    // Replaced package root exposes its virtual path alias and root GUID alias.
    let root_entry = list
        .iter()
        .find(|e| e["path"].as_str() == Some("Packages/com.unbound.sample"))
        .expect("package root listed");
    assert_eq!(
        root_entry["aliasPaths"],
        serde_json::json!(["Packages/com.unity.sample"])
    );
    assert!(
        root_entry["aliasGuids"]
            .as_array()
            .is_some_and(|a| a.len() == 1)
    );

    // asset-info resolves both alias GUID and virtual alias path, and rejects unknown GUIDs.
    let info_by_alias: serde_json::Value = serde_json::from_str(
        &super::asset_info_json(&state, &format!("{{\"guid\":\"{alias_guid}\"}}")).unwrap(),
    )
    .unwrap();
    assert_eq!(info_by_alias["guid"].as_str(), Some(prefab_guid));
    assert_eq!(
        info_by_alias["path"].as_str(),
        Some("Packages/com.unbound.sample/Prefabs/Rig.prefab")
    );

    let info_by_vpath: serde_json::Value = serde_json::from_str(
        &super::asset_info_json(
            &state,
            r#"{"path":"Packages/com.unity.sample/Prefabs/Rig.prefab"}"#,
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(info_by_vpath["guid"].as_str(), Some(prefab_guid));

    assert!(
        super::asset_info_json(&state, r#"{"guid":"99999999999999999999999999999999"}"#).is_err()
    );

    let _ = std::fs::remove_dir_all(&dir);
}
