//! APK and app bundle staging, Gradle export/build and direct APK compilation and signing.
use super::android_incremental::{
    self, AAPT2_CACHE_FORMAT_VERSION, APK_PACK_CACHE_FORMAT_VERSION, DEX_CACHE_FORMAT_VERSION,
    StageManifest, SurgicalSync,
};
use super::{
    AndroidAbi, AndroidBuildArgs, AndroidToolchain, PackManifest, home_dir, invoke_build_callbacks,
    run_checked,
};
use crate::build_android_gradle::{
    self, AndroidDisplayManifestConfig, GradleProjectConfig, GradleSigningConfig,
    ManifestMergeOptions,
};
use crate::build_callbacks::PreparedBuildCallbacks;
use crate::execute_method::RuntimeHandle;
use anyhow::{Context, Result, bail};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;
use unbound_project::Project;
use walkdir::WalkDir;
use zip::ZipArchive;

pub(super) struct PackageInputs<'a> {
    pub(super) args: &'a AndroidBuildArgs,
    pub(super) project: &'a Project,
    pub(super) manifest: &'a PackManifest,
    pub(super) plugins: &'a build_android_gradle::AndroidSdkPlugins,
    pub(super) abis: &'a [AndroidAbi],
    pub(super) toolchain: &'a AndroidToolchain,
    pub(super) min_sdk: u32,
    pub(super) is_aab: bool,
    pub(super) stage: &'a Path,
    pub(super) cache_dir: &'a Path,
    pub(super) callbacks_state: &'a PreparedBuildCallbacks,
    pub(super) native_sizes: &'a BTreeMap<String, u64>,
    pub(super) started: Instant,
}

fn commit_package_stage(sync: SurgicalSync) -> Result<StageManifest> {
    let stage_preserve_dirs: Vec<String> = vec![
        "stage-format.txt".to_string(),
        "cache".to_string(),
        "gradle-project".to_string(),
        "aar-extracted".to_string(),
        "direct-work".to_string(),
    ];
    let (_, manifest) = sync.commit(&stage_preserve_dirs)?;
    Ok(manifest)
}

