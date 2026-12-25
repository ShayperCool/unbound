use super::*;

#[test]
fn package_json_with_a_byte_order_mark_is_read() {
    let root = std::env::temp_dir().join(format!("unbound-package-bom-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut text = UTF8_BOM.to_vec();
    text.extend_from_slice(
        br#"{"name":"com.probe.bom","version":"1.2.3","dependencies":{"com.probe.dep":"1.0.0"}}"#,
    );
    std::fs::write(root.join("package.json"), text).unwrap();
    let json = read_package_json(&root).unwrap();
    assert_eq!(json.name, "com.probe.bom");
    assert_eq!(json.version, "1.2.3");
    assert_eq!(
        json.dependencies.keys().collect::<Vec<_>>(),
        ["com.probe.dep"]
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn ordinary_manifest_type_does_not_restrict_package_discovery() {
    let root =
        std::env::temp_dir().join(format!("unbound-package-null-type-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root.join("package.json"),
        r#"{"name":"com.probe.local","version":"1.0.0","type":null}"#,
    );
    assert_eq!(read_package_json(&root).unwrap().name, "com.probe.local");
    assert_eq!(feature_default_members(&root).count(), 0);
    std::fs::remove_dir_all(&root).unwrap();
}

/// Rewrites each lock the Editor wrote for a probe project from that project's manifest and
/// packages (each package's `package.json` asking for what its lock entry lists), and expects
/// the Editor's bytes: entry order, depths, sources, registries and layout.
#[test]
fn lock_files_are_written_as_the_editor_writes_them() {
    let projects = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/projects");
    for probe in [
        "gameinterop",
        "avoidance",
        "gamepad",
        "urp",
        "buildplayerhandlers",
    ] {
        let project = projects.join(probe);
        let committed =
            std::fs::read_to_string(project.join("Packages/packages-lock.json")).unwrap();
        let lock: serde_json::Value = serde_json::from_str(&committed).unwrap();
        let scratch =
            std::env::temp_dir().join(format!("unbound-lock-{probe}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(scratch.join("Packages")).unwrap();
        std::fs::copy(
            project.join("Packages/manifest.json"),
            scratch.join("Packages/manifest.json"),
        )
        .unwrap();
        let entries = Ordered::deserialize(&lock["dependencies"]).ok();
        assert!(entries.is_none(), "objects of objects are not strings");
        let mut packages = Vec::new();
        for (name, entry) in lock["dependencies"].as_object().unwrap() {
            let source = entry["source"].as_str().unwrap();
            let version = entry["version"].as_str().unwrap();
            let root = match source {
                "embedded" => scratch
                    .join("Packages")
                    .join(version.strip_prefix("file:").unwrap()),
                _ => scratch.join("cache").join(name),
            };
            std::fs::create_dir_all(&root).unwrap();
            // The dependencies in the lock's order, which is the package.json's.
            let start = committed.find(&format!("\"{name}\": {{")).unwrap();
            let block = &committed[start..];
            let deps =
                &block[block.find("\"dependencies\": {").unwrap()..block.find('}').unwrap() + 1];
            std::fs::write(
                root.join("package.json"),
                format!("{{\"name\": \"{name}\", \"version\": \"{version}\", {deps}}}"),
            )
            .unwrap();
            packages.push(Package {
                name: name.clone(),
                version: version.to_string(),
                source: match source {
                    "embedded" => PackageSource::Embedded,
                    "builtin" => PackageSource::BuiltIn,
                    "registry" => PackageSource::Registry,
                    other => panic!("{probe}: no {other} packages expected"),
                },
                root,
                testable: false,
                replaces: None,
                replaced_requested_version: None,
                compat_version: None,
                compat: None,
            });
        }
        // Resolution order is not the lock's.
        packages.reverse();
        assert_eq!(
            lock_text(&scratch, &packages, &FeatureLock::default())
                .unwrap()
                .as_deref(),
            Some(committed.as_str()),
            "{probe}"
        );
        std::fs::remove_dir_all(&scratch).unwrap();
    }
}

#[test]
fn a_git_package_leaves_the_lock_unwritten() {
    let scratch = std::env::temp_dir().join(format!("unbound-lock-git-{}", std::process::id()));
    std::fs::create_dir_all(scratch.join("Packages")).unwrap();
    std::fs::write(
        scratch.join("Packages/manifest.json"),
        "{\"dependencies\": {\"a\": \"https://x/a.git\"}}",
    )
    .unwrap();
    let git = Package {
        name: "a".into(),
        version: "1.0.0".into(),
        source: PackageSource::Git,
        root: scratch.join("a"),
        testable: false,
        replaces: None,
        replaced_requested_version: None,
        compat_version: None,
        compat: None,
    };
    assert_eq!(
        lock_text(&scratch, &[git], &FeatureLock::default()).unwrap(),
        None
    );
    std::fs::remove_dir_all(&scratch).unwrap();
}

/// An embedded package the manifest does not name brings what it asks for into the lock
/// (tests/projects/packageresolve: Timeline and Settings Manager, which only it asks for).
#[test]
fn what_only_an_embedded_package_asks_for_is_locked() {
    let scratch =
        std::env::temp_dir().join(format!("unbound-lock-embedded-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let embedded = scratch.join("Packages/com.probe.own");
    let timeline = scratch.join("cache/com.unity.timeline");
    std::fs::create_dir_all(&embedded).unwrap();
    std::fs::create_dir_all(&timeline).unwrap();
    std::fs::write(
        scratch.join("Packages/manifest.json"),
        "{\"dependencies\": {}}",
    )
    .unwrap();
    std::fs::write(
        embedded.join("package.json"),
        "{\"name\": \"com.probe.own\", \"version\": \"1.0.0\", \
             \"dependencies\": {\"com.unity.timeline\": \"1.7.0\"}}",
    )
    .unwrap();
    std::fs::write(
        timeline.join("package.json"),
        "{\"name\": \"com.unity.timeline\", \"version\": \"1.8.10\", \"dependencies\": {}}",
    )
    .unwrap();
    let package = |name: &str, version: &str, source, root: &Path| Package {
        name: name.into(),
        version: version.into(),
        source,
        root: root.to_path_buf(),
        testable: false,
        replaces: None,
        replaced_requested_version: None,
        compat_version: None,
        compat: None,
    };
    let packages = [
        package(
            "com.unity.timeline",
            "1.8.10",
            PackageSource::Registry,
            &timeline,
        ),
        package("com.probe.own", "1.0.0", PackageSource::Embedded, &embedded),
    ];
    let text = lock_text(&scratch, &packages, &FeatureLock::default())
        .unwrap()
        .unwrap();
    let lock: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(lock["dependencies"]["com.probe.own"]["depth"], 0);
    assert_eq!(
        lock["dependencies"]["com.unity.timeline"]["version"],
        "1.8.10"
    );
    assert_eq!(lock["dependencies"]["com.unity.timeline"]["depth"], 1);
    std::fs::remove_dir_all(&scratch).unwrap();
}

/// npm's tarballs of Unity packages: a GNU long name under the magic `ustar\0 \0`, whose
/// truncated 100-byte name equals another entry's.
#[test]
fn long_names_under_any_magic_and_ustar_prefixes() {
    let odd = b"ustar\0 \0";
    let long = "package/".to_string() + &"a".repeat(92) + ".meta";
    let mut tar = Vec::new();
    tar.extend(header(&long[..100], 3, b'0', odd, ""));
    tar.extend(padded(b"one"));
    tar.extend(header("././@LongLink", long.len() + 1, b'L', odd, ""));
    tar.extend(padded(format!("{long}\0").as_bytes()));
    tar.extend(header(&long[..100], 3, b'0', odd, ""));
    tar.extend(padded(b"two"));
    tar.extend(header("file.txt", 5, b'0', b"ustar\x0000", "package/dir"));
    tar.extend(padded(b"three"));
    tar.extend(vec![0u8; 1024]);
    let entries = tar_entries(&tar).unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].0, long[..100]);
    assert_eq!(entries[1].0, long);
    assert_eq!(entries[1].2, b"two");
    assert_eq!(entries[2].0, "package/dir/file.txt");
}

#[test]
fn lockless_packages_take_the_editors_minimum_where_the_release_does() {
    let root = std::env::temp_dir().join(format!("unbound-minimums-{}", std::process::id()));
    let (project, install) = minimum_project(&root);
    let measured = PackageResolutionRules {
        editor_minimum_versions: true,
        ..PackageResolutionRules::default()
    };
    let raised = versions(&resolve(&project, &install, measured).unwrap());
    assert_eq!(raised["com.example.dep"], "2.0.0");
    // The project's own dependency keeps the version it names, also when a package asks for it.
    assert_eq!(raised["com.example.direct"], "1.0.0");
    // A package with a version but no minimum keeps the version asked for.
    assert_eq!(raised["com.example.free"], "1.0.0");
    // Releases without the rule keep the highest version asked for.
    let kept = versions(&resolve(&project, &install, PackageResolutionRules::default()).unwrap());
    assert_eq!(kept["com.example.dep"], "1.0.0");
    assert_eq!(kept["com.example.direct"], "1.0.0");
    // A lock decides on its own.
    write(
        &project.join("Packages/packages-lock.json"),
        r#"{"dependencies": {"com.example.dep": {"version": "1.0.0", "source": "registry"}}}"#,
    );
    let locked = versions(&resolve(&project, &install, measured).unwrap());
    assert_eq!(locked["com.example.dep"], "1.0.0");
    let _ = std::fs::remove_dir_all(&root);
}

/// Test assemblies build for an embedded package and those the manifest lists in `testables`.
#[test]
fn embedded_and_listed_packages_are_testable() {
    let root = std::env::temp_dir().join(format!("unbound-testables-{}", std::process::id()));
    let (project, install) = minimum_project(&root);
    write(
        &project.join("Packages/manifest.json"),
        r#"{"dependencies": {"com.example.direct": "1.0.0"}, "testables": ["com.example.free"]}"#,
    );
    let resolution = resolve(&project, &install, PackageResolutionRules::default()).unwrap();
    let _ = std::fs::remove_dir_all(&root);
    let testable: BTreeMap<&str, bool> = resolution
        .packages
        .iter()
        .map(|p| (p.name.as_str(), p.testable))
        .collect();
    assert!(testable["com.example.embedded"]);
    assert!(testable["com.example.free"]);
    assert!(!testable["com.example.dep"]);
    assert!(!testable["com.example.direct"]);
}

#[test]
fn versions_compare_by_number_then_release() {
    assert!(newer("1.10.0", "1.9.3"));
    assert!(newer("2.0.0", "2.0.0-pre.1"));
    assert!(!newer("1.2.0", "1.2.0"));
}

#[test]
fn local_tarballs_are_unpacked_by_their_contents() {
    let dir = std::env::temp_dir().join(format!("unbound-tarball-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store = dir.join("store");
    let tarball = dir.join("com.test.local-1.0.0.tgz");
    let package =
        |version: &str| format!(r#"{{"name": "com.test.local", "version": "{version}"}}"#);
    let write = |version: &str, marker: &str| {
        std::fs::write(
            &tarball,
            npm_tarball(&[("package.json", &package(version)), ("Marker.txt", marker)]),
        )
        .unwrap();
        let file = std::fs::File::options().write(true).open(&tarball).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000))
            .unwrap();
    };
    write("1.0.0", "one");
    let first = unpack_local_tarball(&tarball, &store, "com.test.local").unwrap();
    assert_eq!(
        std::fs::read_to_string(first.join("Marker.txt")).unwrap(),
        "one"
    );
    assert!(first.starts_with(store.join("tarballs")));
    // Replaced by an archive of the same size and time: unpacked again.
    write("1.0.0", "two");
    let second = unpack_local_tarball(&tarball, &store, "com.test.local").unwrap();
    assert_ne!(first, second);
    assert_eq!(
        std::fs::read_to_string(second.join("Marker.txt")).unwrap(),
        "two"
    );
    // The same contents again: the first entry.
    write("1.0.0", "one");
    assert_eq!(
        unpack_local_tarball(&tarball, &store, "com.test.local").unwrap(),
        first
    );
    // An archive of another package, or not an archive, fails.
    assert!(unpack_local_tarball(&tarball, &store, "com.test.other").is_err());
    std::fs::write(&tarball, b"not a tarball").unwrap();
    assert!(unpack_local_tarball(&tarball, &store, "com.test.local").is_err());
    assert!(unpack_local_tarball(&dir.join("absent.tgz"), &store, "com.test.local").is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A git package's folder in the project's cache is taken only when its name holds the lock's
/// commit (the Editor names it `<name>@<the commit's first 12 hexadecimal digits>`); a
/// folder of another commit is kept as the fallback, one without a commit in the name is taken
/// from the user's directories only, and without a locked commit any folder is taken.
#[test]
fn git_package_folders_are_taken_for_the_locked_commit() {
    let root = std::env::temp_dir().join(format!("unbound-git-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let user = root.join("user");
    let cache = root.join("Library/PackageCache");
    let name = "com.example.git";
    package(
        &cache.join(format!("{name}@aaaaaaaaaaaa")),
        name,
        "1.0.0",
        "",
    );
    package(
        &cache.join(format!("{name}@bbbbbbbbbbbb")),
        name,
        "2.0.0",
        "",
    );
    let locked_a = "aaaaaaaaaaaa1111111111111111111111111111";
    let locked_c = "cccccccccccc1111111111111111111111111111";
    let dirs = vec![user.clone(), cache.clone()];

    let (locked, other) = find_git(&dirs, 1, name, Some(locked_a));
    assert_eq!(locked.map(|(_, v)| v).as_deref(), Some("1.0.0"));
    assert!(other.is_none());
    // Upper-case hashes name the same commit.
    let upper = locked_a.to_ascii_uppercase();
    let (locked, _) = find_git(&dirs, 1, name, Some(&upper));
    assert_eq!(locked.map(|(_, v)| v).as_deref(), Some("1.0.0"));

    let (locked, other) = find_git(&dirs, 1, name, Some(locked_c));
    assert!(locked.is_none(), "no cached folder holds the lock's commit");
    assert_eq!(other.map(|(_, v)| v).as_deref(), Some("1.0.0"));

    let (locked, _) = find_git(&dirs, 1, name, None);
    assert_eq!(locked.map(|(_, v)| v).as_deref(), Some("1.0.0"));

    // A folder without a commit: the user's is taken, the project cache's is not.
    package(&cache.join(name), name, "3.0.0", "");
    let (locked, other) = find_git(&dirs, 1, name, Some(locked_c));
    assert!(locked.is_none());
    assert!(other.is_some());
    package(&user.join(name), name, "4.0.0", "");
    let (locked, _) = find_git(&dirs, 1, name, Some(locked_c));
    assert_eq!(locked.map(|(_, v)| v).as_deref(), Some("4.0.0"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn file_dependencies_name_folders_or_tarballs_relative_to_packages() {
    assert!(is_tarball("file:../LocalPackages/a-1.0.0.tgz"));
    assert!(is_tarball("file:/abs/A.TAR.GZ"));
    assert!(!is_tarball("file:../my_package_folder"));
    let packages = Path::new("/project/Packages");
    assert_eq!(
        local_path(packages, "file:../x.tgz"),
        Path::new("/project/Packages/../x.tgz")
    );
    assert_eq!(
        local_path(packages, "file:/abs/x.tgz"),
        Path::new("/abs/x.tgz")
    );
}

#[test]
fn edited_manifest_resolves_new_dependency_and_updates_lock_text() {
    let pid = std::process::id();
    let root = std::env::temp_dir().join(format!("unbound-manifest-edit-{pid}"));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    let cache = project.join("Library/PackageCache");
    package(
        &cache.join("com.probe.alpha@1.0.0"),
        "com.probe.alpha",
        "1.0.0",
        "",
    );
    package(
        &cache.join("com.probe.beta@2.1.0"),
        "com.probe.beta",
        "2.1.0",
        "",
    );
    let install = UnityInstall {
        data: root.join("Data"),
        version: UnityVersion::new(6000, 0, 71),
    };
    std::fs::create_dir_all(install.builtin_packages_dir()).unwrap();

    // Initial manifest has only com.probe.alpha.
    write(
        &project.join("Packages/manifest.json"),
        r#"{"dependencies":{"com.probe.alpha":"1.0.0"}}"#,
    );
    let first = resolve(&project, &install, PackageResolutionRules::default()).unwrap();
    let first_lock = lock_text(&project, &first.packages, &first.feature_lock)
        .unwrap()
        .unwrap();
    assert!(first_lock.contains("\"com.probe.alpha\""));
    assert!(!first_lock.contains("\"com.probe.beta\""));

    // Edit manifest.json to add com.probe.beta; re-resolving updates lock_text cleanly.
    write(
        &project.join("Packages/manifest.json"),
        r#"{"dependencies":{"com.probe.alpha":"1.0.0","com.probe.beta":"2.1.0"}}"#,
    );
    let second = resolve(&project, &install, PackageResolutionRules::default()).unwrap();
    let second_lock = lock_text(&project, &second.packages, &second.feature_lock)
        .unwrap()
        .unwrap();
    assert!(second_lock.contains("\"com.probe.alpha\""));
    assert!(second_lock.contains("\"com.probe.beta\""));
    assert!(second_lock.contains("\"version\": \"2.1.0\""));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn non_semver_local_tarball_local_dir_and_git_specs_resolve_cleanly() {
    let root = std::env::temp_dir().join(format!(
        "unbound-non-semver-specs-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    let local_pkgs = root.join("LocalPackages");
    let unbound_store = root.join("unbound-store");
    let install = UnityInstall {
        data: root.join("UnityEditor/Data"),
        version: UnityVersion::new(6000, 0, 71),
    };
    std::fs::create_dir_all(&local_pkgs).unwrap();

    // Unit-check git semver tag extraction (commit hashes and branch names must be rejected).
    assert_eq!(
        crate::git_packages::semver_tag(&crate::git_packages::parse_spec(
            "https://example.com/pkg.git#v1.5.2"
        ))
        .as_deref(),
        Some("1.5.2")
    );
    assert_eq!(
        crate::git_packages::semver_tag(&crate::git_packages::parse_spec(
            "https://example.com/pkg.git#1.5.2-pre.1"
        ))
        .as_deref(),
        Some("1.5.2-pre.1")
    );
    assert_eq!(
        crate::git_packages::semver_tag(&crate::git_packages::parse_spec(
            "https://example.com/pkg.git#184244fa1721e8e5da6aff2aca29b92f0a1e5ec7"
        )),
        None
    );
    assert_eq!(
        crate::git_packages::semver_tag(&crate::git_packages::parse_spec(
            "https://example.com/pkg.git#main"
        )),
        None
    );

    // 1. Local .tgz for a replaceable com.unity.* package (with UTF-8 BOM in package.json).
    let mut unity_tgz_pkg_json = String::from("\u{feff}");
    unity_tgz_pkg_json.push_str(r#"{"name":"com.unity.nuget.newtonsoft-json","version":"3.2.1"}"#);
    std::fs::write(
        local_pkgs.join("com.unity.nuget.newtonsoft-json-3.2.1.tgz"),
        npm_tarball(&[("package.json", &unity_tgz_pkg_json)]),
    )
    .unwrap();

    // 2. Local directory for a replaceable com.unity.* package.
    package(
        &local_pkgs.join("com.unity.localdir"),
        "com.unity.localdir",
        "2.4.0",
        "",
    );

    // 3. Third-party .tgz, local dir, and cached git package (must stay untouched).
    std::fs::write(
        local_pkgs.join("com.thirdparty.foo-1.0.0.tgz"),
        npm_tarball(&[(
            "package.json",
            r#"{"name":"com.thirdparty.foo","version":"1.0.0"}"#,
        )]),
    )
    .unwrap();
    package(
        &local_pkgs.join("com.thirdparty.dir"),
        "com.thirdparty.dir",
        "1.1.0",
        "",
    );
    let cache = project.join("Library/PackageCache");
    package(
        &cache.join("com.thirdparty.git@aaaaaaaaaaaa"),
        "com.thirdparty.git",
        "2.0.0",
        "",
    );
    // 4. Cached git com.unity.gitstub with version 1.0.0 (out of >=1.5.0 <2.0.0 range).
    package(
        &cache.join("com.unity.gitstub@184244fa1721"),
        "com.unity.gitstub",
        "1.0.0",
        "",
    );

    // Clean-room replacements in store.
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.newtonsoft-json@3.2",
        "com.unbound.newtonsoft-json",
        "3.2.1",
        "",
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.nuget.newtonsoft-json",
                    "compatVersion": "3.2.1",
                    "supportedVersions": ">=3.0.0 <4.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.localdir@2.4",
        "com.unbound.localdir",
        "2.4.0",
        "",
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.localdir",
                    "compatVersion": "2.4.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.gittagged@1.5",
        "com.unbound.gittagged",
        "1.5.12",
        "",
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.gittagged",
                    "compatVersion": "1.5.12",
                    "supportedVersions": ">=1.5.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );
    write_unbound_pkg(
        &unbound_store,
        "com.unbound.gitstub@1.5",
        "com.unbound.gitstub",
        "1.5.12",
        "",
        Some(
            r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.gitstub",
                    "compatVersion": "1.5.12",
                    "supportedVersions": ">=1.5.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
        ),
    );

    write(
        &project.join("Packages/manifest.json"),
        r#"{
                "dependencies": {
                    "com.unity.nuget.newtonsoft-json": "file:../../LocalPackages/com.unity.nuget.newtonsoft-json-3.2.1.tgz",
                    "com.unity.localdir": "file:../../LocalPackages/com.unity.localdir",
                    "com.unity.gittagged": "https://example.com/unity-pkg.git#v1.5.2",
                    "com.unity.gitstub": "https://example.com/git-stub.git",
                    "com.unity.gituncached": "https://user:topsecret@example.com/uncached.git",
                    "com.thirdparty.foo": "file:../../LocalPackages/com.thirdparty.foo-1.0.0.tgz",
                    "com.thirdparty.dir": "file:../../LocalPackages/com.thirdparty.dir",
                    "com.thirdparty.git": "https://example.com/thirdparty.git#v2.0.0"
                }
            }"#,
    );
    write(
        &project.join("Packages/packages-lock.json"),
        r#"{
                "dependencies": {
                    "com.unity.nuget.newtonsoft-json": {"version": "file:../../LocalPackages/com.unity.nuget.newtonsoft-json-3.2.1.tgz", "source": "local-tarball"},
                    "com.unity.localdir": {"version": "file:../../LocalPackages/com.unity.localdir", "source": "local"},
                    "com.unity.gittagged": {"version": "https://example.com/unity-pkg.git#v1.5.2", "source": "git"},
                    "com.unity.gitstub": {"version": "https://example.com/git-stub.git", "source": "git", "hash": "184244fa1721e8e5da6aff2aca29b92f0a1e5ec7"},
                    "com.unity.gituncached": {"version": "https://user:topsecret@example.com/uncached.git", "source": "git"},
                    "com.thirdparty.foo": {"version": "file:../../LocalPackages/com.thirdparty.foo-1.0.0.tgz", "source": "local-tarball"},
                    "com.thirdparty.dir": {"version": "file:../../LocalPackages/com.thirdparty.dir", "source": "local"},
                    "com.thirdparty.git": {"version": "https://example.com/thirdparty.git#v2.0.0", "source": "git", "hash": "aaaaaaaaaaaa1111111111111111111111111111"}
                }
            }"#,
    );

    // Strict Unbound mode: .tgz, file: dir, and #v1.5.2 git tag all resolve to com.unbound.*;
    // third-party .tgz/dir/git stay intact; cached com.unity.gitstub reports its real version
    // 1.0.0 (not a semver parse error); uncached git URL redacts credentials.
    let strict_policy = PackagePolicy {
        provider: PackageProvider::Unbound,
        overrides: BTreeMap::new(),
        unbound_package_dirs: vec![unbound_store.clone()],
    };
    let strict = resolve_with_policy(
        &project,
        &install,
        PackageResolutionRules::default(),
        &strict_policy,
    )
    .unwrap();
    assert!(strict.packages.iter().any(|p| {
        p.name == "com.unbound.newtonsoft-json"
            && p.source == PackageSource::Unbound
            && p.replaced_requested_version.as_deref() == Some("3.2.1")
    }));
    assert!(strict.packages.iter().any(|p| {
        p.name == "com.unbound.localdir"
            && p.source == PackageSource::Unbound
            && p.replaced_requested_version.as_deref() == Some("2.4.0")
    }));
    assert!(strict.packages.iter().any(|p| {
        p.name == "com.unbound.gittagged"
            && p.source == PackageSource::Unbound
            && p.replaced_requested_version.as_deref() == Some("1.5.2")
    }));
    assert!(
        strict
            .packages
            .iter()
            .any(|p| p.name == "com.thirdparty.foo" && p.source == PackageSource::LocalTarball)
    );
    assert!(
        strict
            .packages
            .iter()
            .any(|p| p.name == "com.thirdparty.dir" && p.source == PackageSource::Local)
    );
    assert!(
        strict
            .packages
            .iter()
            .any(|p| p.name == "com.thirdparty.git" && p.source == PackageSource::Git)
    );
    let gitstub_unrep = strict
        .unreplaced_unity
        .iter()
        .find(|u| u.name == "com.unity.gitstub")
        .expect("com.unity.gitstub 1.0.0 must be reported as version-incompatible");
    assert_eq!(gitstub_unrep.requested_version, "1.0.0");
    assert!(!gitstub_unrep.reason.contains("not a valid semver"));
    assert!(gitstub_unrep.inspected_unity_root.is_some());
    let gituncached_unrep = strict
        .unreplaced_unity
        .iter()
        .find(|u| u.name == "com.unity.gituncached")
        .expect("uncached untagged git package must be reported");
    assert!(
        !gituncached_unrep.requested_version.contains("topsecret")
            && !gituncached_unrep.reason.contains("topsecret"),
        "credentials must be redacted in diagnostics"
    );

    // Hybrid mode: .tgz, file: dir, and #v1.5.2 git tag replace to com.unbound.*;
    // incompatible cached com.unity.gitstub falls back cleanly to PackageSource::Git.
    write(
        &project.join("Packages/packages-lock.json"),
        r#"{
                "dependencies": {
                    "com.unity.nuget.newtonsoft-json": {"version": "file:../../LocalPackages/com.unity.nuget.newtonsoft-json-3.2.1.tgz", "source": "local-tarball"},
                    "com.unity.localdir": {"version": "file:../../LocalPackages/com.unity.localdir", "source": "local"},
                    "com.unity.gittagged": {"version": "https://example.com/unity-pkg.git#v1.5.2", "source": "git"},
                    "com.unity.gitstub": {"version": "https://example.com/git-stub.git", "source": "git", "hash": "184244fa1721e8e5da6aff2aca29b92f0a1e5ec7"},
                    "com.thirdparty.foo": {"version": "file:../../LocalPackages/com.thirdparty.foo-1.0.0.tgz", "source": "local-tarball"},
                    "com.thirdparty.dir": {"version": "file:../../LocalPackages/com.thirdparty.dir", "source": "local"},
                    "com.thirdparty.git": {"version": "https://example.com/thirdparty.git#v2.0.0", "source": "git", "hash": "aaaaaaaaaaaa1111111111111111111111111111"}
                }
            }"#,
    );
    let hybrid_policy = PackagePolicy {
        provider: PackageProvider::Hybrid,
        overrides: BTreeMap::new(),
        unbound_package_dirs: vec![unbound_store],
    };
    let hybrid = resolve_with_policy(
        &project,
        &install,
        PackageResolutionRules::default(),
        &hybrid_policy,
    )
    .unwrap();
    assert!(hybrid.unreplaced_unity.is_empty());
    assert!(
        hybrid
            .packages
            .iter()
            .any(|p| p.name == "com.unbound.newtonsoft-json")
    );
    assert!(
        hybrid
            .packages
            .iter()
            .any(|p| p.name == "com.unbound.localdir")
    );
    assert!(
        hybrid
            .packages
            .iter()
            .any(|p| p.name == "com.unbound.gittagged")
    );
    assert!(hybrid.packages.iter().any(|p| p.name == "com.unity.gitstub"
        && p.source == PackageSource::Git
        && p.version == "1.0.0"));

    // Lockless manifest: `https://`, `http://`, and `ssh://` URLs without `.git` must still
    // classify as `git` and resolve `#vX.Y.Z` tags to `com.unbound.*` replacements.
    let lockless_project = root.join("lockless-git-urls");
    write(
        &lockless_project.join("Packages/manifest.json"),
        r#"{
                "dependencies": {
                    "com.unity.gittagged": "https://example.com/unity-pkg#v1.5.2",
                    "com.unity.githttp": "http://example.com/unity-http#v1.5.2",
                    "com.unity.gitssh": "ssh://git@example.com/unity-ssh#v1.5.2"
                }
            }"#,
    );
    let lockless_store = root.join("lockless-store");
    for (unity, unbound) in [
        ("com.unity.gittagged", "com.unbound.gittagged"),
        ("com.unity.githttp", "com.unbound.githttp"),
        ("com.unity.gitssh", "com.unbound.gitssh"),
    ] {
        write_unbound_pkg(
            &lockless_store,
            &format!("{unbound}@1.5"),
            unbound,
            "1.5.12",
            "",
            Some(&format!(
                r#"{{
                        "schemaVersion": 1,
                        "replaces": "{unity}",
                        "compatVersion": "1.5.12",
                        "supportedVersions": ">=1.5.0 <2.0.0",
                        "virtualPathAlias": true
                    }}"#
            )),
        );
    }
    let lockless_policy = PackagePolicy {
        provider: PackageProvider::Unbound,
        overrides: BTreeMap::new(),
        unbound_package_dirs: vec![lockless_store],
    };
    let lockless = resolve_with_policy(
        &lockless_project,
        &install,
        PackageResolutionRules::default(),
        &lockless_policy,
    )
    .unwrap();
    assert!(
        lockless.unreplaced_unity.is_empty(),
        "lockless https/http/ssh git URLs without .git must resolve: {:?}",
        lockless.unreplaced_unity
    );
    for unbound in [
        "com.unbound.gittagged",
        "com.unbound.githttp",
        "com.unbound.gitssh",
    ] {
        assert!(
            lockless.packages.iter().any(|p| p.name == unbound
                && p.source == PackageSource::Unbound
                && p.replaced_requested_version.as_deref() == Some("1.5.2")),
            "expected {unbound} replaced from lockless git URL"
        );
    }

    let _ = std::fs::remove_dir_all(&root);
}
