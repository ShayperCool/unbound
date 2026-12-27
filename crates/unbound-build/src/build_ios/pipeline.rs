use super::aot::*;
use super::finalize::*;
use super::physx::*;
use super::plugins::*;
use super::pods::*;
use super::resources::*;
use super::scripts::*;
use super::xcode_project::*;
use super::*;
use crate::ios_incremental::{
    IOS_INCREMENTAL_FORMAT_VERSION, IosOutputState, copy_file_if_changed, ios_build_root,
    ios_cache_root, prune_directory_to_expected, remove_dir_if_exists, remove_file_if_exists,
    sync_dir_into_expected, wipe_ios_build_caches, write_str_if_changed,
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;
use unbound_project::Project;

// =============================================================================
// Main `unbound build ios` Orchestrator
// =============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IosScriptEntry {
    pub assembly: String,
    pub namespace: String,
    pub class_name: String,
    pub execution_order: i32,
}

#[derive(Debug, Serialize)]
pub(super) struct IosRuntimeManifest {
    pub(super) product_name: String,
    pub(super) company_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) cloud_project_id: String,
    pub(super) bundle_identifier: String,
    pub(super) version_name: String,
    pub(super) build_number: String,
    pub(super) unity_version: String,
    pub(super) deployment_target: String,
    pub(super) clear_color: [f32; 4],
    pub(super) orientation: String,
    pub(super) scenes: Vec<String>,
    pub(super) managed_assemblies: Vec<String>,
    pub(super) root_assemblies: Vec<String>,
    pub(super) script_map: BTreeMap<String, IosScriptEntry>,
    pub(super) plugin_dll_guids: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) assembly_references: BTreeMap<String, Vec<String>>,
    pub(super) native_plugins: Vec<String>,
    pub(super) asset_index: String,
    pub(super) resources_index: String,
}

pub fn build_ios(args: &IosBuildArgs) -> Result<()> {
    build_ios_with_runtime(
        args,
        crate::execute_method::RuntimeHandle::Owned(None),
        false,
    )
}

/// Deferred CocoaPods + `xcodebuild` + `.app`/`.ipa` finalization state returned by
/// [`generate_ios_xcode_project`] so `BuildPipeline.BuildPlayer(BuildTarget.iOS)` callers can
/// complete custom post-build Xcode/Info.plist/Podfile mutations before `pod install` and
/// `xcodebuild` compile the `.app`.
pub(crate) struct IosXcodeFinalizePlan {
    pub(crate) xcode_dir: PathBuf,
    pub(crate) out_dir: PathBuf,
    pub(crate) project_unbound_dir: PathBuf,
    pub(crate) ipa_out_path: Option<PathBuf>,
    pub(crate) sdk: IosSdk,
    pub(crate) mode: IosBuildMode,
    pub(crate) config_name: &'static str,
    pub(crate) product_name: String,
    pub(crate) prev_product_name: Option<String>,
    pub(crate) deployment_target: String,
    pub(crate) team_id: Option<String>,
    pub(crate) team_id_explicit: bool,
    pub(crate) staged_local_pods: Option<BTreeMap<String, String>>,
    pub(crate) wants_pod_install: bool,
    pub(crate) pod_install_explicit: bool,
    pub(crate) no_pod_install: bool,
    pub(crate) no_xcodebuild: bool,
    pub(crate) pod_bin: Option<PathBuf>,
    pub(crate) clean: bool,
    pub(crate) prev_podfile_fingerprint: Option<String>,
    pub(crate) prev_integrated_pbxproj_blake3: Option<String>,
    pub(crate) preserved_integrated_pbxproj: bool,
    pub(crate) next_output_state: IosOutputState,
    pub(crate) start: Instant,
}

pub(crate) fn build_ios_with_runtime(
    args: &IosBuildArgs,
    managed_runtime: crate::execute_method::RuntimeHandle<'_>,
    from_build_pipeline: bool,
) -> Result<()> {
    if let Some(plan) = generate_ios_xcode_project(args, managed_runtime, from_build_pipeline)? {
        finalize_ios_xcode_project(&plan)?;
    }
    Ok(())
}

