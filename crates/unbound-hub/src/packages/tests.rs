use super::*;
use crate::distribution::tests::{tar_file, write_index};
use serde_json::{Value, json};
use std::cell::Cell;

fn entry(root: &Path, name: &str, version: &str, dependencies: Value) -> Value {
    let compat = json!({"schemaVersion":1,"replaces":format!("com.unity.{name}"),
        "compatVersion":"1.0.0","supportedVersions":">=1.0.0 <2.0.0"});
    let pkg = json!({"name":format!("com.unbound.{name}"),"version":version,"license":"MIT","dependencies":dependencies});
    let filename = format!("com.unbound.{name}-{version}.tar.gz");
    let artifact = tar_file(
        root,
        &filename,
        &[
            ("package/package.json", pkg.to_string().as_bytes()),
            ("package/unbound-compat.json", compat.to_string().as_bytes()),
            ("package/test.txt", b"original"),
        ],
    );
    json!({"name":pkg["name"], "version":version, "dependencies":dependencies,
        "replaces":compat["replaces"], "compatVersion":compat["compatVersion"],
        "supportedVersions":compat["supportedVersions"], "license":"MIT", "engine":">=6.0.7",
        "size":artifact.size, "sha256":artifact.sha256, "url":format!("https://github.com/ShayperCool/unbound-packages/releases/download/com.unbound.{name}@{version}/{filename}")})
}

/// Use the actual package catalog and archive transport under a private cache. Never mutate
/// process-wide environment variables on a parallel Rust test harness.
#[test]
fn package_downloads_and_offline_launch() {
    if let Some(root) = env::var_os("HUB_PACKAGE_TEST_CHILD") {
        exercise(Path::new(&root));
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let output = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "packages::tests::package_downloads_and_offline_launch",
            "--nocapture",
        ])
        .env("HUB_PACKAGE_TEST_CHILD", temp.path())
        .env("UNBOUND_HUB_FIXTURES", temp.path())
        .env("UNBOUND_CACHE", temp.path().join("cache"))
        .env("UNBOUND_OFFLINE", "1")
        .env_remove("UNBOUND_HUB_HOME")
        .env_remove(ENV_UNBOUND_PACKAGES)
        .env_remove("UNBOUND_PACKAGES")
        .env_remove("UNBOUND_PACKAGE_CACHES")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(temp.path().join("tested").is_file());
}

