use super::*;

#[test]
fn mixed_provider_never_resolves_both_unity_and_unbound_replacements() {
    let root = std::env::temp_dir().join(format!(
        "unbound-mixed-dedup-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let install = UnityInstall {
        data: root.join("UnityEditor/Data"),
        version: UnityVersion::new(6000, 0, 71),
    };
    let unbound_store = root.join("unbound-packages");

    // Unbound packages:
    // - com.unbound.alpha (replaces com.unity.alpha) depends on com.unbound.beta@1.3.2 & com.unbound.helper@1.0.0
    // - com.unbound.zeta (replaces com.unity.zeta) depends on com.unbound.beta@1.3.2 (tests opposite queue pop order)
    // - com.unbound.beta@1.3.2 (replaces com.unity.beta >=1.0.0 <2.0.0)
    // - com.unbound.helper@1.0.0 (pure helper, no `replaces`)
    // - com.unbound.gamma@2.0.0 (replaces com.unity.gamma >=2.0.0 <3.0.0)
    // - com.unbound.delta@1.0.0 (replaces com.unity.delta) depends on com.unbound.gamma@2.0.0
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.alpha@1.0",
        "com.unbound.alpha",
        "1.0.0",
        r#""com.unbound.beta": "1.3.2", "com.unbound.helper": "1.0.0""#,
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.alpha",
                    "compatVersion": "1.0.0",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.zeta@1.0",
        "com.unbound.zeta",
        "1.0.0",
        r#""com.unbound.beta": "1.3.2""#,
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.zeta",
                    "compatVersion": "1.0.0",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.beta@1.3",
        "com.unbound.beta",
        "1.3.2",
        "",
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.beta",
                    "compatVersion": "1.3.2",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.helper@1.0",
        "com.unbound.helper",
        "1.0.0",
        "",
        None,
    );
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.gamma@2.0",
        "com.unbound.gamma",
        "2.0.0",
        "",
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.gamma",
                    "compatVersion": "2.0.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.delta@1.0",
        "com.unbound.delta",
        "1.0.0",
        r#""com.unbound.gamma": "2.0.0""#,
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.delta",
                    "compatVersion": "1.0.0",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.omega@1.0",
        "com.unbound.omega",
        "1.0.0",
        r#""com.unbound.gamma": "2.0.0""#,
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.omega",
                    "compatVersion": "1.0.0",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );

    let setup_cache = |project: &Path| {
        let cache = project.join("Library/PackageCache");
        package(
            &cache.join("com.unity.alpha@1.0.0"),
            "com.unity.alpha",
            "1.0.0",
            r#""com.unity.beta": "1.2.0""#,
        );
        package(
            &cache.join("com.unity.zeta@1.0.0"),
            "com.unity.zeta",
            "1.0.0",
            r#""com.unity.beta": "1.2.0""#,
        );
        package(
            &cache.join("com.unity.beta@1.2.0"),
            "com.unity.beta",
            "1.2.0",
            "",
        );
        package(
            &cache.join("com.unity.beta@1.3.2"),
            "com.unity.beta",
            "1.3.2",
            "",
        );
        package(
            &cache.join("com.unity.consumer@1.0.0"),
            "com.unity.consumer",
            "1.0.0",
            r#""com.unity.beta": "1.2.0""#,
        );
        package(
            &cache.join("com.unity.gamma@1.2.0"),
            "com.unity.gamma",
            "1.2.0",
            "",
        );
        package(
            &cache.join("com.unity.delta@1.0.0"),
            "com.unity.delta",
            "1.0.0",
            r#""com.unity.gamma": "1.2.0""#,
        );
        package(
            &cache.join("com.unity.omega@1.0.0"),
            "com.unity.omega",
            "1.0.0",
            r#""com.unity.gamma": "1.2.0""#,
        );
        package(
            &cache.join("com.unity.gamma-consumer@1.0.0"),
            "com.unity.gamma-consumer",
            "1.0.0",
            r#""com.unity.gamma": "1.2.0""#,
        );
    };

    // Case 1: --package-provider=unity + --package-override com.unity.alpha=unbound (and zeta=unbound
    // for opposite BTreeMap pop order), tested both with and without packages-lock.json.
    for (idx, (pkg_name, with_lock)) in [
        ("com.unity.alpha", true),
        ("com.unity.alpha", false),
        ("com.unity.zeta", true),
        ("com.unity.zeta", false),
    ]
    .into_iter()
    .enumerate()
    {
        let project = root.join(format!("case1-{idx}"));
        setup_cache(&project);
        write(
            &project.join("Packages/manifest.json"),
            &format!(r#"{{"dependencies":{{"{pkg_name}":"1.0.0","com.unity.beta":"1.2.0"}}}}"#),
        );
        if with_lock {
            write(
                &project.join("Packages/packages-lock.json"),
                &format!(
                    r#"{{"dependencies":{{"{pkg_name}":{{"version":"1.0.0","source":"registry"}},"com.unity.beta":{{"version":"1.2.0","source":"registry"}}}}}}"#
                ),
            );
        }
        let mut overrides = BTreeMap::new();
        overrides.insert(pkg_name.into(), PackageProvider::Unbound);
        let policy = PackagePolicy {
            provider: PackageProvider::Unity,
            overrides,
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let res = resolve_with_policy(
            &project,
            &install,
            PackageResolutionRules::default(),
            &policy,
        )
        .unwrap();
        let expected_unbound = pkg_name.replace("com.unity.", "com.unbound.");
        assert!(
            res.packages.iter().any(|p| p.name == expected_unbound),
            "case {idx}: expected {expected_unbound}, got {:?}",
            res.packages.iter().map(|p| &p.name).collect::<Vec<_>>()
        );
        assert!(
            !res.packages.iter().any(|p| p.name == pkg_name),
            "case {idx}: must not also resolve {pkg_name}"
        );
        assert!(
            res.packages.iter().any(|p| p.name == "com.unity.beta"),
            "case {idx}: expected com.unity.beta"
        );
        assert!(
            !res.packages.iter().any(|p| p.name == "com.unbound.beta"),
            "case {idx}: must not resolve both com.unity.beta and com.unbound.beta"
        );
        if with_lock {
            let beta = res
                .packages
                .iter()
                .find(|p| p.name == "com.unity.beta")
                .unwrap();
            assert_eq!(beta.version, "1.2.0", "case {idx}: locked version must win");
        }
        if pkg_name == "com.unity.alpha" {
            // Control: pure helper with no `replaces` must still resolve.
            assert!(
                res.packages
                    .iter()
                    .any(|p| p.name == "com.unbound.helper" && p.source == PackageSource::Unbound),
                "case {idx}: pure com.unbound.helper must still resolve"
            );
        }
    }

    // Case 2: --package-provider=hybrid + --package-override com.unity.beta=unity.
    {
        let project = root.join("case2");
        setup_cache(&project);
        write(
            &project.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.unity.alpha":"1.0.0","com.unity.beta":"1.2.0"}}"#,
        );
        let mut overrides = BTreeMap::new();
        overrides.insert("com.unity.beta".into(), PackageProvider::Unity);
        let policy = PackagePolicy {
            provider: PackageProvider::Hybrid,
            overrides,
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let res = resolve_with_policy(
            &project,
            &install,
            PackageResolutionRules::default(),
            &policy,
        )
        .unwrap();
        assert!(res.packages.iter().any(|p| p.name == "com.unbound.alpha"));
        assert!(res.packages.iter().any(|p| p.name == "com.unity.beta"));
        assert!(!res.packages.iter().any(|p| p.name == "com.unbound.beta"));
    }

    // Case 3: --package-provider=unity + --package-override com.unity.alpha=unbound when
    // com.unity.beta is NOT in manifest.json (only reached via com.unbound.alpha -> com.unbound.beta).
    {
        let project = root.join("case3");
        setup_cache(&project);
        write(
            &project.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.unity.alpha":"1.0.0"}}"#,
        );
        let mut overrides = BTreeMap::new();
        overrides.insert("com.unity.alpha".into(), PackageProvider::Unbound);
        let policy = PackagePolicy {
            provider: PackageProvider::Unity,
            overrides,
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let res = resolve_with_policy(
            &project,
            &install,
            PackageResolutionRules::default(),
            &policy,
        )
        .unwrap();
        assert!(res.packages.iter().any(|p| p.name == "com.unbound.alpha"));
        assert!(res.packages.iter().any(|p| p.name == "com.unity.beta"));
        assert!(!res.packages.iter().any(|p| p.name == "com.unbound.beta"));
    }

    // Case 4: Direct com.unbound.beta in manifest.json + transitive com.unity.beta from
    // com.unity.consumer under --package-provider=unity.
    {
        let project = root.join("case4");
        setup_cache(&project);
        write(
            &project.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.unbound.beta":"1.3.2","com.unity.consumer":"1.0.0"}}"#,
        );
        let policy = PackagePolicy {
            provider: PackageProvider::Unity,
            overrides: BTreeMap::new(),
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let res = resolve_with_policy(
            &project,
            &install,
            PackageResolutionRules::default(),
            &policy,
        )
        .unwrap();
        assert!(res.packages.iter().any(|p| p.name == "com.unbound.beta"));
        assert!(res.packages.iter().any(|p| p.name == "com.unity.consumer"));
        assert!(!res.packages.iter().any(|p| p.name == "com.unity.beta"));
    }

    // Case 5: Hybrid fallback on major mismatch (com.unity.gamma@1.2.0 falls back to Unity while
    // com.unbound.{delta,omega} depend on com.unbound.gamma@2.0.0): must consistently keep Unity
    // com.unity.gamma@1.2.0 regardless of alphabetical / queue.pop() order.
    for (idx, requester) in ["com.unity.delta", "com.unity.omega"]
        .into_iter()
        .enumerate()
    {
        let project = root.join(format!("case5-{idx}"));
        setup_cache(&project);
        write(
            &project.join("Packages/manifest.json"),
            &format!(r#"{{"dependencies":{{"{requester}":"1.0.0","com.unity.gamma":"1.2.0"}}}}"#),
        );
        let policy = PackagePolicy {
            provider: PackageProvider::Hybrid,
            overrides: BTreeMap::new(),
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let res = resolve_with_policy(
            &project,
            &install,
            PackageResolutionRules::default(),
            &policy,
        )
        .unwrap();
        let unity_gamma = res.packages.iter().find(|p| p.name == "com.unity.gamma");
        let has_unbound_gamma = res.packages.iter().any(|p| p.name == "com.unbound.gamma");
        assert!(
            unity_gamma.is_some() && !has_unbound_gamma,
            "case5-{idx} ({requester}): expected Unity com.unity.gamma@1.2.0 without com.unbound.gamma, got {:?}",
            res.packages
                .iter()
                .map(|p| (&p.name, &p.version))
                .collect::<Vec<_>>()
        );
        assert_eq!(unity_gamma.unwrap().version, "1.2.0");
    }

    // Case 6: Stale `com.unbound.*=unbound` override must NOT drop a project's `com.unity.*`
    // dependency when `com.unbound.*` was never requested.
    {
        let project = root.join("case6");
        setup_cache(&project);
        write(
            &project.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.unity.beta":"1.2.0"}}"#,
        );
        let mut overrides = BTreeMap::new();
        overrides.insert("com.unbound.beta".into(), PackageProvider::Unbound);
        let policy = PackagePolicy {
            provider: PackageProvider::Unity,
            overrides,
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let res = resolve_with_policy(
            &project,
            &install,
            PackageResolutionRules::default(),
            &policy,
        )
        .unwrap();
        assert!(res.packages.iter().any(|p| p.name == "com.unity.beta"));
        assert!(!res.packages.iter().any(|p| p.name == "com.unbound.beta"));
    }

    // Case 7: Direct `com.unbound.gamma@2.0.0` in manifest.json + transitive major-mismatched
    // `com.unity.gamma@1.2.0` from `com.unity.gamma-consumer` under Hybrid and Unbound:
    // direct `com.unbound.gamma` must stay resolved and never drop or fail strict mode.
    for (idx, provider) in [PackageProvider::Hybrid, PackageProvider::Unbound]
        .into_iter()
        .enumerate()
    {
        let project = root.join(format!("case7-{idx}"));
        setup_cache(&project);
        write(
            &project.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.unbound.gamma":"2.0.0","com.unity.gamma-consumer":"1.0.0"}}"#,
        );
        let policy = PackagePolicy {
            provider,
            overrides: BTreeMap::new(),
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let res = resolve_with_policy(
            &project,
            &install,
            PackageResolutionRules::default(),
            &policy,
        )
        .unwrap();
        assert!(
            res.packages.iter().any(|p| p.name == "com.unbound.gamma"),
            "case7-{idx} ({provider:?}): direct com.unbound.gamma must remain resolved"
        );
        assert!(
            !res.packages.iter().any(|p| p.name == "com.unity.gamma"),
            "case7-{idx} ({provider:?}): transitive com.unity.gamma must not also resolve"
        );
        assert!(
            !res.unreplaced_unity
                .iter()
                .any(|u| u.name == "com.unity.gamma"),
            "case7-{idx} ({provider:?}): com.unity.gamma must not fail strict mode"
        );
    }

    // Case 8: Direct local (`file:`) `com.unity.beta` + `com.unity.zeta=unbound` without lockfile
    // must keep the local `com.unity.beta` rather than overwriting it with a registry copy.
    {
        let project = root.join("case8");
        setup_cache(&project);
        let local_beta = root.join("local-beta");
        package(&local_beta, "com.unity.beta", "1.1.0", "");
        write(
            &project.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.unity.zeta":"1.0.0","com.unity.beta":"file:../../local-beta"}}"#,
        );
        let mut overrides = BTreeMap::new();
        overrides.insert("com.unity.zeta".into(), PackageProvider::Unbound);
        let policy = PackagePolicy {
            provider: PackageProvider::Unity,
            overrides,
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let res = resolve_with_policy(
            &project,
            &install,
            PackageResolutionRules::default(),
            &policy,
        )
        .unwrap();
        let beta = res
            .packages
            .iter()
            .find(|p| p.name == "com.unity.beta")
            .expect("local com.unity.beta");
        assert_eq!(beta.source, PackageSource::Local);
        assert_eq!(beta.version, "1.1.0");
        assert!(res.packages.iter().any(|p| p.name == "com.unbound.zeta"));
        assert!(!res.packages.iter().any(|p| p.name == "com.unbound.beta"));
    }

    // Case 9: Feature reconciliation (`reconcile == true` with `builtin_feature_defaults` and
    // no lockfile) must preserve transitive dependencies (`com.unity.sub`) of a `com.unbound.*`
    // dependency rewritten to `com.unity.*` (`com.unbound.alpha` -> `com.unbound.beta` ->
    // `com.unity.beta` -> `com.unity.sub`).
    {
        let mut responses = BTreeMap::new();
        responses.insert(
            "/com.probe.member".into(),
            r#"{"versions":{"1.0.0":{"unity":"6000.0"}}}"#.into(),
        );
        let registry = serve_registry(responses);
        let project = root.join("case9");
        let data = root.join("case9-data");
        write(
            &data.join("Resources/PackageManager/BuiltInPackages/com.probe.feature/package.json"),
            r#"{"name":"com.probe.feature","type":"feature","version":"1.0.0","dependencies":{"com.probe.member":"default"}}"#,
        );
        write(
            &data.join("Resources/PackageManager/Editor/manifest.json"),
            r#"{"packages":{"com.probe.member":{"version":"1.0.0"}}}"#,
        );
        let cache = project.join("Library/PackageCache");
        package(
            &cache.join("com.probe.member@1.0.0"),
            "com.probe.member",
            "1.0.0",
            "",
        );
        package(
            &cache.join("com.unity.alpha@1.0.0"),
            "com.unity.alpha",
            "1.0.0",
            r#""com.unity.beta": "1.3.2""#,
        );
        package(
            &cache.join("com.unity.beta@1.3.2"),
            "com.unity.beta",
            "1.3.2",
            r#""com.unity.sub": "1.0.0""#,
        );
        package(
            &cache.join("com.unity.sub@1.0.0"),
            "com.unity.sub",
            "1.0.0",
            "",
        );
        write(
            &project.join("Packages/manifest.json"),
            &format!(
                r#"{{"scopedRegistries":[{{"name":"test","url":"{}","scopes":["com.probe"]}}],"dependencies":{{"com.probe.feature":"1.0.0","com.unity.alpha":"1.0.0"}}}}"#,
                registry.url
            ),
        );
        let case9_install = UnityInstall {
            data,
            version: UnityVersion::new(6000, 0, 71),
        };
        let mut overrides = BTreeMap::new();
        overrides.insert("com.unity.alpha".into(), PackageProvider::Unbound);
        let policy = PackagePolicy {
            provider: PackageProvider::Unity,
            overrides,
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let rules = PackageResolutionRules {
            builtin_feature_defaults: true,
            ..PackageResolutionRules::default()
        };
        let res = resolve_with_offline(&project, &case9_install, rules, &policy, false).unwrap();
        assert!(
            registry.requests() > 0,
            "case9 must resolve com.probe.member from mock registry so feature reconciliation runs"
        );
        drop(registry);
        assert!(res.packages.iter().any(|p| p.name == "com.probe.member"));
        assert!(res.packages.iter().any(|p| p.name == "com.unbound.alpha"));
        assert!(res.packages.iter().any(|p| p.name == "com.unity.beta"));
        assert!(
            res.packages.iter().any(|p| p.name == "com.unity.sub"),
            "transitive dependency com.unity.sub of rewritten com.unity.beta must survive feature reconciliation"
        );
        assert!(!res.packages.iter().any(|p| p.name == "com.unbound.beta"));
    }

    // Case 10: Reverse override direction (`--package-provider=unbound` +
    // `--package-override com.unity.beta=unity`), with and without lockfile and in both
    // alphabetical pop orders (`alpha` and `zeta`): must resolve `com.unbound.{alpha,zeta}`
    // and Unity `com.unity.beta` without also resolving `com.unbound.beta`.
    for (idx, (pkg_name, with_lock)) in [
        ("com.unity.alpha", true),
        ("com.unity.alpha", false),
        ("com.unity.zeta", true),
        ("com.unity.zeta", false),
    ]
    .into_iter()
    .enumerate()
    {
        let project = root.join(format!("case10-{idx}"));
        setup_cache(&project);
        write(
            &project.join("Packages/manifest.json"),
            &format!(r#"{{"dependencies":{{"{pkg_name}":"1.0.0","com.unity.beta":"1.2.0"}}}}"#),
        );
        if with_lock {
            write(
                &project.join("Packages/packages-lock.json"),
                &format!(
                    r#"{{"dependencies":{{"{pkg_name}":{{"version":"1.0.0","source":"registry"}},"com.unity.beta":{{"version":"1.2.0","source":"registry"}}}}}}"#
                ),
            );
        }
        let mut overrides = BTreeMap::new();
        overrides.insert("com.unity.beta".into(), PackageProvider::Unity);
        let policy = PackagePolicy {
            provider: PackageProvider::Unbound,
            overrides,
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let res = resolve_with_policy(
            &project,
            &install,
            PackageResolutionRules::default(),
            &policy,
        )
        .unwrap();
        let expected_unbound = pkg_name.replace("com.unity.", "com.unbound.");
        assert!(
            res.unreplaced_unity.is_empty(),
            "case10-{idx}: unexpected unreplaced {:?}",
            res.unreplaced_unity
        );
        assert!(
            res.packages.iter().any(|p| p.name == expected_unbound),
            "case10-{idx}: expected {expected_unbound}"
        );
        assert!(
            !res.packages.iter().any(|p| p.name == pkg_name),
            "case10-{idx}: must not also resolve {pkg_name}"
        );
        assert!(
            res.packages.iter().any(|p| p.name == "com.unity.beta"),
            "case10-{idx}: expected Unity com.unity.beta"
        );
        assert!(
            !res.packages.iter().any(|p| p.name == "com.unbound.beta"),
            "case10-{idx}: must not resolve both com.unity.beta and com.unbound.beta"
        );
        if with_lock {
            let beta = res
                .packages
                .iter()
                .find(|p| p.name == "com.unity.beta")
                .unwrap();
            assert_eq!(
                beta.version, "1.2.0",
                "case10-{idx}: locked version must win"
            );
        }
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cross_major_supported_versions_range_matches_and_prefers_same_major() {
    let root = std::env::temp_dir().join(format!(
        "unbound-cross-major-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let store = root.join("store");
    let project = root.join("project");
    let install = UnityInstall {
        data: root.join("UnityEditor/Data"),
        version: UnityVersion::new(6000, 0, 71),
    };

    // Cross-major replacement explicitly supporting >=1.20.0 <3.0.0.
    write_unbound_pkg(
        &store,
        "com.unbound.addressables@2.9",
        "com.unbound.addressables",
        "2.9.1",
        "",
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.addressables",
                    "compatVersion": "2.9.1",
                    "supportedVersions": ">=1.20.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    // Control: major-bounded replacement (>=2.0.0 <3.0.0) must still reject 1.24.0.
    write_unbound_pkg(
        &store,
        "com.unbound.bounded@2.0",
        "com.unbound.bounded",
        "2.0.0",
        "",
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.bounded",
                    "compatVersion": "2.0.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );

    let idx = UnboundPackageIndex::scan(std::slice::from_ref(&store));
    assert_eq!(
        idx.select_replacement("com.unity.addressables", "1.24.0")
            .unwrap()
            .compat_version,
        "2.9.1"
    );
    assert_eq!(
        idx.select_replacement("com.unity.addressables", "1.20.0")
            .unwrap()
            .compat_version,
        "2.9.1"
    );
    assert!(
        idx.select_replacement("com.unity.addressables", "1.19.9")
            .is_err()
    );
    assert!(
        idx.select_replacement("com.unity.addressables", "3.0.0")
            .is_err()
    );
    assert!(
        idx.select_replacement("com.unity.bounded", "1.24.0")
            .is_err()
    );

    // Full resolve_with_policy in Unbound and Hybrid modes resolves addressables@1.24.0.
    write(
        &project.join("Packages/manifest.json"),
        r#"{"dependencies":{"com.unity.addressables":"1.24.0"}}"#,
    );
    for provider in [PackageProvider::Unbound, PackageProvider::Hybrid] {
        let policy = PackagePolicy {
            provider,
            overrides: BTreeMap::new(),
            unbound_package_dirs: vec![store.clone()],
        };
        let res = resolve_with_policy(
            &project,
            &install,
            PackageResolutionRules::default(),
            &policy,
        )
        .unwrap();
        assert!(
            res.unreplaced_unity.is_empty(),
            "{provider:?}: expected empty unreplaced_unity, got {:?}",
            res.unreplaced_unity
        );
        let pkg = res
            .packages
            .iter()
            .find(|p| p.name == "com.unbound.addressables")
            .expect("com.unbound.addressables must resolve");
        assert_eq!(pkg.replaces.as_deref(), Some("com.unity.addressables"));
        assert_eq!(pkg.replaced_requested_version.as_deref(), Some("1.24.0"));
        assert_eq!(pkg.version, "2.9.1");
    }

    // Control: when both a same-major 1.24.0 and cross-major 2.9.1 match 1.24.0, same-major wins.
    write_unbound_pkg(
        &store,
        "com.unbound.addressables@1.24",
        "com.unbound.addressables",
        "1.24.0",
        "",
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.addressables",
                    "compatVersion": "1.24.0",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    let idx2 = UnboundPackageIndex::scan(std::slice::from_ref(&store));
    assert_eq!(
        idx2.select_replacement("com.unity.addressables", "1.24.0")
            .unwrap()
            .compat_version,
        "1.24.0"
    );
    assert_eq!(
        idx2.select_replacement("com.unity.addressables", "2.7.6")
            .unwrap()
            .compat_version,
        "2.9.1"
    );

    let _ = std::fs::remove_dir_all(&root);
}
