use super::aot::*;
use super::macho::extract_defined_sim_exports_from_binary;
use super::pbxproj_sanitize::*;
use super::physx::*;
use super::pipeline::*;
use super::plugins::*;
use super::pods::*;
use super::*;
use crate::ios_incremental::{
    blake3_file_hex, copy_file_if_changed, remove_dir_if_exists, sync_dir_exact,
    write_str_if_changed,
};
use anyhow::{Context, Result, bail};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

/// Returns `true` when `xcodebuild` output indicates an iOS code-signing or provisioning-profile
/// failure (for example, a project's committed `appleDeveloperTeamID` has no matching profile or
/// signing certificate installed on the current macOS host).
pub(super) fn is_xcode_code_signing_error(log: &str) -> bool {
    const SIGNING_ERROR_MARKERS: &[&str] = &[
        "error: No profiles for '",
        "error: No signing certificate ",
        "error: Automatic signing is disabled",
        "error: Signing for \"",
        "requires a provisioning profile",
        "doesn't include signing certificate",
        "Code Signing Error:",
    ];
    SIGNING_ERROR_MARKERS.iter().any(|m| log.contains(m))
        || (log.contains("Provisioning profile \"")
            && (log.contains("doesn't match")
                || log.contains("doesn't support")
                || log.contains("cannot be used")
                || log.contains("has expired")))
}

pub(super) fn should_retry_unsigned_device_build(
    sdk: IosSdk,
    team_id: Option<&str>,
    team_id_explicit: bool,
    log: &str,
) -> bool {
    sdk == IosSdk::Device
        && team_id.is_some()
        && !team_id_explicit
        && is_xcode_code_signing_error(log)
}

