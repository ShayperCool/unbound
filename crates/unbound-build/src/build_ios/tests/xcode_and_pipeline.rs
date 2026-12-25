use super::*;

#[test]
fn generate_xcode_project_wires_managed_aot_libraries_and_force_load() {
    let dir = std::env::temp_dir().join(format!("unbound-ios-pbx-aot-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    generate_xcode_project(
        &dir,
        &XcodeProjectSpec {
            product_name: "SampleAot",
            bundle_id: "com.example.sampleaot",
            version_name: "1.0.0",
            build_number: "1",
            deployment_target: "15.0",
            team_id: None,
            has_google_service_plist: false,
            has_managed_aot: true,
            has_physx: true,
            compile_launch_storyboard: true,
            compile_asset_catalog: true,
            fallback_bundle_icons: &[],
            staged_plugins: &[],
            needs_native_lib_build_phase: false,
        },
    )
    .unwrap();
    let pbx = fs::read_to_string(dir.join("Unity-iPhone.xcodeproj/project.pbxproj")).unwrap();
    let _ = fs::remove_dir_all(&dir);

    assert!(pbx.contains("libunbound_managed.a"));
    assert!(pbx.contains("libunbound_managed_bootstrap.a"));
    assert!(pbx.contains("-Wl,-force_load,$(SRCROOT)/Libraries/libunbound_managed_bootstrap.a"));
    assert!(pbx.contains("UNBOUND_IOS_HAS_MANAGED=1"));
    assert!(pbx.contains("libunbound_physx.a"));
    assert!(pbx.contains("-licucore"));
    assert!(pbx.contains("-lz"));
    assert!(pbx.contains("GSS.framework"));
}

#[test]
fn astc_utex_umesh_and_material_packing_roundtrip() {
    let rgba = vec![180u8; 16 * 16 * 4];
    let blocks = unbound_assets::texture::compress_astc_rgba(&rgba, 16, 16, 4, 50).unwrap();
    assert_eq!(blocks.len(), 16 * 16); // 4x4 blocks * 16 bytes
    let utex = unbound_bundle::utex::encode_mips(
        unbound_bundle::utex::UtexFormat::Astc4x4,
        true,
        16,
        16,
        0,
        1,
        &[(16, 16, &blocks[..])],
    )
    .unwrap();
    assert_eq!(&utex[..4], b"UTEX");
    let parsed = unbound_bundle::utex::decode(&utex).unwrap();
    assert_eq!(parsed.format, unbound_bundle::utex::UtexFormat::Astc4x4);
    assert!(parsed.srgb);
    assert_eq!(parsed.mips.len(), 1);
    assert_eq!(parsed.mips[0].data, blocks);

    let docs = b"ios-canonical-umesh-docs";
    let mesh_json = br#"{"name":"Tri","vertexCount":3,"submeshes":[[0,1,2]]}"#.to_vec();
    let umesh = unbound_bundle::umesh::encode(4300000, docs, &[mesh_json.clone()]).unwrap();
    assert_eq!(&umesh[..4], b"UMSH");
    assert_eq!(unbound_bundle::umesh::read_docs_blob(&umesh).unwrap(), docs);
    assert_eq!(
        unbound_bundle::umesh::read_mesh_json(&umesh, 0).unwrap(),
        mesh_json
    );
}

#[test]
fn finalize_packed_ios_scenes_prefers_baked_udoc_preserves_mtimes_and_prunes_stale() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-ios-finalize-scenes-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let src_dir = dir.join("src");
    let scenes_dir = dir.join("out/scenes");
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&scenes_dir).unwrap();

    let s0 = src_dir.join("Main.unity");
    let s1 = src_dir.join("Fallback.unity");
    fs::write(&s0, "%YAML 1.1\n--- !u!1 &1\n").unwrap();
    fs::write(&s1, "%YAML 1.1\n--- !u!1 &2\n").unwrap();
    // Scene 0 has a baked `.udoc` plus a stale `.unity` leftover; scene 2 is stale.
    fs::write(scenes_dir.join("0.udoc"), b"UDZ1baked").unwrap();
    fs::write(scenes_dir.join("0.unity"), "%YAML 1.1\nstale\n").unwrap();
    fs::write(scenes_dir.join("2.udoc"), b"UDZ1stale").unwrap();

    let packed = finalize_packed_ios_scenes(&[s0.clone(), s1.clone()], &scenes_dir).unwrap();
    assert_eq!(packed, vec!["scenes/0.udoc", "scenes/1.unity"]);
    assert!(!scenes_dir.join("0.unity").exists());
    assert!(!scenes_dir.join("2.udoc").exists());
    assert!(scenes_dir.join("0.udoc").is_file());
    assert!(scenes_dir.join("1.unity").is_file());

    // Second call preserves mtime of 1.unity.
    let m1 = fs::metadata(scenes_dir.join("1.unity"))
        .unwrap()
        .modified()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(25));
    let packed2 = finalize_packed_ios_scenes(&[s0, s1], &scenes_dir).unwrap();
    assert_eq!(packed2, packed);
    assert_eq!(
        m1,
        fs::metadata(scenes_dir.join("1.unity"))
            .unwrap()
            .modified()
            .unwrap()
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn validate_ios_build_host_enforces_export_vs_macos_compile() {
    let base = |out: &str| IosBuildArgs {
        project: PathBuf::from("/tmp/proj"),
        out: PathBuf::from(out),
        simulator: false,
        device: false,
        ipa: false,
        release: true,
        bundle_id: None,
        deployment_target: None,
        team_id: None,
        skip_scripts: false,
        export_xcode: false,
        no_xcodebuild: false,
        pod_install: false,
        no_pod_install: false,
        run_build_callbacks: false,
        no_build_callbacks: false,
        scenes: Vec::new(),
        extra_scripting_defines: Vec::new(),
        no_build_player_handler: false,
        playback_engine_dir: None,
        clean: false,
    };

    // Full compile fails loudly on Linux and Windows with actionable export instructions.
    for non_mac in ["linux", "windows"] {
        let err = validate_ios_build_host(non_mac, &base("/tmp/out")).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("--export-xcode") && msg.contains("ios-xcode"),
            "expected actionable export hint for {non_mac}, got: {msg}"
        );

        // Explicit export succeeds on Linux and Windows.
        let mut export_args = base("/tmp/out");
        export_args.export_xcode = true;
        assert_eq!(
            validate_ios_build_host(non_mac, &export_args).unwrap(),
            IosBuildMode::ExportXcodeProject
        );

        // --no-xcodebuild on non-macOS also enters portable export mode.
        let mut no_xb = base("/tmp/out");
        no_xb.no_xcodebuild = true;
        assert_eq!(
            validate_ios_build_host(non_mac, &no_xb).unwrap(),
            IosBuildMode::ExportXcodeProject
        );

        // --ipa or *.ipa rejected in export mode.
        let mut ipa_export = base("/tmp/out");
        ipa_export.export_xcode = true;
        ipa_export.ipa = true;
        assert!(validate_ios_build_host(non_mac, &ipa_export).is_err());

        let mut ipa_ext = base("/tmp/game.ipa");
        ipa_ext.export_xcode = true;
        assert!(validate_ios_build_host(non_mac, &ipa_ext).is_err());

        // --pod-install rejected in export mode on non-macOS.
        let mut pod_export = base("/tmp/out");
        pod_export.export_xcode = true;
        pod_export.pod_install = true;
        assert!(validate_ios_build_host(non_mac, &pod_export).is_err());
    }

    // macOS preserves FullMacOsBuild by default and with --no-xcodebuild, and supports --export-xcode.
    assert_eq!(
        validate_ios_build_host("macos", &base("/tmp/out")).unwrap(),
        IosBuildMode::FullMacOsBuild
    );
    let mut mac_no_xb = base("/tmp/out");
    mac_no_xb.no_xcodebuild = true;
    assert_eq!(
        validate_ios_build_host("macos", &mac_no_xb).unwrap(),
        IosBuildMode::FullMacOsBuild
    );
    let mut mac_export = base("/tmp/out");
    mac_export.export_xcode = true;
    mac_export.pod_install = true;
    assert_eq!(
        validate_ios_build_host("macos", &mac_export).unwrap(),
        IosBuildMode::ExportXcodeProject
    );
    assert_eq!(
        resolve_sdk(&mac_export, IosBuildMode::ExportXcodeProject),
        IosSdk::Device
    );
    assert_eq!(
        resolve_sdk(&base("/tmp/out"), IosBuildMode::FullMacOsBuild),
        IosSdk::Simulator
    );
}