fn exercise(root: &Path) {
    let dir = root.join("unbound-packages");
    let project = root.join("project");
    fs::create_dir_all(project.join("Packages")).unwrap();
    fs::create_dir_all(project.join("ProjectSettings")).unwrap();
    fs::write(
        project.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    let manifest = project.join("Packages/manifest.json");
    let text = r#"{"dependencies":{"com.unity.first":"1.0.0"}}"#;
    fs::write(&manifest, text).unwrap();
    let install = UnityInstall {
        data: root.join("Data"),
        version: UnityVersion::new(6000, 0, 71),
    };
    let cancelled = AtomicBool::new(false);
    let inspect = |engine, mode| plan(&project, engine, &install, mode, &|_, _, _| {}, &cancelled);
    let strict = || inspect("6.0.7", PackageProvider::Unbound);
    // Failure to reach the catalog is not a package choice.
    assert!(strict().unwrap_err().to_string().contains("catalog"));
    write_index(&dir, json!({"schema":1, "packages":[]}));
    let missing = strict().unwrap();
    assert_eq!(missing.unity[0].name, "com.unity.first");
    let mut cmd = Command::new("editor");
    assert!(
        missing
            .prepare(&mut cmd, None, &|_, _, _| {}, &cancelled)
            .is_err()
    );
    assert!(cmd.get_envs().next().is_none());

    let first = entry(
        root,
        "first",
        "1.0.0",
        json!({"com.unbound.referenced":">=1.0.0 <2.0.0"}),
    );
    let other = entry(root, "referenced", "1.0.0", json!({}));
    let incompatible = entry(root, "referenced", "2.0.0", json!({}));
    let unused = entry(root, "unused", "1.0.0", json!({}));
    fs::remove_file(root.join("com.unbound.unused-1.0.0.tar.gz")).unwrap();
    write_index(
        &dir,
        json!({"schema":1,"packages":[first,other,incompatible,unused]}),
    );
    refresh_index().unwrap();
    assert_eq!(
        inspect("6.0.6", PackageProvider::Unbound)
            .unwrap()
            .unity
            .len(),
        1
    );
    let initial = strict().unwrap();
    assert!(initial.unity.is_empty());
    assert_eq!(initial.packages.len(), 2);
    assert!(
        initial
            .packages
            .iter()
            .all(|(_, entry)| entry.version == "1.0.0")
    );
    assert!(
        !initial
            .packages
            .iter()
            .any(|(_, entry)| entry.version == "2.0.0")
    );
    let files = Cell::new(0);
    let progress = |label: &str, _, _| {
        if label.starts_with("Downloading") {
            files.set(files.get() + 1);
        }
    };
    cancelled.store(true, Ordering::Relaxed);
    assert!(
        initial
            .prepare(&mut cmd, None, &progress, &cancelled)
            .is_err()
    );
    assert_eq!(files.get(), 0);
    cancelled.store(false, Ordering::Relaxed);
    initial
        .prepare(&mut cmd, None, &progress, &cancelled)
        .unwrap();
    assert!(files.get() >= 2);
    let vars: BTreeMap<_, _> = cmd.get_envs().collect();
    let paths = vars[std::ffi::OsStr::new(ENV_UNBOUND_PACKAGES)].unwrap();
    assert_eq!(env::split_paths(&paths).count(), 2);
    assert_eq!(
        vars[std::ffi::OsStr::new("UNBOUND_PACKAGE_PROVIDER")].unwrap(),
        "unbound"
    );
    assert_eq!(
        vars[std::ffi::OsStr::new("UNBOUND_HUB_PACKAGE_GRANTS")].unwrap(),
        ""
    );

    let updated = entry(root, "first", "1.1.0", json!({}));
    let document = write_index(&dir, json!({"schema":1,"packages":[updated,first,other]}));
    refresh_index().unwrap();
    // An update should not change an existing project. Offline repair can restore the exact
    // previously verified files from the archive cache even when the remote has gone away.
    fs::remove_file(document).unwrap();
    fs::remove_file(root.join("com.unbound.first-1.0.0.tar.gz")).unwrap();
    fs::remove_file(root.join("com.unbound.referenced-1.0.0.tar.gz")).unwrap();
    let path = initial.packages[0].0.join("test.txt");
    fs::write(&path, "changed").unwrap();
    let again = strict().unwrap();
    assert_eq!(again.preview.selected, initial.preview.selected);
    files.set(0);
    again
        .prepare(&mut cmd, None, &progress, &cancelled)
        .unwrap();
    assert_eq!(files.get(), 0);
    assert_eq!(fs::read_to_string(path).unwrap(), "original");
    assert_eq!(fs::read_to_string(&manifest).unwrap(), text);
    assert!(!project.join("Library").exists());
    fs::write(root.join("tested"), "ok").unwrap();
}

#[test]
fn catalog_rejects_bad_hash_paths_and_duplicate_identities() {
    let temp = tempfile::tempdir().unwrap();
    let mut one = entry(temp.path(), "sample", "1.0.0", json!({}));
    let validate = |entries: Value| {
        serde_json::from_value::<Index>(json!({"schema":1,"packages":entries}))
            .unwrap()
            .validate()
    };
    assert!(validate(json!([one, one])).is_err());
    let mut module = one.clone();
    module["replaces"] = json!("com.unity.modules.audio");
    assert!(validate(json!([module])).is_err());
    let mut invalid_license = one.clone();
    invalid_license["license"] = json!(" ");
    assert!(validate(json!([invalid_license])).is_err());
    one["sha256"] = json!("../outside");
    assert!(validate(json!([one])).is_err());
}

#[test]
fn unpacked_metadata_must_match_catalog_identity_license_and_compatibility_schema() {
    let temp = tempfile::tempdir().unwrap();
    let entry: Entry =
        serde_json::from_value(entry(temp.path(), "example", "1.0.0", json!({}))).unwrap();
    let pkg = temp.path().join("package.json");
    let compat = temp.path().join("unbound-compat.json");
    let metadata = |license: &str| {
        json!({"name":"com.unbound.example","version":"1.0.0","license":license}).to_string()
    };
    let replacement = |schema: u32| {
        json!({"schemaVersion":schema,"replaces":"com.unity.example","compatVersion":"1.0.0","supportedVersions":">=1.0.0 <2.0.0"}).to_string()
    };
    fs::write(&pkg, metadata("MIT")).unwrap();
    fs::write(&compat, replacement(1)).unwrap();
    entry.verify(temp.path()).unwrap();
    fs::write(&compat, replacement(2)).unwrap();
    assert!(entry.verify(temp.path()).is_err());
    fs::write(&compat, replacement(1)).unwrap();
    fs::write(&pkg, metadata("Other")).unwrap();
    assert!(entry.verify(temp.path()).is_err());
}