pub(super) fn package_android(
    inputs: PackageInputs<'_>,
    mut stage_sync: SurgicalSync,
    managed_runtime: &mut RuntimeHandle<'_>,
) -> Result<()> {
    let PackageInputs {
        args,
        project,
        manifest,
        plugins,
        abis,
        toolchain,
        min_sdk,
        is_aab,
        stage,
        cache_dir,
        callbacks_state,
        native_sizes,
        started,
    } = inputs;
    let settings = &project.settings;
    let package_name = manifest.package_name.as_str();
    let product_name = manifest.product_name.as_str();
    let version_name = manifest.version_name.as_str();
    let version_code = manifest.version_code;
    let assets_stage = stage.join("assets");
    let lib_stage = stage.join("lib");
    let res_stage = stage.join("res");
    let java_stage = stage.join("java");
    // 5. Stage base resources (`strings.xml`, cached mipmap icons) and Java compatibility layer.
    let screen_orientation =
        android_screen_orientation(settings.default_orientation, settings.autorotate);
    stage_sync.add_bytes(
        "res/values/strings.xml",
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<resources>\n    <string name=\"app_name\">{}</string>\n</resources>\n",
            xml_escape(product_name)
        ),
    )?;
    let has_app_icon = match build_android_gradle::stage_android_app_icons_cached(
        project,
        cache_dir,
        &mut stage_sync,
        "res",
    ) {
        Ok(staged) => {
            if staged {
                println!("Packaged Android app icons (mipmap-mdpi..mipmap-xxxhdpi)");
            }
            staged
        }
        Err(err) => {
            tracing::warn!("Skipping Android app icon packaging: {err:#}");
            false
        }
    };

    build_android_gradle::stage_full_java_compat_layer_into(&mut stage_sync, "java")?;
    for src in &plugins.direct_java_sources {
        let rel = build_android_gradle::jvm_source_package_rel_path(src)?;
        stage_sync.add_file(&format!("java/{rel}"), src)?;
    }

    let (keystore, ks_pass, key_alias, key_pass) = resolve_signing_config(toolchain, args)?;
    let display_manifest = AndroidDisplayManifestConfig::from_settings(settings);
    let minify_mode = build_android_gradle::AndroidMinifyMode::parse(&args.minify)?;
    let (minify_release, minify_debug) = minify_mode.resolve(
        settings.android_minify_release,
        settings.android_minify_debug,
    );

    // Decide between Gradle mode and direct aapt2/d8 mode before committing staging so direct-mode
    // plugin overlays are committed in a single pass when `--export-gradle` is not also set.
    let use_gradle = args.gradle
        || is_aab
        || plugins.requires_gradle_mode()
        || callbacks_state.has_post_generate_gradle();
    let run_gradle_mode = use_gradle && toolchain.gradle.is_some();

    if !run_gradle_mode && args.export_gradle.is_none() {
        schedule_direct_mode_plugin_overlays(&mut stage_sync, plugins, package_name)?;
    }
    let mut stage_manifest = commit_package_stage(stage_sync)?;

    // An explicitly exported project doubles as the build directory. Generate it and run its
    // callbacks only once, including when export is followed by a direct APK build.
    let mut generate_gradle =
        |gradle_out: &Path| -> Result<build_android_gradle::GradleSyncSummary> {
            let gradle_sync = build_android_gradle::generate_gradle_project_incremental(
                &GradleProjectConfig {
                    out_dir: gradle_out,
                    package_name,
                    product_name,
                    version_name,
                    version_code,
                    unity_version: &manifest.unity_version,
                    min_sdk,
                    target_sdk: toolchain.target_sdk,
                    screen_orientation,
                    is_game: settings.android_is_game,
                    display: display_manifest,
                    has_app_icon,
                    abis,
                    toolchain,
                    res_stage: &res_stage,
                    java_stage: &java_stage,
                    lib_stage: &lib_stage,
                    assets_stage: &assets_stage,
                    plugins,
                    minify_release,
                    minify_debug,
                    use_custom_proguard_file: settings.android_use_custom_proguard_file,
                    signing: Some(GradleSigningConfig {
                        keystore: &keystore,
                        keystore_pass: &ks_pass,
                        key_alias: &key_alias,
                        key_pass: &key_pass,
                    }),
                },
                args.clean,
            )?;
            if args.export_gradle.is_none() {
                println!(
                    "Synced Gradle project: written={}, unchanged={}, removed={}",
                    gradle_sync.written, gradle_sync.unchanged, gradle_sync.removed
                );
            }
            if callbacks_state.has_post_generate_gradle() {
                let rt = managed_runtime.get_or_init()?;
                let module_dir = gradle_out.join("app");
                let invoked = invoke_build_callbacks(
                    rt,
                    "post_generate_gradle",
                    &args.out,
                    Some(&module_dir),
                    args.release,
                    is_aab,
                    0,
                    started.elapsed().as_secs_f64() * 1000.0,
                    true,
                )?;
                if !invoked.is_empty() {
                    println!(
                        "Post-generate Gradle callbacks ({}): {}",
                        module_dir.display(),
                        invoked.join(", ")
                    );
                }
            }
            Ok(gradle_sync)
        };
    let exported_gradle_sync = if let Some(gradle_out) = &args.export_gradle {
        let sync = generate_gradle(gradle_out)?;
        println!("Exported Gradle project to {}", gradle_out.display());
        Some(sync)
    } else {
        None
    };

    if use_gradle {
        if toolchain.gradle.is_none() {
            if args.gradle
                || is_aab
                || !plugins.edm.packages.is_empty()
                || plugins.has_kotlin()
                || plugins.has_any_gradle_template()
                || callbacks_state.has_post_generate_gradle()
            {
                bail!(
                    "Gradle build mode is required for this project (aab={is_aab}, edm_packages={}, kotlin={}, templates={}, post_generate_gradle_callbacks={}) \
                     but no Gradle executable was found. Install Gradle or set GRADLE_HOME/UNBOUND_GRADLE.",
                    plugins.edm.packages.len(),
                    plugins.has_kotlin(),
                    plugins.has_any_gradle_template(),
                    callbacks_state.post_generate_gradle_count,
                );
            }
            println!(
                "Note: Android SDK plugins detected (.aar/.androidlib/google-services.json) but Gradle was not found; falling back to direct aapt2/d8 build."
            );
        } else {
            println!(
                "Using Gradle Android build mode (aars={}, androidlibs={}, edm_packages={}, google_services={}, aab={}, gradle_callbacks={})",
                plugins.aars.len(),
                plugins.androidlibs.len(),
                plugins.edm.packages.len(),
                plugins.google_services_json.is_some(),
                is_aab,
                callbacks_state.post_generate_gradle_count,
            );
            let gradle_work_dir = args
                .export_gradle
                .clone()
                .unwrap_or_else(|| stage.join("gradle-project"));
            let gradle_sync = if let Some(s) = exported_gradle_sync {
                s
            } else {
                generate_gradle(&gradle_work_dir)?
            };
            let can_cache_gradle = !callbacks_state.has_post_generate_gradle();
            let gradle_signing = GradleSigningConfig {
                keystore: &keystore,
                keystore_pass: &ks_pass,
                key_alias: &key_alias,
                key_pass: &key_pass,
            };
            build_android_gradle::invoke_gradle_build_incremental(
                &gradle_work_dir,
                toolchain,
                args.release,
                is_aab,
                &args.out,
                cache_dir,
                &gradle_sync.tree_hash,
                &gradle_sync.external_local_maven_repos,
                &keystore,
                Some(&gradle_signing),
                can_cache_gradle,
                args.clean,
            )?;
        }
    }

    if !run_gradle_mode {
        // 6. Direct offline APK pipeline (cached javac/d8 + cached aapt2 + incremental raw-copy zip +
        //    zipalign + apksigner, with verified no-op signed APK reuse).
        if args.export_gradle.is_some() {
            // Export ran against the clean Gradle staging tree; now layer direct-mode plugin overlays.
            let mut direct_sync = SurgicalSync::open(stage, ".unbound-stage-manifest.json")?;
            for rel in stage_manifest.files.keys() {
                direct_sync.add_file(rel, &stage.join(rel))?;
            }
            schedule_direct_mode_plugin_overlays(&mut direct_sync, plugins, package_name)?;
            stage_manifest = commit_package_stage(direct_sync)?;
        }

        let direct_work = stage.join("direct-work");
        fs::create_dir_all(&direct_work)?;

        let merged_manifest =
            build_android_gradle::generate_merged_manifest_xml(&ManifestMergeOptions {
                package_name,
                version_name,
                version_code,
                min_sdk,
                target_sdk: toolchain.target_sdk,
                screen_orientation,
                is_game: settings.android_is_game,
                display: display_manifest,
                has_app_icon,
                for_gradle_agp8: false,
                plugin_manifests: &plugins.manifests,
            })?;
        let manifest_path = direct_work.join("AndroidManifest.xml");
        android_incremental::atomic_write_bytes(&manifest_path, merged_manifest.as_bytes())?;

        // Run Java/DEX compilation and aapt2 resource compilation/linking concurrently — they read
        // disjoint staged directories (`java/` vs `res/`) and write to disjoint cache subtrees.
        let (dex_res, base_apk_res) = rayon::join(
            || {
                compile_java_and_dex_cached(
                    toolchain,
                    &java_stage,
                    &plugins.jars,
                    min_sdk,
                    cache_dir,
                    &stage_manifest,
                )
            },
            || {
                compile_and_link_resources_cached(
                    toolchain,
                    &manifest_path,
                    &merged_manifest,
                    &res_stage,
                    &plugins.res_dirs,
                    cache_dir,
                    &stage_manifest,
                )
            },
        );
        let dex_dir = dex_res?;
        let base_apk = base_apk_res?;

        let apk_cache_dir = cache_dir.join("apk");
        fs::create_dir_all(&apk_cache_dir)?;
        let signed_stamp_path = apk_cache_dir.join("last-signed.stamp.json");
        let cached_signed_apk = apk_cache_dir.join("last-signed.apk");
        let apk_input_hash = compute_direct_apk_input_hash(
            &toolchain.aapt2,
            &base_apk,
            &dex_dir,
            &stage_manifest,
            &keystore,
            &ks_pass,
            &key_alias,
            &key_pass,
        )?;

        let reused_signed = !args.clean
            && android_incremental::try_reuse_cached_artifact(
                APK_PACK_CACHE_FORMAT_VERSION,
                &signed_stamp_path,
                &cached_signed_apk,
                &apk_input_hash,
                &args.out,
            )?;
        if reused_signed {
            println!("Reusing cached signed Android APK (no inputs changed)");
        } else {
            let unaligned_apk = direct_work.join("unaligned.apk");
            let prev_unaligned_apk = apk_cache_dir.join("last-unaligned.apk");
            let prev_zip_manifest = apk_cache_dir.join("last-unaligned-entries.json");
            let pack_stats = android_incremental::package_apk_incremental(
                &base_apk,
                &dex_dir,
                &lib_stage,
                &assets_stage,
                &unaligned_apk,
                &prev_unaligned_apk,
                &prev_zip_manifest,
                &stage_manifest.files,
            )?;
            if pack_stats.raw_copied > 0 {
                println!(
                    "Incremental APK zip: raw-copied {} unchanged entries, compressed {} changed",
                    pack_stats.raw_copied, pack_stats.recompressed
                );
            }

            let aligned_apk = direct_work.join("aligned.apk");
            run_checked(
                Command::new(&toolchain.zipalign).args([
                    "-f",
                    "-p",
                    "4",
                    &unaligned_apk.to_string_lossy(),
                    &aligned_apk.to_string_lossy(),
                ]),
                "zipalign",
            )?;

            if let Some(parent) = args.out.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::create_dir_all(parent)?;
            }
            sign_and_verify_apk(
                toolchain,
                &aligned_apk,
                &args.out,
                &keystore,
                &ks_pass,
                &key_alias,
                &key_pass,
            )?;
            let _ = android_incremental::store_cached_artifact(
                APK_PACK_CACHE_FORMAT_VERSION,
                &signed_stamp_path,
                &cached_signed_apk,
                &apk_input_hash,
                &args.out,
            );
        }
    }
    if callbacks_state.has_postprocess() {
        let rt = managed_runtime.get_or_init()?;
        let out_size = fs::metadata(&args.out).map(|m| m.len()).unwrap_or(0);
        let invoked = invoke_build_callbacks(
            rt,
            "postprocess",
            &args.out,
            None,
            args.release,
            is_aab,
            out_size,
            started.elapsed().as_secs_f64() * 1000.0,
            true,
        )?;
        if !invoked.is_empty() {
            println!("Postprocess build callbacks: {}", invoked.join(", "));
        }
    }

    print_size_report(&args.out, native_sizes, started.elapsed(), is_aab)?;
    Ok(())
}