pub(crate) fn finalize_ios_xcode_project(plan: &IosXcodeFinalizePlan) -> Result<()> {
    let xcode_dir = &plan.xcode_dir;
    let out_dir = &plan.out_dir;
    let sdk = plan.sdk;
    let mode = plan.mode;
    let config_name = plan.config_name;
    let product_name = &plan.product_name;
    let deployment_target = &plan.deployment_target;
    let podfile_path = xcode_dir.join("Podfile");

    if podfile_path.is_file() {
        let pbxproj_path = xcode_dir.join("Unity-iPhone.xcodeproj/project.pbxproj");
        let pbxproj = fs::read_to_string(&pbxproj_path).unwrap_or_default();
        let podfile_raw = fs::read_to_string(&podfile_path)?;
        if let Some(reconciled) = reconcile_postprocess_podfile(
            &podfile_raw,
            &pbxproj,
            deployment_target,
            plan.staged_local_pods.as_ref(),
        ) {
            let merged_target = !pbxproj_has_native_target(&pbxproj, "UnityFramework")
                && podfile_raw.contains("UnityFramework")
                && !reconciled.contains("UnityFramework");
            write_str_if_changed(&podfile_path, &reconciled)?;
            if merged_target {
                println!(
                    "Reconciled postprocess Podfile target 'UnityFramework' -> 'Unity-iPhone' (single-target Xcode project)"
                );
            } else {
                println!("Restored staged LocalPods paths in postprocess Podfile");
            }
        }
    }

    let current_podfile_fingerprint =
        compute_podfile_fingerprint(xcode_dir, deployment_target, sdk)?;
    let mut final_output_state = plan.next_output_state.clone();
    final_output_state.podfile_fingerprint = current_podfile_fingerprint.clone();

    let mut postprocess_exports: BTreeMap<String, SimExportKind> = BTreeMap::new();
    let mut postprocess_stubbed: BTreeMap<String, SimExportKind> = BTreeMap::new();
    let mut skipped_postprocess_count = 0usize;
    if mode == IosBuildMode::FullMacOsBuild {
        let skipped_postprocess = sanitize_postprocess_pbxproj(xcode_dir, sdk)?;
        if sdk == IosSdk::Simulator {
            skipped_postprocess_count = skipped_postprocess.len();
            if !skipped_postprocess.is_empty() {
                for bin in &skipped_postprocess {
                    extract_defined_sim_exports_from_binary(bin, &mut postprocess_exports);
                }
                let managed_lib = xcode_dir.join("Libraries/libunbound_managed.a");
                if let Ok(needed) = undefined_c_exports_in_managed_lib(&managed_lib) {
                    for c_name in needed {
                        let raw = format!("_{c_name}");
                        if let Some(&kind) = postprocess_exports.get(&raw) {
                            postprocess_stubbed.insert(raw, kind);
                        }
                    }
                }
                if !postprocess_stubbed.is_empty() {
                    let _ = write_sim_postprocess_stubs_mm(xcode_dir, &postprocess_stubbed)?;
                    println!(
                        "Pre-generated {} weak Simulator stub(s) for {} postprocess device-only binary(ies)",
                        postprocess_stubbed.len(),
                        skipped_postprocess_count
                    );
                }
            }
        }
        let pbxproj_path = xcode_dir.join("Unity-iPhone.xcodeproj/project.pbxproj");
        if let Ok(pbx_after_sanitize) = fs::read_to_string(&pbxproj_path)
            && pbxproj_has_all_load(&pbx_after_sanitize)
        {
            let _ = deduplicate_staged_plugin_archives_for_all_load(xcode_dir)?;
        }
    }

    // 7. CocoaPods install (`--pod-install`, or auto-detected on macOS when `Podfile` + `pod` CLI exist).
    let pbxproj_path = xcode_dir.join("Unity-iPhone.xcodeproj/project.pbxproj");
    let should_run_pods = podfile_path.is_file() && plan.wants_pod_install;
    let pbxproj_still_integrated = plan.preserved_integrated_pbxproj
        && plan
            .prev_integrated_pbxproj_blake3
            .as_deref()
            .is_some_and(|expected| {
                blake3_file_hex(&pbxproj_path).ok().as_deref() == Some(expected)
            });
    let pods_up_to_date = !plan.clean
        && pbxproj_still_integrated
        && current_podfile_fingerprint.is_some()
        && plan.prev_podfile_fingerprint == current_podfile_fingerprint
        && xcode_dir.join("Pods").is_dir()
        && xcode_dir.join("Unity-iPhone.xcworkspace").is_dir()
        && xcode_dir.join("Podfile.lock").is_file();
    let mut use_workspace = false;
    if should_run_pods && pods_up_to_date {
        use_workspace = true;
        final_output_state.integrated_pbxproj_blake3 = plan.prev_integrated_pbxproj_blake3.clone();
        println!("Reused up-to-date CocoaPods workspace (Podfile unchanged)");
    } else if should_run_pods {
        if let Some(pod_bin) = &plan.pod_bin {
            let stale_pods = xcode_dir.join("Pods");
            if stale_pods.is_dir() {
                let _ = fs::remove_dir_all(&stale_pods);
            }
            println!(
                "Running `pod install` ({}) in {}...",
                pod_bin.display(),
                xcode_dir.display()
            );
            let mut last_output = None;
            let max_attempts = 5u32;
            static POD_CURL_HOME_COUNTER: std::sync::atomic::AtomicU64 =
                std::sync::atomic::AtomicU64::new(0);
            struct TempDirGuard(Option<PathBuf>);
            impl Drop for TempDirGuard {
                fn drop(&mut self) {
                    if let Some(dir) = self.0.take() {
                        let _ = fs::remove_dir_all(dir);
                    }
                }
            }
            let curl_home_seq =
                POD_CURL_HOME_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let http1_curl_home = std::env::temp_dir().join(format!(
                "unbound-pod-curl-{}-{curl_home_seq}",
                std::process::id()
            ));
            let mut curl_home_guard = TempDirGuard(None);
            let mut created_curl_home = false;
            let caller_set_curl_home = std::env::var_os("CURL_HOME").is_some();
            for attempt in 1..=max_attempts {
                let mut pod_cmd = Command::new(pod_bin);
                pod_cmd
                    .arg("install")
                    .current_dir(xcode_dir)
                    .env("LANG", "en_US.UTF-8")
                    .env("LC_ALL", "en_US.UTF-8");
                // After an HTTP/2 mid-transfer drop, fall back to HTTP/1.1 via a temporary
                // `.curlrc` when the caller did not specify a custom `CURL_HOME`.
                if attempt >= 2 && !caller_set_curl_home {
                    if !created_curl_home && fs::create_dir_all(&http1_curl_home).is_ok() {
                        curl_home_guard.0 = Some(http1_curl_home.clone());
                        if fs::write(http1_curl_home.join(".curlrc"), "http1.1\n").is_ok() {
                            created_curl_home = true;
                        }
                    }
                    if created_curl_home {
                        pod_cmd.env("CURL_HOME", &http1_curl_home);
                    }
                }
                if let Some(pod_dir) = pod_bin.parent() {
                    let current_path = std::env::var_os("PATH").unwrap_or_default();
                    let mut paths: Vec<PathBuf> = std::env::split_paths(&current_path).collect();
                    if !paths.iter().any(|p| p == pod_dir) {
                        paths.insert(0, pod_dir.to_path_buf());
                        if let Ok(joined) = std::env::join_paths(&paths) {
                            pod_cmd.env("PATH", joined);
                        }
                    }
                }
                let output = pod_cmd.output().context("running `pod install`")?;
                if output.status.success() {
                    last_output = Some(output);
                    break;
                }
                let combined = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                let transient_net = is_transient_pod_network_error(&combined);
                last_output = Some(output);
                if !transient_net || attempt == max_attempts {
                    break;
                }
                if caller_set_curl_home {
                    println!(
                        "`pod install` hit transient network transfer drop (attempt {attempt}/{max_attempts}); retrying..."
                    );
                } else {
                    println!(
                        "`pod install` hit transient network transfer drop (attempt {attempt}/{max_attempts}); retrying with HTTP/1.1..."
                    );
                }
                std::thread::sleep(std::time::Duration::from_secs(u64::from(attempt) * 2));
            }
            drop(curl_home_guard);
            let output = last_output.expect("pod install ran at least once");
            if !output.status.success() {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let stderr = String::from_utf8_lossy(&output.stderr);
                bail!(
                    "`pod install` exited with status {}:\n{}\n{}",
                    output.status,
                    tail_lines(&stdout, 40),
                    tail_lines(&stderr, 40),
                );
            }
            if xcode_dir.join("Unity-iPhone.xcworkspace").is_dir() {
                use_workspace = true;
                final_output_state.integrated_pbxproj_blake3 = blake3_file_hex(&pbxproj_path).ok();
                println!("Generated Unity-iPhone.xcworkspace via CocoaPods");
            }
        } else if plan.pod_install_explicit {
            bail!("--pod-install requested, but `pod` (CocoaPods) was not found");
        }
    } else if xcode_dir.join("Unity-iPhone.xcworkspace").is_dir() && !plan.no_pod_install {
        use_workspace = true;
    }

    if mode == IosBuildMode::ExportXcodeProject {
        final_output_state.save(&plan.project_unbound_dir, out_dir)?;
        println!(
            "Exported portable iOS Xcode project at {} in {:.1}s",
            xcode_dir.display(),
            plan.start.elapsed().as_secs_f64()
        );
        if podfile_path.is_file() && !use_workspace {
            println!(
                "Next steps on macOS: run `pod install` in {} then open Unity-iPhone.xcworkspace in Xcode (or build with xcodebuild).",
                xcode_dir.display()
            );
        } else {
            println!(
                "Next steps on macOS: open {}/Unity-iPhone.xcodeproj in Xcode (or run xcodebuild).",
                xcode_dir.display()
            );
        }
        return Ok(());
    }

    if plan.no_xcodebuild {
        final_output_state.save(&plan.project_unbound_dir, out_dir)?;
        println!(
            "Generated iOS Xcode project at {} (skipped xcodebuild)",
            xcode_dir.display()
        );
        return Ok(());
    }

    // 8. Compile & link the iOS `.app` bundle via `xcodebuild`.
    let build_products_root = out_dir.join("BuildProducts");
    let obj_root = out_dir.join("BuildIntermediates");
    if plan.clean
        || plan
            .prev_product_name
            .as_deref()
            .is_some_and(|prev| prev != product_name)
    {
        remove_dir_if_exists(&out_dir.join("DerivedData"))?;
        remove_dir_if_exists(&build_products_root)?;
        remove_dir_if_exists(&obj_root)?;
    }

    let run_target_build = |proj_rel: &str,
                            target_name: &str,
                            force_unsigned: bool|
     -> std::result::Result<(), (anyhow::Error, String)> {
        let mut cmd = Command::new("xcodebuild");
        cmd.args([
            "-project",
            proj_rel,
            "-target",
            target_name,
            "-sdk",
            sdk.xcode_sdk_name(),
            "-configuration",
            config_name,
        ])
        .arg(format!("SYMROOT={}", build_products_root.display()))
        .arg(format!("OBJROOT={}", obj_root.display()))
        .args(["ARCHS=arm64", "ONLY_ACTIVE_ARCH=NO"]);
        if force_unsigned || sdk == IosSdk::Simulator || plan.team_id.is_none() {
            cmd.args([
                "CODE_SIGNING_ALLOWED=NO",
                "CODE_SIGNING_REQUIRED=NO",
                "CODE_SIGN_IDENTITY=",
            ]);
        }
        cmd.arg("build").current_dir(xcode_dir);
        let output = cmd
            .output()
            .context("running xcodebuild")
            .map_err(|e| (e, String::new()))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let full_log = format!("{stdout}\n{stderr}");
            let err = anyhow::anyhow!(
                "xcodebuild ({proj_rel} / {target_name}) failed ({}):\n{}\n{}",
                output.status,
                tail_lines(&stdout, 60),
                tail_lines(&stderr, 60)
            );
            return Err((err, full_log));
        }
        Ok(())
    };

    let mut pods_built = false;
    let mut workspace_missing_dest = false;
    let mut run_unity_app_build =
        |force_unsigned: bool| -> std::result::Result<PathBuf, (anyhow::Error, String)> {
            let mut resolved_products =
                build_products_root.join(sdk.build_products_subdir(config_name));
            if use_workspace && !workspace_missing_dest {
                let destination = match sdk {
                    IosSdk::Simulator => "generic/platform=iOS Simulator",
                    IosSdk::Device => "generic/platform=iOS",
                };
                let mut cmd = Command::new("xcodebuild");
                cmd.args([
                    "-workspace",
                    "Unity-iPhone.xcworkspace",
                    "-scheme",
                    "Unity-iPhone",
                    "-destination",
                    destination,
                    "-sdk",
                    sdk.xcode_sdk_name(),
                    "-configuration",
                    config_name,
                    "-derivedDataPath",
                ])
                .arg(out_dir.join("DerivedData"))
                .args(["ARCHS=arm64", "ONLY_ACTIVE_ARCH=NO"]);
                if force_unsigned || sdk == IosSdk::Simulator || plan.team_id.is_none() {
                    cmd.args([
                        "CODE_SIGNING_ALLOWED=NO",
                        "CODE_SIGNING_REQUIRED=NO",
                        "CODE_SIGN_IDENTITY=",
                    ]);
                }
                cmd.arg("build").current_dir(xcode_dir);

                println!(
                    "Invoking xcodebuild -workspace Unity-iPhone.xcworkspace ({}, {config_name})...",
                    sdk.xcode_sdk_name()
                );
                let output = cmd
                    .output()
                    .context("running xcodebuild -workspace")
                    .map_err(|e| (e, String::new()))?;
                if output.status.success() {
                    resolved_products = out_dir
                        .join("DerivedData/Build/Products")
                        .join(sdk.build_products_subdir(config_name));
                } else {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    let stdout = String::from_utf8_lossy(&output.stdout);
                    let missing_dest = output.status.code() == Some(70)
                        && (stderr.contains("Unable to find a destination")
                            || stderr.contains("Found no destinations"));
                    if missing_dest && xcode_dir.join("Pods/Pods.xcodeproj").is_dir() {
                        workspace_missing_dest = true;
                        if !pods_built {
                            println!(
                                "Xcode scheme destination unavailable for this SDK runtime; building Pods-Unity-iPhone + Unity-iPhone targets directly..."
                            );
                            run_target_build(
                                "Pods/Pods.xcodeproj",
                                "Pods-Unity-iPhone",
                                force_unsigned,
                            )?;
                            pods_built = true;
                        }
                        run_target_build("Unity-iPhone.xcodeproj", "Unity-iPhone", force_unsigned)?;
                    } else {
                        let full_log = format!("{stdout}\n{stderr}");
                        let err = anyhow::anyhow!(
                            "xcodebuild failed ({}):\n{}\n{}",
                            output.status,
                            tail_lines(&stdout, 60),
                            tail_lines(&stderr, 60)
                        );
                        return Err((err, full_log));
                    }
                }
            } else if use_workspace && workspace_missing_dest {
                if !pods_built && xcode_dir.join("Pods/Pods.xcodeproj").is_dir() {
                    run_target_build("Pods/Pods.xcodeproj", "Pods-Unity-iPhone", force_unsigned)?;
                    pods_built = true;
                }
                run_target_build("Unity-iPhone.xcodeproj", "Unity-iPhone", force_unsigned)?;
            } else {
                println!(
                    "Invoking xcodebuild ({}, {config_name})...",
                    sdk.xcode_sdk_name()
                );
                run_target_build("Unity-iPhone.xcodeproj", "Unity-iPhone", force_unsigned)?;
            }
            Ok(resolved_products)
        };

    let products_dir = match run_unity_app_build(false) {
        Ok(dir) => dir,
        Err((err, full_log)) => {
            if should_retry_unsigned_device_build(
                sdk,
                plan.team_id.as_deref(),
                plan.team_id_explicit,
                &full_log,
            ) {
                eprintln!(
                    "Warning: iOS code signing failed for project team '{}' (no matching signing certificate/provisioning profile on this host); retrying unsigned device build (CODE_SIGNING_ALLOWED=NO). Pass --team-id <TEAM> to require signed device builds.",
                    plan.team_id.as_deref().unwrap_or("<project>")
                );
                run_unity_app_build(true).map_err(|(retry_err, _)| retry_err)?
            } else {
                let undefs = if sdk == IosSdk::Simulator && !postprocess_exports.is_empty() {
                    parse_ld_undefined_symbols(&full_log)
                } else {
                    BTreeSet::new()
                };
                if !undefs.is_empty() && undefs.iter().all(|s| postprocess_exports.contains_key(s))
                {
                    let mut newly_added = 0usize;
                    for sym in &undefs {
                        if let Some(&kind) = postprocess_exports.get(sym)
                            && postprocess_stubbed.insert(sym.clone(), kind).is_none()
                        {
                            newly_added += 1;
                        }
                    }
                    if newly_added > 0 {
                        let _ = write_sim_postprocess_stubs_mm(xcode_dir, &postprocess_stubbed)?;
                        println!(
                            "Generated {} weak Simulator stub(s) for {} postprocess device-only binary(ies); relinking...",
                            postprocess_stubbed.len(),
                            skipped_postprocess_count
                        );
                        run_unity_app_build(false).map_err(|(retry_err, _)| retry_err)?
                    } else {
                        return Err(err);
                    }
                } else {
                    return Err(err);
                }
            }
        }
    };
    let built_app = products_dir.join(format!("{product_name}.app"));
    let built_app = if built_app.is_dir() {
        built_app
    } else {
        let fallback = products_dir.join("Unity-iPhone.app");
        if fallback.is_dir() {
            fallback
        } else {
            bail!(
                "xcodebuild succeeded, but expected .app bundle was not found at {}",
                built_app.display()
            );
        }
    };

    let final_app = out_dir.join(
        built_app
            .file_name()
            .unwrap_or_else(|| std::ffi::OsStr::new("Unity-iPhone.app")),
    );
    sync_dir_exact(&built_app, &final_app, false)?;
    let app_size = dir_size(&final_app)?;
    println!(
        "Built iOS app bundle: {} ({:.2} MiB) in {:.1}s",
        final_app.display(),
        app_size as f64 / (1024.0 * 1024.0),
        plan.start.elapsed().as_secs_f64()
    );

    // 9. Optional `.ipa` archive (`Payload/<App>.app`).
    if let Some(ipa_path) = &plan.ipa_out_path {
        package_ipa(&final_app, ipa_path)?;
        let ipa_size = fs::metadata(ipa_path)?.len();
        println!(
            "Packaged iOS .ipa: {} ({:.2} MiB)",
            ipa_path.display(),
            ipa_size as f64 / (1024.0 * 1024.0)
        );
    }

    final_output_state.save(&plan.project_unbound_dir, out_dir)?;
    Ok(())
}

