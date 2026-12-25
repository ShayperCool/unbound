use super::*;

#[test]
fn builtin_feature_defaults_select_stable_compatible_registry_versions() {
    let metadata = serde_json::json!({
        "dist-tags": {"latest": "18.0.1"},
        "versions": {
            "10.1.4": {"unity": "6000.0"},
            "10.2.4": {"unity": "6000.0"},
            "10.2.5-pre.1": {"unity": "6000.0"},
            "10.2.6": {"unity": "6000.0", "unityRelease": "80f1"},
            "10.3.0": {"unity": "6000.0"},
            "13.0.6": {"unity": "6000.3"},
            "18.0.1": {"unity": "7000.0", "unityRelease": "0a1"}
        }
    });
    let editor = UnityVersion::new(6000, 0, 71);
    assert_eq!(
        latest_feature_version(&metadata, editor, "10.2.2").as_deref(),
        Some("10.2.4")
    );
    assert_eq!(
        latest_feature_version(&metadata, UnityVersion::new(6000, 0, 80), "10.2.2").as_deref(),
        Some("10.2.6")
    );
    assert_eq!(
        latest_feature_version(&metadata, UnityVersion::new(6000, 3, 0), "13.0.0").as_deref(),
        Some("13.0.6")
    );
    let alpha: UnityVersion = "6000.0.0a1".parse().unwrap();
    assert_eq!(
        latest_feature_version(&metadata, alpha, "10.2.2").as_deref(),
        Some("10.2.4")
    );
}