fn android_screen_orientation(default_orientation: i64, autorotate: [bool; 4]) -> &'static str {
    match default_orientation {
        0 => "portrait",
        1 => "reversePortrait",
        2 => "reverseLandscape",
        3 => "landscape",
        _ => {
            let [portrait, upside_down, landscape_right, landscape_left] = autorotate;
            let any_portrait = portrait || upside_down;
            let any_landscape = landscape_right || landscape_left;
            match (any_portrait, any_landscape) {
                (false, true) => {
                    if landscape_left && landscape_right {
                        "sensorLandscape"
                    } else if landscape_right {
                        "reverseLandscape"
                    } else {
                        "landscape"
                    }
                }
                (true, false) => {
                    if portrait && upside_down {
                        "sensorPortrait"
                    } else if upside_down {
                        "reversePortrait"
                    } else {
                        "portrait"
                    }
                }
                _ => "fullSensor",
            }
        }
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn schedule_direct_mode_plugin_overlays(
    sync: &mut SurgicalSync,
    plugins: &build_android_gradle::AndroidSdkPlugins,
    package_name: &str,
) -> Result<()> {
    for (abi_name, libs) in &plugins.native_libs {
        for lib in libs {
            if let Some(fname) = lib.file_name().and_then(|n| n.to_str()) {
                let rel = format!("lib/{abi_name}/{fname}");
                if !sync.has_planned(&rel) {
                    sync.add_file(&rel, lib)?;
                }
            }
        }
    }
    for asset_dir in &plugins.asset_dirs {
        sync.add_dir("assets", asset_dir, &[])?;
    }
    if let Some(gs_json) = &plugins.google_services_json {
        let gs_xml = build_android_gradle::generate_google_services_xml(gs_json, package_name)?;
        sync.add_bytes("res/values/googleservices.xml", gs_xml)?;
    }
    if let Some(styles_xml) =
        build_android_gradle::generate_missing_unity_android_styles_xml(&plugins.res_dirs)
    {
        sync.add_bytes("res/values/unbound_unity_styles.xml", styles_xml)?;
    }
    for src in &plugins.java_sources {
        let rel = build_android_gradle::jvm_source_package_rel_path(src)?;
        sync.add_file(&format!("java/{rel}"), src)?;
    }
    Ok(())
}

fn tool_version_string(exe_path: &Path, arg: &str, toolchain: &AndroidToolchain) -> String {
    let mut cmd = Command::new(exe_path);
    cmd.arg(arg);
    apply_java_home(&mut cmd, toolchain);
    cmd.output()
        .ok()
        .map(|o| {
            let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
            s.push_str(&String::from_utf8_lossy(&o.stderr));
            s.trim().to_string()
        })
        .unwrap_or_else(|| exe_path.to_string_lossy().into_owned())
}

fn compile_java_and_dex_cached(
    toolchain: &AndroidToolchain,
    java_root: &Path,
    plugin_jars: &[PathBuf],
    min_sdk: u32,
    cache_dir: &Path,
    stage_manifest: &android_incremental::StageManifest,
) -> Result<PathBuf> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unbound-android-dex-v");
    hasher.update(&DEX_CACHE_FORMAT_VERSION.to_le_bytes());
    hasher.update(&min_sdk.to_le_bytes());
    hasher.update(tool_version_string(&toolchain.javac, "-version", toolchain).as_bytes());
    hasher.update(b"\0");
    hasher.update(tool_version_string(&toolchain.d8, "--version", toolchain).as_bytes());
    hasher.update(b"\0");
    hasher.update(android_incremental::hash_file_blake3(&toolchain.android_jar)?.as_bytes());
    hasher.update(b"\0java\0");
    hasher.update(stage_manifest.tree_hash(Some("java/"), None).as_bytes());
    hasher.update(b"\0jars\0");
    let mut sorted_jars: Vec<&PathBuf> = plugin_jars.iter().collect();
    sorted_jars.sort();
    {
        use rayon::prelude::*;
        let jar_hashes: Vec<Result<(&PathBuf, String)>> = sorted_jars
            .par_iter()
            .map(|jar| Ok((*jar, android_incremental::hash_file_blake3(jar)?)))
            .collect();
        for item in jar_hashes {
            let (jar, fh) = item?;
            hasher.update(jar.to_string_lossy().as_bytes());
            hasher.update(b"=");
            hasher.update(fh.as_bytes());
            hasher.update(b"\n");
        }
    }
    let key = hasher.finalize().to_hex().to_string();

    let dex_cache_root = cache_dir.join("dex");
    let entry_dir = dex_cache_root.join(&key);
    if entry_dir.join(".complete").is_file() && entry_dir.join("classes.dex").is_file() {
        println!("Using cached Java/DEX compilation (classes.dex)");
        return Ok(entry_dir);
    }

    fs::create_dir_all(&dex_cache_root)?;
    let tmp_parent = dex_cache_root.join(format!(".tmp-{key}-{}", std::process::id()));
    if tmp_parent.exists() {
        let _ = fs::remove_dir_all(&tmp_parent);
    }
    let tmp_dex = tmp_parent.join("dex");
    let build_res = (|| -> Result<()> {
        compile_java_and_dex(toolchain, java_root, plugin_jars, min_sdk, &tmp_dex)?;
        android_incremental::atomic_write_bytes(&tmp_dex.join(".complete"), b"ok\n")?;
        Ok(())
    })();
    if let Err(err) = build_res {
        let _ = fs::remove_dir_all(&tmp_parent);
        return Err(err);
    }

    if entry_dir.exists() {
        let _ = fs::remove_dir_all(&entry_dir);
    }
    fs::rename(&tmp_dex, &entry_dir).with_context(|| {
        let _ = fs::remove_dir_all(&tmp_parent);
        format!("installing cached dex dir at {}", entry_dir.display())
    })?;
    let _ = fs::remove_dir_all(&tmp_parent);
    let keep: BTreeSet<String> = [key].into_iter().collect();
    android_incremental::prune_other_entries_in_dir(&dex_cache_root, &keep);
    Ok(entry_dir)
}