/// Materializes native iOS static libraries (`libunbound_ios.a`, NativeAOT managed static
/// libraries, and static PhysX 4.1) inside a previously exported Xcode project directory on macOS.
/// Invoked automatically by `Scripts/build_unbound_ios_libs.sh` during Xcode builds or directly via
/// `unbound build ios --build-exported-libs <xcode_dir>`.
pub fn build_exported_ios_libs(args: &IosExportedLibsArgs) -> Result<()> {
    let host_os = crate::targets::current_host_os();
    if host_os != "macos" {
        bail!(
            "`unbound build ios --build-exported-libs` requires a macOS host with Xcode installed \
             (current host: {host_os})."
        );
    }
    let xcode_dir = fs::canonicalize(&args.xcode_dir).with_context(|| {
        format!(
            "opening exported Xcode project directory at {}",
            args.xcode_dir.display()
        )
    })?;
    let manifest_path = xcode_dir.join("UnboundManaged/export-manifest.json");
    if !manifest_path.is_file() {
        bail!(
            "Missing {} — '{}' does not appear to be an Unbound exported iOS Xcode project.",
            manifest_path.display(),
            xcode_dir.display()
        );
    }
    let manifest_text = fs::read_to_string(&manifest_path)
        .with_context(|| format!("reading {}", manifest_path.display()))?;
    let manifest: IosExportManifest = serde_json::from_str(&manifest_text)
        .with_context(|| format!("parsing {}", manifest_path.display()))?;

    let sdk = if args.device {
        IosSdk::Device
    } else if args.simulator {
        IosSdk::Simulator
    } else if manifest.sdk.eq_ignore_ascii_case("iphonesimulator") {
        IosSdk::Simulator
    } else {
        IosSdk::Device
    };
    let release = args
        .release
        .unwrap_or_else(|| !manifest.configuration.eq_ignore_ascii_case("Debug"));
    let config_name = if release { "Release" } else { "Debug" };

    let toolchain = IosToolchain::discover(sdk)?;
    println!(
        "Materializing Unbound iOS static libraries ({}, {config_name}) for '{}' in {}...",
        sdk.xcode_sdk_name(),
        manifest.product_name,
        xcode_dir.display()
    );

    let libs_dir = xcode_dir.join("Libraries");
    fs::create_dir_all(&libs_dir)?;
    if args.clean {
        clear_stale_exported_ios_libs(&libs_dir)?;
        remove_dir_if_exists(&xcode_dir.join("UnboundManaged/ios-host-build"))?;
    }

    let resolve_opts = crate::modules::MobileResolveOptions {
        override_dir: args.playback_engine_dir.clone(),
        ..Default::default()
    };
    let ios_template = crate::modules::resolve_ios_playback_engine(&resolve_opts, sdk)?;

    let tpl_had_physx = if let Some(ref template) = ios_template {
        println!(
            "Using precompiled iOS PlaybackEngine ({}, source={:?}, path={})",
            template.version,
            template.source,
            template.root.display()
        );
        let (lib_size, had_physx) = stage_ios_native_libs_from_template(template, sdk, &libs_dir)?;
        println!(
            "Staged precompiled libunbound_ios.a ({}, {:.2} MiB)",
            sdk.xcode_sdk_name(),
            lib_size as f64 / (1024.0 * 1024.0)
        );
        had_physx
    } else {
        let staticlib = build_unbound_ios_staticlib(&toolchain, sdk, release)?;
        let dest_lib = libs_dir.join("libunbound_ios.a");
        copy_file_if_changed(&staticlib, &dest_lib).with_context(|| {
            format!("copying {} to {}", staticlib.display(), dest_lib.display())
        })?;
        let lib_size = fs::metadata(&dest_lib)?.len();
        println!(
            "Built libunbound_ios.a ({}, {:.2} MiB)",
            sdk.rust_target(),
            lib_size as f64 / (1024.0 * 1024.0)
        );
        false
    };

    if manifest.has_managed_aot {
        let props_path = xcode_dir.join("UnboundManaged/ios_game.props");
        if !props_path.is_file() {
            bail!(
                "Missing {} required to build NativeAOT managed static libraries.",
                props_path.display()
            );
        }
        let managed_aot = publish_unbound_ios_host_from_props(
            &toolchain,
            sdk,
            release,
            &props_path,
            &libs_dir,
            ios_template.as_ref(),
            args.clean,
        )?;
        println!(
            "Built NativeAOT managed runtime ({}, libunbound_managed.a={:.2} MiB, bootstrap={:.1} KiB)",
            sdk.dotnet_rid(),
            managed_aot.managed_lib_bytes as f64 / (1024.0 * 1024.0),
            managed_aot.bootstrap_lib_bytes as f64 / 1024.0,
        );
        if sdk == IosSdk::Simulator {
            materialize_sim_skipped_stubs_for_export(
                &xcode_dir,
                &libs_dir.join("libunbound_managed.a"),
            )?;
        } else if xcode_dir.join(SIM_SKIPPED_STUBS_REL_PATH).is_file() {
            // Never keep Simulator weak stubs populated when rebuilding for a physical device.
            write_sim_skipped_stubs_c(&xcode_dir, &BTreeSet::new())?;
        }
    }

    if manifest.has_physx && !tpl_had_physx {
        let repo_root = find_unbound_repo_root()?;
        stage_ios_physx(
            &repo_root,
            &toolchain,
            sdk,
            &manifest.deployment_target,
            &libs_dir,
        )?;
    }

    write_str_if_changed(
        &libs_dir.join(".unbound_sdk_stamp"),
        &format!("{}|{config_name}\n", sdk.xcode_sdk_name()),
    )?;
    Ok(())
}

