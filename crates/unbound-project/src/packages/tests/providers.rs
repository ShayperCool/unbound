use super::*;

#[test]
fn provider_modes_selection_overrides_and_zero_manifest_mutation() {
    let root = std::env::temp_dir().join(format!(
        "unbound-provider-switch-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    let unbound_store = root.join("unbound-packages");
    let install = UnityInstall {
        data: root.join("UnityEditor/Data"),
        version: UnityVersion::new(6000, 0, 71),
    };
    let builtin = install.builtin_packages_dir();
    let pkg_cache = project.join("Library/PackageCache");

    // Built-in engine module (must never be flagged in strict unbound mode).
    package(
        &builtin.join("com.unity.modules.core"),
        "com.unity.modules.core",
        "1.0.0",
        "",
    );
    // Cached Unity packages.
    package(
        &pkg_cache.join("com.unity.sample@2.7.6"),
        "com.unity.sample",
        "2.7.6",
        "",
    );
    package(
        &pkg_cache.join("com.unity.other@1.2.0"),
        "com.unity.other",
        "1.2.0",
        "",
    );

    // Unbound clean-room store: two versions of com.unbound.sample + a transitive helper.
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.sample@1.24",
        "com.unbound.sample",
        "1.24.0",
        "",
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.sample",
                    "compatVersion": "1.24.0",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.sample@2.9",
        "com.unbound.sample",
        "2.9.0",
        r#""com.unbound.helper": "1.0.0""#,
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.sample",
                    "compatVersion": "2.9.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.helper",
        "com.unbound.helper",
        "1.0.0",
        "",
        None,
    );

    let manifest_text = r#"{
  "dependencies": {
    "com.unity.modules.core": "1.0.0",
    "com.unity.sample": "2.7.6",
    "com.unity.other": "1.2.0"
  }
}
"#;
    let lock_text_orig = r#"{
  "dependencies": {
    "com.unity.sample": {
      "version": "2.7.6",
      "depth": 0,
      "source": "registry",
      "dependencies": {},
      "url": "https://packages.unity.com"
    },
    "com.unity.other": {
      "version": "1.2.0",
      "depth": 0,
      "source": "registry",
      "dependencies": {},
      "url": "https://packages.unity.com"
    },
    "com.unity.modules.core": {
      "version": "1.0.0",
      "depth": 0,
      "source": "builtin",
      "dependencies": {}
    }
  }
}
"#;
    write(&project.join("Packages/manifest.json"), manifest_text);
    write(&project.join("Packages/packages-lock.json"), lock_text_orig);

    // 1. unity mode ignores com.unbound.* stores and resolves Unity packages normally.
    let unity_policy = PackagePolicy {
        provider: PackageProvider::Unity,
        overrides: BTreeMap::new(),
        unbound_package_dirs: vec![unbound_store.clone()],
    };
    let unity_res = resolve_with_policy(
        &project,
        &install,
        PackageResolutionRules::default(),
        &unity_policy,
    )
    .unwrap();
    assert!(unity_res.unreplaced_unity.is_empty());
    assert!(
        unity_res
            .packages
            .iter()
            .any(|p| p.name == "com.unity.sample" && p.source == PackageSource::Registry)
    );
    assert!(
        !unity_res
            .packages
            .iter()
            .any(|p| p.name == "com.unbound.sample")
    );

    // 2. hybrid mode replaces com.unity.sample -> com.unbound.sample@2.9 (plus transitive
    //    com.unbound.helper), and falls back to Unity for com.unity.other.
    let hybrid_policy = PackagePolicy {
        provider: PackageProvider::Hybrid,
        overrides: BTreeMap::new(),
        unbound_package_dirs: vec![unbound_store.clone()],
    };
    let hybrid_res = resolve_with_policy(
        &project,
        &install,
        PackageResolutionRules::default(),
        &hybrid_policy,
    )
    .unwrap();
    assert!(hybrid_res.unreplaced_unity.is_empty());
    let replaced = hybrid_res
        .packages
        .iter()
        .find(|p| p.name == "com.unbound.sample")
        .expect("replaced sample");
    assert_eq!(replaced.source, PackageSource::Unbound);
    assert_eq!(replaced.version, "2.9.0");
    assert_eq!(replaced.replaces.as_deref(), Some("com.unity.sample"));
    assert_eq!(
        replaced.replaced_requested_version.as_deref(),
        Some("2.7.6")
    );
    assert_eq!(replaced.compat_version.as_deref(), Some("2.9.0"));
    assert!(
        hybrid_res
            .packages
            .iter()
            .any(|p| p.name == "com.unbound.helper" && p.source == PackageSource::Unbound)
    );
    assert!(
        hybrid_res
            .packages
            .iter()
            .any(|p| p.name == "com.unity.other" && p.source == PackageSource::Registry)
    );
    // lock_text must never write com.unbound.* into packages-lock.json.
    assert_eq!(
        lock_text(&project, &hybrid_res.packages, &hybrid_res.feature_lock).unwrap(),
        None
    );

    // 3. unbound strict mode records com.unity.other in unreplaced_unity while allowing
    //    com.unity.modules.core.
    let strict_policy = PackagePolicy {
        provider: PackageProvider::Unbound,
        overrides: BTreeMap::new(),
        unbound_package_dirs: vec![unbound_store.clone()],
    };
    let strict_res = resolve_with_policy(
        &project,
        &install,
        PackageResolutionRules::default(),
        &strict_policy,
    )
    .unwrap();
    assert_eq!(strict_res.unreplaced_unity.len(), 1);
    assert_eq!(strict_res.unreplaced_unity[0].name, "com.unity.other");
    assert_eq!(strict_res.unreplaced_unity[0].requested_major_minor, "1.2");
    assert!(
        strict_res
            .packages
            .iter()
            .any(|p| p.name == "com.unity.modules.core")
    );
    let msg = format_unreplaced_unity_error(&strict_res.unreplaced_unity);
    assert!(msg.contains("com.unity.other"));
    assert!(msg.contains("1.2"));

    // 4. Explicit override `com.unity.other=unbound` fails loudly even when global is `unity`.
    let mut override_map = BTreeMap::new();
    override_map.insert("com.unity.other".into(), PackageProvider::Unbound);
    let override_policy = PackagePolicy {
        provider: PackageProvider::Unity,
        overrides: override_map,
        unbound_package_dirs: vec![unbound_store.clone()],
    };
    let override_res = resolve_with_policy(
        &project,
        &install,
        PackageResolutionRules::default(),
        &override_policy,
    )
    .unwrap();
    assert_eq!(override_res.unreplaced_unity.len(), 1);
    assert_eq!(override_res.unreplaced_unity[0].name, "com.unity.other");
    assert!(override_res.unreplaced_unity[0].explicit_override);

    // 5. Project manifest.json and packages-lock.json are byte-for-byte untouched.
    assert_eq!(
        std::fs::read_to_string(project.join("Packages/manifest.json")).unwrap(),
        manifest_text
    );
    assert_eq!(
        std::fs::read_to_string(project.join("Packages/packages-lock.json")).unwrap(),
        lock_text_orig
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn unbound_version_selection_respects_major_boundary_and_prefers_exact_minor() {
    let root = std::env::temp_dir().join(format!(
        "unbound-ver-select-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let store = root.join("store");

    // Only v2.9 exists initially: 1.24.0 must NOT match across major boundary.
    write_unbound_pkg(
        &store,
        "com.unbound.addr@2.9",
        "com.unbound.addr",
        "2.9.0",
        "",
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.addressables",
                    "compatVersion": "2.9.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    let idx = UnboundPackageIndex::scan(std::slice::from_ref(&store));
    assert!(
        idx.select_replacement("com.unity.addressables", "1.24.0")
            .is_err()
    );
    assert_eq!(
        idx.select_replacement("com.unity.addressables", "2.7.6")
            .unwrap()
            .compat_version,
        "2.9.0"
    );

    // Add @1.24 and @2.7: 1.24.5 picks @1.24; 2.7.6 prefers exact minor @2.7; 2.8.0 picks
    // highest matching in major 2 (@2.9).
    write_unbound_pkg(
        &store,
        "com.unbound.addr@1.24",
        "com.unbound.addr",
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
    write_unbound_pkg(
        &store,
        "com.unbound.addr@2.7",
        "com.unbound.addr",
        "2.7.0",
        "",
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.addressables",
                    "compatVersion": "2.7.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    let idx2 = UnboundPackageIndex::scan(std::slice::from_ref(&store));
    assert_eq!(
        idx2.select_replacement("com.unity.addressables", "1.24.5")
            .unwrap()
            .compat_version,
        "1.24.0"
    );
    assert_eq!(
        idx2.select_replacement("com.unity.addressables", "2.7.6")
            .unwrap()
            .compat_version,
        "2.7.0"
    );
    assert_eq!(
        idx2.select_replacement("com.unity.addressables", "2.8.0")
            .unwrap()
            .compat_version,
        "2.9.0"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn policy_precedence_layers_and_toml_config() {
    let root = std::env::temp_dir().join(format!(
        "unbound-policy-prec-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    write(
        &root.join(PROJECT_PROVIDER_CONFIG),
        r#"
provider = "hybrid"

[overrides]
"com.unity.a" = "unbound"
"com.unity.b" = "unbound"
"com.unity.c" = "unity"
"#,
    );
    let proj_cfg = PackagePolicy::load_project_config(&root).unwrap();
    assert_eq!(proj_cfg.provider, Some(PackageProvider::Hybrid));

    // Precedence: CLI override > Env override > TOML override > CLI provider > Env provider > TOML provider > default.
    let policy = PackagePolicy::from_layers(
        Some(PackageProvider::Unbound),
        &[("com.unity.a".into(), PackageProvider::Unity)],
        &[PathBuf::from("/cli/pkgs")],
        Some("unity"),
        Some("com.unity.a=hybrid,com.unity.b=unity"),
        &[PathBuf::from("/env/pkgs")],
        &proj_cfg,
        &[PathBuf::from("/default/pkgs")],
    )
    .unwrap();

    assert_eq!(policy.provider, PackageProvider::Unbound); // CLI provider beats Env & TOML
    assert_eq!(
        policy.effective_provider("com.unity.a"),
        PackageProvider::Unity
    ); // CLI override beats Env & TOML
    assert_eq!(
        policy.effective_provider("com.unity.b"),
        PackageProvider::Unity
    ); // Env override beats TOML
    assert_eq!(
        policy.effective_provider("com.unity.c"),
        PackageProvider::Unity
    ); // TOML override beats CLI provider
    assert_eq!(
        policy.effective_provider("com.unity.d"),
        PackageProvider::Unbound
    ); // falls back to global CLI provider
    assert_eq!(
        policy.unbound_package_dirs,
        vec![
            PathBuf::from("/cli/pkgs"),
            PathBuf::from("/env/pkgs"),
            PathBuf::from("/default/pkgs"),
        ]
    );

    // Without CLI/Env provider, TOML provider applies.
    let from_toml =
        PackagePolicy::from_layers(None, &[], &[], None, None, &[], &proj_cfg, &[]).unwrap();
    assert_eq!(from_toml.provider, PackageProvider::Hybrid);

    // Without anything, default is Unity.
    let default_pol = PackagePolicy::from_layers(
        None,
        &[],
        &[],
        None,
        None,
        &[],
        &ProjectProviderConfig::default(),
        &[],
    )
    .unwrap();
    assert_eq!(default_pol.provider, PackageProvider::Unity);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn local_unity_package_and_builtin_feature_expand_under_unbound_policy() {
    let root = std::env::temp_dir().join(format!(
        "unbound-local-feature-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    let local_unity = root.join("local-unity-sample");
    let unbound_store = root.join("unbound-store");
    let install = UnityInstall {
        data: root.join("UnityEditor/Data"),
        version: UnityVersion::new(6000, 0, 71),
    };
    let builtin = install.builtin_packages_dir();

    // 1. Local `com.unity.sample` referenced via `file:../local-unity-sample` (version 2.4.0 in package.json).
    package(&local_unity, "com.unity.sample", "2.4.0", "");
    // 2. Built-in feature bundle (`"type": "feature"`) depending on `com.unity.member`.
    write(
        &builtin.join("com.unity.feature.sample/package.json"),
        r#"{"name":"com.unity.feature.sample","type":"feature","version":"1.0.0","dependencies":{"com.unity.member":"2.1.0"}}"#,
    );
    // 3. Clean-room replacements for both `com.unity.sample` and `com.unity.member`.
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.sample@2.4",
        "com.unbound.sample",
        "2.4.0",
        "",
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.sample",
                    "compatVersion": "2.4.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.member@2.1",
        "com.unbound.member",
        "2.1.0",
        "",
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.member",
                    "compatVersion": "2.1.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    write(
        &project.join("Packages/manifest.json"),
        r#"{
                "dependencies": {
                    "com.unity.sample": "file:../../local-unity-sample",
                    "com.unity.feature.sample": "1.0.0"
                }
            }"#,
    );

    let policy = PackagePolicy {
        provider: PackageProvider::Unbound,
        overrides: BTreeMap::new(),
        unbound_package_dirs: vec![unbound_store],
    };
    let res = resolve_with_policy(
        &project,
        &install,
        PackageResolutionRules::default(),
        &policy,
    )
    .unwrap();

    // Both the `file:` local dependency and the feature bundle's member must resolve to com.unbound.*.
    assert!(
        res.packages
            .iter()
            .any(|p| p.name == "com.unbound.sample" && p.source == PackageSource::Unbound),
        "local file: com.unity.sample must match via its package.json semver: {:?}",
        res.packages.iter().map(|p| &p.name).collect::<Vec<_>>()
    );
    assert!(
        res.packages
            .iter()
            .any(|p| p.name == "com.unbound.member" && p.source == PackageSource::Unbound),
        "built-in feature bundle must expand member dependencies in strict unbound mode"
    );
    // The feature bundle itself is recorded in unreplaced_unity with its inspected_unity_root.
    assert!(
        res.unreplaced_unity
            .iter()
            .any(|u| u.name == "com.unity.feature.sample" && u.inspected_unity_root.is_some())
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn package_version_upgrades_triggers_only_when_resolved_is_newer_and_never_touches_manifest() {
    let root =
        std::env::temp_dir().join(format!("unbound-pkg-upgrade-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("proj");
    let unity_data = root.join("unity/Editor/Data");
    let unbound_store = root.join("unbound-store");
    std::fs::create_dir_all(&unity_data).unwrap();
    std::fs::create_dir_all(project.join("Assets")).unwrap();
    std::fs::create_dir_all(project.join("ProjectSettings")).unwrap();

    let install = UnityInstall {
        data: unity_data,
        version: UnityVersion::new(6000, 0, 71),
    };

    // 1. Upgraded: manifest asks 1.11.2 -> com.unbound.inputsystem resolves 1.20.2.
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.inputsystem@1.20.2",
        "com.unbound.inputsystem",
        "1.20.2",
        "",
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.inputsystem",
                    "compatVersion": "1.20.2",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    // 2. Exact match: manifest asks 2.9.0 -> com.unbound.exact resolves 2.9.0 (must NOT trigger).
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.exact@2.9.0",
        "com.unbound.exact",
        "2.9.0",
        "",
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.exact",
                    "compatVersion": "2.9.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    // 3. Older compat version: manifest asks 1.5.0 -> com.unbound.older resolves 1.4.0 (must NOT trigger).
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.older@1.4.0",
        "com.unbound.older",
        "1.4.0",
        "",
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.older",
                    "compatVersion": "1.4.0",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );

    let manifest_path = project.join("Packages/manifest.json");
    let manifest_before = r#"{
  "dependencies": {
    "com.unity.inputsystem": "1.11.2",
    "com.unity.exact": "2.9.0",
    "com.unity.older": "1.5.0"
  }
}
"#;
    write(&manifest_path, manifest_before);

    let policy = PackagePolicy {
        provider: PackageProvider::Unbound,
        overrides: BTreeMap::new(),
        unbound_package_dirs: vec![unbound_store],
    };
    let res = resolve_with_policy(
        &project,
        &install,
        PackageResolutionRules::default(),
        &policy,
    )
    .unwrap();

    // Only com.unity.inputsystem 1.11.2 -> com.unbound.inputsystem 1.20.2 triggers!
    assert_eq!(
        res.package_version_upgrades,
        vec![PackageVersionUpgrade {
            package_id: "com.unity.inputsystem".into(),
            requested_version: "1.11.2".into(),
            resolved_package_id: "com.unbound.inputsystem".into(),
            resolved_version: "1.20.2".into(),
        }]
    );

    // Packages/manifest.json must be byte-for-byte identical.
    let manifest_after = std::fs::read_to_string(&manifest_path).unwrap();
    assert_eq!(manifest_after, manifest_before);

    // Structured CLI log line includes exact upgrade and untouched manifest note.
    let log_line = format_package_version_upgrades_log(&res.package_version_upgrades).unwrap();
    assert!(log_line.contains("com.unity.inputsystem 1.11.2 -> com.unbound.inputsystem 1.20.2"));
    assert!(log_line.contains("Packages/manifest.json untouched"));
    assert!(format_package_version_upgrades_log(&[]).is_none());

    // Per-project dismissal persists strictly under unbound_dir, never inside Assets/Packages/ProjectSettings.
    let project_unbound_dir = crate::unbound_dir(&project);
    let other_unbound_dir = root.join("other-proj/Library/Unbound");
    assert!(!is_package_upgrade_notice_dismissed(&project_unbound_dir));
    assert!(!is_package_upgrade_notice_dismissed(&other_unbound_dir));
    dismiss_package_upgrade_notice(&project_unbound_dir).unwrap();
    assert!(is_package_upgrade_notice_dismissed(&project_unbound_dir));
    assert!(!is_package_upgrade_notice_dismissed(&other_unbound_dir));
    assert!(
        std::fs::read_dir(project.join("Assets"))
            .unwrap()
            .next()
            .is_none(),
        "dismissal must never write into Assets/"
    );
    assert!(
        std::fs::read_dir(project.join("ProjectSettings"))
            .unwrap()
            .next()
            .is_none(),
        "dismissal must never write into ProjectSettings/"
    );
    let pkg_entries: Vec<_> = std::fs::read_dir(project.join("Packages"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(pkg_entries, vec![std::ffi::OsString::from("manifest.json")]);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn compute_package_version_upgrades_handles_semver_and_specifier_edge_cases() {
    let make_pkg =
        |name: &str, version: &str, replaces: Option<&str>, source: PackageSource| Package {
            name: name.into(),
            version: version.into(),
            root: PathBuf::from("/tmp/fake"),
            source,
            testable: false,
            replaces: replaces.map(str::to_string),
            replaced_requested_version: None,
            compat_version: Some(version.into()),
            compat: None,
        };

    let mut manifest = BTreeMap::new();
    // 1. Build metadata equal -> NOT an upgrade.
    manifest.insert("com.unity.meta".into(), "1.2.3".into());
    // 2. Prerelease -> release within major -> IS an upgrade.
    manifest.insert("com.unity.prerelease".into(), "1.2.3-pre.1".into());
    // 3. Prerelease numeric upgrade: pre.2 -> pre.10 -> IS an upgrade.
    manifest.insert("com.unity.prenum".into(), "1.2.3-pre.2".into());
    // 4. Prerelease numeric downgrade: pre.10 -> pre.2 -> NOT an upgrade.
    manifest.insert("com.unity.predown".into(), "1.2.3-pre.10".into());
    // 5. Major version mismatch: 1.9.0 -> 2.0.0 -> NOT an upgrade (out of major-compat scope).
    manifest.insert("com.unity.major".into(), "1.9.0".into());
    // 6. Non-semver specifiers (git, file:, tarball) -> NOT upgrades.
    manifest.insert(
        "com.unity.git".into(),
        "https://example.com/pkg.git#v1.0.0".into(),
    );
    manifest.insert("com.unity.local".into(), "file:../local-pkg".into());
    manifest.insert("com.unity.tgz".into(), "file:../pkg-1.0.0.tgz".into());
    // 7. Non-Unity package -> NOT an upgrade.
    manifest.insert("com.thirdparty.foo".into(), "1.0.0".into());

    let packages = vec![
        make_pkg(
            "com.unbound.meta",
            "1.2.3+build99",
            Some("com.unity.meta"),
            PackageSource::Unbound,
        ),
        make_pkg(
            "com.unbound.prerelease",
            "1.2.3",
            Some("com.unity.prerelease"),
            PackageSource::Unbound,
        ),
        make_pkg(
            "com.unbound.prenum",
            "1.2.3-pre.10",
            Some("com.unity.prenum"),
            PackageSource::Unbound,
        ),
        make_pkg(
            "com.unbound.predown",
            "1.2.3-pre.2",
            Some("com.unity.predown"),
            PackageSource::Unbound,
        ),
        make_pkg(
            "com.unbound.major",
            "2.0.0",
            Some("com.unity.major"),
            PackageSource::Unbound,
        ),
        make_pkg(
            "com.unbound.git",
            "1.5.0",
            Some("com.unity.git"),
            PackageSource::Unbound,
        ),
        make_pkg(
            "com.unbound.local",
            "1.5.0",
            Some("com.unity.local"),
            PackageSource::Unbound,
        ),
        make_pkg(
            "com.unbound.tgz",
            "1.5.0",
            Some("com.unity.tgz"),
            PackageSource::Unbound,
        ),
        make_pkg(
            "com.unbound.thirdparty",
            "1.5.0",
            Some("com.thirdparty.foo"),
            PackageSource::Unbound,
        ),
    ];

    let upgrades = compute_package_version_upgrades(&manifest, &packages);
    assert_eq!(
        upgrades,
        vec![
            PackageVersionUpgrade {
                package_id: "com.unity.prenum".into(),
                requested_version: "1.2.3-pre.2".into(),
                resolved_package_id: "com.unbound.prenum".into(),
                resolved_version: "1.2.3-pre.10".into(),
            },
            PackageVersionUpgrade {
                package_id: "com.unity.prerelease".into(),
                requested_version: "1.2.3-pre.1".into(),
                resolved_package_id: "com.unbound.prerelease".into(),
                resolved_version: "1.2.3".into(),
            },
        ]
    );
}