fn compile_and_link_resources_cached(
    toolchain: &AndroidToolchain,
    manifest_path: &Path,
    merged_manifest: &str,
    res_dir: &Path,
    extra_res_dirs: &[PathBuf],
    cache_dir: &Path,
    stage_manifest: &android_incremental::StageManifest,
) -> Result<PathBuf> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unbound-android-aapt2-v");
    hasher.update(&AAPT2_CACHE_FORMAT_VERSION.to_le_bytes());
    hasher.update(tool_version_string(&toolchain.aapt2, "version", toolchain).as_bytes());
    hasher.update(b"\0");
    hasher.update(android_incremental::hash_file_blake3(&toolchain.android_jar)?.as_bytes());
    hasher.update(b"\0manifest\0");
    hasher.update(merged_manifest.as_bytes());
    hasher.update(b"\0res\0");
    hasher.update(stage_manifest.tree_hash(Some("res/"), None).as_bytes());
    hasher.update(b"\0extra_res\0");
    for (idx, dir) in extra_res_dirs.iter().enumerate() {
        if !dir.is_dir() {
            continue;
        }
        hasher.update(&(idx as u64).to_le_bytes());
        let mut files: Vec<(String, PathBuf)> = Vec::new();
        for entry in WalkDir::new(dir).into_iter().filter_map(|e| e.ok()) {
            if !entry.file_type().is_file() {
                continue;
            }
            let rel = entry
                .path()
                .strip_prefix(dir)?
                .to_string_lossy()
                .replace('\\', "/");
            files.push((rel, entry.path().to_path_buf()));
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
        {
            use rayon::prelude::*;
            let hashed: Vec<Result<(String, String)>> = files
                .into_par_iter()
                .map(|(rel, path)| Ok((rel, android_incremental::hash_file_blake3(&path)?)))
                .collect();
            for item in hashed {
                let (rel, fh) = item?;
                hasher.update(rel.as_bytes());
                hasher.update(b"=");
                hasher.update(fh.as_bytes());
                hasher.update(b"\n");
            }
        }
    }
    let key = hasher.finalize().to_hex().to_string();

    let aapt_cache_root = cache_dir.join("aapt2");
    let entry_dir = aapt_cache_root.join(&key);
    let cached_base_apk = entry_dir.join("base.apk");
    if entry_dir.join(".complete").is_file() && cached_base_apk.is_file() {
        println!("Using cached aapt2 compiled resources (base.apk)");
        return Ok(cached_base_apk);
    }

    fs::create_dir_all(&aapt_cache_root)?;
    let tmp_dir = aapt_cache_root.join(format!(".tmp-{key}-{}", std::process::id()));
    if tmp_dir.exists() {
        let _ = fs::remove_dir_all(&tmp_dir);
    }
    fs::create_dir_all(&tmp_dir)?;
    let tmp_compiled = tmp_dir.join("compiled-res");
    let tmp_base = tmp_dir.join("base.apk");
    let build_res = (|| -> Result<()> {
        compile_and_link_resources(
            toolchain,
            manifest_path,
            res_dir,
            extra_res_dirs,
            &tmp_compiled,
            &tmp_base,
        )?;
        let _ = fs::remove_dir_all(&tmp_compiled);
        android_incremental::atomic_write_bytes(&tmp_dir.join(".complete"), b"ok\n")?;
        Ok(())
    })();
    if let Err(err) = build_res {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(err);
    }

    if entry_dir.exists() {
        let _ = fs::remove_dir_all(&entry_dir);
    }
    fs::rename(&tmp_dir, &entry_dir).with_context(|| {
        let _ = fs::remove_dir_all(&tmp_dir);
        format!("installing cached aapt2 output at {}", entry_dir.display())
    })?;
    let keep: BTreeSet<String> = [key].into_iter().collect();
    android_incremental::prune_other_entries_in_dir(&aapt_cache_root, &keep);
    Ok(cached_base_apk)
}

