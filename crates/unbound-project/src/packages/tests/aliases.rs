use super::*;

#[test]
fn unity6_textmeshpro_aliases_to_unbound_ugui_without_duplicates() {
    let root = std::env::temp_dir().join(format!(
        "unbound-tmp-alias-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let unbound_store = root.join("unbound-store");
    let install6 = UnityInstall {
        data: root.join("Unity6/Data"),
        version: UnityVersion::new(6000, 0, 71),
    };
    let builtin6 = install6.builtin_packages_dir();
    package(
        &builtin6.join("com.unity.modules.ui"),
        "com.unity.modules.ui",
        "1.0.0",
        "",
    );
    package(
        &builtin6.join("com.unity.modules.imgui"),
        "com.unity.modules.imgui",
        "1.0.0",
        "",
    );
    package(
        &builtin6.join("com.unity.ugui"),
        "com.unity.ugui",
        "2.0.0",
        r#""com.unity.modules.ui":"1.0.0","com.unity.modules.imgui":"1.0.0""#,
    );
    write(
        &builtin6.join("com.unity.textmeshpro/package.json"),
        r#"{"name":"com.unity.textmeshpro","version":"5.0.0","type":"shim","dependencies":{"com.unity.ugui":"2.0.0"}}"#,
    );
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.ugui@2.0",
        "com.unbound.ugui",
        "2.0.0",
        r#""com.unity.modules.ui":"1.0.0","com.unity.modules.imgui":"1.0.0""#,
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.ugui",
                    "compatVersion": "2.0.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );

    // 1. Alone (`com.unity.textmeshpro@5.0.0` and legacy `@3.0.6`) under Unbound & Hybrid.
    for (idx, (ver, provider)) in [
        ("5.0.0", PackageProvider::Unbound),
        ("5.0.0", PackageProvider::Hybrid),
        ("3.0.6", PackageProvider::Unbound),
        ("3.0.6", PackageProvider::Hybrid),
    ]
    .into_iter()
    .enumerate()
    {
        let project = root.join(format!("alone-{idx}"));
        write(
            &project.join("Packages/manifest.json"),
            &format!(r#"{{"dependencies":{{"com.unity.textmeshpro":"{ver}"}}}}"#),
        );
        let policy = PackagePolicy {
            provider,
            overrides: BTreeMap::new(),
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let res = resolve_with_policy(
            &project,
            &install6,
            PackageResolutionRules::default(),
            &policy,
        )
        .unwrap();
        assert!(
            res.unreplaced_unity.is_empty(),
            "alone-{idx}: expected no unreplaced_unity, got {:?}",
            res.unreplaced_unity
        );
        let ugui_matches: Vec<_> = res
            .packages
            .iter()
            .filter(|p| p.name == "com.unbound.ugui")
            .collect();
        assert_eq!(
            ugui_matches.len(),
            1,
            "alone-{idx}: exactly one com.unbound.ugui"
        );
        assert_eq!(ugui_matches[0].replaces.as_deref(), Some("com.unity.ugui"));
        assert!(
            !res.packages
                .iter()
                .any(|p| p.name == "com.unity.textmeshpro")
        );
        assert!(!res.packages.iter().any(|p| p.name == "com.unity.ugui"));
        assert!(
            res.packages
                .iter()
                .any(|p| p.name == "com.unity.modules.ui"),
            "alone-{idx}: com.unbound.ugui dependencies must be expanded"
        );
        assert_eq!(
            res.replaced_package_aliases
                .get("com.unity.textmeshpro")
                .map(String::as_str),
            Some("5.0.0")
        );
    }

    // 2. Alongside `com.unity.ugui@2.0.0` (with and without lockfile) under Unbound & Hybrid:
    //    must resolve EXACTLY ONE `com.unbound.ugui` with `replaces == Some("com.unity.ugui")`.
    for (idx, (with_lock, provider)) in [
        (false, PackageProvider::Unbound),
        (true, PackageProvider::Unbound),
        (false, PackageProvider::Hybrid),
        (true, PackageProvider::Hybrid),
    ]
    .into_iter()
    .enumerate()
    {
        let project = root.join(format!("both-{idx}"));
        write(
            &project.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.unity.textmeshpro":"5.0.0","com.unity.ugui":"2.0.0"}}"#,
        );
        if with_lock {
            write(
                &project.join("Packages/packages-lock.json"),
                r#"{
                        "dependencies": {
                            "com.unity.textmeshpro": {"version": "5.0.0", "source": "builtin"},
                            "com.unity.ugui": {"version": "2.0.0", "source": "builtin"}
                        }
                    }"#,
            );
        }
        let policy = PackagePolicy {
            provider,
            overrides: BTreeMap::new(),
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let res = resolve_with_policy(
            &project,
            &install6,
            PackageResolutionRules::default(),
            &policy,
        )
        .unwrap();
        assert!(res.unreplaced_unity.is_empty());
        let ugui_matches: Vec<_> = res
            .packages
            .iter()
            .filter(|p| p.name == "com.unbound.ugui")
            .collect();
        assert_eq!(
            ugui_matches.len(),
            1,
            "both-{idx}: must not duplicate com.unbound.ugui"
        );
        assert_eq!(ugui_matches[0].replaces.as_deref(), Some("com.unity.ugui"));
        assert!(
            !res.packages
                .iter()
                .any(|p| p.name == "com.unity.textmeshpro")
        );
        assert!(!res.packages.iter().any(|p| p.name == "com.unity.ugui"));
        assert_eq!(
            res.replaced_package_aliases
                .get("com.unity.textmeshpro")
                .map(String::as_str),
            Some("5.0.0")
        );
    }

    // 3. Control: on Unity 2022.3 (< Feature::UguiContainsTextMeshPro), com.unity.textmeshpro
    //    is a separate package and must NOT alias to com.unbound.ugui@2.0.
    let install2022 = UnityInstall {
        data: root.join("Unity2022/Data"),
        version: UnityVersion::new(2022, 3, 10),
    };
    let proj2022 = root.join("unity2022");
    write(
        &proj2022.join("Packages/manifest.json"),
        r#"{"dependencies":{"com.unity.textmeshpro":"3.0.6"}}"#,
    );
    let strict_policy = PackagePolicy {
        provider: PackageProvider::Unbound,
        overrides: BTreeMap::new(),
        unbound_package_dirs: vec![unbound_store.clone()],
    };
    let res2022 = resolve_with_policy(
        &proj2022,
        &install2022,
        PackageResolutionRules::default(),
        &strict_policy,
    )
    .unwrap();
    assert!(
        res2022
            .unreplaced_unity
            .iter()
            .any(|u| u.name == "com.unity.textmeshpro"),
        "Unity 2022.3 must not alias com.unity.textmeshpro to com.unbound.ugui"
    );
    assert!(
        !res2022
            .packages
            .iter()
            .any(|p| p.name == "com.unbound.ugui")
    );

    // 4. Control: under Hybrid with explicit `com.unity.ugui=unity` override, aliasing
    //    `com.unity.textmeshpro` must NOT inject a duplicate `com.unbound.ugui`.
    let proj_override = root.join("ugui-unity-override");
    write(
        &proj_override.join("Packages/manifest.json"),
        r#"{"dependencies":{"com.unity.textmeshpro":"5.0.0","com.unity.ugui":"2.0.0"}}"#,
    );
    let mut overrides = BTreeMap::new();
    overrides.insert("com.unity.ugui".into(), PackageProvider::Unity);
    let hybrid_override = PackagePolicy {
        provider: PackageProvider::Hybrid,
        overrides,
        unbound_package_dirs: vec![unbound_store],
    };
    let res_override = resolve_with_policy(
        &proj_override,
        &install6,
        PackageResolutionRules::default(),
        &hybrid_override,
    )
    .unwrap();
    assert!(
        res_override
            .packages
            .iter()
            .any(|p| p.name == "com.unity.ugui" && p.source == PackageSource::BuiltIn)
    );
    assert!(
        !res_override
            .packages
            .iter()
            .any(|p| p.name == "com.unbound.ugui"),
        "must not mix Unity com.unity.ugui with com.unbound.ugui"
    );

    // 5. Control: under Hybrid with `com.unity.ugui=unity` override and ONLY
    //    `com.unity.textmeshpro` in `manifest.json` (no direct `com.unity.ugui` root), plus a
    //    transitive dependency on `com.unbound.ugui`, must still honor `com.unity.ugui=unity`
    //    and NEVER inject `com.unbound.ugui`.
    let proj_override_no_root = root.join("ugui-unity-override-no-root");
    let helper_store = root.join("helper-store");
    write_unbound_pkg(
        &helper_store,
        "com.unbound.ugui@2.0",
        "com.unbound.ugui",
        "2.0.0",
        r#""com.unity.modules.ui":"1.0.0","com.unity.modules.imgui":"1.0.0""#,
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.ugui",
                    "compatVersion": "2.0.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    write_unbound_pkg(
        &helper_store,
        "com.unbound.uihelper@1.0",
        "com.unbound.uihelper",
        "1.0.0",
        r#""com.unbound.ugui":"2.0.0""#,
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.uihelper",
                    "compatVersion": "1.0.0",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    write(
        &proj_override_no_root.join("Packages/manifest.json"),
        r#"{"dependencies":{"com.unity.textmeshpro":"5.0.0","com.unity.uihelper":"1.0.0"}}"#,
    );
    let mut overrides_no_root = BTreeMap::new();
    overrides_no_root.insert("com.unity.ugui".into(), PackageProvider::Unity);
    let hybrid_override_no_root = PackagePolicy {
        provider: PackageProvider::Hybrid,
        overrides: overrides_no_root,
        unbound_package_dirs: vec![helper_store.clone()],
    };
    let res_override_no_root = resolve_with_policy(
        &proj_override_no_root,
        &install6,
        PackageResolutionRules::default(),
        &hybrid_override_no_root,
    )
    .unwrap();
    assert!(
        res_override_no_root
            .packages
            .iter()
            .any(|p| p.name == "com.unity.ugui" && p.source == PackageSource::BuiltIn),
        "expected Unity com.unity.ugui when com.unity.ugui=unity is set without direct root"
    );
    assert!(
        !res_override_no_root
            .packages
            .iter()
            .any(|p| p.name == "com.unbound.ugui"),
        "must not inject com.unbound.ugui when com.unity.ugui=unity is overridden"
    );

    // 6. Multi-release store containing BOTH `com.unbound.textmeshpro@3.0` and
    //    `com.unbound.ugui@2.0`: Unity 6 with legacy `"com.unity.textmeshpro": "3.0.6"`
    //    must resolve ONLY `com.unbound.ugui@2.0` (never both), while Unity 2022.3 with the
    //    same store resolves `com.unbound.textmeshpro@3.0`.
    let multi_store = root.join("multi-release-store");
    write_unbound_pkg(
        &multi_store,
        "com.unbound.ugui@2.0",
        "com.unbound.ugui",
        "2.0.0",
        r#""com.unity.modules.ui":"1.0.0","com.unity.modules.imgui":"1.0.0""#,
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.ugui",
                    "compatVersion": "2.0.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    write_unbound_pkg(
        &multi_store,
        "com.unbound.textmeshpro@3.0",
        "com.unbound.textmeshpro",
        "3.0.6",
        "",
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.textmeshpro",
                    "compatVersion": "3.0.6",
                    "supportedVersions": ">=3.0.0 <4.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    let multi_policy = PackagePolicy {
        provider: PackageProvider::Unbound,
        overrides: BTreeMap::new(),
        unbound_package_dirs: vec![multi_store],
    };
    let proj6_upgraded = root.join("unity6-upgraded-tmp3");
    write(
        &proj6_upgraded.join("Packages/manifest.json"),
        r#"{"dependencies":{"com.unity.textmeshpro":"3.0.6","com.unity.ugui":"2.0.0"}}"#,
    );
    let res6_upgraded = resolve_with_policy(
        &proj6_upgraded,
        &install6,
        PackageResolutionRules::default(),
        &multi_policy,
    )
    .unwrap();
    assert!(res6_upgraded.unreplaced_unity.is_empty());
    assert_eq!(
        res6_upgraded
            .packages
            .iter()
            .filter(|p| p.name == "com.unbound.ugui")
            .count(),
        1
    );
    assert!(
        !res6_upgraded
            .packages
            .iter()
            .any(|p| p.name == "com.unbound.textmeshpro"),
        "Unity 6 must not also resolve legacy com.unbound.textmeshpro@3.0 alongside com.unbound.ugui@2.0"
    );
    let res2022_multi = resolve_with_policy(
        &proj2022,
        &install2022,
        PackageResolutionRules::default(),
        &multi_policy,
    )
    .unwrap();
    assert!(res2022_multi.unreplaced_unity.is_empty());
    assert!(
        res2022_multi
            .packages
            .iter()
            .any(|p| p.name == "com.unbound.textmeshpro")
    );
    assert!(
        !res2022_multi
            .packages
            .iter()
            .any(|p| p.name == "com.unbound.ugui")
    );

    // 7. Non-semver `com.unity.ugui` root specifiers (`file:` dir, `.tgz` tarball, git `#v2.0.0`,
    //    and built-in `"default"`) alongside `com.unity.textmeshpro`, plus queue pop-order
    //    where `com.unity.textmeshpro` is popped BEFORE `com.unity.ugui` via a higher-sorting
    //    embedded package `com.zzz.consumer`.
    let local_ugui_dir = root.join("LocalPackages/com.unity.ugui");
    package(&local_ugui_dir, "com.unity.ugui", "2.0.0", "");
    let local_ugui_tgz = root.join("LocalPackages/com.unity.ugui-2.0.0.tgz");
    std::fs::write(
        &local_ugui_tgz,
        npm_tarball(&[(
            "package.json",
            r#"{"name":"com.unity.ugui","version":"2.0.0"}"#,
        )]),
    )
    .unwrap();
    for (idx, (ugui_spec, with_early_tmp_consumer)) in [
        ("file:../../LocalPackages/com.unity.ugui", false),
        ("file:../../LocalPackages/com.unity.ugui", true),
        ("file:../../LocalPackages/com.unity.ugui-2.0.0.tgz", false),
        ("https://example.com/ugui#v2.0.0", false),
        ("default", false),
        ("2.0.0", true),
    ]
    .into_iter()
    .enumerate()
    {
        for provider in [PackageProvider::Unbound, PackageProvider::Hybrid] {
            let proj_spec = root.join(format!("ugui-spec-{idx}-{provider:?}"));
            write(
                &proj_spec.join("Packages/manifest.json"),
                &format!(
                    r#"{{"dependencies":{{"com.unity.textmeshpro":"5.0.0","com.unity.ugui":"{ugui_spec}"}}}}"#
                ),
            );
            if with_early_tmp_consumer {
                // Embedded package sorting after `com.unity.ugui` pops first and pushes
                // `com.unity.textmeshpro` onto the top of the stack so TMP pops before uGUI.
                package(
                    &proj_spec.join("Packages/com.zzz.consumer"),
                    "com.zzz.consumer",
                    "1.0.0",
                    r#""com.unity.textmeshpro":"5.0.0""#,
                );
            }
            let spec_policy = PackagePolicy {
                provider,
                overrides: BTreeMap::new(),
                unbound_package_dirs: vec![helper_store.clone()],
            };
            let res_spec = resolve_with_policy(
                &proj_spec,
                &install6,
                PackageResolutionRules::default(),
                &spec_policy,
            )
            .unwrap();
            assert!(
                res_spec.unreplaced_unity.is_empty(),
                "ugui-spec-{idx}-{provider:?} ({ugui_spec}): unexpected unreplaced {:?}",
                res_spec.unreplaced_unity
            );
            let ugui_pkgs: Vec<_> = res_spec
                .packages
                .iter()
                .filter(|p| p.name == "com.unbound.ugui")
                .collect();
            assert_eq!(
                ugui_pkgs.len(),
                1,
                "ugui-spec-{idx}-{provider:?} ({ugui_spec}): expected exactly one com.unbound.ugui"
            );
            assert_eq!(ugui_pkgs[0].replaces.as_deref(), Some("com.unity.ugui"));
            assert_eq!(
                ugui_pkgs[0].replaced_requested_version.as_deref(),
                Some("2.0.0"),
                "ugui-spec-{idx}-{provider:?} ({ugui_spec}): expected resolved semver 2.0.0"
            );
            assert_eq!(
                res_spec
                    .replaced_package_aliases
                    .get("com.unity.textmeshpro")
                    .map(String::as_str),
                Some("5.0.0")
            );
        }
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn mixed_unity_provider_with_ugui_unbound_override_aliases_unity6_tmp_without_duplicates() {
    let root = std::env::temp_dir().join(format!(
        "unbound-mixed-ugui-tmp-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let unbound_store = root.join("unbound-store");
    let install6 = UnityInstall {
        data: root.join("Unity6/Data"),
        version: UnityVersion::new(6000, 0, 71),
    };
    let builtin6 = install6.builtin_packages_dir();
    package(
        &builtin6.join("com.unity.modules.ui"),
        "com.unity.modules.ui",
        "1.0.0",
        "",
    );
    package(
        &builtin6.join("com.unity.ugui"),
        "com.unity.ugui",
        "2.0.0",
        r#""com.unity.modules.ui":"1.0.0""#,
    );
    write(
        &builtin6.join("com.unity.textmeshpro/package.json"),
        r#"{"name":"com.unity.textmeshpro","version":"5.0.0","type":"shim","dependencies":{"com.unity.ugui":"2.0.0"}}"#,
    );
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.ugui@2.0",
        "com.unbound.ugui",
        "2.0.0",
        r#""com.unity.modules.ui":"1.0.0""#,
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.ugui",
                    "compatVersion": "2.0.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );

    // 1. Unity 6 with `--package-provider=unity --package-override=com.unity.ugui=unbound`
    //    and both `com.unity.ugui@2.0.0` and legacy `com.unity.textmeshpro@3.0.6` (with &
    //    without lockfile, and both pop orders): must resolve ONLY `com.unbound.ugui@2.0`,
    //    fold `com.unity.textmeshpro` into `replaced_package_aliases`, and never resolve
    //    Unity `com.unity.textmeshpro` alongside `com.unbound.ugui`.
    for (idx, (with_lock, early_tmp_consumer)) in [(false, false), (true, false), (false, true)]
        .into_iter()
        .enumerate()
    {
        let project = root.join(format!("unity-override-ugui-{idx}"));
        let cache = project.join("Library/PackageCache");
        package(
            &cache.join("com.unity.textmeshpro@3.0.6"),
            "com.unity.textmeshpro",
            "3.0.6",
            "",
        );
        write(
            &project.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.unity.textmeshpro":"3.0.6","com.unity.ugui":"2.0.0"}}"#,
        );
        if with_lock {
            write(
                &project.join("Packages/packages-lock.json"),
                r#"{
                        "dependencies": {
                            "com.unity.textmeshpro": {"version": "3.0.6", "source": "registry"},
                            "com.unity.ugui": {"version": "2.0.0", "source": "builtin"}
                        }
                    }"#,
            );
        }
        if early_tmp_consumer {
            package(
                &project.join("Packages/com.zzz.consumer"),
                "com.zzz.consumer",
                "1.0.0",
                r#""com.unity.textmeshpro":"3.0.6""#,
            );
        }
        let mut overrides = BTreeMap::new();
        overrides.insert("com.unity.ugui".into(), PackageProvider::Unbound);
        let policy = PackagePolicy {
            provider: PackageProvider::Unity,
            overrides,
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let res = resolve_with_policy(
            &project,
            &install6,
            PackageResolutionRules::default(),
            &policy,
        )
        .unwrap();
        assert!(
            res.unreplaced_unity.is_empty(),
            "case {idx}: unexpected unreplaced {:?}",
            res.unreplaced_unity
        );
        assert_eq!(
            res.packages
                .iter()
                .filter(|p| p.name == "com.unbound.ugui")
                .count(),
            1,
            "case {idx}: expected exactly one com.unbound.ugui"
        );
        assert!(
            !res.packages
                .iter()
                .any(|p| p.name == "com.unity.textmeshpro"),
            "case {idx}: must not resolve Unity com.unity.textmeshpro alongside com.unbound.ugui, got {:?}",
            res.packages.iter().map(|p| &p.name).collect::<Vec<_>>()
        );
        assert!(
            !res.packages.iter().any(|p| p.name == "com.unity.ugui"),
            "case {idx}: must not resolve Unity com.unity.ugui alongside com.unbound.ugui"
        );
        assert_eq!(
            res.replaced_package_aliases
                .get("com.unity.textmeshpro")
                .map(String::as_str),
            Some("5.0.0"),
            "case {idx}: expected com.unity.textmeshpro alias entry"
        );
    }

    // 2. Unity 6 with `--package-provider=unity` and direct `com.unbound.ugui@2.0.0` in
    //    `manifest.json` alongside `com.unity.textmeshpro@3.0.6`: must fold TMP into
    //    `replaced_package_aliases` instead of resolving both.
    {
        let project = root.join("direct-unbound-ugui-with-tmp");
        let cache = project.join("Library/PackageCache");
        package(
            &cache.join("com.unity.textmeshpro@3.0.6"),
            "com.unity.textmeshpro",
            "3.0.6",
            "",
        );
        write(
            &project.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.unbound.ugui":"2.0.0","com.unity.textmeshpro":"3.0.6"}}"#,
        );
        let policy = PackagePolicy {
            provider: PackageProvider::Unity,
            overrides: BTreeMap::new(),
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let res = resolve_with_policy(
            &project,
            &install6,
            PackageResolutionRules::default(),
            &policy,
        )
        .unwrap();
        assert!(res.packages.iter().any(|p| p.name == "com.unbound.ugui"));
        assert!(
            !res.packages
                .iter()
                .any(|p| p.name == "com.unity.textmeshpro"),
            "direct com.unbound.ugui must suppress Unity com.unity.textmeshpro on Unity 6"
        );
        assert_eq!(
            res.replaced_package_aliases
                .get("com.unity.textmeshpro")
                .map(String::as_str),
            Some("5.0.0")
        );
    }

    // 3. Control: on Unity 2022.3 (< Feature::UguiContainsTextMeshPro), overriding
    //    `com.unity.ugui=unbound` under `--package-provider=unity` must keep
    //    `com.unity.textmeshpro@3.0.6` resolved from Unity as a separate package.
    {
        let install2022 = UnityInstall {
            data: root.join("Unity2022/Data"),
            version: UnityVersion::new(2022, 3, 10),
        };
        let builtin2022 = install2022.builtin_packages_dir();
        package(
            &builtin2022.join("com.unity.modules.ui"),
            "com.unity.modules.ui",
            "1.0.0",
            "",
        );
        let project = root.join("unity2022-control");
        let cache = project.join("Library/PackageCache");
        package(
            &cache.join("com.unity.textmeshpro@3.0.6"),
            "com.unity.textmeshpro",
            "3.0.6",
            "",
        );
        write(
            &project.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.unity.textmeshpro":"3.0.6","com.unity.ugui":"2.0.0"}}"#,
        );
        let mut overrides = BTreeMap::new();
        overrides.insert("com.unity.ugui".into(), PackageProvider::Unbound);
        let policy = PackagePolicy {
            provider: PackageProvider::Unity,
            overrides,
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let res = resolve_with_policy(
            &project,
            &install2022,
            PackageResolutionRules::default(),
            &policy,
        )
        .unwrap();
        assert!(res.packages.iter().any(|p| p.name == "com.unbound.ugui"));
        assert!(
            res.packages
                .iter()
                .any(|p| p.name == "com.unity.textmeshpro"),
            "Unity 2022.3 must keep com.unity.textmeshpro separate from com.unbound.ugui"
        );
        assert!(
            !res.replaced_package_aliases
                .contains_key("com.unity.textmeshpro")
        );
    }

    // 4. Inherited `com.unity.ugui=unbound` override on Unity 6 when `com.unity.textmeshpro`
    //    is listed alone and no compatible `com.unbound.ugui` exists must mark
    //    `explicit_override == true` so strict gates and `--player` never silently drop it.
    {
        let empty_store = root.join("empty-unbound-store");
        std::fs::create_dir_all(&empty_store).unwrap();
        let project = root.join("tmp-alone-missing-ugui");
        write(
            &project.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.unity.textmeshpro":"5.0.0"}}"#,
        );
        let mut overrides = BTreeMap::new();
        overrides.insert("com.unity.ugui".into(), PackageProvider::Unbound);
        let policy = PackagePolicy {
            provider: PackageProvider::Unity,
            overrides,
            unbound_package_dirs: vec![empty_store],
        };
        let res = resolve_with_policy(
            &project,
            &install6,
            PackageResolutionRules::default(),
            &policy,
        )
        .unwrap();
        let unrep = res
            .unreplaced_unity
            .iter()
            .find(|u| u.name == "com.unity.textmeshpro")
            .expect("expected unreplaced com.unity.textmeshpro when com.unbound.ugui is absent");
        assert!(
            unrep.explicit_override,
            "inherited com.unity.ugui=unbound override must propagate explicit_override = true"
        );
    }

    // 5. Control: explicit `com.unity.textmeshpro=unity` override prevents inheriting
    //    `com.unity.ugui=unbound` promotion.
    {
        let project = root.join("explicit-tmp-unity-override");
        let cache = project.join("Library/PackageCache");
        package(
            &cache.join("com.unity.textmeshpro@3.0.6"),
            "com.unity.textmeshpro",
            "3.0.6",
            "",
        );
        write(
            &project.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.unity.textmeshpro":"3.0.6","com.unity.ugui":"2.0.0"}}"#,
        );
        let mut overrides = BTreeMap::new();
        overrides.insert("com.unity.ugui".into(), PackageProvider::Unbound);
        overrides.insert("com.unity.textmeshpro".into(), PackageProvider::Unity);
        let policy = PackagePolicy {
            provider: PackageProvider::Unity,
            overrides,
            unbound_package_dirs: vec![unbound_store],
        };
        let res = resolve_with_policy(
            &project,
            &install6,
            PackageResolutionRules::default(),
            &policy,
        )
        .unwrap();
        assert!(res.packages.iter().any(|p| p.name == "com.unbound.ugui"));
        assert!(
            res.packages
                .iter()
                .any(|p| p.name == "com.unity.textmeshpro"),
            "explicit com.unity.textmeshpro=unity override must keep com.unity.textmeshpro on Unity"
        );
        assert!(
            !res.replaced_package_aliases
                .contains_key("com.unity.textmeshpro")
        );
    }

    // 6. Control: `--package-provider=unity --package-override=com.unity.ugui=hybrid` when
    //    `com.unbound.ugui` is missing or major-mismatched must fall back cleanly to Unity
    //    for both `com.unity.ugui` and `com.unity.textmeshpro` across both pop orders.
    {
        let mismatched_store = root.join("mismatched-ugui-store");
        write_unbound_pkg(
            &mismatched_store,
            "com.unbound.ugui@1.0",
            "com.unbound.ugui",
            "1.0.0",
            r#""com.unity.modules.ui":"1.0.0""#,
            Some(
                r#"{
                        "schemaVersion": 1,
                        "replaces": "com.unity.ugui",
                        "compatVersion": "1.0.0",
                        "supportedVersions": ">=1.0.0 <2.0.0",
                        "virtualPathAlias": true
                    }"#,
            ),
        );
        for (idx, early_tmp_consumer) in [false, true].into_iter().enumerate() {
            let project = root.join(format!("hybrid-ugui-fallback-{idx}"));
            write(
                &project.join("Packages/manifest.json"),
                r#"{"dependencies":{"com.unity.textmeshpro":"5.0.0","com.unity.ugui":"2.0.0"}}"#,
            );
            if early_tmp_consumer {
                package(
                    &project.join("Packages/com.zzz.consumer"),
                    "com.zzz.consumer",
                    "1.0.0",
                    r#""com.unity.textmeshpro":"5.0.0""#,
                );
            }
            let mut overrides = BTreeMap::new();
            overrides.insert("com.unity.ugui".into(), PackageProvider::Hybrid);
            let policy = PackagePolicy {
                provider: PackageProvider::Unity,
                overrides,
                unbound_package_dirs: vec![mismatched_store.clone()],
            };
            let res = resolve_with_policy(
                &project,
                &install6,
                PackageResolutionRules::default(),
                &policy,
            )
            .unwrap();
            assert!(
                res.unreplaced_unity.is_empty(),
                "hybrid fallback {idx}: unexpected unreplaced {:?}",
                res.unreplaced_unity
            );
            assert!(
                res.replaced_package_aliases.is_empty(),
                "hybrid fallback {idx}: expected empty replaced_package_aliases, got {:?}",
                res.replaced_package_aliases
            );
            assert!(
                res.packages
                    .iter()
                    .any(|p| p.name == "com.unity.ugui" && p.source == PackageSource::BuiltIn),
                "hybrid fallback {idx}: expected Unity com.unity.ugui"
            );
            assert!(
                res.packages.iter().any(
                    |p| p.name == "com.unity.textmeshpro" && p.source == PackageSource::BuiltIn
                ),
                "hybrid fallback {idx}: expected Unity com.unity.textmeshpro"
            );
            assert!(
                !res.packages.iter().any(|p| p.name == "com.unbound.ugui"),
                "hybrid fallback {idx}: must not resolve incompatible com.unbound.ugui"
            );
        }
    }

    let _ = std::fs::remove_dir_all(&root);
}
