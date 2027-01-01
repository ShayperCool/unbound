//! Gradle and Java discovery, environment overrides, and build/signing processes.

use super::{
    GradleSigningConfig, compare_version_strings, find_gradle_property, gradle_build_cache_enabled,
    hash_external_local_maven_repos, parse_optional_gradle_bool_env,
};
use crate::build_android::AndroidToolchain;
use crate::build_android::android_incremental::{self, GRADLE_OUTPUT_CACHE_FORMAT_VERSION};
use anyhow::{Context, Result, anyhow, bail};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

pub(super) struct GradlePropertyOverrides {
    pub(super) cache: Option<String>,
    pub(super) jvmargs: Option<String>,
    pub(super) jetifier: Option<String>,
}

impl GradlePropertyOverrides {
    pub(super) fn from_env() -> Self {
        Self {
            cache: std::env::var("UNBOUND_GRADLE_CACHE").ok(),
            jvmargs: std::env::var("UNBOUND_GRADLE_JVMARGS").ok(),
            jetifier: std::env::var("UNBOUND_GRADLE_JETIFIER").ok(),
        }
    }
}

/// Discovers a usable Gradle executable, checking explicit env vars, PATH, `~/.gradle/wrapper/dists`,
/// Unity Hub AndroidPlayer, and Homebrew.
pub fn find_gradle_executable() -> Option<PathBuf> {
    let gradle_name = if cfg!(windows) {
        "gradle.bat"
    } else {
        "gradle"
    };
    if let Ok(explicit) = std::env::var("UNBOUND_GRADLE") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(h) = std::env::var_os("GRADLE_HOME")
        && let Some(found) = find_gradle_in_root(&PathBuf::from(h), gradle_name)
    {
        return Some(found);
    }
    if let Some(path) = std::env::var_os("PATH")
        && let Some(found) = std::env::split_paths(&path)
            .map(|dir| dir.join(gradle_name))
            .find(|p| p.is_file())
    {
        return Some(found);
    }
    // Check cached Gradle wrapper distributions under `~/.gradle/wrapper/dists/`.
    if let Some(home) = home_dir() {
        let dists = home.join(".gradle/wrapper/dists");
        if dists.is_dir() {
            let mut found = Vec::new();
            for entry in WalkDir::new(&dists)
                .max_depth(5)
                .into_iter()
                .filter_map(|e| e.ok())
            {
                if entry.file_type().is_file()
                    && entry.file_name().to_str() == Some(gradle_name)
                    && entry
                        .path()
                        .parent()
                        .and_then(|p| p.file_name())
                        .and_then(|n| n.to_str())
                        == Some("bin")
                {
                    found.push(entry.path().to_path_buf());
                }
            }
            found.sort_by(|a, b| {
                compare_version_strings(&a.to_string_lossy(), &b.to_string_lossy())
            });
            if let Some(latest) = found.pop() {
                return Some(latest);
            }
        }
    }
    // Check Homebrew common locations on macOS.
    for candidate in ["/opt/homebrew/bin/gradle", "/usr/local/bin/gradle"] {
        let p = PathBuf::from(candidate);
        if p.is_file() {
            return Some(p);
        }
    }
    // Check Unity Hub AndroidPlayer bundled Gradle.
    for player in crate::build_android::unity_android_player_roots() {
        if let Some(found) = find_gradle_in_root(&player.join("Tools/gradle"), gradle_name) {
            return Some(found);
        }
    }
    None
}

fn find_gradle_in_root(gradle_root: &Path, gradle_name: &str) -> Option<PathBuf> {
    let g = gradle_root.join("bin").join(gradle_name);
    if g.is_file() {
        return Some(g);
    }
    find_gradle_launcher_jar(&gradle_root.join("lib"))
}

fn find_gradle_launcher_jar(lib_dir: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(lib_dir).ok()?;
    let mut jars: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("gradle-launcher-") && n.ends_with(".jar"))
        })
        .collect();
    jars.sort_by(|a, b| compare_version_strings(&a.to_string_lossy(), &b.to_string_lossy()));
    jars.pop()
}

fn build_gradle_command(gradle_path: &Path, java_home: Option<&Path>) -> Command {
    let is_launcher_jar = gradle_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("jar"));
    if is_launcher_jar {
        let java_name = if cfg!(windows) { "java.exe" } else { "java" };
        let java_bin = java_home
            .map(|h| h.join("bin").join(java_name))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| PathBuf::from(java_name));
        let mut cmd = Command::new(java_bin);
        cmd.arg("-Xmx4096m")
            .arg("-classpath")
            .arg(gradle_path)
            .arg("org.gradle.launcher.GradleMain");
        cmd
    } else {
        Command::new(gradle_path)
    }
}