#[test]
fn feature_lock_depth_reflects_displaced_and_matching_manifest_versions() {
    let project = std::env::temp_dir().join(format!("unbound-feature-lock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&project);
    let manifest = project.join("Packages/manifest.json");
    let feature = project.join("feature");
    let member = project.join("member");
    write(
        &feature.join("package.json"),
        r#"{"name":"com.probe.feature","type":"feature","version":"1.0.0","dependencies":{"com.probe.member":"default"}}"#,
    );
    let shared = project.join("shared");
    let changed = project.join("changed");
    package(
        &member,
        "com.probe.member",
        "2.0.0",
        r#""com.probe.shared": "1.0.0", "com.probe.changed": "2.0.0""#,
    );
    package(&shared, "com.probe.shared", "1.0.0", "");
    package(&changed, "com.probe.changed", "2.0.0", "");
    let packages = [
        Package {
            name: "com.probe.feature".into(),
            root: feature,
            source: PackageSource::BuiltIn,
            version: "1.0.0".into(),
            testable: false,
            replaces: None,
            replaced_requested_version: None,
            compat_version: None,
            compat: None,
        },
        Package {
            name: "com.probe.member".into(),
            root: member,
            source: PackageSource::Registry,
            version: "2.0.0".into(),
            testable: false,
            replaces: None,
            replaced_requested_version: None,
            compat_version: None,
            compat: None,
        },
        Package {
            name: "com.probe.shared".into(),
            root: shared,
            source: PackageSource::Registry,
            version: "1.0.0".into(),
            testable: false,
            replaces: None,
            replaced_requested_version: None,
            compat_version: None,
            compat: None,
        },
        Package {
            name: "com.probe.changed".into(),
            root: changed,
            source: PackageSource::Registry,
            version: "2.0.0".into(),
            testable: false,
            replaces: None,
            replaced_requested_version: None,
            compat_version: None,
            compat: None,
        },
    ];
    let mut features = FeatureLock::default();
    features
        .recommendations
        .insert("com.probe.member".into(), "2.0.0".into());
    for (pin, expected_depth) in [("1.0.0", 1), ("2.0.0", 0)] {
        write(
            &manifest,
            &format!(
                r#"{{"dependencies":{{"com.probe.feature":"1.0.0","com.probe.member":"{pin}"}}}}"#
            ),
        );
        if expected_depth == 1 {
            features
                .displaced
                .insert("com.probe.member".into(), vec!["com.probe.shared".into()]);
        } else {
            features.displaced.clear();
        }
        let text = lock_text(&project, &packages, &features).unwrap().unwrap();
        let lock: serde_json::Value = serde_json::from_str(&text).unwrap();
        let deps = &lock["dependencies"];
        assert_eq!(
            deps["com.probe.feature"]["dependencies"]["com.probe.member"],
            "2.0.0"
        );
        assert_eq!(deps["com.probe.member"]["depth"], expected_depth);
        assert_eq!(deps["com.probe.shared"]["depth"], 1);
        assert_eq!(deps["com.probe.changed"]["depth"], expected_depth + 1);
    }
    write(
        &manifest,
        r#"{"dependencies":{"com.probe.feature":"1.0.0","com.probe.member":"1.0.0"}}"#,
    );
    let err = lock_text(&project, &packages, &FeatureLock::default())
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("com.probe.member"),
        "expected unresolved default member error, got: {err}"
    );
    std::fs::remove_dir_all(&project).unwrap();
}

#[test]
fn final_feature_graph_retracts_requests_of_a_replaced_version() {
    let root = std::env::temp_dir().join(format!("unbound-feature-graph-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = [
        (
            "com.probe.feature",
            "1.0.0",
            r#""com.probe.member":"default""#,
        ),
        ("com.probe.member", "2.0.0", ""),
        (
            "com.probe.other-root",
            "1.0.0",
            r#""com.probe.shared":"1.0.0""#,
        ),
        ("com.probe.shared", "2.0.0", ""),
        ("com.probe.removed", "1.0.0", ""),
    ];
    let mut resolution = Resolution::default();
    for (name, version, dependencies) in paths {
        let path = root.join(name);
        package(&path, name, version, dependencies);
        resolution.packages.push(Package {
            name: name.into(),
            version: version.into(),
            root: path,
            source: PackageSource::Registry,
            testable: false,
            replaces: None,
            replaced_requested_version: None,
            compat_version: None,
            compat: None,
        });
    }
    let direct = |name: &str, version: &str| {
        (
            name.into(),
            (version.into(), "registry".into(), None),
            false,
        )
    };
    let roots = [
        direct("com.probe.feature", "1.0.0"),
        direct("com.probe.member", "1.0.0"),
        direct("com.probe.other-root", "1.0.0"),
    ];
    let requests = feature_graph_requests(
        &resolution,
        &roots,
        &root.join("builtin"),
        None,
        None,
        UnityVersion::new(6000, 0, 71),
    );
    assert_eq!(
        requests
            .iter()
            .filter(|entry| entry.0 == "com.probe.shared")
            .map(|entry| entry.1.0.as_str())
            .collect::<Vec<_>>(),
        ["1.0.0"]
    );
    assert!(!requests.iter().any(|entry| entry.0 == "com.probe.removed"));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn feature_reconcile_converges_without_alternating_on_self_upgrading_cycle() {
    let root = std::env::temp_dir().join(format!("unbound-feature-cycle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut responses = BTreeMap::new();
    responses.insert(
        "/com.probe.member".into(),
        r#"{"versions":{"1.0.0":{"unity":"6000.0"}}}"#.into(),
    );
    let registry = serve_registry(responses);
    let project = root.join("project");
    write(
        &project.join("Packages/manifest.json"),
        &format!(
            r#"{{"scopedRegistries":[{{"name":"test","url":"{}","scopes":["com.probe"]}}],"dependencies":{{"com.probe.feature":"1.0.0","com.probe.root":"1.0.0"}}}}"#,
            registry.url
        ),
    );
    let data = root.join("Data");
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
        &cache.join("com.probe.root@1.0.0"),
        "com.probe.root",
        "1.0.0",
        r#""com.probe.cycle":"1.0.0","com.probe.aa-collateral":"1.0.0""#,
    );
    package(
        &cache.join("com.probe.cycle@1.0.0"),
        "com.probe.cycle",
        "1.0.0",
        r#""com.probe.helper":"1.0.0""#,
    );
    package(
        &cache.join("com.probe.helper@1.0.0"),
        "com.probe.helper",
        "1.0.0",
        r#""com.probe.cycle":"2.0.0","com.probe.aa-collateral":"2.0.0""#,
    );
    package(
        &cache.join("com.probe.aa-collateral@1.0.0"),
        "com.probe.aa-collateral",
        "1.0.0",
        "",
    );
    package(
        &cache.join("com.probe.aa-collateral@2.0.0"),
        "com.probe.aa-collateral",
        "2.0.0",
        "",
    );
    package(
        &cache.join("com.probe.cycle@2.0.0"),
        "com.probe.cycle",
        "2.0.0",
        "",
    );
    let install = UnityInstall {
        data,
        version: UnityVersion::new(6000, 0, 71),
    };
    let rules = PackageResolutionRules {
        builtin_feature_defaults: true,
        ..PackageResolutionRules::default()
    };
    let resolution =
        resolve_with_offline(&project, &install, rules, &PackagePolicy::default(), false).unwrap();
    assert!(registry.requests() > 0);
    drop(registry);
    let selected = versions(&resolution);
    assert_eq!(
        selected.get("com.probe.cycle").map(String::as_str),
        Some("2.0.0")
    );
    assert_eq!(
        selected.get("com.probe.aa-collateral").map(String::as_str),
        Some("1.0.0")
    );
    assert!(!selected.contains_key("com.probe.helper"));
    assert!(resolution.missing.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn feature_lock_refuses_to_write_default_when_registry_lookup_fails() {
    let root = std::env::temp_dir().join(format!(
        "unbound-feature-unresolved-lock-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let registry = serve_registry(BTreeMap::new());
    let project = root.join("project");
    write(
        &project.join("Packages/manifest.json"),
        &format!(
            r#"{{"scopedRegistries":[{{"name":"test","url":"{}","scopes":["com.probe"]}}],"dependencies":{{"com.probe.feature":"1.0.0","com.probe.member":"1.0.0"}}}}"#,
            registry.url
        ),
    );
    let data = root.join("Data");
    write(
        &data.join("Resources/PackageManager/BuiltInPackages/com.probe.feature/package.json"),
        r#"{"name":"com.probe.feature","type":"feature","version":"1.0.0","dependencies":{"com.probe.member":"default"}}"#,
    );
    write(
        &data.join("Resources/PackageManager/Editor/manifest.json"),
        r#"{"packages":{"com.probe.member":{"version":"1.0.0"}}}"#,
    );
    package(
        &project.join("Library/PackageCache/com.probe.member@1.0.0"),
        "com.probe.member",
        "1.0.0",
        "",
    );
    let install = UnityInstall {
        data,
        version: UnityVersion::new(6000, 0, 71),
    };
    let rules = PackageResolutionRules {
        builtin_feature_defaults: true,
        ..PackageResolutionRules::default()
    };
    let resolution =
        resolve_with_offline(&project, &install, rules, &PackagePolicy::default(), false).unwrap();
    assert!(
        registry.requests() > 0,
        "test must query the mock registry to exercise lookup failure"
    );
    drop(registry);
    assert!(resolution.missing.is_empty());
    assert!(resolution.inexact.is_empty());
    let err = lock_text(&project, &resolution.packages, &resolution.feature_lock)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("com.probe.feature") && err.contains("com.probe.member"),
        "expected unresolved feature default error, got: {err}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn feature_reconcile_does_not_memoize_missing_candidates_hiding_later_fallback() {
    let pid = std::process::id();
    let root = std::env::temp_dir().join(format!("unbound-feature-miss-{pid}"));
    let _ = std::fs::remove_dir_all(&root);
    let late = format!("com.probe.late-{pid}");
    let store_entry = crate::cache_root()
        .join("packages")
        .join(format!("{late}@2.0.0"));
    let _ = std::fs::remove_dir_all(&store_entry);

    let mut responses = BTreeMap::new();
    responses.insert(
        "/com.probe.member".into(),
        r#"{"versions":{"1.0.0":{"unity":"6000.0"}}}"#.into(),
    );
    let registry = serve_registry(responses);
    let project = root.join("project");
    write(
        &project.join("Packages/manifest.json"),
        &format!(
            r#"{{"scopedRegistries":[{{"name":"test","url":"{}","scopes":["com.probe"]}}],"dependencies":{{"com.probe.feature":"1.0.0","com.probe.mid":"1.0.0","com.probe.zzz":"1.0.0"}}}}"#,
            registry.url
        ),
    );
    let data = root.join("Data");
    let bundled = data.join("Resources/PackageManager/Editor");
    write(
        &data.join("Resources/PackageManager/BuiltInPackages/com.probe.feature/package.json"),
        r#"{"name":"com.probe.feature","type":"feature","version":"1.0.0","dependencies":{"com.probe.member":"default"}}"#,
    );
    write(
        &bundled.join("manifest.json"),
        r#"{"packages":{"com.probe.member":{"version":"1.0.0"}}}"#,
    );
    // Bundled tarball unpacked into the store only when provisional com.probe.mid@1.0.0 runs.
    std::fs::write(
        bundled.join(format!("{late}-2.0.0.tgz")),
        npm_tarball(&[(
            "package.json",
            &format!(r#"{{"name":"{late}","version":"2.0.0","dependencies":{{}}}}"#),
        )]),
    )
    .unwrap();
    let cache = project.join("Library/PackageCache");
    // Queue pops in reverse key order: zzz (asks for late@1.0.0 -> initial miss),
    // mid@1.0.0 (unpacks bundled late@2.0.0), then feature -> member@1.0.0 -> mid@2.0.0
    // (replaces mid@1.0.0 and drops its late@2.0.0 request).
    package(
        &cache.join("com.probe.zzz@1.0.0"),
        "com.probe.zzz",
        "1.0.0",
        &format!(r#""{late}":"1.0.0""#),
    );
    package(
        &cache.join("com.probe.member@1.0.0"),
        "com.probe.member",
        "1.0.0",
        r#""com.probe.mid":"2.0.0""#,
    );
    package(
        &cache.join("com.probe.mid@1.0.0"),
        "com.probe.mid",
        "1.0.0",
        &format!(r#""{late}":"2.0.0""#),
    );
    package(
        &cache.join("com.probe.mid@2.0.0"),
        "com.probe.mid",
        "2.0.0",
        "",
    );
    let install = UnityInstall {
        data,
        version: UnityVersion::new(6000, 0, 71),
    };
    let rules = PackageResolutionRules {
        builtin_feature_defaults: true,
        ..PackageResolutionRules::default()
    };
    let resolution =
        resolve_with_offline(&project, &install, rules, &PackagePolicy::default(), false).unwrap();
    assert!(registry.requests() > 0);
    drop(registry);
    let _ = std::fs::remove_dir_all(&store_entry);
    let _ = std::fs::remove_dir_all(&root);
    let selected = versions(&resolution);
    assert_eq!(selected.get(&late).map(String::as_str), Some("2.0.0"));
    assert!(resolution.missing.is_empty());
    assert!(resolution.inexact.contains(&(late, "1.0.0".to_string())));
}

#[test]
fn offline_mode_skips_feature_registry_lookup_and_package_downloads() {
    let pid = std::process::id();
    let root = std::env::temp_dir().join(format!(
        "unbound-feature-offline-{pid}-{:?}",
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let uncached = format!("com.probe.uncached-{pid}");
    let mut responses = BTreeMap::new();
    responses.insert(
        "/com.probe.member".into(),
        r#"{"versions":{"1.0.0":{"unity":"6000.0"}}}"#.into(),
    );
    let registry = serve_registry(responses);
    let project = root.join("project");
    write(
        &project.join("Packages/manifest.json"),
        &format!(
            r#"{{"scopedRegistries":[{{"name":"test","url":"{}","scopes":["com.probe"]}}],"dependencies":{{"com.probe.feature":"1.0.0","{uncached}":"1.0.0"}}}}"#,
            registry.url
        ),
    );
    let data = root.join("Data");
    write(
        &data.join("Resources/PackageManager/BuiltInPackages/com.probe.feature/package.json"),
        r#"{"name":"com.probe.feature","type":"feature","version":"1.0.0","dependencies":{"com.probe.member":"default"}}"#,
    );
    write(
        &data.join("Resources/PackageManager/Editor/manifest.json"),
        r#"{"packages":{"com.probe.member":{"version":"1.0.0"}}}"#,
    );
    package(
        &project.join("Library/PackageCache/com.probe.member@1.0.0"),
        "com.probe.member",
        "1.0.0",
        "",
    );
    let install = UnityInstall {
        data,
        version: UnityVersion::new(6000, 0, 71),
    };
    let rules = PackageResolutionRules {
        builtin_feature_defaults: true,
        ..PackageResolutionRules::default()
    };

    // Offline must never contact the registry for feature defaults or uncached downloads.
    let offline =
        resolve_with_offline(&project, &install, rules, &PackagePolicy::default(), true).unwrap();
    assert_eq!(
        registry.requests(),
        0,
        "offline resolution must not send HTTP requests to scoped registries"
    );
    assert!(
        !offline
            .feature_lock
            .recommendations
            .contains_key("com.probe.member")
    );
    assert!(offline.missing.iter().any(|(name, _, _)| name == &uncached));

    // Control: the exact same project contacts the registry when online (both feature lookup
    // and uncached package lookup).
    let online =
        resolve_with_offline(&project, &install, rules, &PackagePolicy::default(), false).unwrap();
    assert!(registry.requests() >= 2);
    assert_eq!(
        online
            .feature_lock
            .recommendations
            .get("com.probe.member")
            .map(String::as_str),
        Some("1.0.0")
    );
    drop(registry);
    let _ = std::fs::remove_dir_all(&root);
}