/// Strips Xcode Run Script build phase SDK/toolchain/MSBuild-colliding variables from host-invoked
/// `cargo` / `dotnet` subprocesses. Xcode's `PhaseScriptExecution` exports hundreds of build
/// settings into the environment (including `SDKROOT` and `TARGETNAME`, which MSBuild imports
/// case-insensitively as `$(TargetName)`), so when running inside an Xcode build phase we rebuild
/// a clean host environment from an allow-list of system, Rust, .NET, proxy, and Unbound variables.
pub(super) const XCODE_PHASE_ENV_VARS_TO_CLEAR: &[&str] = &[
    "SDKROOT",
    "IPHONEOS_DEPLOYMENT_TARGET",
    "MACOSX_DEPLOYMENT_TARGET",
    "PLATFORM_NAME",
    "TARGETNAME",
    "TARGET_NAME",
    "ARCHS",
    "VALID_ARCHS",
    "CC",
    "CXX",
    "CFLAGS",
    "CXXFLAGS",
    "LDFLAGS",
];

pub(super) fn is_preserved_host_env_var(key: &str) -> bool {
    matches!(
        key,
        "PATH"
            | "HOME"
            | "USER"
            | "LOGNAME"
            | "SHELL"
            | "TMPDIR"
            | "TERM"
            | "TZ"
            | "LANG"
            | "DEVELOPER_DIR"
            | "SSH_AUTH_SOCK"
            | "RUSTFLAGS"
            | "RUST_LOG"
            | "RUST_BACKTRACE"
            | "HTTP_PROXY"
            | "HTTPS_PROXY"
            | "ALL_PROXY"
            | "NO_PROXY"
            | "http_proxy"
            | "https_proxy"
            | "all_proxy"
            | "no_proxy"
            | "SSL_CERT_FILE"
            | "SSL_CERT_DIR"
            | "REQUESTS_CA_BUNDLE"
            | "CURL_CA_BUNDLE"
            | "MSBuildEnableWorkloadResolver"
    ) || key.starts_with("LC_")
        || key.starts_with("XDG_")
        || key.starts_with("CARGO_")
        || key.starts_with("RUSTUP_")
        || key.starts_with("RUSTC")
        || key.starts_with("DOTNET_")
        || key.starts_with("NUGET_")
        || key.starts_with("MSBUILDSDKRESOLVER_")
        || key.starts_with("UNBOUND_")
        || key.starts_with("FORGE_")
        || key.starts_with("KACHE_")
        || key.starts_with("SCCACHE_")
}

