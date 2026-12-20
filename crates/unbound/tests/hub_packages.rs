//! A real editor startup must consume the *specific* package roots selected by Hub. An
//! additional Unity dependency found after that choice must fail before compilation or fetch.
use std::{env, fs, process::Command};

#[test]
fn editor_reads_content_addressed_packages_and_rejects_unapproved_transitive_dependencies() {
    let root = env::temp_dir().join(format!("unbound-hub-package-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for dir in [
        "Data/Managed",
        "Data/Resources",
        "Assets",
        "Packages",
        "ProjectSettings",
        "cache/a/package",
        "cache/b/package",
    ] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    fs::write(
        root.join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.71f1\n",
    )
    .unwrap();
    let manifest = root.join("Packages/manifest.json");
    let deps = r#"{"dependencies":{"com.unity.first":"1.0.0"}}"#;
    fs::write(&manifest, deps).unwrap();
    let first = root.join("cache/a/package");
    let second = root.join("cache/b/package");
    fs::write(first.join("package.json"),r#"{"name":"com.unbound.first","version":"1.0.0","dependencies":{"com.unbound.second":"1.0.0"}}"#).unwrap();
    fs::write(first.join("unbound-compat.json"),r#"{"schemaVersion":1,"replaces":"com.unity.first","compatVersion":"1.0.0","supportedVersions":">=1.0.0 <2.0.0"}"#).unwrap();
    fs::write(second.join("package.json"),r#"{"name":"com.unbound.second","version":"1.0.0","dependencies":{"com.unity.last":"1.0.0"}}"#).unwrap();
    let status = root.join("status");
    fs::write(&status, "").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_unbound"))
        .args(["edit", "-p"])
        .arg(&root)
        .arg("--unity")
        .arg(root.join("Data"))
        .env("UNBOUND_HUB_STATUS", &status)
        .env_remove("UNBOUND_HUB_ENGINE_LEASE")
        .env_remove("UNBOUND_PROJECT_DATA")
        .env("UNBOUND_OFFLINE", "1")
        .env("UNBOUND_CACHE", root.join("cache"))
        .env("UNBOUND_HUB_PACKAGE_GRANTS", "")
        .env("UNBOUND_PACKAGE_PROVIDER", "hybrid")
        .env("UNBOUND_PACKAGE_OVERRIDES", "com.unity.first=unity")
        .env(
            "UNBOUND_UNBOUND_PACKAGES",
            env::join_paths([first, second]).unwrap(),
        )
        .output()
        .unwrap();
    assert!(!output.status.success());
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(
        message.contains("com.unity.last@1.0.0 was not approved"),
        "{message}"
    );
    assert!(!fs::read_to_string(status).unwrap().contains("READY"));
    assert_eq!(fs::read_to_string(manifest).unwrap(), deps);
    fs::remove_dir_all(root).unwrap();
}