// AndroidX Browser 1.9.0 requires AGP >= 8.9.1. AGP 8.10 also supports compileSdk 36
// on Gradle >= 8.11.1 and JDK 17 (developer.android.com/build/releases/agp-8-10-0-release-notes).
const MIN_AGP_VERSION: &str = "8.10.0";

/// Prefer an explicit override, then the newest compatible stable AGP 8.x in the cache.
pub fn detect_agp_version() -> String {
    select_agp_version(
        std::env::var("UNBOUND_AGP_VERSION").ok().as_deref(),
        default_gradle_modules_cache_dir().as_deref(),
    )
}

fn select_agp_version(version_override: Option<&str>, cache: Option<&Path>) -> String {
    if let Some(v) = version_override.map(str::trim).filter(|v| !v.is_empty()) {
        return v.to_owned();
    }
    find_highest_cached_gradle_module(cache, "com.android.tools.build", "gradle", |v| {
        v.starts_with("8.")
            && v.split('.').all(|part| part.parse::<u32>().is_ok())
            && compare_version_strings(v, MIN_AGP_VERSION).is_ge()
    })
    .unwrap_or_else(|| MIN_AGP_VERSION.to_owned())
}

/// Detects the best Kotlin Gradle plugin version when Kotlin sources are present.
pub fn detect_kotlin_plugin_version() -> String {
    if let Ok(v) = std::env::var("UNBOUND_KOTLIN_VERSION")
        && !v.trim().is_empty()
    {
        return v.trim().to_string();
    }
    if let Some(cached) = find_highest_cached_gradle_module(
        default_gradle_modules_cache_dir().as_deref(),
        "org.jetbrains.kotlin",
        "kotlin-gradle-plugin",
        |_| true,
    ) {
        return cached;
    }
    "2.0.21".to_string()
}

fn find_highest_cached_gradle_module(
    cache: Option<&Path>,
    group: &str,
    artifact: &str,
    accept: impl Fn(&str) -> bool,
) -> Option<String> {
    let dir = cache?.join(group).join(artifact);
    fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|v| accept(v))
        .max_by(|a, b| compare_version_strings(a, b))
}