pub(super) fn clear_xcode_phase_env(cmd: &mut Command) {
    clear_xcode_phase_env_from(cmd, std::env::vars_os());
}

pub(super) fn clear_xcode_phase_env_from<I>(cmd: &mut Command, parent_env: I)
where
    I: IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
{
    let vars: Vec<(std::ffi::OsString, std::ffi::OsString)> = parent_env.into_iter().collect();
    let in_xcode_phase = vars.iter().any(|(k, _)| {
        let k = k.to_string_lossy();
        k == "XCODE_VERSION_ACTUAL" || k == "TARGETNAME" || k == "XCODE_PRODUCT_BUILD_VERSION"
    });
    if in_xcode_phase {
        cmd.env_clear();
        for (k, v) in vars {
            if is_preserved_host_env_var(&k.to_string_lossy()) {
                cmd.env(k, v);
            }
        }
    } else {
        for key in XCODE_PHASE_ENV_VARS_TO_CLEAR {
            cmd.env_remove(key);
        }
    }
}

/// Stages precompiled `libunbound_ios.a` (and optional `libunbound_physx.a`) from an iOS
/// PlaybackEngine template into `libs_dir` without invoking Rust or C++ compilers.
pub(crate) fn stage_ios_native_libs_from_template(
    template: &crate::modules::IosPlaybackTemplate,
    sdk: IosSdk,
    libs_dir: &Path,
) -> Result<(u64, bool)> {
    let src_ios = template.libunbound_ios_a(sdk);
    if !src_ios.is_file() {
        bail!(
            "iOS PlaybackEngine template {} is missing {}",
            template.root.display(),
            src_ios.display()
        );
    }
    fs::create_dir_all(libs_dir)?;
    let dest_ios = libs_dir.join("libunbound_ios.a");
    copy_file_if_changed(&src_ios, &dest_ios)
        .with_context(|| format!("copying {} to {}", src_ios.display(), dest_ios.display()))?;
    let ios_bytes = fs::metadata(&dest_ios)?.len();

    let mut had_physx = false;
    if let Some(src_physx) = template.libunbound_physx_a(sdk) {
        let dest_physx = libs_dir.join("libunbound_physx.a");
        copy_file_if_changed(&src_physx, &dest_physx).with_context(|| {
            format!(
                "copying {} to {}",
                src_physx.display(),
                dest_physx.display()
            )
        })?;
        had_physx = true;
    }

    Ok((ios_bytes, had_physx))
}

