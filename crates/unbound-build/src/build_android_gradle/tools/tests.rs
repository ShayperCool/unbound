use super::*;

#[test]
fn agp_version_has_a_floor_without_a_cache() {
    assert_eq!(select_agp_version(None, None), "8.10.0");
}

#[test]
fn agp_version_ignores_stale_cache_and_prefers_newer_cached_versions() {
    let dir = std::env::temp_dir().join(format!(
        "unbound-agp-{}",
        crate::incremental::unique_tmp_suffix()
    ));
    let versions = dir.join("com.android.tools.build/gradle");
    let detect = || select_agp_version(None, Some(&dir));
    fs::create_dir_all(versions.join("8.7.2")).unwrap();
    assert_eq!(detect(), "8.10.0");
    fs::create_dir(versions.join("8.10.0-rc01")).unwrap();
    assert_eq!(detect(), "8.10.0");
    fs::create_dir(versions.join("8.10.0")).unwrap();
    assert_eq!(detect(), "8.10.0");
    fs::create_dir(versions.join("8.10.1")).unwrap();
    fs::create_dir(versions.join("9.0.0")).unwrap();
    assert_eq!(detect(), "8.10.1");
    assert_eq!(select_agp_version(Some("8.7.2"), Some(&dir)), "8.7.2");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn gradle_launcher_jar_discovery_and_command_construction() {
    let dir = std::env::temp_dir().join(format!(
        "unbound_gradle_launcher_test_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let lib_dir = dir.join("lib");
    let java_bin_dir = dir.join("jdk/bin");
    fs::create_dir_all(&lib_dir).unwrap();
    fs::create_dir_all(&java_bin_dir).unwrap();

    let jar_old = lib_dir.join("gradle-launcher-8.7.jar");
    let jar_new = lib_dir.join("gradle-launcher-8.13.jar");
    let unrelated = lib_dir.join("gradle-core-8.13.jar");
    fs::write(&jar_old, b"old").unwrap();
    fs::write(&jar_new, b"new").unwrap();
    fs::write(&unrelated, b"core").unwrap();

    let found = find_gradle_launcher_jar(&lib_dir).expect("should find gradle-launcher jar");
    assert_eq!(found, jar_new);

    let java_name = if cfg!(windows) { "java.exe" } else { "java" };
    let fake_java = java_bin_dir.join(java_name);
    fs::write(&fake_java, b"").unwrap();
    let jar_cmd = build_gradle_command(&found, Some(&dir.join("jdk")));
    assert_eq!(jar_cmd.get_program(), fake_java.as_os_str());
    let args: Vec<String> = jar_cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        args,
        vec![
            "-Xmx4096m".to_string(),
            "-classpath".to_string(),
            found.to_string_lossy().into_owned(),
            "org.gradle.launcher.GradleMain".to_string(),
        ]
    );

    let bin_path = dir.join("bin/gradle");
    let bin_cmd = build_gradle_command(&bin_path, Some(&dir.join("jdk")));
    assert_eq!(bin_cmd.get_program(), bin_path.as_os_str());
    assert_eq!(bin_cmd.get_args().count(), 0);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn gradle_daemon_flag_defaults_safe_allows_opt_in_and_disables_on_ci() {
    assert_eq!(gradle_daemon_flag(None, None), "--no-daemon");
    assert_eq!(gradle_daemon_flag(Some(""), None), "--no-daemon");
    assert_eq!(gradle_daemon_flag(Some("0"), None), "--no-daemon");
    assert_eq!(gradle_daemon_flag(Some("false"), None), "--no-daemon");

    assert_eq!(gradle_daemon_flag(Some("1"), None), "--daemon");
    assert_eq!(gradle_daemon_flag(Some("true"), None), "--daemon");
    assert_eq!(gradle_daemon_flag(Some(" YES "), None), "--daemon");
    assert_eq!(gradle_daemon_flag(Some("on"), Some("0")), "--daemon");
    assert_eq!(gradle_daemon_flag(Some("1"), Some("false")), "--daemon");

    // CI always enforces --no-daemon so ephemeral runners never leak daemon processes.
    assert_eq!(gradle_daemon_flag(Some("1"), Some("true")), "--no-daemon");
    assert_eq!(gradle_daemon_flag(Some("true"), Some("1")), "--no-daemon");
}

#[test]
fn gradle_build_args_enables_parallel_and_cache_respects_overrides_and_ci_guard() {
    assert_eq!(
        gradle_build_args(":app:assembleRelease", None, None, None, None),
        vec![
            ":app:assembleRelease",
            "--no-daemon",
            "--console=plain",
            "--parallel",
            "--build-cache",
        ]
    );
    assert_eq!(
        gradle_build_args(":app:assembleDebug", Some("1"), None, None, None),
        vec![
            ":app:assembleDebug",
            "--daemon",
            "--console=plain",
            "--parallel",
            "--build-cache",
        ]
    );
    // CI always enforces --no-daemon even when UNBOUND_GRADLE_DAEMON=1.
    assert_eq!(
        gradle_build_args(":app:bundleRelease", Some("1"), Some("true"), None, None),
        vec![
            ":app:bundleRelease",
            "--no-daemon",
            "--console=plain",
            "--parallel",
            "--build-cache",
        ]
    );
    // UNBOUND_GRADLE_CACHE=0 disables build cache even if gradle.properties has caching=true.
    assert_eq!(
        gradle_build_args(
            ":app:assembleRelease",
            None,
            None,
            Some("0"),
            Some("org.gradle.parallel=true\norg.gradle.caching=true\n"),
        ),
        vec![
            ":app:assembleRelease",
            "--no-daemon",
            "--console=plain",
            "--parallel",
            "--no-build-cache",
        ]
    );
    // Explicit user opt-out in gradle.properties is respected on the CLI.
    assert_eq!(
        gradle_build_args(
            ":app:assembleRelease",
            None,
            None,
            None,
            Some("org.gradle.parallel=false\norg.gradle.caching=false\n"),
        ),
        vec![
            ":app:assembleRelease",
            "--no-daemon",
            "--console=plain",
            "--no-build-cache",
        ]
    );
}