#[allow(clippy::too_many_arguments)]
fn compute_direct_apk_input_hash(
    build_tools_marker: &Path,
    base_apk: &Path,
    dex_dir: &Path,
    stage_manifest: &android_incremental::StageManifest,
    keystore: &Path,
    ks_pass: &str,
    key_alias: &str,
    key_pass: &str,
) -> Result<String> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unbound-android-direct-apk-v");
    hasher.update(&APK_PACK_CACHE_FORMAT_VERSION.to_le_bytes());
    hasher.update(b"\0tools\0");
    hasher.update(build_tools_marker.to_string_lossy().as_bytes());
    hasher.update(b"\0base\0");
    hasher.update(android_incremental::hash_file_blake3(base_apk)?.as_bytes());
    hasher.update(b"\0dex\0");
    let mut dex_files: Vec<PathBuf> = fs::read_dir(dex_dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("dex"))
        .collect();
    dex_files.sort();
    for dex in dex_files {
        if let Some(name) = dex.file_name().and_then(|n| n.to_str()) {
            hasher.update(name.as_bytes());
            hasher.update(b"=");
            hasher.update(android_incremental::hash_file_blake3(&dex)?.as_bytes());
            hasher.update(b"\n");
        }
    }
    hasher.update(b"\0lib\0");
    hasher.update(stage_manifest.tree_hash(Some("lib/"), None).as_bytes());
    hasher.update(b"\0assets\0");
    hasher.update(stage_manifest.tree_hash(Some("assets/"), None).as_bytes());
    hasher.update(b"\0sign\0");
    hasher.update(android_incremental::hash_file_blake3(keystore)?.as_bytes());
    for s in [ks_pass, key_alias, key_pass] {
        hasher.update(&(s.len() as u64).to_le_bytes());
        hasher.update(s.as_bytes());
    }
    Ok(hasher.finalize().to_hex().to_string())
}

fn compile_java_and_dex(
    toolchain: &AndroidToolchain,
    java_root: &Path,
    plugin_jars: &[PathBuf],
    min_sdk: u32,
    dex_out: &Path,
) -> Result<()> {
    let classes_dir = dex_out.with_file_name("classes");
    fs::create_dir_all(&classes_dir)?;
    fs::create_dir_all(dex_out)?;

    let mut java_files = Vec::new();
    for entry in WalkDir::new(java_root).into_iter().filter_map(|e| e.ok()) {
        if entry.file_type().is_file()
            && entry.path().extension().and_then(|e| e.to_str()) == Some("java")
        {
            java_files.push(entry.path().to_path_buf());
        }
    }

    let mut classpath = vec![toolchain.android_jar.clone()];
    classpath.extend(plugin_jars.iter().cloned());
    let cp = std::env::join_paths(&classpath)?;

    let mut javac = Command::new(&toolchain.javac);
    javac
        .args(["--release", "8", "-d"])
        .arg(&classes_dir)
        .arg("-classpath")
        .arg(&cp)
        .args(&java_files);
    apply_java_home(&mut javac, toolchain);
    run_checked(&mut javac, "javac")?;

    let mut class_files = Vec::new();
    for entry in WalkDir::new(&classes_dir)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if entry.file_type().is_file()
            && entry.path().extension().and_then(|e| e.to_str()) == Some("class")
        {
            class_files.push(entry.path().to_path_buf());
        }
    }

    let mut d8 = Command::new(&toolchain.d8);
    d8.arg("--min-api")
        .arg(min_sdk.to_string())
        .arg("--lib")
        .arg(&toolchain.android_jar)
        .arg("--output")
        .arg(dex_out)
        .args(&class_files)
        .args(plugin_jars);
    apply_java_home(&mut d8, toolchain);
    run_checked(&mut d8, "d8")?;
    Ok(())
}