pub(super) fn build_unbound_ios_staticlib(
    toolchain: &IosToolchain,
    sdk: IosSdk,
    release: bool,
) -> Result<PathBuf> {
    let cargo_bin = toolchain.cargo_bin.as_ref().ok_or_else(|| {
        anyhow::anyhow!(
            "Rust `cargo` is required to compile libunbound_ios.a from source, but was not found. \
             Install the precompiled iOS PlaybackEngine (`unbound modules install ios`) or install Rust."
        )
    })?;
    let repo_root = find_unbound_repo_root()?;
    let target = sdk.rust_target();
    let profile = if release { "ios-release" } else { "dev" };
    let profile_dir = if release { "ios-release" } else { "debug" };

    println!("Cross-compiling crates/unbound-ios for {target} (profile={profile})...");
    let mut cmd = Command::new(cargo_bin);
    cmd.current_dir(&repo_root)
        .arg("build")
        .arg("--manifest-path")
        .arg(repo_root.join("Cargo.toml"))
        .args(["-p", "unbound-ios", "--target", target, "--locked"]);
    clear_xcode_phase_env(&mut cmd);
    if release {
        cmd.args(["--profile", "ios-release"]);
    }

    let status = cmd
        .status()
        .with_context(|| format!("running cargo build for {target}"))?;
    if !status.success() {
        bail!("cargo build -p unbound-ios --target {target} failed with {status}");
    }

    let target_root = std::env::var_os("CARGO_TARGET_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .map(|td| {
            if td.is_absolute() {
                td
            } else {
                repo_root.join(td)
            }
        })
        .unwrap_or_else(|| repo_root.join("target"));
    let lib = target_root
        .join(target)
        .join(profile_dir)
        .join("libunbound_ios.a");
    if !lib.is_file() {
        bail!(
            "cargo build succeeded, but {} was not produced",
            lib.display()
        );
    }
    Ok(lib)
}