#[test]
fn portable_xcode_export_has_relative_paths_escaping_and_run_script_phase() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-ios-portable-export-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let proj_dir = dir.join("HostProject");
    let xcode_dir = dir.join("ExportedXcode");
    fs::create_dir_all(proj_dir.join("Assets/LocalPods/MySdk")).unwrap();
    fs::create_dir_all(proj_dir.join("Assets/Plugins/iOS")).unwrap();
    fs::create_dir_all(xcode_dir.join("UnboundManaged/Assemblies")).unwrap();
    let fake_facade_dir = dir.join("HostFacades");
    fs::create_dir_all(&fake_facade_dir).unwrap();
    fs::write(fake_facade_dir.join("UnityEngine.UIModule.dll"), b"facade").unwrap();
    fs::write(
        fake_facade_dir.join("UnityEngine.CoreModule.dll"),
        b"skip-core",
    )
    .unwrap();
    fs::write(
        proj_dir.join("Assets/LocalPods/MySdk/MySdk.podspec"),
        "Pod::Spec.new { |s| s.name = 'MySdk' }\n",
    )
    .unwrap();
    let dll_path = xcode_dir.join("UnboundManaged/Assemblies/Assembly-CSharp.dll");
    fs::write(&dll_path, b"dll").unwrap();

    let mut compiled = IosCompiledManaged::default();
    compiled.dll_paths.push(dll_path);
    compiled
        .packed_paths
        .push("managed/Assembly-CSharp.dll".into());
    compiled.root_assembly_names.push("Assembly-CSharp".into());
    compiled
        .root_types
        .entry("Assembly-CSharp".into())
        .or_default()
        .insert("Demo.Bootstrap".into());
    compiled.facade_dir = Some(fake_facade_dir.clone());

    let manifest = IosExportManifest {
        schema_version: 1,
        export_host_os: "linux".into(),
        product_name: "Space & Time".into(),
        bundle_identifier: "com.example.spacetime".into(),
        sdk: "iphoneos".into(),
        configuration: "Release".into(),
        deployment_target: "15.0".into(),
        has_managed_aot: true,
        has_physx: true,
        precompiled_native_libs: false,
        required_libraries: vec![
            "Libraries/libunbound_ios.a".into(),
            "Libraries/libunbound_managed.a".into(),
            "Libraries/libunbound_managed_bootstrap.a".into(),
            "Libraries/libunbound_physx.a".into(),
        ],
        managed_assemblies: compiled.packed_paths.clone(),
    };

    stage_portable_managed_aot_inputs(&xcode_dir, &compiled, &manifest).unwrap();
    write_export_build_scripts_and_readme(&xcode_dir, &manifest, true).unwrap();

    let mut edm = EdmIosResolution::default();
    parse_edm4u_ios_xml_into(
            r#"<dependencies><iosPods><iosPod name="MySdk" path="Assets/LocalPods/MySdk" /></iosPods></dependencies>"#,
            &mut edm,
        )
        .unwrap();
    let local_overrides = stage_local_pods_for_export(&edm, &proj_dir, &xcode_dir).unwrap();
    let podfile = generate_podfile_with_local_overrides(&edm, "15.0", None, Some(&local_overrides));
    fs::write(xcode_dir.join("Podfile"), &podfile).unwrap();

    let staged_plugin = StagedPlugin {
        xcode_rel_path: "Libraries/Plugins/Bridge & Helper.mm".into(),
        name: "Bridge & Helper.mm".into(),
        kind: IosPluginKind::ObjCppSource,
        embed: false,
        compile_flags: Some("-fno-objc-arc".into()),
        framework_dependencies: vec!["StoreKit".into()],
    };
    generate_xcode_project(
        &xcode_dir,
        &XcodeProjectSpec {
            product_name: "Space & Time",
            bundle_id: "com.example.spacetime",
            version_name: "1.0.0",
            build_number: "1",
            deployment_target: "15.0",
            team_id: None,
            has_google_service_plist: false,
            has_managed_aot: true,
            has_physx: true,
            compile_launch_storyboard: true,
            compile_asset_catalog: true,
            fallback_bundle_icons: &[],
            staged_plugins: &[staged_plugin],
            needs_native_lib_build_phase: true,
        },
    )
    .unwrap();

    let host_prefix = dir.to_string_lossy().into_owned();
    let pbx = fs::read_to_string(xcode_dir.join("Unity-iPhone.xcodeproj/project.pbxproj")).unwrap();
    let scheme = fs::read_to_string(
        xcode_dir.join("Unity-iPhone.xcodeproj/xcshareddata/xcschemes/Unity-iPhone.xcscheme"),
    )
    .unwrap();
    let props = fs::read_to_string(xcode_dir.join("UnboundManaged/ios_game.props")).unwrap();
    let script = fs::read_to_string(xcode_dir.join("Scripts/build_unbound_ios_libs.sh")).unwrap();
    let manifest_json =
        fs::read_to_string(xcode_dir.join("UnboundManaged/export-manifest.json")).unwrap();

    // Zero host path leakage across all exported text files.
    for (label, text) in [
        ("project.pbxproj", &pbx),
        ("Unity-iPhone.xcscheme", &scheme),
        ("ios_game.props", &props),
        ("build_unbound_ios_libs.sh", &script),
        ("Podfile", &podfile),
        ("export-manifest.json", &manifest_json),
    ] {
        assert!(
            !text.contains(&host_prefix),
            "{label} leaked absolute host path '{host_prefix}'"
        );
        assert!(
            !text.contains('\r'),
            "{label} must use LF line endings for macOS portability"
        );
    }

    // Verify Run Script build phase ordering, sandboxing opt-out, quoting, and escaping.
    let run_script_pos = pbx
        .find("Prepare Unbound iOS Native Libraries */,\n")
        .expect("missing Run Script build phase in target buildPhases");
    let sources_pos = pbx
        .find("/* Sources */,\n")
        .expect("missing Sources build phase");
    assert!(
        run_script_pos < sources_pos,
        "Run Script build phase must run before Sources/Frameworks"
    );
    assert!(pbx.contains("isa = PBXShellScriptBuildPhase;"));
    assert!(pbx.contains("ENABLE_USER_SCRIPT_SANDBOXING = NO;"));
    assert!(pbx.contains("Scripts/build_unbound_ios_libs.sh"));
    assert!(pbx.contains("\"$(SRCROOT)/Libraries/libunbound_ios.a\","));
    assert!(pbx.contains("\"$(SRCROOT)/Libraries/libunbound_managed.a\","));
    assert!(pbx.contains("\"$(SRCROOT)/Libraries/libunbound_managed_bootstrap.a\","));
    assert!(pbx.contains("\"$(SRCROOT)/Libraries/libunbound_physx.a\","));
    assert!(pbx.contains("PRODUCT_NAME = \"Space & Time\";"));
    let cargo_bin_pos = script
        .find("${HOME}/.cargo/bin")
        .expect("script must include rustup cargo bin on PATH");
    let brew_bin_pos = script
        .find("/opt/homebrew/bin")
        .expect("script must include homebrew bin on PATH");
    assert!(
        cargo_bin_pos < brew_bin_pos,
        "rustup cargo bin must precede Homebrew on PATH"
    );
    assert!(
            script.contains(
                "cd \"$UNBOUND_REPO_ROOT\"\n  unset SDKROOT IPHONEOS_DEPLOYMENT_TARGET MACOSX_DEPLOYMENT_TARGET PLATFORM_NAME ARCHS VALID_ARCHS CC CXX CFLAGS CXXFLAGS LDFLAGS\n  exec cargo run"
            ),
            "repo fallback must cd to UNBOUND_REPO_ROOT and unset Xcode cross-SDK vars before cargo run"
        );
    let mut sanitized = Command::new("env");
    clear_xcode_phase_env_from(
        &mut sanitized,
        [
            ("XCODE_VERSION_ACTUAL".into(), "2620".into()),
            ("TARGETNAME".into(), "Unity-iPhone".into()),
            ("SDKROOT".into(), "/fake/iPhoneSimulator.sdk".into()),
            ("IPHONEOS_DEPLOYMENT_TARGET".into(), "15.0".into()),
            ("PLATFORM_NAME".into(), "iphonesimulator".into()),
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("DOTNET_ROOT".into(), "/usr/local/share/dotnet".into()),
            ("UNBOUND_REPO_ROOT".into(), "/repo".into()),
        ],
    );
    let kept: Vec<(String, Option<String>)> = sanitized
        .get_envs()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.map(|val| val.to_string_lossy().into_owned()),
            )
        })
        .collect();
    assert!(kept.iter().any(|(k, v)| k == "PATH" && v.is_some()));
    assert!(kept.iter().any(|(k, v)| k == "DOTNET_ROOT" && v.is_some()));
    assert!(
        kept.iter()
            .any(|(k, v)| k == "UNBOUND_REPO_ROOT" && v.is_some())
    );
    assert!(!kept.iter().any(|(k, _)| k == "TARGETNAME"));
    assert!(!kept.iter().any(|(k, _)| k == "SDKROOT"));
    assert!(!kept.iter().any(|(k, _)| k == "PLATFORM_NAME"));

    // Control: outside an Xcode build phase, only explicit cross-SDK/compiler overrides are
    // cleared while unrelated host environment variables remain inherited.
    let mut outside_xcode = Command::new("env");
    clear_xcode_phase_env_from(
        &mut outside_xcode,
        [
            ("SDKROOT".into(), "/fake/iPhoneSimulator.sdk".into()),
            ("CC".into(), "/fake/clang".into()),
            ("CUSTOM_CI_VAR".into(), "keep-me".into()),
        ],
    );
    let removed_outside: Vec<String> = outside_xcode
        .get_envs()
        .filter_map(|(k, v)| v.is_none().then_some(k.to_string_lossy().into_owned()))
        .collect();
    assert!(removed_outside.iter().any(|k| k == "SDKROOT"));
    assert!(removed_outside.iter().any(|k| k == "CC"));
    assert!(!removed_outside.iter().any(|k| k == "CUSTOM_CI_VAR"));
    assert!(pbx.contains("path = \"Libraries/Plugins/Bridge & Helper.mm\";"));
    assert!(scheme.contains("BuildableName = \"Space &amp; Time.app\""));

    // Verify relative MSBuild props and staged facades/pods.
    assert!(props.contains("$(MSBuildThisFileDirectory)Assemblies/Assembly-CSharp.dll"));
    assert!(props.contains("$(MSBuildThisFileDirectory)Facades/UnityEngine.UIModule.dll"));
    assert!(!props.contains("UnityEngine.CoreModule.dll"));
    assert!(props.contains("$(MSBuildThisFileDirectory)GameTrimRoots.xml"));
    assert!(
        xcode_dir
            .join("UnboundManaged/Facades/UnityEngine.UIModule.dll")
            .is_file()
    );
    assert!(xcode_dir.join("LocalPods/MySdk/MySdk.podspec").is_file());
    assert!(podfile.contains(":path => 'LocalPods/MySdk'"));

    // Control: macOS full build omits PBXShellScriptBuildPhase.
    let mac_dir = dir.join("MacFull");
    fs::create_dir_all(&mac_dir).unwrap();
    generate_xcode_project(
        &mac_dir,
        &XcodeProjectSpec {
            product_name: "MacApp",
            bundle_id: "com.example.macapp",
            version_name: "1.0.0",
            build_number: "1",
            deployment_target: "15.0",
            team_id: None,
            has_google_service_plist: false,
            has_managed_aot: true,
            has_physx: true,
            compile_launch_storyboard: true,
            compile_asset_catalog: true,
            fallback_bundle_icons: &[],
            staged_plugins: &[],
            needs_native_lib_build_phase: false,
        },
    )
    .unwrap();
    let mac_pbx =
        fs::read_to_string(mac_dir.join("Unity-iPhone.xcodeproj/project.pbxproj")).unwrap();
    assert!(!mac_pbx.contains("PBXShellScriptBuildPhase"));
    assert!(!mac_pbx.contains("build_unbound_ios_libs.sh"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn xcode_project_emits_unity_framework_swift_compat_header_and_swift_settings() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-ios-swift-hdr-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = fs::remove_dir_all(&dir);

    // Case 1: Project without `.swift` plugins (both export and direct build).
    for (subdir, needs_native_lib_build_phase) in [("NoSwiftExport", true), ("NoSwiftMac", false)] {
        let xcode_dir = dir.join(subdir);
        fs::create_dir_all(&xcode_dir).unwrap();
        write_unity_ios_runtime_sources(&xcode_dir).unwrap();
        let objc_plugin = StagedPlugin {
            xcode_rel_path: "Libraries/Plugins/Analytics/Wrapper.mm".into(),
            name: "Wrapper.mm".into(),
            kind: IosPluginKind::ObjCppSource,
            embed: false,
            compile_flags: None,
            framework_dependencies: Vec::new(),
        };
        generate_xcode_project(
            &xcode_dir,
            &XcodeProjectSpec {
                product_name: "NoSwiftApp",
                bundle_id: "com.example.noswift",
                version_name: "1.0.0",
                build_number: "1",
                deployment_target: "15.0",
                team_id: None,
                has_google_service_plist: false,
                has_managed_aot: true,
                has_physx: false,
                compile_launch_storyboard: true,
                compile_asset_catalog: true,
                fallback_bundle_icons: &[],
                staged_plugins: &[objc_plugin],
                needs_native_lib_build_phase,
            },
        )
        .unwrap();

        let swift_hdr = xcode_dir.join("Classes/UnityFramework/UnityFramework-Swift.h");
        assert!(swift_hdr.is_file());
        assert!(!xcode_dir.join("Classes/UnityFramework-Swift.h").exists());
        let pbx =
            fs::read_to_string(xcode_dir.join("Unity-iPhone.xcodeproj/project.pbxproj")).unwrap();
        assert!(pbx.contains("\"$(SRCROOT)/Classes\""));
        assert!(!pbx.contains("$(SRCROOT)/Classes/UnityFramework"));
        assert!(!pbx.contains("SWIFT_VERSION"));
        assert!(!pbx.contains("SWIFT_OBJC_INTERFACE_HEADER_NAME"));
        assert!(!pbx.contains("DEFINES_MODULE"));
        assert!(!pbx.contains("$(DERIVED_FILE_DIR)"));
    }

    // Case 2: Project with `.swift` plugin(s) configures Swift ObjC header generation without
    // clobbering it with an unconditional empty stub.
    for (subdir, needs_native_lib_build_phase) in
        [("WithSwiftExport", true), ("WithSwiftMac", false)]
    {
        let xcode_dir = dir.join(subdir);
        fs::create_dir_all(&xcode_dir).unwrap();
        write_unity_ios_runtime_sources(&xcode_dir).unwrap();
        let plugins = [
            StagedPlugin {
                xcode_rel_path: "Libraries/Plugins/Analytics/Wrapper.mm".into(),
                name: "Wrapper.mm".into(),
                kind: IosPluginKind::ObjCppSource,
                embed: false,
                compile_flags: None,
                framework_dependencies: Vec::new(),
            },
            StagedPlugin {
                xcode_rel_path: "Libraries/Plugins/Analytics/StoreBridge.swift".into(),
                name: "StoreBridge.swift".into(),
                kind: IosPluginKind::SwiftSource,
                embed: false,
                compile_flags: None,
                framework_dependencies: vec!["StoreKit".into()],
            },
        ];
        generate_xcode_project(
            &xcode_dir,
            &XcodeProjectSpec {
                product_name: "SwiftApp",
                bundle_id: "com.example.swiftapp",
                version_name: "1.0.0",
                build_number: "1",
                deployment_target: "15.0",
                team_id: None,
                has_google_service_plist: false,
                has_managed_aot: true,
                has_physx: false,
                compile_launch_storyboard: true,
                compile_asset_catalog: true,
                fallback_bundle_icons: &[],
                staged_plugins: &plugins,
                needs_native_lib_build_phase,
            },
        )
        .unwrap();

        let pbx =
            fs::read_to_string(xcode_dir.join("Unity-iPhone.xcodeproj/project.pbxproj")).unwrap();
        assert_eq!(pbx.matches("SWIFT_VERSION = 5.0;").count(), 2);
        assert_eq!(
            pbx.matches("SWIFT_OBJC_INTERFACE_HEADER_NAME = \"UnityFramework-Swift.h\";")
                .count(),
            2
        );
        assert_eq!(pbx.matches("DEFINES_MODULE = YES;").count(), 2);
        assert_eq!(
            pbx.matches("ALWAYS_EMBED_SWIFT_STANDARD_LIBRARIES = YES;")
                .count(),
            2
        );
        let derived_pos = pbx
            .find("\"$(DERIVED_FILE_DIR)\"")
            .expect("Swift target must expose $(DERIVED_FILE_DIR) in HEADER_SEARCH_PATHS");
        let classes_pos = pbx
            .find("\"$(SRCROOT)/Classes\"")
            .expect("missing $(SRCROOT)/Classes in HEADER_SEARCH_PATHS");
        assert!(
            derived_pos < classes_pos,
            "$(DERIVED_FILE_DIR) must precede $(SRCROOT)/Classes in HEADER_SEARCH_PATHS"
        );
        assert!(!pbx.contains("$(SRCROOT)/Classes/UnityFramework"));
        // Forwarding shim delegates to <UnityFramework-Swift.h> and never creates a top-level
        // Classes/UnityFramework-Swift.h that could shadow Xcode's generated header.
        let swift_hdr =
            fs::read_to_string(xcode_dir.join("Classes/UnityFramework/UnityFramework-Swift.h"))
                .unwrap();
        assert!(swift_hdr.contains("#import <UnityFramework-Swift.h>"));
        assert!(!xcode_dir.join("Classes/UnityFramework-Swift.h").exists());
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn review_fixes_repo_override_stale_libs_local_pods_and_script_defaults() {
    let dir = std::env::temp_dir().join(format!("unbound-ios-revfix-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);

    // 1. UNBOUND_REPO_ROOT override resolves before CARGO_MANIFEST_DIR.
    let fake_repo = dir.join("CustomUnboundRepo");
    fs::create_dir_all(fake_repo.join("crates/unbound-ios")).unwrap();
    fs::write(
        fake_repo.join("crates/unbound-ios/Cargo.toml"),
        "[package]\n",
    )
    .unwrap();
    assert_eq!(
        find_unbound_repo_root_with_override(Some(fake_repo.clone())).unwrap(),
        fake_repo
    );

    // 2. Re-export clears stale Unbound static archives and SDK stamp while preserving Plugins/.
    let libs_dir = dir.join("Export/Libraries");
    fs::create_dir_all(libs_dir.join("Plugins")).unwrap();
    for f in [
        "libunbound_ios.a",
        "libunbound_managed.a",
        "libunbound_managed_bootstrap.a",
        "libunbound_physx.a",
        ".unbound_sdk_stamp",
    ] {
        fs::write(libs_dir.join(f), b"stale").unwrap();
    }
    fs::write(libs_dir.join("Plugins/KeepMe.mm"), b"// plugin").unwrap();
    clear_stale_exported_ios_libs(&libs_dir).unwrap();
    assert!(!libs_dir.join("libunbound_managed.a").exists());
    assert!(!libs_dir.join(".unbound_sdk_stamp").exists());
    assert!(libs_dir.join("Plugins/KeepMe.mm").is_file());

    // 3. stage_local_pods_for_export handles Windows backslashes, .podspec file paths with
    //    sibling sources, and symlinks inside local pods.
    let proj = dir.join("Proj");
    let pod_a = proj.join("Assets/LocalPods/PodFileRef");
    fs::create_dir_all(pod_a.join("Sources")).unwrap();
    fs::write(pod_a.join("PodFileRef.podspec"), "Pod::Spec.new {}\n").unwrap();
    fs::write(pod_a.join("Sources/Helper.m"), "// helper").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("Sources/Helper.m", pod_a.join("HelperLink.m")).unwrap();

    let mut edm = EdmIosResolution::default();
    parse_edm4u_ios_xml_into(
        r#"<dependencies><iosPods>
                <iosPod name="PodFileRef" path="Assets\LocalPods\PodFileRef\PodFileRef.podspec" />
            </iosPods></dependencies>"#,
        &mut edm,
    )
    .unwrap();
    let xcode_dir = dir.join("Export");
    let staged = stage_local_pods_for_export(&edm, &proj, &xcode_dir).unwrap();
    assert_eq!(
        staged.get("PodFileRef").map(String::as_str),
        Some("LocalPods/PodFileRef")
    );
    assert!(
        xcode_dir
            .join("LocalPods/PodFileRef/PodFileRef.podspec")
            .is_file()
    );
    assert!(
        xcode_dir
            .join("LocalPods/PodFileRef/Sources/Helper.m")
            .is_file()
    );
    #[cfg(unix)]
    assert!(
        fs::symlink_metadata(xcode_dir.join("LocalPods/PodFileRef/HelperLink.m"))
            .unwrap()
            .file_type()
            .is_symlink()
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn unsigned_device_retry_only_applies_to_implicit_project_team_signing_failures() {
    let missing_profile_log = "Unity-iPhone.xcodeproj: error: No profiles for 'com.example.app' were found: Xcode couldn't find any iOS App Development provisioning profiles matching 'com.example.app'. Automatic signing is disabled and unable to generate a profile.";
    let no_cert_log = "error: No signing certificate \"iOS Development\" found: No \"iOS Development\" signing certificate matching team ID \"TEAM123456\" with a private key was found.";
    let linker_error_log = "clang: error: linker command failed with exit code 1 (use -v to see invocation)\nld: unresolved reference \"_missing_entry\" for architecture arm64";

    // Implicit team ID from ProjectSettings + missing profile / cert -> retry unsigned.
    assert!(should_retry_unsigned_device_build(
        IosSdk::Device,
        Some("TEAM123456"),
        false,
        missing_profile_log,
    ));
    assert!(should_retry_unsigned_device_build(
        IosSdk::Device,
        Some("TEAM123456"),
        false,
        no_cert_log,
    ));

    // Control: explicit CLI --team-id must NOT silently fall back to unsigned.
    assert!(!should_retry_unsigned_device_build(
        IosSdk::Device,
        Some("TEAM123456"),
        true,
        missing_profile_log,
    ));

    // Control: non-signing linker/compiler failures must NOT trigger unsigned retry.
    assert!(!should_retry_unsigned_device_build(
        IosSdk::Device,
        Some("TEAM123456"),
        false,
        linker_error_log,
    ));

    // Control: Simulator builds already disable signing and must NOT trigger device retry.
    assert!(!should_retry_unsigned_device_build(
        IosSdk::Simulator,
        Some("TEAM123456"),
        false,
        missing_profile_log,
    ));

    // Control: no team ID already disabled signing on the first attempt.
    assert!(!should_retry_unsigned_device_build(
        IosSdk::Device,
        None,
        false,
        missing_profile_log,
    ));
}

#[test]
fn generate_xcode_project_quotes_search_paths_with_spaces() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-ios-spaced-search-paths-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let plugins = vec![
            StagedPlugin {
                xcode_rel_path:
                    "Libraries/Plugins/Packages/com.example.haptics/Vendor v4.12/Plugins/iOS/SampleKit.framework"
                        .into(),
                name: "SampleKit.framework".into(),
                kind: IosPluginKind::Framework,
                embed: false,
                compile_flags: None,
                framework_dependencies: Vec::new(),
            },
            StagedPlugin {
                xcode_rel_path: "Libraries/Plugins/CleanDir/CleanKit.framework".into(),
                name: "CleanKit.framework".into(),
                kind: IosPluginKind::Framework,
                embed: false,
                compile_flags: None,
                framework_dependencies: Vec::new(),
            },
        ];
    generate_xcode_project(
        &dir,
        &XcodeProjectSpec {
            product_name: "SpaceTest",
            bundle_id: "com.example.spacetest",
            version_name: "1.0.0",
            build_number: "1",
            deployment_target: "15.0",
            team_id: None,
            has_google_service_plist: false,
            has_managed_aot: false,
            has_physx: false,
            compile_launch_storyboard: false,
            compile_asset_catalog: false,
            fallback_bundle_icons: &[],
            staged_plugins: &plugins,
            needs_native_lib_build_phase: false,
        },
    )
    .unwrap();

    let pbx = fs::read_to_string(dir.join("Unity-iPhone.xcodeproj/project.pbxproj")).unwrap();
    assert!(pbx.contains(
            "\"\\\"$(SRCROOT)/Libraries/Plugins/Packages/com.example.haptics/Vendor v4.12/Plugins/iOS\\\"\""
        ));
    // Control: paths without whitespace remain cleanly single-quoted in pbxproj.
    assert!(pbx.contains("\"$(SRCROOT)/Libraries/Plugins/CleanDir\""));
    assert!(!pbx.contains("\"\\\"$(SRCROOT)/Libraries/Plugins/CleanDir\\\"\""));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn stage_ios_native_libs_and_host_csproj_from_precompiled_template_without_rust() {
    let root = std::env::temp_dir().join(format!("unbound-bm01-ios-stage-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let tpl_dir = root.join("ios-tpl");
    fs::create_dir_all(tpl_dir.join("device")).unwrap();
    fs::create_dir_all(tpl_dir.join("simulator")).unwrap();
    fs::create_dir_all(tpl_dir.join("managed/Unbound.IosHost")).unwrap();
    fs::write(tpl_dir.join("device/libunbound_ios.a"), b"DEV_IOS_LIB").unwrap();
    fs::write(tpl_dir.join("device/libunbound_physx.a"), b"DEV_PHYSX_LIB").unwrap();
    fs::write(tpl_dir.join("simulator/libunbound_ios.a"), b"SIM_IOS_LIB").unwrap();
    fs::write(
        tpl_dir.join("managed/Unbound.IosHost/Unbound.IosHost.csproj"),
        b"<Project />",
    )
    .unwrap();
    fs::write(tpl_dir.join("managed/UnityEngine.CoreModule.dll"), b"CORE").unwrap();
    fs::write(tpl_dir.join("managed/TrimRoots.xml"), b"<linker />").unwrap();
    fs::write(
        tpl_dir.join("managed/BinaryFormatterRd.xml"),
        b"<Directives />",
    )
    .unwrap();
    fs::write(tpl_dir.join("VERSION"), "6.0.7\n").unwrap();
    fs::write(
        tpl_dir.join("manifest.json"),
        serde_json::to_string(&crate::modules::IosPlaybackManifest {
            platform: "ios".into(),
            version: "6.0.7".into(),
            format: crate::modules::IOS_PLAYBACK_FORMAT.into(),
            sdks: vec!["iphoneos".into(), "iphonesimulator".into()],
        })
        .unwrap(),
    )
    .unwrap();

    let template = crate::modules::validate_ios_template_dir(
        &tpl_dir,
        Some("6.0.7"),
        Some(IosSdk::Device),
        crate::desktop_templates::TemplateSource::GlobalCache,
    )
    .unwrap();

    // Device stages both libunbound_ios.a and libunbound_physx.a.
    let dev_libs = root.join("out-dev/Libraries");
    let (dev_bytes, dev_physx) =
        stage_ios_native_libs_from_template(&template, IosSdk::Device, &dev_libs).unwrap();
    assert_eq!(dev_bytes, b"DEV_IOS_LIB".len() as u64);
    assert!(dev_physx);
    assert_eq!(
        fs::read(dev_libs.join("libunbound_ios.a")).unwrap(),
        b"DEV_IOS_LIB"
    );
    assert_eq!(
        fs::read(dev_libs.join("libunbound_physx.a")).unwrap(),
        b"DEV_PHYSX_LIB"
    );

    // Simulator stages simulator libunbound_ios.a and reports had_physx=false when omitted.
    let sim_libs = root.join("out-sim/Libraries");
    let (sim_bytes, sim_physx) =
        stage_ios_native_libs_from_template(&template, IosSdk::Simulator, &sim_libs).unwrap();
    assert_eq!(sim_bytes, b"SIM_IOS_LIB".len() as u64);
    assert!(!sim_physx);
    assert_eq!(
        fs::read(sim_libs.join("libunbound_ios.a")).unwrap(),
        b"SIM_IOS_LIB"
    );

    // NativeAOT host csproj resolves to the template's managed/ directory without any repo checkout.
    let (cwd, csproj) = resolve_ios_host_csproj(Some(&template)).unwrap();
    assert_eq!(cwd, tpl_dir.join("managed"));
    assert_eq!(
        csproj,
        tpl_dir.join("managed/Unbound.IosHost/Unbound.IosHost.csproj")
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn export_build_libs_script_has_no_unescaped_backticks_in_double_quoted_echo() {
    for (idx, line) in EXPORT_BUILD_LIBS_SCRIPT.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("echo \"") {
            let mut prev_backslash = false;
            for ch in trimmed.chars() {
                if ch == '`' && !prev_backslash {
                    panic!(
                        "EXPORT_BUILD_LIBS_SCRIPT line {} contains unescaped backtick in double-quoted echo: {trimmed}",
                        idx + 1
                    );
                }
                prev_backslash = ch == '\\' && !prev_backslash;
            }
        }
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::process::Stdio;
        let mut child = Command::new("sh")
            .arg("-n")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn sh -n");
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(EXPORT_BUILD_LIBS_SCRIPT.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "sh -n failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn export_xcode_incremental_preserves_mtimes_prunes_deletions_and_matches_clean() {
    fn snapshot_tree(root: &Path) -> BTreeMap<String, (String, std::time::SystemTime)> {
        let mut out = BTreeMap::new();
        for entry in WalkDir::new(root).into_iter().filter_map(|e| e.ok()) {
            if !entry.file_type().is_file() {
                continue;
            }
            let rel = entry
                .path()
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let hash = blake3_file_hex(entry.path()).unwrap();
            let mtime = fs::metadata(entry.path()).unwrap().modified().unwrap();
            out.insert(rel, (hash, mtime));
        }
        out
    }

    let root = std::env::temp_dir().join(format!("unbound-ios-inc-e2e-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let proj = root.join("proj");
    let out_inc = root.join("out-inc");
    let out_clean = root.join("out-clean");

    fs::create_dir_all(proj.join("Assets/Scenes")).unwrap();
    fs::create_dir_all(proj.join("Assets/Textures")).unwrap();
    fs::create_dir_all(proj.join("Assets/StreamingAssets")).unwrap();
    fs::create_dir_all(proj.join("Assets/Plugins/iOS")).unwrap();
    fs::create_dir_all(proj.join("Assets/Editor")).unwrap();
    fs::create_dir_all(proj.join("Assets/MyPod")).unwrap();
    fs::create_dir_all(proj.join("Packages")).unwrap();
    fs::create_dir_all(proj.join("ProjectSettings")).unwrap();

    fs::write(
        proj.join("Packages/manifest.json"),
        r#"{"dependencies":{}}"#,
    )
    .unwrap();
    fs::write(
        proj.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();

    let scene_guid = "aa110000000000000000000000000001";
    let tex_keep_guid = "aa110000000000000000000000000002";
    let tex_edit_guid = "aa110000000000000000000000000003";
    let tex_del_guid = "aa110000000000000000000000000004";
    let mat_guid = "aa110000000000000000000000000005";

    fs::write(
            proj.join("ProjectSettings/EditorBuildSettings.asset"),
            format!(
                "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n    guid: {scene_guid}\n"
            ),
        )
        .unwrap();
    let write_scene = |include_del: bool| {
        let del_line = if include_del {
            format!("  m_DelTex: {{fileID: 2800000, guid: {tex_del_guid}, type: 3}}\n")
        } else {
            String::new()
        };
        fs::write(
                proj.join("Assets/Scenes/Main.unity"),
                format!(
                    "%YAML 1.1\n--- !u!1 &1\nGameObject:\n  m_Name: Root\n--- !u!23 &2\nMeshRenderer:\n  m_Materials:\n  - {{fileID: 2100000, guid: {mat_guid}, type: 2}}\n  m_KeepTex: {{fileID: 2800000, guid: {tex_keep_guid}, type: 3}}\n  m_EditTex: {{fileID: 2800000, guid: {tex_edit_guid}, type: 3}}\n{del_line}"
                ),
            )
            .unwrap();
    };
    write_scene(true);
    fs::write(
        proj.join("Assets/Scenes/Main.unity.meta"),
        format!("fileFormatVersion: 2\nguid: {scene_guid}\n"),
    )
    .unwrap();
    fs::write(
        proj.join("Assets/Textures/Mat.mat"),
        "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Name: TestMat\n",
    )
    .unwrap();
    fs::write(
        proj.join("Assets/Textures/Mat.mat.meta"),
        format!("fileFormatVersion: 2\nguid: {mat_guid}\n"),
    )
    .unwrap();

    let img_keep = image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255]));
    img_keep
        .save(proj.join("Assets/Textures/Keep.png"))
        .unwrap();
    fs::write(
        proj.join("Assets/Textures/Keep.png.meta"),
        format!("fileFormatVersion: 2\nguid: {tex_keep_guid}\n"),
    )
    .unwrap();

    let img_edit1 = image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 10, 10, 255]));
    img_edit1
        .save(proj.join("Assets/Textures/Edit.png"))
        .unwrap();
    fs::write(
        proj.join("Assets/Textures/Edit.png.meta"),
        format!("fileFormatVersion: 2\nguid: {tex_edit_guid}\n"),
    )
    .unwrap();

    let img_del = image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 200, 10, 255]));
    img_del.save(proj.join("Assets/Textures/Del.png")).unwrap();
    fs::write(
        proj.join("Assets/Textures/Del.png.meta"),
        format!("fileFormatVersion: 2\nguid: {tex_del_guid}\n"),
    )
    .unwrap();

    fs::write(proj.join("Assets/StreamingAssets/hello.txt"), b"hello-v1").unwrap();
    fs::write(
        proj.join("Assets/Plugins/iOS/MyNative.m"),
        "int my_native_fn(void) { return 42; }\n",
    )
    .unwrap();
    fs::write(
            proj.join("Assets/GoogleService-Info.plist"),
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>PROJECT_ID</key><string>demo</string></dict></plist>\n",
        )
        .unwrap();
    fs::write(
        proj.join("Assets/MyPod/MyLocalPod.podspec"),
        "Pod::Spec.new { |s| s.name = 'MyLocalPod'; s.version = '1.0.0' }\n",
    )
    .unwrap();
    fs::write(
            proj.join("Assets/Editor/MyPodDependencies.xml"),
            "<dependencies><iosPods><iosPod name=\"MyLocalPod\" path=\"Assets/MyPod\" /></iosPods></dependencies>\n",
        )
        .unwrap();

    let make_args = |out: &Path, clean: bool| IosBuildArgs {
        project: proj.clone(),
        out: out.to_path_buf(),
        simulator: false,
        device: true,
        ipa: false,
        release: true,
        bundle_id: Some("com.unbound.inctest".to_string()),
        deployment_target: Some("15.0".to_string()),
        team_id: None,
        skip_scripts: true,
        export_xcode: true,
        no_xcodebuild: true,
        pod_install: false,
        no_pod_install: true,
        run_build_callbacks: false,
        no_build_callbacks: true,
        scenes: Vec::new(),
        extra_scripting_defines: Vec::new(),
        no_build_player_handler: true,
        playback_engine_dir: None,
        clean,
    };

    // 1. Cold export
    build_ios(&make_args(&out_inc, false)).unwrap();
    let snap1 = snapshot_tree(&out_inc);
    assert!(snap1.contains_key("Unity-iPhone.xcodeproj/project.pbxproj"));
    assert!(snap1.contains_key(&format!(
        "Data/unbound/assets/textures/{tex_keep_guid}.utex"
    )));
    assert!(snap1.contains_key(&format!("Data/unbound/assets/textures/{tex_del_guid}.utex")));
    assert!(snap1.contains_key("Data/Raw/hello.txt"));
    assert!(snap1.contains_key("Libraries/Plugins/MyNative.m"));
    assert!(snap1.contains_key("GoogleService-Info.plist"));
    assert!(snap1.contains_key("Podfile"));
    assert!(snap1.contains_key("LocalPods/MyLocalPod/MyLocalPod.podspec"));

    // 2. No-op incremental export must preserve exact mtime of EVERY exported file.
    std::thread::sleep(std::time::Duration::from_millis(30));
    build_ios(&make_args(&out_inc, false)).unwrap();
    let snap2 = snapshot_tree(&out_inc);
    assert_eq!(
        snap1.len(),
        snap2.len(),
        "no-op must keep identical file count"
    );
    for (rel, (h1, m1)) in &snap1 {
        let (h2, m2) = snap2
            .get(rel)
            .unwrap_or_else(|| panic!("missing file after no-op: {rel}"));
        assert_eq!(h1, h2, "hash changed on no-op: {rel}");
        assert_eq!(m1, m2, "mtime changed on no-op: {rel}");
    }

    // 3. Edit 1 texture + 1 StreamingAsset: edited outputs update; untouched files keep mtimes.
    std::thread::sleep(std::time::Duration::from_millis(30));
    let img_edit2 = image::RgbaImage::from_pixel(4, 4, image::Rgba([20, 20, 240, 255]));
    img_edit2
        .save(proj.join("Assets/Textures/Edit.png"))
        .unwrap();
    fs::write(proj.join("Assets/StreamingAssets/hello.txt"), b"hello-v2").unwrap();
    build_ios(&make_args(&out_inc, false)).unwrap();
    let snap3 = snapshot_tree(&out_inc);
    let edit_utex = format!("Data/unbound/assets/textures/{tex_edit_guid}.utex");
    let keep_utex = format!("Data/unbound/assets/textures/{tex_keep_guid}.utex");
    assert_ne!(
        snap2[&edit_utex].0, snap3[&edit_utex].0,
        "edited texture must update"
    );
    assert_ne!(snap2["Data/Raw/hello.txt"].0, snap3["Data/Raw/hello.txt"].0);
    for untouched in [
        keep_utex.as_str(),
        "Classes/main.mm",
        "Classes/UnityAppController.mm",
        "LaunchScreen.storyboard",
        "Unity-iPhone.xcodeproj/project.pbxproj",
        "Libraries/Plugins/MyNative.m",
        "Podfile",
        "Scripts/build_unbound_ios_libs.sh",
    ] {
        assert_eq!(
            snap2[untouched].1, snap3[untouched].1,
            "untouched file mtime must be preserved on single-asset edit: {untouched}"
        );
    }

    // 4. Delete texture, StreamingAsset, native plugin, GoogleService-Info.plist, and EDM4U pod.
    std::thread::sleep(std::time::Duration::from_millis(30));
    write_scene(false);
    fs::remove_file(proj.join("Assets/Textures/Del.png")).unwrap();
    fs::remove_file(proj.join("Assets/Textures/Del.png.meta")).unwrap();
    fs::remove_file(proj.join("Assets/StreamingAssets/hello.txt")).unwrap();
    fs::remove_file(proj.join("Assets/Plugins/iOS/MyNative.m")).unwrap();
    fs::remove_file(proj.join("Assets/GoogleService-Info.plist")).unwrap();
    fs::remove_file(proj.join("Assets/Editor/MyPodDependencies.xml")).unwrap();
    build_ios(&make_args(&out_inc, false)).unwrap();
    let snap_after_del = snapshot_tree(&out_inc);
    assert!(
        !snap_after_del.contains_key(&format!("Data/unbound/assets/textures/{tex_del_guid}.utex"))
    );
    assert!(!snap_after_del.contains_key("Data/Raw/hello.txt"));
    assert!(!out_inc.join("Data/Raw").exists());
    assert!(!snap_after_del.contains_key("Libraries/Plugins/MyNative.m"));
    assert!(!out_inc.join("Libraries/Plugins").exists());
    assert!(!snap_after_del.contains_key("GoogleService-Info.plist"));
    assert!(!snap_after_del.contains_key("Podfile"));
    assert!(!out_inc.join("LocalPods").exists());

    // 5. Fresh clean export into a separate directory must match the incremental tree byte-for-byte!
    build_ios(&make_args(&out_clean, true)).unwrap();
    let snap_clean = snapshot_tree(&out_clean);
    let inc_hashes: BTreeMap<String, String> = snap_after_del
        .iter()
        .map(|(k, (h, _))| (k.clone(), h.clone()))
        .collect();
    let clean_hashes: BTreeMap<String, String> = snap_clean
        .iter()
        .map(|(k, (h, _))| (k.clone(), h.clone()))
        .collect();
    assert_eq!(
        inc_hashes, clean_hashes,
        "incremental export after edits + deletions must match clean export byte-for-byte"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cocoapods_pbxproj_preservation_and_reintegration_guard() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-ios-pod-pbxproj-guard-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    fn make_spec(build_number: &str) -> XcodeProjectSpec<'_> {
        XcodeProjectSpec {
            product_name: "PodApp",
            bundle_id: "com.unbound.podapp",
            version_name: "1.0.0",
            build_number,
            deployment_target: "15.0",
            team_id: None,
            has_google_service_plist: false,
            has_managed_aot: false,
            has_physx: false,
            compile_launch_storyboard: true,
            compile_asset_catalog: true,
            fallback_bundle_icons: &[],
            staged_plugins: &[],
            needs_native_lib_build_phase: false,
        }
    }

    // 1. Initial raw generation produces raw project.pbxproj.
    let g1 = generate_xcode_project_with_pod_guard(&dir, &make_spec("1"), None).unwrap();
    assert!(!g1.preserved_integrated_pbxproj);
    let pbx_path = dir.join("Unity-iPhone.xcodeproj/project.pbxproj");
    let raw_text = fs::read_to_string(&pbx_path).unwrap();
    assert_eq!(g1.raw_pbxproj_blake3, blake3_hex(raw_text.as_bytes()));

    // Simulate `pod install` injecting Pods xcconfig + `[CP] Embed Pods Frameworks` into project.pbxproj.
    let integrated_text = format!(
        "{raw_text}\n/* CocoaPods: Pods-Unity-iPhone.release.xcconfig [CP] Embed Pods Frameworks */\n"
    );
    fs::write(&pbx_path, &integrated_text).unwrap();
    let integrated_hash = blake3_hex(integrated_text.as_bytes());
    let integrated_mtime = fs::metadata(&pbx_path).unwrap().modified().unwrap();

    // 2. Unchanged raw inputs + matching on-disk integrated pbxproj -> preserve file & exact mtime.
    std::thread::sleep(std::time::Duration::from_millis(25));
    let g2 = generate_xcode_project_with_pod_guard(
        &dir,
        &make_spec("1"),
        Some((&g1.raw_pbxproj_blake3, &integrated_hash)),
    )
    .unwrap();
    assert!(g2.preserved_integrated_pbxproj);
    assert_eq!(fs::read_to_string(&pbx_path).unwrap(), integrated_text);
    assert_eq!(
        fs::metadata(&pbx_path).unwrap().modified().unwrap(),
        integrated_mtime
    );

    // 3. Changing raw inputs (e.g. build number) must rewrite raw project.pbxproj and force re-integration.
    let g3 = generate_xcode_project_with_pod_guard(
        &dir,
        &make_spec("2"),
        Some((&g1.raw_pbxproj_blake3, &integrated_hash)),
    )
    .unwrap();
    assert!(!g3.preserved_integrated_pbxproj);
    let rewritten = fs::read_to_string(&pbx_path).unwrap();
    assert!(!rewritten.contains("[CP] Embed Pods Frameworks"));
    assert!(rewritten.contains("CURRENT_PROJECT_VERSION = 2;"));

    // 4. Tampered on-disk pbxproj (does not match prev integrated hash) must also rewrite raw pbxproj.
    fs::write(&pbx_path, "/* tampered */").unwrap();
    let g4 = generate_xcode_project_with_pod_guard(
        &dir,
        &make_spec("1"),
        Some((&g1.raw_pbxproj_blake3, &integrated_hash)),
    )
    .unwrap();
    assert!(!g4.preserved_integrated_pbxproj);
    assert_eq!(fs::read_to_string(&pbx_path).unwrap(), raw_text);

    let _ = fs::remove_dir_all(&dir);
}