pub(crate) fn generate_ios_xcode_project(
    args: &IosBuildArgs,
    mut managed_runtime: crate::execute_method::RuntimeHandle<'_>,
    from_build_pipeline: bool,
) -> Result<Option<IosXcodeFinalizePlan>> {
    let start = Instant::now();
    let host_os = crate::targets::current_host_os();
    let mode = validate_ios_build_host(host_os, args)?;
    let sdk = resolve_sdk(args, mode);
    let config_name = if args.release { "Release" } else { "Debug" };

    let project_root = fs::canonicalize(&args.project)
        .with_context(|| format!("opening Unity project at {}", args.project.display()))?;
    let project = Project::open_with_options(
        &project_root,
        &unbound_project::OpenOptions {
            allow_unreplaced_unity: true,
            ..Default::default()
        },
    )?;
    crate::package_gate::enforce_strict_package_gate(&project)?;

    let mut _preloaded_native_api: Option<Box<unbound_runtime::native_api::NativeApi>> = None;
    let mut preloaded_callbacks: Option<crate::build_callbacks::PreparedBuildCallbacks> = None;

    // Check for registered BuildPlayerWindow handlers before running the standard build.
    if !from_build_pipeline
        && !args.no_build_player_handler
        && !args.no_build_callbacks
        && !(args.skip_scripts && !args.run_build_callbacks)
        && let crate::execute_method::RuntimeHandle::Owned(ref mut owned_slot) = managed_runtime
    {
        let overrides = crate::execute_method::BuildContextOverrides {
            default_out: Some(args.out.clone()),
            release: Some(args.release),
            bundle_id: args.bundle_id.clone(),
            skip_scripts: args.skip_scripts,
            no_build_callbacks: args.no_build_callbacks,
            run_build_callbacks: args.run_build_callbacks,
            simulator: args.simulator,
            device: args.device,
            ipa: args.ipa,
            deployment_target: args.deployment_target.clone(),
            team_id: args.team_id.clone(),
            export_xcode: args.export_xcode,
            no_xcodebuild: args.no_xcodebuild,
            pod_install: args.pod_install,
            no_pod_install: args.no_pod_install,
            ios_clean: args.clean,
            ..Default::default()
        };
        match crate::execute_method::try_run_build_player_handler(
            &project,
            "iOS",
            crate::execute_method::BUILD_TARGET_IOS,
            crate::execute_method::BUILD_TARGET_GROUP_IOS,
            &args.out,
            &args.scenes,
            !args.release,
            &args.extra_scripting_defines,
            overrides,
            owned_slot,
        )? {
            crate::execute_method::BuildHandlerCheck::Handled(_) => return Ok(None),
            crate::execute_method::BuildHandlerCheck::DomainPreparedWithoutHandler {
                preprocess_count,
                postprocess_count,
                native_api,
                ..
            } => {
                _preloaded_native_api = Some(native_api);
                preloaded_callbacks = Some(crate::build_callbacks::PreparedBuildCallbacks {
                    preprocess_count,
                    post_generate_gradle_count: 0,
                    postprocess_count,
                    excluded_plugins: Vec::new(),
                    editor_domain_loaded: true,
                });
            }
            crate::execute_method::BuildHandlerCheck::NotPresent => {}
        }
    }

    let product_name = if project.settings.product_name.trim().is_empty() {
        project_root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("UnboundApp")
            .to_string()
    } else {
        project.settings.product_name.trim().to_string()
    };
    let bundle_id = args
        .bundle_id
        .clone()
        .or_else(|| project.settings.identifier_for("iOS").map(str::to_string))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| sanitize_bundle_id(&project.settings.company_name, &product_name));
    let version_name = if project.settings.bundle_version.trim().is_empty() {
        "1.0.0".to_string()
    } else {
        project.settings.bundle_version.trim().to_string()
    };
    let build_number = if project.settings.ios_build_number.trim().is_empty() {
        "1".to_string()
    } else {
        project.settings.ios_build_number.trim().to_string()
    };
    let base_deployment_target = args.deployment_target.clone().unwrap_or_else(|| {
        if project.settings.ios_target_os_version.trim().is_empty() {
            "15.0".to_string()
        } else {
            project.settings.ios_target_os_version.trim().to_string()
        }
    });
    let explicit_team_id = args
        .team_id
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(ToString::to_string);
    let team_id_explicit = explicit_team_id.is_some();
    let team_id = explicit_team_id.or_else(|| {
        let t = project.settings.apple_developer_team_id.trim();
        (!t.is_empty()).then(|| t.to_string())
    });

    let (out_dir, ipa_out_path) = resolve_output_paths(&args.out, args.ipa, &product_name);
    crate::build_desktop::validate_output_not_inside_project_sources(&project_root, &out_dir)?;
    let xcode_dir = match mode {
        IosBuildMode::ExportXcodeProject => out_dir.clone(),
        IosBuildMode::FullMacOsBuild => out_dir.join("XcodeProject"),
    };
    let project_unbound_dir = project.unbound_dir();
    if args.clean {
        println!(
            "Clean iOS build requested (`--clean`): clearing iOS caches and output directories..."
        );
        wipe_ios_build_caches(&project_unbound_dir)?;
        remove_dir_if_exists(&xcode_dir)?;
        if mode == IosBuildMode::FullMacOsBuild {
            for sub in [
                "ManagedBuild",
                "ManagedAot",
                "DerivedData",
                "BuildProducts",
                "BuildIntermediates",
            ] {
                remove_dir_if_exists(&out_dir.join(sub))?;
            }
        }
    }
    fs::create_dir_all(&xcode_dir)?;
    let prev_output_state = if args.clean {
        None
    } else {
        IosOutputState::load(&project_unbound_dir, &out_dir)
    };

    let toolchain = match mode {
        IosBuildMode::FullMacOsBuild => {
            let tc = IosToolchain::discover(sdk)?;
            println!(
                "Building iOS ({}, {config_name}) for '{}' ({bundle_id}) using {} ({})",
                sdk.xcode_sdk_name(),
                product_name,
                tc.xcode_version,
                tc.sdk_path.display()
            );
            Some(tc)
        }
        IosBuildMode::ExportXcodeProject => {
            println!(
                "Exporting portable iOS Xcode project ({}, {config_name}) for '{}' ({bundle_id}) on {host_os}...",
                sdk.xcode_sdk_name(),
                product_name,
            );
            None
        }
    };

    // 1. Discover & invoke Editor Preprocess build callbacks (BuildTarget.iOS), running
    //    [InitializeOnLoad] / [InitializeOnLoadMethod] before preprocess hooks so SDKs that
    //    dynamically activate iOS native libraries via PluginImporter update .meta files prior to
    //    plugin scanning.
    let callbacks = if let Some(preloaded) = preloaded_callbacks {
        preloaded
    } else {
        prepare_ios_build_callbacks(&project, args, sdk, &mut managed_runtime)?
    };
    let mut editor_domain_prepared = callbacks.editor_domain_loaded
        || matches!(
            managed_runtime,
            crate::execute_method::RuntimeHandle::Shared(_)
        );
    let mut additional_streaming_assets = Vec::new();
    let mut excluded_plugins = callbacks.excluded_plugins.clone();
    let mut post_preprocess_preloaded_assets: Vec<(String, i64)> = Vec::new();
    if callbacks.has_preprocess() {
        let rt = managed_runtime.get_or_init()?;
        let pre = crate::build_callbacks::invoke_build_callbacks_detailed(
            rt,
            "preprocess",
            "iOS",
            Some(sdk.unity_sdk_version()),
            &xcode_dir,
            None,
            args.release,
            false,
            0,
            start.elapsed().as_secs_f64() * 1000.0,
            true,
        )?;
        println!("Ran {} iOS preprocess callback(s)", pre.invoked.len());
        additional_streaming_assets = pre.additional_streaming_assets;
        excluded_plugins = pre.excluded_plugins;
        post_preprocess_preloaded_assets = pre
            .preloaded_assets
            .into_iter()
            .map(|p| (p.guid, p.file_id))
            .collect();
    }

    // 2. Scan EDM4U `<iosPods>`, `Assets/Plugins/iOS/` + UPM native plugins, and `GoogleService-Info.plist`.
    let edm_ios = scan_edm4u_ios_pods_with_packages(&project_root, &project.packages)?;
    let deployment_target = edm_ios.effective_deployment_target(&base_deployment_target);
    let allow_bitcode_recompile = cfg!(target_os = "macos") && mode == IosBuildMode::FullMacOsBuild;
    let (mut ios_plugins, mut skipped_sim_archives) = scan_ios_plugins_with_skipped(
        &project_root,
        &project.packages,
        sdk,
        true,
        allow_bitcode_recompile,
        &excluded_plugins,
    )?;
    let excluded_plugin_count = filter_excluded_ios_plugins(&mut ios_plugins, &excluded_plugins);
    let ios_plugin_sources: Vec<PathBuf> =
        ios_plugins.iter().map(|p| p.source_path.clone()).collect();
    crate::package_gate::verify_player_outputs(&project, &ios_plugin_sources)?;
    if !excluded_plugins.is_empty() {
        println!(
            "Applied {} PluginImporter.SetIncludeInBuildDelegate exclusion(s) ({} post-filtered)",
            excluded_plugins.len(),
            excluded_plugin_count
        );
    }
    let google_service_plist = find_google_service_info_plist(&project_root);

    if !edm_ios.is_empty() {
        println!(
            "EDM4U iOS: {} pod(s) from {} *Dependencies.xml file(s)",
            edm_ios.pods.len(),
            edm_ios.source_files.len()
        );
    }
    if !ios_plugins.is_empty() {
        println!("iOS native plugins: {} item(s)", ios_plugins.len());
    }
    if let Some(gs) = &google_service_plist {
        println!("Firebase config: {}", gs.display());
    }

    // 3. Pack Data/unbound/ (scenes, assets, shaders, manifest) surgically so unchanged
    //    files keep their exact mtimes and stale outputs from removed assets are pruned.
    //    Compiled managed `.dll`s are staged outside `Data/` (`out_dir/ManagedBuild` on full
    //    macOS builds, or `xcode_dir/UnboundManaged/Assemblies` on portable Xcode exports)
    //    because NativeAOT compiles them into `libunbound_managed.a` and iOS never loads IL
    //    assemblies from disk.
    let data_dir = xcode_dir.join("Data");
    let unbound_data_dir = data_dir.join("unbound");
    let scenes_out_dir = unbound_data_dir.join("scenes");
    let managed_out_dir = match mode {
        IosBuildMode::ExportXcodeProject => xcode_dir.join("UnboundManaged/Assemblies"),
        IosBuildMode::FullMacOsBuild => out_dir.join("ManagedBuild"),
    };
    fs::create_dir_all(&scenes_out_dir)?;

    let (scene_paths, clear_color) = resolve_ios_scenes(&project, &args.scenes);
    let streaming_src = project_root.join("Assets/StreamingAssets");
    let raw_dst = data_dir.join("Raw");
    let mut expected_raw_files: BTreeSet<PathBuf> = BTreeSet::new();
    if streaming_src.is_dir() {
        sync_dir_into_expected(
            &streaming_src,
            &raw_dst,
            true,
            &mut expected_raw_files,
            &raw_dst,
        )?;
        let streaming_aa_ios = streaming_src.join("aa/iOS");
        if streaming_aa_ios.is_dir() {
            println!(
                "Packed Addressables iOS payload from {}",
                streaming_aa_ios.display()
            );
        }
    }
    let extra_ios_streaming = stage_additional_streaming_assets_incremental(
        &additional_streaming_assets,
        &raw_dst,
        &mut expected_raw_files,
    )?;
    if extra_ios_streaming > 0 {
        println!(
            "Packed {extra_ios_streaming} additional iOS StreamingAssets file(s) from build processors"
        );
    }
    // Pack Addressables iOS catalog/bundles if built under Unbound's Library or project Library.
    let aa_lib_candidates = [
        project_unbound_dir.join("Library/com.unity.addressables/aa/iOS"),
        project_root.join("Library/com.unity.addressables/aa/iOS"),
    ];
    for aa_lib_root in aa_lib_candidates {
        if aa_lib_root.is_dir() {
            if aa_lib_root.join("settings.json").is_file() {
                if !expected_raw_files.contains(Path::new("aa/settings.json")) {
                    let aa_dst = raw_dst.join("aa");
                    sync_dir_into_expected(
                        &aa_lib_root,
                        &aa_dst,
                        true,
                        &mut expected_raw_files,
                        &raw_dst,
                    )?;
                    println!(
                        "Packed Addressables iOS payload from {}",
                        aa_lib_root.display()
                    );
                }
                break;
            } else {
                if !expected_raw_files
                    .iter()
                    .any(|p| p.starts_with(Path::new("aa/iOS")))
                {
                    let aa_dst = raw_dst.join("aa/iOS");
                    sync_dir_into_expected(
                        &aa_lib_root,
                        &aa_dst,
                        true,
                        &mut expected_raw_files,
                        &raw_dst,
                    )?;
                    println!(
                        "Packed Addressables iOS payload from {}",
                        aa_lib_root.display()
                    );
                }
                break;
            }
        }
    }
    prune_directory_to_expected(&raw_dst, &expected_raw_files, true)?;

    let (asset_summary, mut res_index) = if !args.skip_scripts {
        struct PipelineIosEditorHooks<'a, 'rt> {
            project: &'a Project,
            ios_sdk: String,
            defer_initialize_on_load: bool,
            validate_fp: Option<String>,
            managed_runtime: &'a mut crate::execute_method::RuntimeHandle<'rt>,
            editor_domain_prepared: &'a mut bool,
        }
        impl crate::build_ios_assets::IosEditorBuildHooks for PipelineIosEditorHooks<'_, '_> {
            fn import_scripted(
                &mut self,
                reqs: &[crate::build_ios_assets::ScriptedIosAssetRequest],
            ) -> Result<BTreeMap<String, (i64, String)>> {
                if reqs.is_empty() {
                    return Ok(BTreeMap::new());
                }
                if !*self.editor_domain_prepared
                    && let crate::execute_method::RuntimeHandle::Owned(owned_slot) =
                        self.managed_runtime
                {
                    let prep = crate::build_callbacks::prepare_editor_build_callbacks(
                        self.project,
                        "iOS",
                        Some(self.ios_sdk.as_str()),
                        &[],
                        true,
                        false,
                        false,
                        owned_slot,
                    )?;
                    *self.editor_domain_prepared = prep.editor_domain_loaded;
                }
                let Some(runtime) = self
                    .managed_runtime
                    .as_ref()
                    .filter(|_| *self.editor_domain_prepared)
                else {
                    return Ok(BTreeMap::new());
                };
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct ImportedItem {
                    guid: String,
                    main_file_id: i64,
                    yaml: String,
                }
                #[derive(Deserialize)]
                struct Resp {
                    #[serde(default)]
                    assets: Vec<ImportedItem>,
                }
                let resp: Resp =
                    runtime.call("import-scripted-assets", &json!({ "assets": reqs }))?;
                let mut out = BTreeMap::new();
                for item in resp.assets {
                    out.insert(
                        item.guid.to_ascii_lowercase(),
                        (item.main_file_id, item.yaml),
                    );
                }
                if !out.is_empty() {
                    println!("Imported {} ScriptedImporter asset(s) for iOS", out.len());
                }
                Ok(out)
            }

            fn validate_scripts_fingerprint(&self) -> Option<&str> {
                self.validate_fp.as_deref()
            }

            fn validate_documents(
                &mut self,
                scratch_dir: &Path,
                candidates: &mut [crate::pack::validate::ValidationCandidate<'_>],
            ) -> Result<usize> {
                crate::pack::validate::validate_documents_batch(
                    self.project,
                    "iOS",
                    Some(self.ios_sdk.as_str()),
                    false,
                    self.defer_initialize_on_load,
                    self.validate_fp.as_deref(),
                    scratch_dir,
                    self.managed_runtime,
                    self.editor_domain_prepared,
                    candidates,
                )
            }
        }

        let validate_fp =
            crate::pack::validate::compute_on_validate_scripts_fingerprint(&project, "iOS");
        let mut hooks = PipelineIosEditorHooks {
            project: &project,
            ios_sdk: sdk.unity_sdk_version().to_string(),
            defer_initialize_on_load: args.no_build_callbacks,
            validate_fp,
            managed_runtime: &mut managed_runtime,
            editor_domain_prepared: &mut editor_domain_prepared,
        };
        crate::build_ios_assets::pack_ios_assets_incremental(
            &project,
            &unbound_data_dir,
            &args.scenes,
            &post_preprocess_preloaded_assets,
            Some(&mut hooks),
            false,
        )?
    } else {
        crate::build_ios_assets::pack_ios_assets_incremental(
            &project,
            &unbound_data_dir,
            &args.scenes,
            &post_preprocess_preloaded_assets,
            None,
            false,
        )?
    };
    let packed_scenes = finalize_packed_ios_scenes(&scene_paths, &scenes_out_dir)?;

    // Stage baked standalone built-in resources (`Resources/ui_default_theme.bin`: always includes
    // `GameSkin` from `unity default resources`, plus the UI Toolkit default theme when used) via a
    // scratch dir so an unchanged file keeps its mtime.
    let ui_theme_dest = data_dir.join("Resources/ui_default_theme.bin");
    let ui_stage_dir = ios_build_root(&project_unbound_dir).join("ui-theme-stage");
    let staged_theme = ui_stage_dir.join("Resources/ui_default_theme.bin");
    remove_file_if_exists(&staged_theme)?;
    let staged = crate::desktop_pack_helpers::stage_ui_default_theme_if_needed(
        &project,
        asset_summary.has_ui_toolkit_assets,
        &ui_stage_dir,
    )?;
    if staged && staged_theme.is_file() {
        copy_file_if_changed(&staged_theme, &ui_theme_dest)?;
    } else {
        remove_file_if_exists(&ui_theme_dest)?;
        prune_directory_to_expected(&data_dir.join("Resources"), &BTreeSet::new(), true)?;
    }
    println!(
        "Packed iOS assets: textures={} (ASTC={}, cache_hits={}, {:.1} KiB -> {:.1} KiB), models={} (cache_hits={}), materials={}, sprites={}, resources={}, docs={} (cache_hits={}), pruned={}",
        asset_summary.texture_count,
        asset_summary.astc_texture_count,
        asset_summary.texture_cache_hits,
        asset_summary.texture_raw_bytes as f64 / 1024.0,
        asset_summary.texture_packed_bytes as f64 / 1024.0,
        asset_summary.model_count,
        asset_summary.model_cache_hits,
        asset_summary.material_count,
        asset_summary.sprite_count,
        asset_summary.resource_count,
        asset_summary.packed_doc_count,
        asset_summary.doc_cache_hits,
        asset_summary.pruned_files,
    );
    let compiled_managed = if args.skip_scripts {
        prune_directory_to_expected(&managed_out_dir, &BTreeSet::new(), false)?;
        IosCompiledManaged::default()
    } else {
        compile_ios_scripts(
            &project,
            &managed_out_dir,
            &scene_paths,
            &asset_summary.reachable_guids,
            &asset_summary.serialize_reference_types,
            args.release,
            &args.extra_scripting_defines,
            args.clean,
            &mut managed_runtime,
        )?
    };

    let company_name = if project.settings.company_name.trim().is_empty() {
        "DefaultCompany".to_string()
    } else {
        project.settings.company_name.trim().to_string()
    };
    let manifest = IosRuntimeManifest {
        product_name: product_name.clone(),
        company_name,
        cloud_project_id: project.settings.cloud_project_id.clone(),
        bundle_identifier: bundle_id.clone(),
        version_name: version_name.clone(),
        build_number: build_number.clone(),
        unity_version: project.version.to_string(),
        deployment_target: deployment_target.clone(),
        clear_color,
        orientation: orientation_label(project.settings.default_orientation).to_string(),
        scenes: packed_scenes,
        managed_assemblies: compiled_managed.packed_paths.clone(),
        root_assemblies: if compiled_managed.initializer_assemblies.is_empty() {
            compiled_managed.root_assembly_names.clone()
        } else {
            compiled_managed.initializer_assemblies.clone()
        },
        script_map: compiled_managed.script_map.clone(),
        plugin_dll_guids: compiled_managed.plugin_dll_guids.clone(),
        assembly_references: compiled_managed.assembly_references.clone(),
        native_plugins: ios_plugins.iter().map(|p| p.rel_path.clone()).collect(),
        asset_index: "assets/index.json".to_string(),
        resources_index: "resources.json".to_string(),
    };
    write_str_if_changed(
        &unbound_data_dir.join("manifest.json"),
        &serde_json::to_string_pretty(&manifest)?,
    )?;

    let shader_stage_path =
        ios_build_root(&project_unbound_dir).join("shaders-stage/shaders.ushader");
    let shader_bundle_path = unbound_data_dir.join("shaders.ushader");
    let shader_summary = crate::shader_precompile::precompile_project_shaders(
        &project,
        &crate::shader_precompile::PrecompileTarget {
            target_name: "ios",
            device: unbound_graphics::GraphicsDevice::Metal,
            extra_shader_files: Vec::new(),
            reachable_files: None,
        },
        &shader_stage_path,
    )?;
    if shader_stage_path.is_file() {
        copy_file_if_changed(&shader_stage_path, &shader_bundle_path)?;
    } else {
        remove_file_if_exists(&shader_bundle_path)?;
    }
    println!(
        "Precompiled iOS shaders: shaders={}, variants={}, size={:.1} KiB{}",
        shader_summary.shader_count,
        shader_summary.variant_count,
        shader_summary.bundle_bytes as f64 / 1024.0,
        if shader_summary.from_cache {
            " (cached)"
        } else {
            ""
        }
    );
    crate::build_ios_assets::reconcile_ios_shader_bundle_in_memory(
        &mut res_index,
        &shader_bundle_path,
    )?;
    write_str_if_changed(
        &unbound_data_dir.join("resources.json"),
        &serde_json::to_string_pretty(&res_index)?,
    )?;

    // 4. Native iOS static libraries (`Libraries/libunbound_ios.a`, NativeAOT managed static
    //    libraries, and static PhysX 4.1) on macOS, OR portable staging of NativeAOT inputs +
    //    Xcode Run Script materialization on cross-OS Xcode project exports.
    let libs_dir = xcode_dir.join("Libraries");
    fs::create_dir_all(&libs_dir)?;
    let mut exported_managed_fingerprint: Option<String> = None;
    let (lib_size, has_managed_aot, has_physx) = match toolchain.as_ref() {
        Some(tc) => {
            let resolve_opts = crate::modules::MobileResolveOptions {
                override_dir: args.playback_engine_dir.clone(),
                ..Default::default()
            };
            let ios_template = crate::modules::resolve_ios_playback_engine(&resolve_opts, sdk)?;

            let (lib_size, tpl_had_physx) = if let Some(ref template) = ios_template {
                println!(
                    "Using precompiled iOS PlaybackEngine ({}, source={:?}, path={})",
                    template.version,
                    template.source,
                    template.root.display()
                );
                let (bytes, had_physx) =
                    stage_ios_native_libs_from_template(template, sdk, &libs_dir)?;
                println!(
                    "Staged precompiled libunbound_ios.a ({}, {:.2} MiB)",
                    sdk.xcode_sdk_name(),
                    bytes as f64 / (1024.0 * 1024.0)
                );
                (bytes, had_physx)
            } else {
                let staticlib = build_unbound_ios_staticlib(tc, sdk, args.release)?;
                let dest_lib = libs_dir.join("libunbound_ios.a");
                copy_file_if_changed(&staticlib, &dest_lib).with_context(|| {
                    format!("copying {} to {}", staticlib.display(), dest_lib.display())
                })?;
                let bytes = fs::metadata(&dest_lib)?.len();
                println!(
                    "Built libunbound_ios.a ({}, {:.2} MiB)",
                    sdk.rust_target(),
                    bytes as f64 / (1024.0 * 1024.0)
                );
                (bytes, false)
            };

            let has_managed_aot = if args.skip_scripts {
                remove_file_if_exists(&libs_dir.join("libunbound_managed.a"))?;
                remove_file_if_exists(&libs_dir.join("libunbound_managed_bootstrap.a"))?;
                false
            } else {
                let managed_aot = build_managed_ios_aot(
                    tc,
                    sdk,
                    args.release,
                    &out_dir,
                    &libs_dir,
                    &compiled_managed,
                    ios_template.as_ref(),
                    args.clean,
                )?;
                println!(
                    "Built NativeAOT managed runtime ({}, libunbound_managed.a={:.2} MiB, bootstrap={:.1} KiB)",
                    sdk.dotnet_rid(),
                    managed_aot.managed_lib_bytes as f64 / (1024.0 * 1024.0),
                    managed_aot.bootstrap_lib_bytes as f64 / 1024.0,
                );
                true
            };
            let has_physx = if has_managed_aot {
                if tpl_had_physx {
                    true
                } else {
                    let repo_root = find_unbound_repo_root()?;
                    stage_ios_physx(&repo_root, tc, sdk, &deployment_target, &libs_dir)?;
                    true
                }
            } else {
                remove_file_if_exists(&libs_dir.join("libunbound_physx.a"))?;
                false
            };
            (lib_size, has_managed_aot, has_physx)
        }
        None => {
            let has_managed_aot = !args.skip_scripts;
            let has_physx = has_managed_aot;
            let mut required_libraries = vec!["Libraries/libunbound_ios.a".to_string()];
            if has_managed_aot {
                required_libraries.push("Libraries/libunbound_managed.a".to_string());
                required_libraries.push("Libraries/libunbound_managed_bootstrap.a".to_string());
            }
            if has_physx {
                required_libraries.push("Libraries/libunbound_physx.a".to_string());
            }
            let export_manifest = IosExportManifest {
                schema_version: 1,
                export_host_os: host_os.to_string(),
                product_name: product_name.clone(),
                bundle_identifier: bundle_id.clone(),
                sdk: sdk.xcode_sdk_name().to_string(),
                configuration: config_name.to_string(),
                deployment_target: deployment_target.clone(),
                has_managed_aot,
                has_physx,
                precompiled_native_libs: false,
                required_libraries,
                managed_assemblies: compiled_managed.packed_paths.clone(),
            };
            let fp =
                stage_portable_managed_aot_inputs(&xcode_dir, &compiled_managed, &export_manifest)?;
            let managed_changed = args.clean
                || prev_output_state
                    .as_ref()
                    .and_then(|s| s.exported_managed_fingerprint.as_deref())
                    != Some(fp.as_str());
            if managed_changed {
                clear_stale_exported_ios_libs(&libs_dir)?;
            }
            exported_managed_fingerprint = Some(fp);
            write_export_build_scripts_and_readme(
                &xcode_dir,
                &export_manifest,
                !edm_ios.is_empty(),
            )?;
            (0u64, has_managed_aot, has_physx)
        }
    };

    // 5. Generate Xcode project (`Unity-iPhone.xcodeproj`, `Classes/`, `Info.plist`, `Podfile`).
    let orientations = supported_orientations(
        project.settings.default_orientation,
        project.settings.autorotate,
    );
    let icon_cache_dir = ios_cache_root(&project_unbound_dir).join("icons");
    let retag_cache_dir = ios_cache_root(&project_unbound_dir).join("retagged-plugins");
    let launch_storyboard_path = xcode_dir.join("LaunchScreen.storyboard");
    write_str_if_changed(&launch_storyboard_path, LAUNCH_SCREEN_STORYBOARD)?;
    generate_ios_app_icon_catalog_cached(&project_root, &xcode_dir, Some(&icon_cache_dir))?;
    let (compile_launch_storyboard, compile_asset_catalog) = if host_os == "macos" {
        let storyboard_ok =
            can_compile_launch_storyboard(&launch_storyboard_path, &deployment_target);
        if !storyboard_ok {
            tracing::warn!(
                "ibtool cannot compile LaunchScreen.storyboard with the installed Xcode SDK runtime; \
                 falling back to UILaunchScreen dictionary in Info.plist"
            );
        }
        let catalog_ok =
            can_compile_asset_catalog(&xcode_dir.join("Images.xcassets"), &deployment_target);
        (storyboard_ok, catalog_ok)
    } else {
        (true, true)
    };
    let fallback_bundle_icons = if compile_asset_catalog {
        Vec::new()
    } else {
        tracing::warn!(
            "actool cannot compile Images.xcassets with the installed Xcode SDK runtime; \
             bundling pre-sized AppIcon PNGs with CFBundleIcons in Info.plist"
        );
        generate_fallback_bundle_app_icons_cached(&xcode_dir, Some(&icon_cache_dir))?
    };
    let current_fallback_set: BTreeSet<String> = fallback_bundle_icons.iter().cloned().collect();
    if let Some(prev_state) = &prev_output_state {
        for stale_icon in &prev_state.fallback_bundle_icons {
            if !current_fallback_set.contains(stale_icon) {
                remove_file_if_exists(&xcode_dir.join(stale_icon))?;
            }
        }
    }
    let info_plist = generate_merged_info_plist(
        &project_root,
        &product_name,
        &bundle_id,
        &version_name,
        &build_number,
        &deployment_target,
        &orientations,
        compile_launch_storyboard,
        !fallback_bundle_icons.is_empty(),
    );
    write_str_if_changed(&xcode_dir.join("Info.plist"), &info_plist)?;

    let gs_dst = xcode_dir.join("GoogleService-Info.plist");
    if let Some(gs_src) = &google_service_plist {
        copy_file_if_changed(gs_src, &gs_dst)?;
    } else {
        remove_file_if_exists(&gs_dst)?;
    }

    let podfile_path = xcode_dir.join("Podfile");
    let mut staged_local_pods: Option<BTreeMap<String, String>> = None;
    if !edm_ios.is_empty() {
        let podfile_contents = match mode {
            IosBuildMode::ExportXcodeProject => {
                let staged_pods = stage_local_pods_for_export(&edm_ios, &project_root, &xcode_dir)?;
                let contents = generate_podfile_with_local_overrides(
                    &edm_ios,
                    &deployment_target,
                    None,
                    Some(&staged_pods),
                );
                staged_local_pods = Some(staged_pods);
                contents
            }
            IosBuildMode::FullMacOsBuild => {
                remove_dir_if_exists(&xcode_dir.join("LocalPods"))?;
                generate_podfile_for_project(&edm_ios, &deployment_target, Some(&project_root))
            }
        };
        write_str_if_changed(&podfile_path, &podfile_contents)?;
    } else {
        remove_file_if_exists(&podfile_path)?;
        remove_dir_if_exists(&xcode_dir.join("LocalPods"))?;
        remove_dir_if_exists(&xcode_dir.join("Pods"))?;
        remove_file_if_exists(&xcode_dir.join("Podfile.lock"))?;
        remove_dir_if_exists(&xcode_dir.join("Unity-iPhone.xcworkspace"))?;
    }

    let plugins_root = xcode_dir.join("Libraries/Plugins");
    let (mut staged_plugins, mut expected_plugin_files) = stage_ios_plugins_incremental(
        &xcode_dir,
        &ios_plugins,
        &deployment_target,
        allow_bitcode_recompile,
        Some(&retag_cache_dir),
        &mut skipped_sim_archives,
    )?;
    let mut staged_sim_exports = false;
    if sdk == IosSdk::Simulator && has_managed_aot && !skipped_sim_archives.is_empty() {
        let sim_stub = match mode {
            IosBuildMode::FullMacOsBuild => generate_sim_skipped_archive_stubs(
                &xcode_dir,
                &libs_dir.join("libunbound_managed.a"),
                &skipped_sim_archives,
            )?,
            IosBuildMode::ExportXcodeProject => {
                let s = stage_sim_skipped_stubs_for_export(&xcode_dir, &skipped_sim_archives)?;
                staged_sim_exports = s.is_some();
                s
            }
        };
        if let Some(sim_stub) = sim_stub {
            if let Some(rel) = sim_stub.xcode_rel_path.strip_prefix("Libraries/Plugins/") {
                expected_plugin_files.insert(PathBuf::from(rel));
            }
            staged_plugins.push(sim_stub);
        }
    }
    if !staged_sim_exports {
        remove_file_if_exists(&xcode_dir.join(SIM_SKIPPED_EXPORTS_REL_PATH))?;
    }
    if sdk == IosSdk::Simulator && mode == IosBuildMode::FullMacOsBuild {
        let pp_stub = write_sim_postprocess_stubs_mm(&xcode_dir, &BTreeMap::new())?;
        if let Some(rel) = pp_stub.xcode_rel_path.strip_prefix("Libraries/Plugins/") {
            expected_plugin_files.insert(PathBuf::from(rel));
        }
        staged_plugins.push(pp_stub);
    }
    prune_directory_to_expected(&plugins_root, &expected_plugin_files, true)?;

    let pod_bin = match toolchain.as_ref() {
        Some(tc) => tc.pod_bin.clone(),
        None if args.pod_install => crate::build_ios_assets::find_pod_executable(),
        None => None,
    };
    let wants_pod_install = !args.no_pod_install
        && match mode {
            IosBuildMode::ExportXcodeProject => args.pod_install,
            IosBuildMode::FullMacOsBuild => {
                args.pod_install || (pod_bin.is_some() && !args.no_xcodebuild)
            }
        };
    let prev_podfile_fingerprint = prev_output_state
        .as_ref()
        .and_then(|s| s.podfile_fingerprint.clone());
    let prev_integrated_pbxproj_blake3 = prev_output_state
        .as_ref()
        .and_then(|s| s.integrated_pbxproj_blake3.clone());
    let pre_pp_podfile_fp = if !args.clean && wants_pod_install && podfile_path.is_file() {
        compute_podfile_fingerprint(&xcode_dir, &deployment_target, sdk)?
    } else {
        None
    };
    let can_preserve_integrated_pbxproj = !args.clean
        && wants_pod_install
        && !callbacks.has_postprocess()
        && !from_build_pipeline
        && podfile_path.is_file()
        && pre_pp_podfile_fp.is_some()
        && prev_podfile_fingerprint == pre_pp_podfile_fp
        && xcode_dir.join("Pods").is_dir()
        && xcode_dir.join("Unity-iPhone.xcworkspace").is_dir()
        && xcode_dir.join("Podfile.lock").is_file();
    let pod_pbxproj_guard = if can_preserve_integrated_pbxproj {
        prev_output_state.as_ref().and_then(|s| {
            Some((
                s.raw_pbxproj_blake3.as_deref()?,
                s.integrated_pbxproj_blake3.as_deref()?,
            ))
        })
    } else {
        None
    };

    write_unity_ios_runtime_sources(&xcode_dir)?;
    let generated_xcode = generate_xcode_project_with_pod_guard(
        &xcode_dir,
        &XcodeProjectSpec {
            product_name: &product_name,
            bundle_id: &bundle_id,
            version_name: &version_name,
            build_number: &build_number,
            deployment_target: &deployment_target,
            team_id: team_id.as_deref(),
            has_google_service_plist: google_service_plist.is_some(),
            has_managed_aot,
            has_physx,
            compile_launch_storyboard,
            compile_asset_catalog,
            fallback_bundle_icons: &fallback_bundle_icons,
            staged_plugins: &staged_plugins,
            needs_native_lib_build_phase: mode == IosBuildMode::ExportXcodeProject,
        },
        pod_pbxproj_guard,
    )?;

    // 6. Invoke Editor Postprocess build callbacks (allows PBXProject / PlistDocument patching
    //    before `pod install` and `xcodebuild` run). `finalize_ios_xcode_project` decides after
    //    postprocess reconciliation whether CocoaPods `Pods/` + integrated `project.pbxproj` can
    //    be reused or must be reinstalled.
    if callbacks.has_postprocess() {
        let rt = managed_runtime.get_or_init()?;
        let invoked = invoke_ios_build_callbacks(
            rt,
            "postprocess",
            sdk,
            &xcode_dir,
            args.release,
            lib_size,
            start.elapsed().as_secs_f64() * 1000.0,
            true,
        )?;
        println!("Ran {} iOS postprocess callback(s)", invoked.len());
    }
    let next_output_state = IosOutputState {
        format_version: IOS_INCREMENTAL_FORMAT_VERSION,
        sdk: sdk.xcode_sdk_name().to_string(),
        configuration: config_name.to_string(),
        product_name: product_name.clone(),
        bundle_identifier: bundle_id.clone(),
        deployment_target: deployment_target.clone(),
        podfile_fingerprint: None,
        raw_pbxproj_blake3: Some(generated_xcode.raw_pbxproj_blake3),
        integrated_pbxproj_blake3: None,
        exported_managed_fingerprint,
        fallback_bundle_icons: current_fallback_set,
    };
    Ok(Some(IosXcodeFinalizePlan {
        xcode_dir,
        out_dir,
        project_unbound_dir,
        ipa_out_path,
        sdk,
        mode,
        config_name,
        product_name,
        prev_product_name: prev_output_state.map(|s| s.product_name),
        deployment_target,
        team_id,
        team_id_explicit,
        staged_local_pods,
        wants_pod_install,
        pod_install_explicit: args.pod_install,
        no_pod_install: args.no_pod_install,
        no_xcodebuild: args.no_xcodebuild,
        pod_bin,
        clean: args.clean,
        prev_podfile_fingerprint,
        prev_integrated_pbxproj_blake3,
        preserved_integrated_pbxproj: generated_xcode.preserved_integrated_pbxproj,
        next_output_state,
        start,
    }))
}

pub(super) fn resolve_sdk(args: &IosBuildArgs, mode: IosBuildMode) -> IosSdk {
    if args.device {
        IosSdk::Device
    } else if args.simulator {
        IosSdk::Simulator
    } else if mode == IosBuildMode::ExportXcodeProject
        || args.ipa
        || args
            .out
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("ipa"))
    {
        IosSdk::Device
    } else {
        IosSdk::Simulator
    }
}

pub(super) fn resolve_output_paths(
    out: &Path,
    ipa_flag: bool,
    product_name: &str,
) -> (PathBuf, Option<PathBuf>) {
    if out
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("ipa"))
    {
        let dir = out
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .join(format!("{}_build", sanitize_filename(product_name)));
        (dir, Some(out.to_path_buf()))
    } else if ipa_flag {
        let ipa = out.join(format!("{}.ipa", sanitize_filename(product_name)));
        (out.to_path_buf(), Some(ipa))
    } else {
        (out.to_path_buf(), None)
    }
}