/// Resolves a real `JAVA_HOME` suitable for Gradle (important on macOS where `/usr/bin/java` is a stub).
pub fn resolve_java_home_for_gradle(toolchain_java_home: Option<&Path>) -> Option<PathBuf> {
    if let Some(h) = toolchain_java_home {
        return Some(h.to_path_buf());
    }
    if let Some(h) = std::env::var_os("JAVA_HOME") {
        let p = PathBuf::from(h);
        if p.is_dir() {
            return Some(p);
        }
    }
    #[cfg(target_os = "macos")]
    {
        for args in [&["-v", "17"][..], &[][..]] {
            if let Ok(out) = Command::new("/usr/libexec/java_home").args(args).output()
                && out.status.success()
            {
                let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !path.is_empty() {
                    let p = PathBuf::from(path);
                    if p.is_dir() {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

pub(super) fn default_gradle_modules_cache_dir() -> Option<PathBuf> {
    let dir = home_dir()?.join(".gradle/caches/modules-2/files-2.1");
    dir.is_dir().then_some(dir)
}

/// Runs Gradle (`assembleRelease`/`assembleDebug` or `bundleRelease`/`bundleDebug`) on the
/// generated Gradle project and copies the resulting `.apk` or `.aab` to `out_path`, reusing a
/// content-hash-verified cached artifact on true no-op rebuilds when `can_cache` is true.
#[allow(clippy::too_many_arguments)]
pub fn invoke_gradle_build_incremental(
    gradle_dir: &Path,
    toolchain: &AndroidToolchain,
    release: bool,
    build_aab: bool,
    out_path: &Path,
    cache_dir: &Path,
    tree_hash: &str,
    external_local_maven_repos: &[PathBuf],
    keystore_path: &Path,
    signing: Option<&GradleSigningConfig<'_>>,
    can_cache: bool,
    clean: bool,
) -> Result<bool> {
    let gradle_bin = toolchain
        .gradle
        .clone()
        .or_else(find_gradle_executable)
        .ok_or_else(|| {
            anyhow!(
                "Gradle executable not found. Install Gradle, set GRADLE_HOME/UNBOUND_GRADLE, \
                 or use a machine with a cached Gradle distribution in ~/.gradle/wrapper/dists."
            )
        });

    let variant_tag = format!(
        "{}-{}",
        if release { "release" } else { "debug" },
        if build_aab { "aab" } else { "apk" }
    );
    let gradle_cache = cache_dir.join("gradle-output");
    let stamp_path = gradle_cache.join(format!("{variant_tag}.stamp.json"));
    let cached_ext = if build_aab { "aab" } else { "apk" };
    let cached_artifact = gradle_cache.join(format!("{variant_tag}.{cached_ext}"));

    let input_hash = if can_cache && let Ok(ref gbin) = gradle_bin {
        let java_home = resolve_java_home_for_gradle(toolchain.java_home.as_deref());
        let mut h = blake3::Hasher::new();
        h.update(&GRADLE_OUTPUT_CACHE_FORMAT_VERSION.to_le_bytes());
        h.update(tree_hash.as_bytes());
        h.update(b"\0");
        h.update(&[u8::from(release), u8::from(build_aab)]);
        h.update(gbin.to_string_lossy().as_bytes());
        if let Ok(gbin_hash) = android_incremental::hash_file_blake3(gbin) {
            h.update(b"=");
            h.update(gbin_hash.as_bytes());
        }
        h.update(b"\0build_tools\0");
        h.update(toolchain.aapt2.to_string_lossy().as_bytes());
        h.update(b"\0");
        if let Some(ref jh) = java_home {
            h.update(jh.to_string_lossy().as_bytes());
        }
        h.update(b"\0");
        if keystore_path.is_file()
            && let Ok(ks_hash) = android_incremental::hash_file_blake3(keystore_path)
        {
            h.update(ks_hash.as_bytes());
        }
        h.update(b"\0local_maven\0");
        hash_external_local_maven_repos(&mut h, external_local_maven_repos)?;
        Some(h.finalize().to_hex().to_string())
    } else {
        None
    };

    if !clean
        && let Some(ref key) = input_hash
        && android_incremental::try_reuse_cached_artifact(
            GRADLE_OUTPUT_CACHE_FORMAT_VERSION,
            &stamp_path,
            &cached_artifact,
            key,
            out_path,
        )?
    {
        println!(
            "Reusing cached Gradle Android {} (no inputs changed)",
            if build_aab { "AAB" } else { "APK" }
        );
        return Ok(true);
    }

    invoke_gradle_build(gradle_dir, toolchain, release, build_aab, signing, out_path)?;

    if let Some(ref key) = input_hash {
        let _ = android_incremental::store_cached_artifact(
            GRADLE_OUTPUT_CACHE_FORMAT_VERSION,
            &stamp_path,
            &cached_artifact,
            key,
            out_path,
        );
    }
    Ok(false)
}

/// Returns the Gradle daemon CLI flag for `invoke_gradle_build`.
///
/// Defaults to `--no-daemon` so isolated build directories and CI runners never leak zombie
/// Gradle daemons. Local interactive builds can opt into daemon reuse by setting
/// `UNBOUND_GRADLE_DAEMON=1` (or `true`/`yes`/`on`); on CI (`CI` set to a truthy value),
/// `--no-daemon` is always enforced regardless of `UNBOUND_GRADLE_DAEMON`.
pub(crate) fn gradle_daemon_flag(daemon_env: Option<&str>, ci_env: Option<&str>) -> &'static str {
    let in_ci = ci_env
        .map(str::trim)
        .is_some_and(|v| !v.is_empty() && v != "0" && !v.eq_ignore_ascii_case("false"));
    if in_ci {
        return "--no-daemon";
    }
    let enable_daemon = daemon_env.map(str::trim).is_some_and(|v| {
        v == "1"
            || v.eq_ignore_ascii_case("true")
            || v.eq_ignore_ascii_case("yes")
            || v.eq_ignore_ascii_case("on")
    });
    if enable_daemon {
        "--daemon"
    } else {
        "--no-daemon"
    }
}

/// Builds the Gradle CLI argument list for `invoke_gradle_build`, enabling `--parallel` and
/// `--build-cache` by default while honoring `--no-daemon` / CI daemon guards,
/// `UNBOUND_GRADLE_CACHE=0`, and explicit user `org.gradle.parallel` / `org.gradle.caching`
/// overrides in `gradle.properties`.
pub(crate) fn gradle_build_args(
    task: &str,
    daemon_env: Option<&str>,
    ci_env: Option<&str>,
    cache_env: Option<&str>,
    gradle_properties_content: Option<&str>,
) -> Vec<String> {
    let daemon_flag = gradle_daemon_flag(daemon_env, ci_env);
    let enable_parallel = gradle_properties_content
        .and_then(|c| find_gradle_property(c, "org.gradle.parallel"))
        .and_then(|v| parse_optional_gradle_bool_env(Some(&v)))
        .unwrap_or(true);
    let env_cache = gradle_build_cache_enabled(cache_env);
    let prop_cache = gradle_properties_content
        .and_then(|c| find_gradle_property(c, "org.gradle.caching"))
        .and_then(|v| parse_optional_gradle_bool_env(Some(&v)))
        .unwrap_or(true);
    let enable_cache = env_cache && prop_cache;

    let mut args = vec![
        task.to_string(),
        daemon_flag.to_string(),
        "--console=plain".to_string(),
    ];
    if enable_parallel {
        args.push("--parallel".to_string());
    }
    if enable_cache {
        args.push("--build-cache".to_string());
    } else {
        args.push("--no-build-cache".to_string());
    }
    args
}

/// Runs Gradle (`assembleRelease`/`assembleDebug` or `bundleRelease`/`bundleDebug`) on the
/// generated Gradle project and copies the resulting `.apk` or `.aab` to `out_path`.
pub fn invoke_gradle_build(
    gradle_dir: &Path,
    toolchain: &AndroidToolchain,
    release: bool,
    build_aab: bool,
    signing: Option<&GradleSigningConfig<'_>>,
    out_path: &Path,
) -> Result<()> {
    let gradle_bin = toolchain
        .gradle
        .clone()
        .or_else(find_gradle_executable)
        .ok_or_else(|| {
            anyhow!(
                "Gradle executable not found. Install Gradle, set GRADLE_HOME/UNBOUND_GRADLE, \
                 or use a machine with a cached Gradle distribution in ~/.gradle/wrapper/dists."
            )
        })?;

    let variant = if release { "Release" } else { "Debug" };
    let task = if build_aab {
        format!(":app:bundle{variant}")
    } else {
        format!(":app:assemble{variant}")
    };

    println!("Running Gradle ({}) task {task}...", gradle_bin.display());

    let java_home = resolve_java_home_for_gradle(toolchain.java_home.as_deref());
    let gradle_props = fs::read_to_string(gradle_dir.join("gradle.properties")).ok();
    let args = gradle_build_args(
        &task,
        std::env::var("UNBOUND_GRADLE_DAEMON").ok().as_deref(),
        std::env::var("CI").ok().as_deref(),
        std::env::var("UNBOUND_GRADLE_CACHE").ok().as_deref(),
        gradle_props.as_deref(),
    );
    let mut cmd = build_gradle_command(&gradle_bin, java_home.as_deref());
    cmd.current_dir(gradle_dir)
        .args(&args)
        .env("ANDROID_HOME", &toolchain.sdk_root)
        .env("ANDROID_SDK_ROOT", &toolchain.sdk_root);
    if let Some(ref java_home) = java_home {
        cmd.env("JAVA_HOME", java_home);
    }

    let output = cmd
        .output()
        .with_context(|| format!("invoking Gradle at {}", gradle_bin.display()))?;
    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "Gradle {task} failed (exit {:?}):\n{stdout}{stderr}",
            output.status.code()
        );
    }

    let variant_dir = if release { "release" } else { "debug" };
    let search_dir = if build_aab {
        gradle_dir
            .join("app/build/outputs/bundle")
            .join(variant_dir)
    } else {
        gradle_dir.join("app/build/outputs/apk").join(variant_dir)
    };
    let wanted_ext = if build_aab { "aab" } else { "apk" };

    let built = find_built_artifact(&search_dir, wanted_ext).ok_or_else(|| {
        anyhow!(
            "Gradle {task} succeeded but no .{wanted_ext} artifact was found under {}",
            search_dir.display()
        )
    })?;

    if let Some(parent) = out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    // In no-NDK release builds (e.g. precompiled PlaybackEngine), AGP's `stripReleaseDebugSymbols`
    // silently skips stripping `.so` libraries merged from `.aar`/Maven plugins. Strip any
    // remaining debug/symtab sections from `lib/*/*.so` in pure Rust, then zipalign and re-sign.
    // AABs (`build_aab`) skip this APK zip post-pass because staged `.so`s are already stripped via
    // `strip_planned_release_elfs`, while bundle archives use `base/lib/*/*.so` + `jarsigner`.
    let mut stripped_and_resigned = false;
    if release
        && !build_aab
        && let Some(sign_cfg) = signing
    {
        let suffix = crate::incremental::unique_tmp_suffix();
        let tmp_unsigned = gradle_dir.join(format!("unbound-poststrip-unsigned-{suffix}.apk"));
        let tmp_aligned = gradle_dir.join(format!("unbound-poststrip-aligned-{suffix}.apk"));
        let strip_res = (|| -> Result<bool> {
            let stats = crate::elf_strip::strip_unstripped_so_in_apk_zip(&built, &tmp_unsigned)?;
            if stats.stripped_count == 0 {
                return Ok(false);
            }
            println!(
                "Stripped {} unstripped APK .so library/libraries: {:.2} MiB -> {:.2} MiB",
                stats.stripped_count,
                stats.bytes_before as f64 / (1024.0 * 1024.0),
                stats.bytes_after as f64 / (1024.0 * 1024.0),
            );
            let mut align = Command::new(&toolchain.zipalign);
            align
                .args(["-f", "-p", "4"])
                .arg(&tmp_unsigned)
                .arg(&tmp_aligned);
            let aout = align
                .output()
                .context("invoking zipalign after ELF strip")?;
            if !aout.status.success() {
                let stdout = String::from_utf8_lossy(&aout.stdout);
                let stderr = String::from_utf8_lossy(&aout.stderr);
                bail!(
                    "zipalign failed after post-Gradle ELF strip (exit {:?}):\n{stdout}{stderr}",
                    aout.status.code()
                );
            }
            let mut sign = Command::new(&toolchain.apksigner);
            sign.args(["sign", "--ks"])
                .arg(sign_cfg.keystore)
                .args([
                    "--ks-pass",
                    &format!("pass:{}", sign_cfg.keystore_pass),
                    "--ks-key-alias",
                    sign_cfg.key_alias,
                    "--key-pass",
                    &format!("pass:{}", sign_cfg.key_pass),
                    "--out",
                ])
                .arg(out_path)
                .arg(&tmp_aligned);
            if let Some(ref java_home) = java_home {
                sign.env("JAVA_HOME", java_home);
            }
            let sout = sign
                .output()
                .context("invoking apksigner sign after ELF strip")?;
            if !sout.status.success() {
                let stdout = String::from_utf8_lossy(&sout.stdout);
                let stderr = String::from_utf8_lossy(&sout.stderr);
                bail!(
                    "apksigner sign failed after post-Gradle ELF strip (exit {:?}):\n{stdout}{stderr}",
                    sout.status.code()
                );
            }
            Ok(true)
        })();
        let _ = fs::remove_file(&tmp_unsigned);
        let _ = fs::remove_file(&tmp_aligned);
        stripped_and_resigned = strip_res?;
    }

    if !stripped_and_resigned {
        fs::copy(&built, out_path)
            .with_context(|| format!("copying {} -> {}", built.display(), out_path.display()))?;
    }

    // Verify signed APK with `apksigner verify`.
    if !build_aab {
        let mut verify = Command::new(&toolchain.apksigner);
        verify.arg("verify").arg(out_path);
        if let Some(ref java_home) = java_home {
            verify.env("JAVA_HOME", java_home);
        }
        let vout = verify.output().context("invoking apksigner verify")?;
        if !vout.status.success() {
            let stdout = String::from_utf8_lossy(&vout.stdout);
            let stderr = String::from_utf8_lossy(&vout.stderr);
            bail!(
                "apksigner verify failed for Gradle APK {}:\n{stdout}{stderr}",
                out_path.display()
            );
        }
    }

    Ok(())
}

fn find_built_artifact(dir: &Path, ext: &str) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = WalkDir::new(dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.path().to_path_buf())
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        })
        .collect();
    candidates.sort();
    // Prefer signed (`!unsigned`) over unsigned if both exist.
    candidates
        .iter()
        .find(|p| {
            !p.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .contains("unsigned")
        })
        .cloned()
        .or_else(|| candidates.into_iter().next())
}

#[cfg(test)]
mod tests;