fn compile_and_link_resources(
    toolchain: &AndroidToolchain,
    manifest_path: &Path,
    res_dir: &Path,
    extra_res_dirs: &[PathBuf],
    compiled_dir: &Path,
    base_apk: &Path,
) -> Result<()> {
    use rayon::prelude::*;

    fs::create_dir_all(compiled_dir)?;
    let active_dirs: Vec<(usize, &Path)> = std::iter::once(res_dir)
        .chain(extra_res_dirs.iter().map(PathBuf::as_path))
        .enumerate()
        .filter(|(_, dir)| dir.is_dir())
        .collect();

    // Compile independent Android resource directories concurrently with `aapt2 compile --dir`
    // while keeping deterministic `flat_zips` overlay ordering for `aapt2 link`.
    let flat_zips: Vec<PathBuf> = active_dirs
        .par_iter()
        .map(|&(idx, dir)| {
            let zip_out = compiled_dir.join(format!("res_{idx}.zip"));
            run_checked(
                Command::new(&toolchain.aapt2)
                    .args(["compile", "--dir"])
                    .arg(dir)
                    .arg("-o")
                    .arg(&zip_out),
                "aapt2 compile",
            )?;
            Ok(zip_out)
        })
        .collect::<Result<Vec<_>>>()?;

    let mut link = Command::new(&toolchain.aapt2);
    link.arg("link")
        .arg("-I")
        .arg(&toolchain.android_jar)
        .arg("--manifest")
        .arg(manifest_path)
        .arg("--auto-add-overlay")
        .arg("-o")
        .arg(base_apk);
    for flat in &flat_zips {
        link.arg(flat);
    }
    run_checked(&mut link, "aapt2 link")?;
    Ok(())
}

fn resolve_signing_config(
    toolchain: &AndroidToolchain,
    args: &AndroidBuildArgs,
) -> Result<(PathBuf, String, String, String)> {
    if let Some(ks) = &args.keystore {
        return Ok((
            ks.clone(),
            args.keystore_pass
                .clone()
                .unwrap_or_else(|| "android".to_string()),
            args.key_alias
                .clone()
                .unwrap_or_else(|| "androiddebugkey".to_string()),
            args.key_pass
                .clone()
                .unwrap_or_else(|| "android".to_string()),
        ));
    }

    let cache_dir = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("unbound/android");
    fs::create_dir_all(&cache_dir)?;
    let ks = cache_dir.join("debug.keystore");
    if !ks.is_file() {
        let mut kt = Command::new(&toolchain.keytool);
        kt.args([
            "-genkeypair",
            "-v",
            "-keystore",
            &ks.to_string_lossy(),
            "-storepass",
            "android",
            "-alias",
            "androiddebugkey",
            "-keypass",
            "android",
            "-keyalg",
            "RSA",
            "-keysize",
            "2048",
            "-validity",
            "10000",
            "-dname",
            "CN=Android Debug,O=Android,C=US",
        ]);
        apply_java_home(&mut kt, toolchain);
        run_checked(&mut kt, "keytool -genkeypair")?;
    }
    Ok((
        ks,
        "android".to_string(),
        "androiddebugkey".to_string(),
        "android".to_string(),
    ))
}

fn sign_and_verify_apk(
    toolchain: &AndroidToolchain,
    aligned_apk: &Path,
    out_apk: &Path,
    keystore: &Path,
    ks_pass: &str,
    key_alias: &str,
    key_pass: &str,
) -> Result<()> {
    let mut sign = Command::new(&toolchain.apksigner);
    sign.args(["sign", "--ks"])
        .arg(keystore)
        .args([
            "--ks-pass",
            &format!("pass:{ks_pass}"),
            "--ks-key-alias",
            key_alias,
            "--key-pass",
            &format!("pass:{key_pass}"),
            "--out",
        ])
        .arg(out_apk)
        .arg(aligned_apk);
    apply_java_home(&mut sign, toolchain);
    run_checked(&mut sign, "apksigner sign")?;

    let mut verify = Command::new(&toolchain.apksigner);
    verify.arg("verify").arg(out_apk);
    apply_java_home(&mut verify, toolchain);
    run_checked(&mut verify, "apksigner verify")?;
    Ok(())
}

fn apply_java_home(cmd: &mut Command, toolchain: &AndroidToolchain) {
    if let Some(home) = &toolchain.java_home {
        cmd.env("JAVA_HOME", home);
    }
}