pub(super) fn find_unbound_repo_root() -> Result<PathBuf> {
    let env_override = std::env::var_os("UNBOUND_REPO_ROOT")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    find_unbound_repo_root_with_override(env_override)
}

pub(super) fn find_unbound_repo_root_with_override(
    env_override: Option<PathBuf>,
) -> Result<PathBuf> {
    if let Some(root) = env_override
        && root.join("crates/unbound-ios/Cargo.toml").is_file()
    {
        return Ok(root);
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    if let Some(root) = manifest_dir.parent().and_then(Path::parent)
        && root.join("crates/unbound-ios/Cargo.toml").is_file()
    {
        return Ok(root.to_path_buf());
    }
    let cwd = std::env::current_dir()?;
    if cwd.join("crates/unbound-ios/Cargo.toml").is_file() {
        return Ok(cwd);
    }
    bail!(
        "could not locate Unbound workspace containing crates/unbound-ios/Cargo.toml \
         (set UNBOUND_REPO_ROOT=/path/to/unbound)"
    );
}

/// Removes stale Unbound-generated static archives and SDK stamps from `Libraries/` during
/// `--export-xcode` re-exports so Xcode never silently links outdated C# AOT libraries.
pub(super) fn clear_stale_exported_ios_libs(libs_dir: &Path) -> Result<()> {
    for file_name in [
        "libunbound_ios.a",
        "libunbound_managed.a",
        "libunbound_managed_bootstrap.a",
        "libunbound_physx.a",
        ".unbound_sdk_stamp",
    ] {
        let path = libs_dir.join(file_name);
        if path.is_file() {
            fs::remove_file(&path)
                .with_context(|| format!("removing stale exported library {}", path.display()))?;
        }
    }
    Ok(())
}

// =============================================================================
// Packaging & General Helpers
// =============================================================================

pub(super) fn package_ipa(app_dir: &Path, ipa_path: &Path) -> Result<()> {
    if let Some(parent) = ipa_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = fs::File::create(ipa_path)?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let app_name = app_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Unity-iPhone.app");

    for entry in WalkDir::new(app_dir).into_iter().filter_map(|e| e.ok()) {
        let path = entry.path();
        let Ok(rel) = path.strip_prefix(app_dir) else {
            continue;
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        let zip_path = format!(
            "Payload/{app_name}/{}",
            rel.to_string_lossy().replace('\\', "/")
        );
        if entry.file_type().is_dir() {
            zip.add_directory(format!("{zip_path}/"), options)?;
        } else if entry.file_type().is_file() {
            #[cfg(unix)]
            let file_opts = {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(path)?.permissions().mode();
                options.unix_permissions(mode)
            };
            #[cfg(not(unix))]
            let file_opts = options;
            zip.start_file(&zip_path, file_opts)?;
            let bytes = fs::read(path)?;
            zip.write_all(&bytes)?;
        }
    }
    zip.finish()?;
    Ok(())
}