fn print_size_report(
    artifact_path: &Path,
    native_raw_sizes: &BTreeMap<String, u64>,
    elapsed: std::time::Duration,
    is_aab: bool,
) -> Result<()> {
    let kind = if is_aab { "AAB" } else { "APK" };
    let total_bytes = fs::metadata(artifact_path)?.len();
    let file = File::open(artifact_path)?;
    let mut zip = ZipArchive::new(file)?;
    let mut dex_compressed = 0u64;
    let mut dex_raw = 0u64;
    let mut unbound_so_compressed = 0u64;
    let mut coreclr_so_compressed = 0u64;
    let mut coreclr_so_raw = 0u64;
    let mut plugin_so_compressed = 0u64;
    let mut plugin_so_raw = 0u64;
    let mut bcl_compressed = 0u64;
    let mut bcl_raw = 0u64;
    let mut ue_compressed = 0u64;
    let mut ue_raw = 0u64;
    let mut facades_compressed = 0u64;
    let mut facades_raw = 0u64;
    let mut game_compressed = 0u64;
    let mut game_raw = 0u64;
    let mut assets_compressed = 0u64;
    let mut assets_raw = 0u64;

    for i in 0..zip.len() {
        let entry = zip.by_index(i)?;
        let name = entry.name()?;
        let norm = name.strip_prefix("base/").unwrap_or(&name);
        if norm.ends_with(".dex") {
            dex_compressed += entry.compressed_size();
            dex_raw += entry.size();
        } else if norm.starts_with("lib/") {
            let fname = Path::new(norm)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");
            if fname == "libunbound.so" {
                unbound_so_compressed += entry.compressed_size();
            } else if fname == "libcoreclr.so"
                || fname == "libclrjit.so"
                || fname.starts_with("libSystem.")
            {
                coreclr_so_compressed += entry.compressed_size();
                coreclr_so_raw += entry.size();
            } else {
                plugin_so_compressed += entry.compressed_size();
                plugin_so_raw += entry.size();
            }
        } else if norm.starts_with("assets/unbound/managed/") {
            let fname = Path::new(norm)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");
            if fname == "UnityEngine.CoreModule.dll"
                || fname == "Unbound.AndroidHost.dll"
                || fname == "Unbound.StandaloneHost.dll"
            {
                ue_compressed += entry.compressed_size();
                ue_raw += entry.size();
            } else {
                bcl_compressed += entry.compressed_size();
                bcl_raw += entry.size();
            }
        } else if norm.starts_with("assets/unbound/facades/") {
            facades_compressed += entry.compressed_size();
            facades_raw += entry.size();
        } else if norm.starts_with("assets/unbound/game/") {
            game_compressed += entry.compressed_size();
            game_raw += entry.size();
        } else if norm.starts_with("assets/") {
            assets_compressed += entry.compressed_size();
            assets_raw += entry.size();
        }
    }

    println!(
        "\nBuilt Android {kind} in {:.2?}: {}",
        elapsed,
        artifact_path.display()
    );
    println!(
        "  Total {kind} size:         {:>10} bytes ({:.2} MB)",
        total_bytes,
        total_bytes as f64 / 1_048_576.0
    );
    for (abi, raw) in native_raw_sizes {
        println!(
            "  lib/{abi}/libunbound.so:   {:>10} bytes compressed ({:.2} MB raw)",
            unbound_so_compressed,
            *raw as f64 / 1_048_576.0
        );
    }
    println!(
        "  CoreCLR runtime .so:       {:>10} bytes compressed ({:.2} MB raw)",
        coreclr_so_compressed,
        coreclr_so_raw as f64 / 1_048_576.0
    );
    if plugin_so_raw > 0 {
        println!(
            "  Native plugin .so:         {:>10} bytes compressed ({} bytes raw)",
            plugin_so_compressed, plugin_so_raw
        );
    }
    println!(
        "  Trimmed .NET 10 BCL:       {:>10} bytes compressed ({:.2} MB raw)",
        bcl_compressed,
        bcl_raw as f64 / 1_048_576.0
    );
    println!(
        "  UnityEngine + AndroidHost: {:>10} bytes compressed ({:.2} MB raw)",
        ue_compressed,
        ue_raw as f64 / 1_048_576.0
    );
    println!(
        "  UnityEngine facades:       {:>10} bytes compressed ({} bytes raw)",
        facades_compressed, facades_raw
    );
    println!(
        "  Game assemblies:           {:>10} bytes compressed ({} bytes raw)",
        game_compressed, game_raw
    );
    println!(
        "  Packed scenes & assets:    {:>10} bytes compressed ({} bytes raw)",
        assets_compressed, assets_raw
    );
    println!(
        "  classes.dex:               {:>10} bytes compressed ({} bytes raw)",
        dex_compressed, dex_raw
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_plan_is_deterministic_and_invalidates_only_the_changed_asset() {
        let root = std::env::temp_dir().join(format!(
            "unbound-package-plan-{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let stage = root.join("stage");
        let dex = root.join("dex");
        let base = root.join("base.apk");
        let keystore = root.join("test.keystore");
        fs::create_dir_all(&dex).unwrap();
        fs::write(dex.join("classes.dex"), b"dex").unwrap();
        fs::write(&base, b"base").unwrap();
        fs::write(&keystore, b"key").unwrap();
        let plan = |asset: &[u8]| {
            let mut sync = SurgicalSync::open(&stage, ".unbound-stage-manifest.json").unwrap();
            sync.add_bytes("lib/arm64-v8a/libunbound.so", b"native")
                .unwrap();
            sync.add_bytes("assets/other.utex", b"texture").unwrap();
            sync.add_bytes("assets/scene.udoc", asset).unwrap();
            let manifest = commit_package_stage(sync).unwrap();
            let key = compute_direct_apk_input_hash(
                Path::new("tools/aapt2"),
                &base,
                &dex,
                &manifest,
                &keystore,
                "pass",
                "alias",
                "pass",
            )
            .unwrap();
            (manifest.files, key)
        };
        let before = plan(b"first");
        assert_eq!(before, plan(b"first"));
        let after = plan(b"other");
        assert_eq!(after, plan(b"other"));
        assert_ne!(before.1, after.1);
        assert_eq!(before.0.len(), 3);
        assert_eq!(
            before.0.keys().collect::<Vec<_>>(),
            after.0.keys().collect::<Vec<_>>()
        );
        for (path, record) in before.0 {
            if path == "assets/scene.udoc" {
                assert_ne!(record.hash, after.0[&path].hash);
            } else {
                assert_eq!(record, after.0[&path]);
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn direct_apk_input_hash_invalidates_on_signing_and_tool_changes() {
        let root = std::env::temp_dir().join(format!(
            "unbound_android_apk_hash_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let dex_dir = root.join("dex");
        fs::create_dir_all(&dex_dir).unwrap();
        let base_apk = root.join("base.apk");
        let ks = root.join("debug.keystore");
        fs::write(&base_apk, b"BASE").unwrap();
        fs::write(dex_dir.join("classes.dex"), b"DEX").unwrap();
        fs::write(&ks, b"KEYSTORE-V1").unwrap();
        let manifest = android_incremental::StageManifest::default();

        let h1 = compute_direct_apk_input_hash(
            Path::new("/sdk/build-tools/34.0.0/aapt2"),
            &base_apk,
            &dex_dir,
            &manifest,
            &ks,
            "pass1",
            "alias1",
            "kpass1",
        )
        .unwrap();
        let h_alias = compute_direct_apk_input_hash(
            Path::new("/sdk/build-tools/34.0.0/aapt2"),
            &base_apk,
            &dex_dir,
            &manifest,
            &ks,
            "pass1",
            "alias2",
            "kpass1",
        )
        .unwrap();
        let h_pass = compute_direct_apk_input_hash(
            Path::new("/sdk/build-tools/34.0.0/aapt2"),
            &base_apk,
            &dex_dir,
            &manifest,
            &ks,
            "pass2",
            "alias1",
            "kpass1",
        )
        .unwrap();
        let h_tools = compute_direct_apk_input_hash(
            Path::new("/sdk/build-tools/35.0.0/aapt2"),
            &base_apk,
            &dex_dir,
            &manifest,
            &ks,
            "pass1",
            "alias1",
            "kpass1",
        )
        .unwrap();
        fs::write(&ks, b"KEYSTORE-V2").unwrap();
        let h_ks = compute_direct_apk_input_hash(
            Path::new("/sdk/build-tools/34.0.0/aapt2"),
            &base_apk,
            &dex_dir,
            &manifest,
            &ks,
            "pass1",
            "alias1",
            "kpass1",
        )
        .unwrap();

        assert_ne!(h1, h_alias);
        assert_ne!(h1, h_pass);
        assert_ne!(h1, h_tools);
        assert_ne!(h1, h_ks);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn direct_mode_plugin_overlays_omit_v35_opt_out_and_preserve_custom_v35() {
        let root =
            std::env::temp_dir().join(format!("unbound-direct-v35-parity-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let stage = root.join("stage");
        fs::create_dir_all(&stage).unwrap();

        let plugins = build_android_gradle::AndroidSdkPlugins::default();
        let v35_path = stage.join("res/values-v35/unbound_unity_styles.xml");
        let base_styles_path = stage.join("res/values/unbound_unity_styles.xml");

        // 1) Direct APK mode never emits values-v35/unbound_unity_styles.xml or
        //    windowOptOutEdgeToEdgeEnforcement (matching Unity 6000.0.71f1 templates), while still
        //    generating base values/unbound_unity_styles.xml when UnityThemeSelector is absent.
        let mut sync = SurgicalSync::open(&stage, ".manifest.json").unwrap();
        schedule_direct_mode_plugin_overlays(&mut sync, &plugins, "com.example.demo").unwrap();
        sync.commit(&[]).unwrap();
        assert!(
            !v35_path.exists(),
            "direct APK mode must never emit res/values-v35/unbound_unity_styles.xml"
        );
        let base_xml = fs::read_to_string(&base_styles_path).unwrap();
        assert!(
            base_xml.contains("name=\"UnityThemeSelector\""),
            "{base_xml}"
        );
        assert!(
            !base_xml.contains("windowOptOutEdgeToEdgeEnforcement"),
            "{base_xml}"
        );

        // 2) Control: a custom project/plugin values-v35/styles.xml in plugins.res_dirs is left
        //    untouched (passed directly to AAPT2 alongside res_stage) and does not collide with
        //    base values/unbound_unity_styles.xml.
        let custom_res = root.join("plugin-res");
        fs::create_dir_all(custom_res.join("values-v35")).unwrap();
        let custom_v35_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<resources>
    <style name="UnityThemeSelector" parent="BaseUnityTheme">
        <item name="android:windowOptOutEdgeToEdgeEnforcement">true</item>
    </style>
</resources>
"#;
        let custom_v35_file = custom_res.join("values-v35/styles.xml");
        fs::write(&custom_v35_file, custom_v35_xml).unwrap();
        let mut custom_plugins = build_android_gradle::AndroidSdkPlugins::default();
        custom_plugins.res_dirs.push(custom_res);
        let mut sync = SurgicalSync::open(&stage, ".manifest.json").unwrap();
        schedule_direct_mode_plugin_overlays(&mut sync, &custom_plugins, "com.example.demo")
            .unwrap();
        sync.commit(&[]).unwrap();
        assert!(!v35_path.exists());
        assert_eq!(
            fs::read_to_string(&custom_v35_file).unwrap(),
            custom_v35_xml
        );
        assert!(
            base_styles_path.exists(),
            "base values/unbound_unity_styles.xml must still supply BaseUnityTheme / UnityThemeSelector"
        );

        // 3) Control: if a stale values-v35/unbound_unity_styles.xml existed from a prior build,
        //    incremental SurgicalSync prunes it cleanly.
        let mut seed_sync = SurgicalSync::open(&stage, ".manifest.json").unwrap();
        seed_sync
            .add_bytes("res/values-v35/unbound_unity_styles.xml", "<resources/>")
            .unwrap();
        seed_sync.commit(&[]).unwrap();
        assert!(v35_path.exists());

        let mut clean_sync = SurgicalSync::open(&stage, ".manifest.json").unwrap();
        schedule_direct_mode_plugin_overlays(&mut clean_sync, &plugins, "com.example.demo")
            .unwrap();
        clean_sync.commit(&[]).unwrap();
        assert!(
            !v35_path.exists(),
            "incremental direct-mode sync must prune stale values-v35/unbound_unity_styles.xml"
        );

        let _ = fs::remove_dir_all(&root);
    }
}
