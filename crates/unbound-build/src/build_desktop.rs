//! `unbound build <macos|linux|windows>` / `unbound build --target <macos|linux|windows>`:
//! self-contained native desktop standalone player builder (`unbound-desktop-standalone-v2`).
//!
//! Produces a relocatable, self-contained native desktop player bundle with zero wrapper scripts,
//! zero raw source files (`.cs`, `.fbx`, `.psd`, `.unity`, `.shader`), and zero host dependency on
//! the Unity Editor or a system `.NET` installation:
//! - macOS: `<OutDir>/<ProductName>.app` (`Contents/Info.plist`, `Contents/PkgInfo`,
//!   `Contents/MacOS/<Executable>` (slim native `unbound-player`),
//!   `Contents/Resources/Data/{boot.ubc,pack_index.json,shaders.ushader,manifest.json,managed,facades,Assemblies,Plugins,StreamingAssets,Resources,dotnet,scenes,assets,ProjectSettings}`
//!   + optional `AppIcon.icns`/`.png`)
//! - Linux: `<OutDir>/<ProductName>/` (`<Executable>` (slim native `unbound-player`),
//!   `<Executable>_Data/{boot.ubc,pack_index.json,shaders.ushader,manifest.json,managed,facades,Assemblies,Plugins,StreamingAssets,Resources,dotnet,scenes,assets,ProjectSettings}`)
//! - Windows: `<OutDir>/<ProductName>/` (`<Executable>.exe` (slim native `unbound-player.exe`),
//!   `<Executable>_Data/{boot.ubc,pack_index.json,shaders.ushader,manifest.json,managed,facades,Assemblies,Plugins,StreamingAssets,Resources,dotnet,scenes,assets,ProjectSettings}`)

#[path = "desktop_incremental.rs"]
pub(crate) mod desktop_incremental;

use self::desktop_incremental::{
    BundleSyncSession, CachedIlPassManifest, CachedRpGlobalsManifest, CachedScriptedItemManifest,
    CachedScriptedItemOutcome, CachedSynthesizedRpGlobal, DESKTOP_ICON_CACHE_VERSION,
    DESKTOP_IL_CACHE_VERSION, DESKTOP_PLAYER_BIN_CACHE_VERSION,
    DESKTOP_PROJECT_SETTINGS_CACHE_VERSION, DESKTOP_RESOURCE_CACHE_VERSION,
    DESKTOP_RP_GLOBAL_CACHE_VERSION, DESKTOP_SCRIPTED_IMPORTER_CACHE_VERSION,
    DESKTOP_UDOC_CACHE_VERSION, DesktopCacheLayout, UdocCacheHeader,
    compute_editor_bake_env_fingerprint, encode_udoc_cache_entry, fingerprint_dll_directory,
    hash_file_blake3, hash_files_parallel, publish_cache_dir_atomic, publish_cache_file_atomic,
    read_audio_cache_header, read_audio_cache_payload, read_udoc_cache_header,
    read_udoc_cache_payload, sync_generated_shaders_dir, try_load_il_cache_entry,
    unique_tmp_suffix, validate_udoc_deps_and_key, write_bytes_atomic, write_cache_bytes_atomic,
};
use crate::asset_discovery::{
    AssetDiscoveryOptions, discover_mobile_assets_with_scenes, has_editor_segment,
    has_native_bundle_segment, has_test_segment, is_excluded_runtime_asset,
};
use crate::build_android::normalize_staged_game_dlls;
use crate::build_android_gradle::{resize_icon_to_png, resolve_icon_path_by_guid, xml_escape};
use crate::build_ios::sanitize_bundle_id;
use crate::desktop_icns::write_icns_from_path;
use crate::desktop_pe::{
    PePatchOptions, PeSubsystem, PeVersionInfo, build_ico_from_path, patch_pe_resources,
};
use crate::desktop_templates::{
    PLAYBACK_ENGINES_ENV, PlaybackPlatform, TemplateResolveOptions, TemplateSource,
    resolve_playback_engine,
};
use crate::pack::docs::{
    DocumentLoadOutcome, build_umesh_document_loader, compact_lighting_data_file_cached,
    extract_prefab_root_info, is_lighting_or_probes_doc, load_documents_with_fallback,
    looks_like_lighting_or_probes_asset, read_yaml_first_file_id, scan_yaml_guid_references,
};
use crate::pack::mesh_strip::MeshChannelStripPlan;
use crate::pack::models::{ModelPackOptions, encode_imported_model_umesh_with_options};
use crate::pack::shaders::{
    extract_compute_kernel_pragmas, extract_packed_shader_metadata,
    merge_precompiled_shader_headers,
};
use crate::pack::streaming::collect_additional_streaming_assets_rel;
use crate::pack::textures::{
    DESKTOP_TEXTURE_META_POLICY, encode_hdr_subresources_rgba16f, flatten_imported_subresources,
    hdr_encoding_tag, is_all_subresources_opaque, is_valid_utex_cache_file,
    orient_subresource_for_block_compression, parse_texture_meta,
};
use crate::pack::{
    ESSENTIAL_PROJECT_SETTINGS_FILES, is_editor_path, is_excluded_player_assembly,
    is_scripted_importer_meta, packed_asset_kind, parse_meta_guid, resolve_unity_source_path,
};
use crate::shader_precompile::{PrecompileTarget, precompile_project_shaders};
use crate::targets::current_host_os;
use anyhow::{Context, Result, anyhow, bail};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;
use unbound_compat::CompileMode;
use unbound_graphics::GraphicsDevice;
use unbound_project::{
    CodeOptimization, Project, assetdb::read_meta_guid, compile::CompileResponse,
};
use unbound_runtime::standalone_pack::{
    DesktopAssemblyEntry, DesktopAudioSettings, DesktopBootConfig, DesktopPackIndex,
    DesktopPackedAsset, DesktopPackedAudioMeta, DesktopPackedScene, DesktopPackedSecondaryTexture,
    DesktopPackedSpriteMeta, DesktopPackedTextureMeta, DesktopPluginScriptEntry,
    DesktopScriptEntry,
};
use unbound_yaml::Guid;
use walkdir::WalkDir;

/// Current desktop standalone manifest format identifier.
pub const DESKTOP_STANDALONE_FORMAT: &str = "unbound-desktop-standalone-v2";

/// Current `pack_index.json` schema version for desktop standalone players.
const DESKTOP_PACK_INDEX_VERSION: u32 = 1;

/// Cache format version for host-baked desktop `.umesh` blobs.
const DESKTOP_UMESH_CACHE_VERSION: u32 = 7;

/// Cache format version for host-baked desktop BCn/HDR `.utex` textures.
const DESKTOP_UTEX_CACHE_VERSION: u32 = 5;

/// Cache format version for host-baked desktop standalone audio blobs (Ogg Vorbis / FSB5).
const DESKTOP_AUDIO_CACHE_VERSION: u32 = 4;

/// Cache format version for R2R-stripped IL-only `.NET` CoreCLR BCL assemblies.
const DESKTOP_DOTNET_IL_CACHE_VERSION: u32 = 2;

/// Supported standalone desktop build targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DesktopTarget {
    Macos,
    Linux,
    Windows,
}

impl DesktopTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Macos => "macos",
            Self::Linux => "linux",
            Self::Windows => "windows",
        }
    }

    pub fn host_os(self) -> &'static str {
        match self {
            Self::Macos => "macos",
            Self::Linux => "linux",
            Self::Windows => "windows",
        }
    }

    pub fn graphics_device(self) -> GraphicsDevice {
        match self {
            Self::Macos => GraphicsDevice::Metal,
            Self::Linux | Self::Windows => GraphicsDevice::Vulkan,
        }
    }

    pub fn plugin_platform(self) -> &'static str {
        match self {
            Self::Macos => "OSXUniversal",
            Self::Linux => "Linux64",
            Self::Windows => "Win64",
        }
    }

    pub fn plugin_cpu(self) -> &'static str {
        match self {
            Self::Macos => "ARM64",
            Self::Linux | Self::Windows => "x86_64",
        }
    }

    pub fn standalone_os_define(self) -> &'static str {
        match self {
            Self::Macos => "UNITY_STANDALONE_OSX",
            Self::Linux => "UNITY_STANDALONE_LINUX",
            Self::Windows => "UNITY_STANDALONE_WIN",
        }
    }

    pub fn addressables_subdir(self) -> &'static str {
        match self {
            Self::Macos => "OSX",
            Self::Linux => "Linux",
            Self::Windows => "Windows",
        }
    }

    pub fn build_target_name(self) -> &'static str {
        match self {
            Self::Macos => "StandaloneOSX",
            Self::Linux => "StandaloneLinux64",
            Self::Windows => "StandaloneWindows64",
        }
    }

    pub fn native_plugin_extensions(self) -> &'static [&'static str] {
        match self {
            Self::Macos => &["bundle", "dylib"],
            Self::Linux => &["so"],
            Self::Windows => &["dll"],
        }
    }

    pub fn physx_library_name(self) -> &'static str {
        match self {
            Self::Macos => "libunbound_physx.dylib",
            Self::Linux => "libunbound_physx.so",
            Self::Windows => "unbound_physx.dll",
        }
    }

    pub fn is_current_host(self) -> bool {
        let normalized = match current_host_os().trim() {
            "darwin" | "osx" => "macos",
            other => other,
        };
        normalized == self.host_os()
    }

    pub fn pe_machine(self) -> Option<u16> {
        match self {
            Self::Macos => Some(0xAA64),
            Self::Linux | Self::Windows => Some(0x8664),
        }
    }
}

/// CLI and library arguments for a standalone desktop player build.
#[derive(Debug, Clone)]
pub struct DesktopBuildArgs {
    pub target: DesktopTarget,
    pub project: PathBuf,
    pub out: PathBuf,
    pub release: bool,
    pub development: bool,
    pub bundle_id: Option<String>,
    pub product_name: Option<String>,
    pub min_macos_version: Option<String>,
    /// Optional explicit PlaybackEngine template directory (`--playback-engine <PATH>`).
    pub playback_engine_dir: Option<PathBuf>,
    pub scenes: Vec<String>,
    pub skip_scripts: bool,
    /// Extra C# preprocessor defines forwarded from `BuildPlayerOptions.extraScriptingDefines`.
    pub extra_scripting_defines: Vec<String>,
    /// Skip invoking registered `BuildPlayerWindow` handlers (set automatically during re-entrant
    /// `BuildPipeline.BuildPlayer` execution).
    pub no_build_player_handler: bool,
    /// Force running Editor build callbacks even when auto-discovery finds no markers.
    pub run_build_callbacks: bool,
    /// Disable Editor build callbacks even when Editor scripts/plugins implement them.
    pub no_build_callbacks: bool,
    /// Wipe incremental build caches and output staging for this target before building cleanly.
    pub clean: bool,
}

/// Structured result produced by [`build_desktop`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopBuildReport {
    pub target: String,
    pub artifact_path: PathBuf,
    pub executable_path: PathBuf,
    pub product_name: String,
    pub bundle_id: String,
    pub version: String,
    pub development: bool,
    pub scenes: Vec<String>,
    pub compiled_assemblies: Vec<String>,
    pub packed_assets: usize,
    pub duration_ms: u64,
}

/// Computed output paths for a desktop standalone v2 bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopOutputPaths {
    pub bundle_root: PathBuf,
    pub contents_dir: Option<PathBuf>,
    pub executable_path: PathBuf,
    pub resources_dir: PathBuf,
    pub data_dir: PathBuf,
    pub managed_dir: PathBuf,
    pub facades_dir: PathBuf,
    pub assemblies_dir: PathBuf,
    pub plugins_dir: PathBuf,
    pub streaming_assets_dir: PathBuf,
    pub dotnet_dir: PathBuf,
    pub executable_name: String,
}

/// Metadata written into a macOS `.app` bundle's `Contents/Info.plist`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacosPlistMetadata {
    pub product_name: String,
    pub executable_name: String,
    pub bundle_id: String,
    pub version: String,
    pub min_macos_version: String,
    pub icon_file: Option<String>,
}

/// Sanitizes a Unity `ProductName` into a safe single directory/bundle component
/// (never contains path separators, `..`, NUL, control characters, or a leading dot).
pub fn sanitize_bundle_name(product_name: &str) -> String {
    let mut out = String::with_capacity(product_name.len());
    for ch in product_name.trim().chars() {
        if ch.is_control()
            || matches!(
                ch,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'
            )
        {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    while out.contains("..") {
        out = out.replace("..", "_");
    }
    while out.contains("__") {
        out = out.replace("__", "_");
    }
    let trimmed = out.trim_matches(|c: char| c == '.' || c == '_' || c.is_whitespace());
    if trimmed.is_empty() {
        "UnboundPlayer".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Sanitizes a Unity `ProductName` into a safe executable filename with no whitespace,
/// path separators, or shell metacharacters.
pub fn sanitize_executable_name(product_name: &str) -> String {
    let mut out = String::with_capacity(product_name.len());
    let mut prev_sep = false;
    for ch in product_name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_sep = false;
        } else if matches!(ch, '-' | '_') {
            if !out.is_empty() && !prev_sep {
                out.push(ch);
                prev_sep = true;
            }
        } else if !out.is_empty() && !prev_sep {
            out.push('-');
            prev_sep = true;
        }
    }
    let trimmed = out.trim_matches(|c| c == '-' || c == '_');
    if trimmed.is_empty() {
        "UnboundPlayer".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Resolves all internal paths for a desktop standalone v2 bundle from `--out` and product metadata.
pub fn resolve_desktop_output_paths(
    target: DesktopTarget,
    out: &Path,
    product_name: &str,
) -> Result<DesktopOutputPaths> {
    if out.as_os_str().is_empty() {
        bail!("output path (--out) must not be empty");
    }
    let safe_bundle = sanitize_bundle_name(product_name);
    let safe_exec = sanitize_executable_name(product_name);

    match target {
        DesktopTarget::Macos => {
            let is_explicit_app = out
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("app"));
            let bundle_root = if is_explicit_app {
                out.to_path_buf()
            } else {
                out.join(format!("{safe_bundle}.app"))
            };
            let contents_dir = bundle_root.join("Contents");
            let macos_dir = contents_dir.join("MacOS");
            let resources_dir = contents_dir.join("Resources");
            let data_dir = resources_dir.join("Data");
            Ok(DesktopOutputPaths {
                executable_path: macos_dir.join(&safe_exec),
                managed_dir: data_dir.join("managed"),
                facades_dir: data_dir.join("facades"),
                assemblies_dir: data_dir.join("Assemblies"),
                plugins_dir: data_dir.join("Plugins"),
                streaming_assets_dir: data_dir.join("StreamingAssets"),
                dotnet_dir: data_dir.join("dotnet"),
                data_dir,
                resources_dir,
                contents_dir: Some(contents_dir),
                bundle_root,
                executable_name: safe_exec,
            })
        }
        DesktopTarget::Linux => {
            let bundle_root = out.join(&safe_bundle);
            let resources_dir = bundle_root.clone();
            let data_dir = bundle_root.join(format!("{safe_exec}_Data"));
            Ok(DesktopOutputPaths {
                executable_path: bundle_root.join(&safe_exec),
                managed_dir: data_dir.join("managed"),
                facades_dir: data_dir.join("facades"),
                assemblies_dir: data_dir.join("Assemblies"),
                plugins_dir: data_dir.join("Plugins"),
                streaming_assets_dir: data_dir.join("StreamingAssets"),
                dotnet_dir: data_dir.join("dotnet"),
                data_dir,
                resources_dir,
                contents_dir: None,
                bundle_root,
                executable_name: safe_exec,
            })
        }
        DesktopTarget::Windows => {
            let bundle_root = out.join(&safe_bundle);
            let resources_dir = bundle_root.clone();
            let data_dir = bundle_root.join(format!("{safe_exec}_Data"));
            Ok(DesktopOutputPaths {
                executable_path: bundle_root.join(format!("{safe_exec}.exe")),
                managed_dir: data_dir.join("managed"),
                facades_dir: data_dir.join("facades"),
                assemblies_dir: data_dir.join("Assemblies"),
                plugins_dir: data_dir.join("Plugins"),
                streaming_assets_dir: data_dir.join("StreamingAssets"),
                dotnet_dir: data_dir.join("dotnet"),
                data_dir,
                resources_dir,
                contents_dir: None,
                bundle_root,
                executable_name: safe_exec,
            })
        }
    }
}

/// Ensures the requested bundle output path never overlaps the project's own source trees
/// (`Assets/`, `Packages/`, `ProjectSettings/`), the project root itself, or any ancestor of the
/// project root (preventing accidental deletion of the project).
pub fn validate_output_not_inside_project_sources(
    project_root: &Path,
    bundle_root: &Path,
) -> Result<()> {
    let canon_project =
        fs::canonicalize(project_root).unwrap_or_else(|_| project_root.to_path_buf());
    let resolved_bundle = resolve_lexically_against_existing_ancestor(bundle_root)?;

    if resolved_bundle == canon_project || canon_project.starts_with(&resolved_bundle) {
        bail!(
            "output bundle path '{}' cannot be the Unity project root or an ancestor containing it",
            bundle_root.display()
        );
    }
    for forbidden in ["Assets", "Packages", "ProjectSettings"] {
        let dir = canon_project.join(forbidden);
        if resolved_bundle == dir || resolved_bundle.starts_with(&dir) {
            bail!(
                "output bundle path '{}' cannot be placed inside project '{forbidden}/'",
                bundle_root.display()
            );
        }
    }
    Ok(())
}

fn resolve_lexically_against_existing_ancestor(path: &Path) -> Result<PathBuf> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };

    let mut cur = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if cur.exists() {
                    cur = fs::canonicalize(&cur).unwrap_or(cur);
                }
                cur.pop();
            }
            Component::Prefix(_) | Component::RootDir => {
                cur.push(comp.as_os_str());
            }
            Component::Normal(seg) => {
                cur.push(seg);
                if let Ok(meta) = fs::symlink_metadata(&cur)
                    && meta.file_type().is_symlink()
                    && let Ok(canon) = fs::canonicalize(&cur)
                {
                    cur = canon;
                }
            }
        }
    }

    let mut existing = cur.clone();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        let Some(last) = existing.components().next_back() else {
            break;
        };
        match last {
            Component::Normal(seg) => {
                tail.push(seg.to_os_string());
                existing.pop();
            }
            _ => break,
        }
    }
    let mut resolved = fs::canonicalize(&existing).unwrap_or(existing);
    for seg in tail.into_iter().rev() {
        resolved.push(seg);
    }
    Ok(resolved)
}

/// Generates a standard macOS `Contents/Info.plist` for a standalone `.app` player bundle.
pub fn generate_macos_info_plist(meta: &MacosPlistMetadata) -> String {
    let name = xml_escape(&meta.product_name);
    let exec = xml_escape(&meta.executable_name);
    let bundle_id = xml_escape(&meta.bundle_id);
    let version = xml_escape(&meta.version);
    let min_os = xml_escape(&meta.min_macos_version);
    let icon_block = match meta.icon_file.as_deref() {
        Some(icon) if !icon.is_empty() => format!(
            "\t<key>CFBundleIconFile</key>\n\t<string>{}</string>\n",
            xml_escape(icon)
        ),
        _ => String::new(),
    };

    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key>
	<string>en</string>
	<key>CFBundleDisplayName</key>
	<string>{name}</string>
	<key>CFBundleExecutable</key>
	<string>{exec}</string>
	<key>CFBundleIdentifier</key>
	<string>{bundle_id}</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>{name}</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>{version}</string>
	<key>CFBundleVersion</key>
	<string>{version}</string>
{icon_block}	<key>LSMinimumSystemVersion</key>
	<string>{min_os}</string>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSPrincipalClass</key>
	<string>NSApplication</string>
</dict>
</plist>
"#
    )
}

/// Builds a self-contained standalone desktop player package for any supported target OS
/// (Linux, Windows, or macOS) from any host OS using local or PlaybackEngine templates.
pub fn build_desktop(args: &DesktopBuildArgs) -> Result<DesktopBuildReport> {
    build_desktop_with_runtime(
        args,
        crate::execute_method::RuntimeHandle::Owned(None),
        false,
    )
}

pub(crate) fn build_desktop_with_runtime(
    args: &DesktopBuildArgs,
    mut managed_runtime: crate::execute_method::RuntimeHandle<'_>,
    from_build_pipeline: bool,
) -> Result<DesktopBuildReport> {
    let started = Instant::now();

    let is_dev = args.development || !args.release;
    let config_label = if is_dev { "Development" } else { "Release" };
    let device = args.target.graphics_device();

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

    // Check for registered BuildPlayerWindow handlers before running the standard build.
    let mut preloaded_callbacks: Option<crate::build_callbacks::PreparedBuildCallbacks> = None;
    let mut _preloaded_native_api: Option<Box<unbound_runtime::native_api::NativeApi>> = None;
    if !from_build_pipeline
        && !args.no_build_player_handler
        && !args.no_build_callbacks
        && !(args.skip_scripts && !args.run_build_callbacks)
        && let crate::execute_method::RuntimeHandle::Owned(ref mut owned_slot) = managed_runtime
    {
        let unity_target = match args.target {
            DesktopTarget::Macos => crate::execute_method::BUILD_TARGET_STANDALONE_OSX,
            DesktopTarget::Linux => crate::execute_method::BUILD_TARGET_STANDALONE_LINUX64,
            DesktopTarget::Windows => crate::execute_method::BUILD_TARGET_STANDALONE_WINDOWS64,
        };
        let overrides = crate::execute_method::BuildContextOverrides {
            default_out: Some(args.out.clone()),
            release: Some(!is_dev),
            bundle_id: args.bundle_id.clone(),
            product_name: args.product_name.clone(),
            min_macos_version: args.min_macos_version.clone(),
            playback_engine_dir: args.playback_engine_dir.clone(),
            skip_scripts: args.skip_scripts,
            run_build_callbacks: args.run_build_callbacks,
            no_build_callbacks: args.no_build_callbacks,
            ..Default::default()
        };
        match crate::execute_method::try_run_build_player_handler(
            &project,
            args.target.build_target_name(),
            unity_target,
            crate::execute_method::BUILD_TARGET_GROUP_STANDALONE,
            &args.out,
            &args.scenes,
            is_dev,
            &args.extra_scripting_defines,
            overrides,
            owned_slot,
        )? {
            crate::execute_method::BuildHandlerCheck::Handled(outcome) => {
                let artifact_path = outcome.last_output_path.unwrap_or_else(|| args.out.clone());
                let product_name = args
                    .product_name
                    .clone()
                    .unwrap_or_else(|| project.settings.product_name.trim().to_string());
                let bundle_id = args.bundle_id.clone().unwrap_or_default();
                return Ok(DesktopBuildReport {
                    target: args.target.as_str().to_string(),
                    executable_path: artifact_path.clone(),
                    artifact_path,
                    product_name,
                    bundle_id,
                    version: project.settings.bundle_version.clone(),
                    development: is_dev,
                    scenes: args.scenes.clone(),
                    compiled_assemblies: Vec::new(),
                    packed_assets: 0,
                    duration_ms: started.elapsed().as_millis() as u64,
                });
            }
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

    let product_name = args
        .product_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            let s = project.settings.product_name.trim();
            (!s.is_empty()).then(|| s.to_string())
        })
        .unwrap_or_else(|| {
            project_root
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("UnboundPlayer")
                .to_string()
        });

    let bundle_id = args
        .bundle_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            project
                .settings
                .identifier_for("Standalone")
                .or_else(|| project.settings.identifier_for("macOS"))
                .or_else(|| project.settings.identifier_for("OSX"))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| sanitize_bundle_id(&project.settings.company_name, &product_name));

    let version = if project.settings.bundle_version.trim().is_empty() {
        "1.0.0".to_string()
    } else {
        project.settings.bundle_version.trim().to_string()
    };
    let min_macos_version = args
        .min_macos_version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("13.0")
        .to_string();

    let paths = resolve_desktop_output_paths(args.target, &args.out, &product_name)?;
    validate_output_not_inside_project_sources(&project_root, &paths.bundle_root)?;

    // Resolve target PlaybackEngine early so missing cross-OS templates fail fast before baking.
    let playback =
        resolve_desktop_playback_payload(args.target, args.playback_engine_dir.as_deref())?;

    let cache = DesktopCacheLayout::new(&project.unbound_dir(), args.target);
    if args.clean {
        cache.wipe_target_cache()?;
        let compile_cache = project
            .unbound_dir()
            .join("DesktopPlayerScriptAssemblies")
            .join(args.target.as_str())
            .join(if is_dev { "dev" } else { "release" });
        if compile_cache.exists() {
            let _ = fs::remove_dir_all(&compile_cache);
        }
        let gen_shaders_dir = project.unbound_dir().join("GeneratedShaders");
        if gen_shaders_dir.exists() {
            let _ = fs::remove_dir_all(&gen_shaders_dir);
        }
    }

    let callback_platform = args.target.build_target_name();
    let mut editor_domain_prepared = preloaded_callbacks.is_some()
        || matches!(
            managed_runtime,
            crate::execute_method::RuntimeHandle::Shared(_)
        );
    let callbacks_state = if let Some(preloaded) = preloaded_callbacks {
        preloaded
    } else if args.no_build_callbacks || (args.skip_scripts && !args.run_build_callbacks) {
        crate::build_callbacks::PreparedBuildCallbacks::default()
    } else {
        match &mut managed_runtime {
            crate::execute_method::RuntimeHandle::Shared(_) => {
                crate::build_callbacks::PreparedBuildCallbacks {
                    preprocess_count: 1,
                    post_generate_gradle_count: 0,
                    postprocess_count: 1,
                    excluded_plugins: Vec::new(),
                    editor_domain_loaded: true,
                }
            }
            crate::execute_method::RuntimeHandle::Owned(owned_slot) => {
                let prepared = crate::build_callbacks::prepare_editor_build_callbacks(
                    &project,
                    callback_platform,
                    None,
                    &[],
                    args.run_build_callbacks,
                    args.no_build_callbacks,
                    args.skip_scripts,
                    owned_slot,
                )?;
                if prepared.editor_domain_loaded {
                    editor_domain_prepared = true;
                }
                prepared
            }
        }
    };
    let mut additional_streaming_assets = Vec::new();
    let mut callback_preloaded_assets: Vec<(String, i64)> = Vec::new();
    if callbacks_state.has_preprocess() {
        let rt = managed_runtime.get_or_init()?;
        let pre = crate::build_callbacks::invoke_build_callbacks_detailed(
            rt,
            "preprocess",
            callback_platform,
            None,
            &paths.bundle_root,
            None,
            !is_dev,
            false,
            0,
            started.elapsed().as_secs_f64() * 1000.0,
            true,
        )?;
        if !pre.invoked.is_empty() {
            println!("Preprocess build callbacks: {}", pre.invoked.join(", "));
        }
        additional_streaming_assets = pre.additional_streaming_assets;
        callback_preloaded_assets = pre
            .preloaded_assets
            .into_iter()
            .map(|p| (p.guid, p.file_id))
            .collect();
    }

    println!(
        "Building standalone {} player ({config_label}, {DESKTOP_STANDALONE_FORMAT}{}) for '{}' ({bundle_id}) -> {}",
        args.target.as_str(),
        if args.clean { ", clean" } else { "" },
        product_name,
        paths.bundle_root.display()
    );

    let canonical_bundle_root = resolve_lexically_against_existing_ancestor(&paths.bundle_root)?;
    let mut sync = BundleSyncSession::open(
        &cache,
        &paths.bundle_root,
        &canonical_bundle_root,
        args.target,
        &product_name,
        &paths.executable_name,
        is_dev,
        &project.version.to_string(),
        args.clean,
    )?;

    if let Some(parent) = paths.executable_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::create_dir_all(&paths.data_dir)?;
    fs::create_dir_all(&paths.managed_dir)?;
    fs::create_dir_all(&paths.facades_dir)?;
    fs::create_dir_all(&paths.assemblies_dir)?;
    fs::create_dir_all(&paths.plugins_dir)?;
    fs::create_dir_all(&paths.streaming_assets_dir)?;

    // 1. Resolve scenes & discover all reachable runtime assets (including UPM packages).
    let asset_db = project.asset_db();
    let explicit_resolved = if !args.scenes.is_empty() {
        Some(resolve_explicit_scenes(
            &project_root,
            &asset_db,
            &args.scenes,
        )?)
    } else {
        None
    };
    let override_discovery_scenes: Option<Vec<(String, PathBuf)>> =
        explicit_resolved.as_ref().map(|scenes| {
            scenes
                .iter()
                .map(|(rel, _)| (rel.clone(), project_root.join(rel)))
                .collect()
        });

    let discovered = discover_mobile_assets_with_scenes(
        &project,
        &asset_db,
        AssetDiscoveryOptions {
            exclude_builtin_packages: false,
            exclude_samples: false,
            seed_shaders: true,
            seed_streaming_assets: true,
            seed_project_settings: true,
        },
        override_discovery_scenes.as_deref(),
    );
    let discovered_sources = crate::package_gate::collect_discovered_asset_paths(&discovered);
    crate::package_gate::verify_player_outputs(&project, &discovered_sources)?;

    let resolved_scenes = match explicit_resolved {
        Some(scenes) => scenes,
        None => {
            resolve_default_build_scenes(&project_root, &project, &asset_db, &discovered.scenes)
        }
    };
    if resolved_scenes.is_empty() {
        bail!(
            "no scenes to include in standalone build: add at least one enabled scene to \
             ProjectSettings/EditorBuildSettings.asset or pass --scene"
        );
    }

    // 2. Compile managed player scripts, stage UnityEngine facades + precompiled desktop managed
    //    plugins, apply Cecil IL passes (content-hash cached), and collect prebaked assembly &
    //    initializer metadata.
    let (
        desktop_assemblies,
        compiled_assemblies,
        has_runtime_initializer_manifest,
        runtime_initializers,
        native_plugins,
        preloaded_native_plugins,
        staged_assembly_hashes,
    ) = if args.skip_scripts {
        (
            Vec::new(),
            Vec::new(),
            true,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            BTreeMap::new(),
        )
    } else {
        compile_and_stage_desktop_managed(
            &project,
            &asset_db,
            args.target,
            is_dev,
            &args.extra_scripting_defines,
            &paths,
            &playback.managed_dir,
            &cache,
            &mut sync,
            &mut managed_runtime,
        )?
    };

    // 3. Index reachable scenes and assets (deferring raw YAML/scene/baked-asset copies until
    //    baking), then populate RenderPipelineGlobalSettings and run Editor ScriptedImporters
    //    (both content-hash cached) BEFORE shader precompilation and `.udoc` / `.utex` baking.
    let mut pack_result = stage_desktop_scenes_and_assets_inner(
        &project,
        &discovered,
        &resolved_scenes,
        &paths.data_dir,
        true,
    )?;
    let mut extra_shader_files: Vec<PathBuf> = discovered
        .all_reachable_files
        .iter()
        .filter(|p| {
            p.is_file()
                && p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                    matches!(
                        e.to_ascii_lowercase().as_str(),
                        "shader" | "shadergraph" | "compute"
                    )
                })
        })
        .cloned()
        .collect();
    let post_preprocess_preloaded =
        crate::desktop_pack_helpers::stage_post_preprocess_preloaded_assets(
            &project,
            &asset_db,
            &discovered,
            &paths.data_dir,
            &callback_preloaded_assets,
            &mut pack_result,
            &mut extra_shader_files,
            Some(&mut sync),
        )?;
    let _ = crate::desktop_pack_helpers::stage_ui_toolkit_text_references(
        &project,
        &asset_db,
        &discovered,
        &paths.data_dir,
        &mut pack_result,
        &mut extra_shader_files,
        Some(&mut sync),
    )?;
    let mut synthesized_rp_globals: Vec<(String, String, i64)> = Vec::new();
    let mut sico_hierarchy_overrides: HashMap<Guid, PathBuf> = HashMap::new();
    let has_scripted_assets =
        has_desktop_scripted_importer_assets(&asset_db, &project_root, &pack_result.assets);
    if !args.skip_scripts {
        let needs_editor_bake = !collect_rp_global_settings_guids(&project).is_empty()
            || crate::desktop_pack_helpers::project_uses_custom_render_pipeline(&project)
            || has_scripted_assets;
        if needs_editor_bake {
            let editor_env_fp =
                compute_editor_bake_env_fingerprint(&project, &staged_assembly_hashes);
            synthesized_rp_globals = bake_desktop_rp_global_settings_incremental(
                &mut managed_runtime,
                &mut editor_domain_prepared,
                callback_platform,
                &project,
                &asset_db,
                &discovered,
                &paths.data_dir,
                args.target,
                &cache,
                &editor_env_fp,
                &mut pack_result,
                &mut extra_shader_files,
                &mut sync,
            )?;
            sico_hierarchy_overrides = bake_desktop_scripted_importer_assets_incremental(
                &mut managed_runtime,
                &mut editor_domain_prepared,
                callback_platform,
                &project,
                &asset_db,
                &discovered,
                &paths.data_dir,
                args.target,
                &cache,
                &editor_env_fp,
                &mut pack_result,
                &mut extra_shader_files,
                &mut sync,
            )?;
        } else {
            // No RP globals or ScriptedImporter assets remain; prune any stale files left in
            // `<project-data>/GeneratedShaders/` from earlier builds (e.g. after deleting the last
            // `.shadergraph` or `.vfx` asset).
            sync_generated_shaders_dir(&project.unbound_dir(), &BTreeMap::new())?;
        }
    } else if !has_scripted_assets || args.clean {
        sync_generated_shaders_dir(&project.unbound_dir(), &BTreeMap::new())?;
    }

    // 4. Precompile shaders into `<Data>/shaders.ushader` (v3) targeting the desktop GPU backend
    //    (now including all `.shader` files generated by ShaderGraphImporter and RP resources).
    let mut post_pack_sources = extra_shader_files.clone();
    post_pack_sources.extend(
        additional_streaming_assets
            .iter()
            .map(|a| a.source_path.clone()),
    );
    crate::package_gate::verify_player_outputs(&project, &post_pack_sources)?;

    let shader_bundle_path = paths.data_dir.join("shaders.ushader");
    fs::create_dir_all(&cache.target_cache_dir)?;
    let tmp_shader_bundle = cache
        .target_cache_dir
        .join(format!(".shaders-tmp-{}.ushader", unique_tmp_suffix()));
    let shader_summary_res = precompile_project_shaders(
        &project,
        &PrecompileTarget {
            target_name: "Standalone",
            device,
            extra_shader_files,
            reachable_files: None,
        },
        &tmp_shader_bundle,
    );
    let shader_summary = match shader_summary_res {
        Ok(s) => s,
        Err(err) => {
            let _ = fs::remove_file(&tmp_shader_bundle);
            return Err(err);
        }
    };
    let shader_sync_res =
        sync.sync_file_from_source(&shader_bundle_path, &tmp_shader_bundle, None, false);
    let _ = fs::remove_file(&tmp_shader_bundle);
    shader_sync_res?;
    println!(
        "Precompiled {} desktop shader(s) ({} variant(s), {} compute kernel(s), {:.2} MB{})",
        shader_summary.shader_count,
        shader_summary.variant_count,
        shader_summary.compute_kernel_count,
        shader_summary.bundle_bytes as f64 / (1024.0 * 1024.0),
        if shader_summary.from_cache {
            ", cached"
        } else {
            ""
        }
    );
    merge_precompiled_shader_headers(&shader_bundle_path, &mut pack_result.shader_headers)?;
    crate::desktop_pack_helpers::reconcile_shadergraph_entries(&mut pack_result);

    // 4a. Bake models (.umesh v3), pre-flatten YAML/scenes (.udoc LZ4), BCn/HDR textures
    //     (.utex v3), and audio clips — all per-asset content-hash cached and diff-synced.
    bake_desktop_models_inner(
        &project,
        &asset_db,
        &paths.data_dir,
        args.target,
        &cache.umesh_dir,
        &mut pack_result.assets,
        Some(&mut sync),
    )?;
    let on_validate_fp = (!args.skip_scripts)
        .then(|| {
            crate::pack::validate::compute_on_validate_scripts_fingerprint(
                &project,
                callback_platform,
            )
        })
        .flatten();
    let mut desktop_doc_validate_ctx = DesktopDocValidateCtx {
        project: &project,
        platform: callback_platform,
        skip_scripts: args.skip_scripts,
        defer_initialize_on_load: args.no_build_callbacks,
        scripts_fingerprint: on_validate_fp.as_deref(),
        managed_runtime: &mut managed_runtime,
        editor_domain_prepared: &mut editor_domain_prepared,
    };
    bake_desktop_yaml_documents_inner(
        &asset_db,
        &paths.data_dir,
        &sico_hierarchy_overrides,
        &pack_result.staged_sources,
        Some(&cache.udoc_dir),
        &mut pack_result.scenes,
        &mut pack_result.assets,
        Some(&mut sync),
        Some(&mut desktop_doc_validate_ctx),
    )?;
    bake_desktop_textures_inner(
        &project,
        &paths.data_dir,
        args.target,
        &cache.utex_dir,
        &mut pack_result.assets,
        Some(&mut sync),
    )?;
    let audio_settings = DesktopAudioSettings::from(
        &unbound_runtime::audio::ProjectAudioSettings::read(&project_root),
    );
    bake_desktop_audio_inner(
        &project,
        &paths.data_dir,
        args.target,
        &cache.audio_dir,
        audio_settings.sample_rate,
        &mut pack_result.assets,
        Some(&mut sync),
    )?;
    // Sync all remaining non-baked runtime assets (fonts, UXML/USS/TSS, TextAssets, LightingData,
    // LightProbes, etc.) directly from their project/cached sources into `<Data>/`.
    sync_remaining_raw_desktop_assets(
        &pack_result,
        &paths.data_dir,
        &cache.utex_dir,
        &cache.udoc_dir,
        &mut sync,
    )?;

    // 4a2. Append `unbound-compat.json` GUID alias rows after all baking so replaced `com.unbound.*`
    //      package assets and shaders resolve by their original Unity GUIDs at runtime.
    append_compat_desktop_asset_aliases(
        &asset_db,
        &mut pack_result.assets,
        &mut pack_result.shader_guids,
    );

    // 4b. Bake `ProjectSettings/*.asset` into `<Data>/ProjectSettings/*.asset.udoc`.
    let project_settings_docs =
        bake_project_settings_docs_incremental(&project_root, &paths.data_dir, &cache, &mut sync)?;

    // 4c. Bake built-in `LegacyRuntime.ttf` and UI Toolkit default theme subset into `<Data>/Resources/`.
    stage_builtin_legacy_font_incremental(&project, &paths.data_dir, &cache, &mut sync)?;
    let _ = crate::desktop_pack_helpers::stage_ui_default_theme_incremental(
        &project,
        &pack_result.assets,
        &paths.data_dir,
        &cache,
        &mut sync,
    )?;

    // 4d. Stage StreamingAssets (project + build processor callbacks + Addressables).
    let streaming_count = stage_desktop_streaming_assets_incremental(
        &project_root,
        &project,
        args.target,
        &additional_streaming_assets,
        &paths.streaming_assets_dir,
        &mut sync,
    )?;

    // 5. Write `<Data>/pack_index.json` and binary `<Data>/boot.ubc` (`UBC1` v100).
    let pack_index = DesktopPackIndex {
        format_version: DESKTOP_PACK_INDEX_VERSION,
        unity_version: project.version.to_string(),
        scenes: pack_result.scenes.clone(),
        assets: pack_result.assets.clone(),
        project_settings_docs,
        audio_settings,
        shader_headers: pack_result.shader_headers.clone(),
    };
    sync.sync_file_from_bytes(
        &paths.data_dir.join("pack_index.json"),
        &serde_json::to_vec(&pack_index)?,
        None,
        false,
    )?;

    let mut boot_cfg = DesktopBootConfig {
        target_os: args.target.as_str().to_string(),
        product_name: product_name.clone(),
        bundle_id: bundle_id.clone(),
        version: version.clone(),
        is_development_build: is_dev,
        first_scene: resolved_scenes[0].0.clone(),
        build_scenes: resolved_scenes.clone(),
        disabled_modules: Vec::new(),
        shader_guids: pack_result.shader_guids.into_iter().collect(),
        shader_headers: pack_result.shader_headers.into_iter().collect(),
        assemblies: desktop_assemblies,
        has_runtime_initializer_manifest,
        runtime_initializers,
        native_plugins,
        preloaded_native_plugins,
        ..Default::default()
    };
    unbound_runtime::config::populate_desktop_boot_config(
        &project,
        "Standalone",
        device,
        &mut boot_cfg,
    );
    crate::desktop_pack_helpers::apply_post_preprocess_boot_overrides(
        &post_preprocess_preloaded,
        &synthesized_rp_globals,
        &mut boot_cfg,
    )?;
    // Ensure Standalone OS & build-mode scripting defines match the compiled player assemblies.
    normalize_standalone_target_defines(
        &mut boot_cfg.scripting_defines,
        args.target,
        is_dev,
        &args.extra_scripting_defines,
    );
    sync.sync_file_from_bytes(
        &paths.data_dir.join("boot.ubc"),
        &boot_cfg.encode_ubc1(),
        None,
        false,
    )?;

    // 6. Stage slim native `unbound-player` binary (including Windows PE resource patching when
    //    targeting Windows), slim `managed-player/`, and target CoreCLR `dotnet/`.
    let player_input_key = stage_player_binary_incremental(
        &project_root,
        &project,
        &paths,
        args.target,
        &playback.player_binary,
        &product_name,
        &version,
        is_dev,
        playback.from_template,
        &cache,
        &mut sync,
    )?;
    stage_managed_player_incremental(
        &paths,
        args.target,
        &playback.managed_dir,
        is_dev,
        playback.from_template,
        &cache,
        &mut sync,
    )?;
    stage_bundled_dotnet_incremental(
        &playback.dotnet_dir,
        args.target,
        &paths.dotnet_dir,
        !is_dev,
        Some(&mut managed_runtime),
        &mut sync,
    )?;

    // 7. Pure-Rust cross-OS icon/metadata injection and macOS `.app` bundle metadata (zero wrapper scripts!).
    stage_window_icon_incremental(&project_root, &project, &paths.data_dir, &cache, &mut sync);
    let icon_file = if args.target == DesktopTarget::Macos {
        stage_macos_app_icon_incremental(
            &project_root,
            &project,
            &paths.resources_dir,
            &cache,
            &mut sync,
        )
    } else {
        None
    };
    if args.target == DesktopTarget::Macos {
        write_macos_bundle_metadata_incremental(
            &paths,
            &MacosPlistMetadata {
                product_name: product_name.clone(),
                executable_name: paths.executable_name.clone(),
                bundle_id: bundle_id.clone(),
                version: version.clone(),
                min_macos_version,
                icon_file,
            },
            &mut sync,
        )?;
    }

    let artifact_path =
        fs::canonicalize(&paths.bundle_root).unwrap_or_else(|_| paths.bundle_root.clone());
    let executable_path =
        fs::canonicalize(&paths.executable_path).unwrap_or_else(|_| paths.executable_path.clone());
    let scene_paths: Vec<String> = resolved_scenes.iter().map(|(p, _)| p.clone()).collect();
    let packed_assets = pack_index.scenes.len() + pack_index.assets.len() + streaming_count;

    let manifest = json!({
        "format": DESKTOP_STANDALONE_FORMAT,
        "target": args.target.as_str(),
        "productName": product_name,
        "bundleId": bundle_id,
        "version": version,
        "configuration": config_label,
        "development": is_dev,
        "scenes": scene_paths,
        "compiledAssemblies": compiled_assemblies,
        "packedAssets": packed_assets,
        "shaderCount": shader_summary.shader_count,
        "shaderVariantCount": shader_summary.variant_count,
        "executable": paths.executable_name,
    });
    sync.sync_file_from_bytes(
        &paths.data_dir.join("manifest.json"),
        serde_json::to_string_pretty(&manifest)?.as_bytes(),
        None,
        false,
    )?;

    // Prune any stale files (deleted scenes, assets, scripts, StreamingAssets, plugins, icons)
    // and empty non-structural directories so incremental outputs match a clean build identically.
    let mut structural_dirs = vec![
        paths.data_dir.clone(),
        paths.managed_dir.clone(),
        paths.facades_dir.clone(),
        paths.assemblies_dir.clone(),
        paths.plugins_dir.clone(),
        paths.streaming_assets_dir.clone(),
        paths.dotnet_dir.clone(),
        paths.data_dir.join("scenes"),
        paths.data_dir.join("ProjectSettings"),
    ];
    if let Some(ref contents) = paths.contents_dir {
        structural_dirs.push(contents.clone());
        structural_dirs.push(contents.join("MacOS"));
        structural_dirs.push(paths.resources_dir.clone());
    }
    let codesig_path = paths
        .bundle_root
        .join("Contents/_CodeSignature/CodeResources");
    let codesig_valid = cfg!(target_os = "macos")
        && args.target == DesktopTarget::Macos
        && !sync.bundle_mutated()
        && sync.is_dest_unchanged_on_disk(&codesig_path);
    let preserve_codesig: &[&str] = if codesig_valid {
        &["Contents/_CodeSignature/CodeResources"]
    } else {
        &[]
    };
    sync.prune_stale_files(&structural_dirs, preserve_codesig)?;

    // Ad-hoc sign the completed macOS `.app` bundle on macOS hosts when any file in the bundle
    // changed (or `_CodeSignature/CodeResources` is absent or tampered) so
    // `codesign --verify --deep --strict` passes without re-signing nested already-signed `.NET`
    // dylibs. Re-record `paths.executable_path` with its `player_input_key` after signing because
    // `codesign` mutates the Mach-O executable in place.
    if args.target == DesktopTarget::Macos && cfg!(target_os = "macos") {
        if sync.bundle_mutated() || !codesig_valid || !codesig_path.is_file() {
            sign_macos_app_bundle(&paths.bundle_root)?;
            sync.record_written_file(&paths.executable_path, Some(player_input_key), true)?;
            if codesig_path.is_file() {
                sync.record_written_file(&codesig_path, None, false)?;
            }
        } else {
            sync.retain_unchanged(&codesig_path)?;
        }
    }

    // Persist incremental bundle manifest strictly under `<project-data>/desktop-build/manifests/`
    // (ZERO cache/manifest files inside the shipped standalone output bundle).
    sync.save_manifest()?;

    if sync.is_incremental_reuse() {
        println!(
            "Incremental bundle sync: {} reused, {} written, {} pruned",
            sync.stats.reused_files, sync.stats.written_files, sync.stats.pruned_files
        );
    }

    let duration_ms = started.elapsed().as_millis() as u64;

    if callbacks_state.has_postprocess() {
        let rt = managed_runtime.get_or_init()?;
        let invoked = crate::build_callbacks::invoke_build_callbacks(
            rt,
            "postprocess",
            callback_platform,
            None,
            &artifact_path,
            None,
            !is_dev,
            false,
            0,
            started.elapsed().as_secs_f64() * 1000.0,
            true,
        )?;
        if !invoked.is_empty() {
            println!("Postprocess build callbacks: {}", invoked.join(", "));
        }
    }

    println!(
        "Built standalone {} player in {:.2}s ({} scene(s), {} assembly(ies), {} packed item(s))",
        args.target.as_str(),
        duration_ms as f64 / 1000.0,
        scene_paths.len(),
        compiled_assemblies.len(),
        packed_assets
    );
    println!("Artifact: {}", artifact_path.display());

    Ok(DesktopBuildReport {
        target: args.target.as_str().to_string(),
        artifact_path,
        executable_path,
        product_name,
        bundle_id,
        version,
        development: is_dev,
        scenes: scene_paths,
        compiled_assemblies,
        packed_assets,
        duration_ms,
    })
}

fn ensure_define(defines: &mut Vec<String>, name: &str) {
    if !defines.iter().any(|d| d == name) {
        defines.push(name.to_string());
    }
}

/// Ensures target-OS Standalone scripting defines (`UNITY_STANDALONE`, `UNITY_64`, and the
/// target OS's `UNITY_STANDALONE_{LINUX,WIN,OSX}`) match `target`, stripping any other desktop
/// OS defines so cross-OS builds never mix host and target defines.
fn normalize_standalone_target_defines(
    defines: &mut Vec<String>,
    target: DesktopTarget,
    development: bool,
    extra_scripting_defines: &[String],
) {
    let target_os_define = target.standalone_os_define();
    let target_platform_define = match target {
        DesktopTarget::Macos => "PLATFORM_STANDALONE_OSX",
        DesktopTarget::Linux => "PLATFORM_STANDALONE_LINUX",
        DesktopTarget::Windows => "PLATFORM_STANDALONE_WIN",
    };
    defines.retain(|d| {
        if matches!(
            d.as_str(),
            "UNITY_STANDALONE_LINUX" | "UNITY_STANDALONE_WIN" | "UNITY_STANDALONE_OSX"
        ) {
            return d == target_os_define;
        }
        if matches!(
            d.as_str(),
            "PLATFORM_STANDALONE_LINUX" | "PLATFORM_STANDALONE_WIN" | "PLATFORM_STANDALONE_OSX"
        ) {
            return d == target_platform_define;
        }
        if d == "UNITY_STANDALONE_LINUX_API" && target != DesktopTarget::Linux {
            return false;
        }
        true
    });
    ensure_define(defines, "UNITY_STANDALONE");
    ensure_define(defines, "UNITY_64");
    ensure_define(defines, target_os_define);
    if development {
        ensure_define(defines, "DEVELOPMENT_BUILD");
        ensure_define(defines, "DEBUG");
    } else {
        defines.retain(|d| d != "DEVELOPMENT_BUILD" && d != "DEBUG");
    }
    for extra in extra_scripting_defines {
        let trimmed = extra.trim();
        if !trimmed.is_empty() {
            ensure_define(defines, trimmed);
        }
    }
}

fn resolve_explicit_scenes(
    project_root: &Path,
    asset_db: &unbound_project::AssetDb,
    explicit_scenes: &[String],
) -> Result<Vec<(String, String)>> {
    let canon_root = fs::canonicalize(project_root).unwrap_or_else(|_| project_root.to_path_buf());
    let mut out = Vec::with_capacity(explicit_scenes.len());
    let mut seen = BTreeSet::new();
    for raw in explicit_scenes {
        let unity_path = validate_relative_unity_path(raw)?;
        if !unity_path.to_ascii_lowercase().ends_with(".unity") {
            bail!("scene override '{raw}' must be a .unity scene path");
        }
        let abs = project_root.join(&unity_path);
        if !abs.is_file() {
            bail!("scene override '{unity_path}' does not exist in project");
        }
        let canon = fs::canonicalize(&abs)?;
        if !canon.starts_with(&canon_root) {
            bail!("scene override '{raw}' resolves outside the project root");
        }
        if !seen.insert(unity_path.clone()) {
            continue;
        }
        let guid = asset_db
            .by_path(&unity_path)
            .map(|a| a.guid.to_string())
            .or_else(|| {
                read_meta_guid(Path::new(&format!("{}.meta", abs.display()))).map(|g| g.to_string())
            })
            .unwrap_or_else(|| synthetic_guid_for_path(&unity_path));
        out.push((unity_path, guid));
    }
    Ok(out)
}

fn resolve_default_build_scenes(
    project_root: &Path,
    project: &Project,
    asset_db: &unbound_project::AssetDb,
    discovered_scenes: &[(String, PathBuf)],
) -> Vec<(String, String)> {
    let enabled_from_settings: Vec<(String, String)> = project
        .settings
        .build_scenes
        .iter()
        .filter(|s| s.enabled && !s.path.is_empty() && project_root.join(&s.path).is_file())
        .map(|s| (s.path.replace('\\', "/"), s.guid.to_string()))
        .collect();
    if !enabled_from_settings.is_empty() {
        return enabled_from_settings;
    }

    discovered_scenes
        .iter()
        .map(|(unity_path, abs)| {
            let guid = asset_db
                .by_path(unity_path)
                .map(|a| a.guid.to_string())
                .or_else(|| {
                    read_meta_guid(Path::new(&format!("{}.meta", abs.display())))
                        .map(|g| g.to_string())
                })
                .unwrap_or_else(|| synthetic_guid_for_path(unity_path));
            (unity_path.clone(), guid)
        })
        .collect()
}

fn validate_relative_unity_path(raw: &str) -> Result<String> {
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty() {
        bail!("scene path must not be empty");
    }
    let path = Path::new(&trimmed);
    if path.is_absolute() {
        bail!("scene path '{raw}' must be relative to the project root (e.g. Assets/Main.unity)");
    }
    for comp in path.components() {
        if matches!(
            comp,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            bail!("scene path '{raw}' must not contain path traversal segments");
        }
    }
    Ok(trimmed)
}

fn synthetic_guid_for_path(unity_path: &str) -> String {
    let hash = blake3::hash(unity_path.as_bytes());
    let bytes = hash.as_bytes();
    let mut s = String::with_capacity(32);
    for b in &bytes[..16] {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn ensure_safe_relative_path(rel: &Path) -> Result<()> {
    for comp in rel.components() {
        if matches!(
            comp,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            bail!(
                "unsafe path component encountered while staging '{}'",
                rel.display()
            );
        }
    }
    Ok(())
}

fn is_desktop_source_only_asset(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "cs" | "asmdef"
            | "asmref"
            | "rsp"
            | "meta"
            | "dll"
            | "so"
            | "dylib"
            | "bundle"
            | "a"
            | "lib"
            | "pdb"
            | "mdb"
            | "cginc"
            | "hlsl"
            | "glslinc"
            | "shadersubgraph"
            | "raytrace"
    )
}

pub(crate) fn is_desktop_shader_source(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(ext.as_str(), "shader" | "shadergraph" | "compute")
}

pub(crate) struct DesktopPackResult {
    pub(crate) scenes: Vec<DesktopPackedScene>,
    pub(crate) assets: Vec<DesktopPackedAsset>,
    pub(crate) shader_guids: BTreeMap<String, String>,
    pub(crate) shader_headers: BTreeMap<String, String>,
    /// Maps a pack-relative path (e.g. `scenes/0.unity` or `assets/Assets/Foo.mat`) to the
    /// authoritative source file on disk (either the project file or a cached Editor-baked YAML)
    /// so incremental builds avoid writing temporary raw YAML files into `<Data>/`.
    pub(crate) staged_sources: HashMap<String, PathBuf>,
}

impl DesktopPackResult {
    pub(crate) fn source_path_for(&self, pack_rel: &str, data_dir: &Path) -> PathBuf {
        self.staged_sources
            .get(pack_rel)
            .cloned()
            .unwrap_or_else(|| data_dir.join(pack_rel))
    }
}

#[cfg(test)]
fn stage_desktop_scenes_and_assets(
    project: &Project,
    discovered: &crate::asset_discovery::DiscoveredAssets,
    resolved_scenes: &[(String, String)],
    data_dir: &Path,
) -> Result<DesktopPackResult> {
    stage_desktop_scenes_and_assets_inner(project, discovered, resolved_scenes, data_dir, false)
}

fn stage_desktop_scenes_and_assets_inner(
    project: &Project,
    discovered: &crate::asset_discovery::DiscoveredAssets,
    resolved_scenes: &[(String, String)],
    data_dir: &Path,
    defer_all_disk_copies: bool,
) -> Result<DesktopPackResult> {
    let scenes_dir = data_dir.join("scenes");
    fs::create_dir_all(&scenes_dir)?;

    let mut packed_scenes = Vec::with_capacity(resolved_scenes.len());
    let mut scene_file_set = BTreeSet::new();
    let mut staged_sources = HashMap::new();
    for (idx, (unity_path, guid)) in resolved_scenes.iter().enumerate() {
        let src = project.root.join(unity_path);
        if !src.is_file() {
            bail!("build scene '{unity_path}' does not exist");
        }
        scene_file_set.insert(src.clone());
        let pack_rel = format!("scenes/{idx}.unity");
        if defer_all_disk_copies {
            staged_sources.insert(pack_rel.clone(), src);
        } else {
            fs::copy(&src, data_dir.join(&pack_rel))
                .with_context(|| format!("staging scene {}", src.display()))?;
        }
        packed_scenes.push(DesktopPackedScene {
            build_index: idx,
            unity_path: unity_path.clone(),
            pack_path: pack_rel,
            guid: guid.clone(),
        });
    }

    let standalone_lighting = project.settings.lighting_encodings("Standalone");
    let mut pack_result = DesktopPackResult {
        scenes: packed_scenes,
        assets: Vec::new(),
        shader_guids: BTreeMap::new(),
        shader_headers: BTreeMap::new(),
        staged_sources,
    };
    let mut seen_guids = BTreeSet::new();

    for asset_path in &discovered.all_reachable_files {
        if scene_file_set.contains(asset_path) {
            continue;
        }
        stage_desktop_asset_entry_inner(
            project,
            discovered,
            asset_path,
            data_dir,
            standalone_lighting,
            &mut seen_guids,
            &mut pack_result,
            defer_all_disk_copies,
        )?;
    }

    pack_result
        .assets
        .sort_by(|a, b| a.unity_path.cmp(&b.unity_path));

    Ok(pack_result)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn stage_desktop_asset_entry(
    project: &Project,
    discovered: &crate::asset_discovery::DiscoveredAssets,
    asset_path: &Path,
    data_dir: &Path,
    standalone_lighting: unbound_compat::LightingEncodings,
    seen_guids: &mut BTreeSet<String>,
    pack_result: &mut DesktopPackResult,
    sync: Option<&mut BundleSyncSession>,
) -> Result<bool> {
    stage_desktop_asset_entry_inner(
        project,
        discovered,
        asset_path,
        data_dir,
        standalone_lighting,
        seen_guids,
        pack_result,
        sync.is_some(),
    )
}

#[allow(clippy::too_many_arguments)]
fn stage_desktop_asset_entry_inner(
    project: &Project,
    discovered: &crate::asset_discovery::DiscoveredAssets,
    asset_path: &Path,
    data_dir: &Path,
    standalone_lighting: unbound_compat::LightingEncodings,
    seen_guids: &mut BTreeSet<String>,
    pack_result: &mut DesktopPackResult,
    defer_all_disk_copies: bool,
) -> Result<bool> {
    if !asset_path.is_file()
        || is_excluded_runtime_asset(asset_path)
        || is_desktop_source_only_asset(asset_path)
    {
        return Ok(false);
    }
    let unity_path = if let Some(u) = discovered.path_to_unity.get(asset_path) {
        u.clone()
    } else if let Ok(rel) = asset_path.strip_prefix(&project.root) {
        rel.to_string_lossy().replace('\\', "/")
    } else {
        return Ok(false);
    };
    if (has_editor_segment(&unity_path)
        && (is_desktop_shader_source(asset_path)
            || asset_path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| {
                    e.eq_ignore_ascii_case("urtshader") || e.eq_ignore_ascii_case("raytrace")
                })))
        || has_test_segment(&unity_path, false)
        || has_native_bundle_segment(&unity_path)
        || unity_path.starts_with("Assets/StreamingAssets/")
    {
        return Ok(false);
    }
    let Some(guid) = discovered.path_to_guid.get(asset_path) else {
        return Ok(false);
    };
    let guid_str = guid.to_string();
    if !seen_guids.insert(guid_str.clone()) {
        return Ok(false);
    }

    // Shader & compute sources are never written as raw files into `<Data>/`; their names,
    // GUIDs, and stripped ShaderLab headers are stored in `boot.ubc` / `pack_index.json`,
    // while compiled WGSL programs live in `shaders.ushader`.
    if is_desktop_shader_source(asset_path) {
        let ext = asset_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if ext == "compute" {
            let kernel_stub = extract_compute_kernel_pragmas(asset_path);
            if !kernel_stub.is_empty() {
                pack_result
                    .shader_headers
                    .insert(unity_path.clone(), kernel_stub);
            }
            pack_result.assets.push(DesktopPackedAsset {
                guid: guid_str,
                unity_path,
                pack_path: String::new(),
                kind: "compute".to_string(),
                main_file_id: 7200000,
                main_name: asset_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(str::to_string),
                shader_name: None,
                texture: None,
                audio: None,
            });
        } else {
            let shader_name =
                extract_packed_shader_metadata(asset_path, &mut pack_result.shader_headers);
            if let Some(ref sname) = shader_name {
                pack_result
                    .shader_guids
                    .insert(guid_str.clone(), sname.clone());
            }
            pack_result.assets.push(DesktopPackedAsset {
                guid: guid_str,
                unity_path,
                pack_path: String::new(),
                kind: "shader".to_string(),
                main_file_id: 4800000,
                main_name: shader_name.clone(),
                shader_name,
                texture: None,
                audio: None,
            });
        }
        return Ok(true);
    }

    let mut kind = packed_asset_kind(asset_path);
    if kind == "unknown" && is_scripted_importer_meta(asset_path) {
        kind = "text";
    }

    let pack_rel = format!("assets/{unity_path}");
    ensure_safe_relative_path(Path::new(&pack_rel))?;

    // Models, textures, and audio clips are baked directly from their source paths into
    // `.umesh`/`.utex`/`.ogg`/`.fsb` (never leaving raw `.fbx`/`.psd`/`.wav` copies behind).
    // When incremental staging is active (`defer_all_disk_copies`), all remaining assets are
    // recorded in `staged_sources` and either baked to `.udoc`/`.sico` or diff-synced into
    // `<Data>/` after baking so no temporary raw YAML copies are written and deleted.
    let deferred_bake = matches!(kind, "model" | "texture" | "audio");
    if !deferred_bake {
        if defer_all_disk_copies {
            pack_result
                .staged_sources
                .insert(pack_rel.clone(), asset_path.to_path_buf());
        } else {
            let dest = data_dir.join(&pack_rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(asset_path, &dest)
                .with_context(|| format!("packing asset {}", asset_path.display()))?;
        }
    }

    let texture = if kind == "texture" {
        parse_desktop_texture_meta(asset_path, standalone_lighting)
    } else {
        None
    };
    let main_file_id = if kind == "yaml" {
        read_yaml_first_file_id(asset_path)
    } else {
        0
    };

    pack_result.assets.push(DesktopPackedAsset {
        guid: guid_str,
        unity_path,
        pack_path: pack_rel,
        kind: kind.to_string(),
        main_file_id,
        main_name: None,
        shader_name: None,
        texture,
        audio: None,
    });
    Ok(true)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DesktopBakeScriptedAssetsResponse {
    #[serde(default)]
    baked_guids: Vec<String>,
    #[serde(default)]
    baked_sico_assets: Vec<crate::desktop_pack_helpers::BakedSicoAsset>,
    #[serde(default)]
    synthesized_rp_globals: Vec<crate::desktop_pack_helpers::SynthesizedRpGlobal>,
    #[serde(default)]
    generated_shaders_by_guid: HashMap<String, Vec<String>>,
}

fn is_desktop_scripted_importer_entry(
    asset_db: &unbound_project::AssetDb,
    project_root: &Path,
    entry: &DesktopPackedAsset,
) -> bool {
    let lower_path = entry.unity_path.to_ascii_lowercase();
    let is_shadergraph =
        lower_path.ends_with(".shadergraph") || lower_path.ends_with(".shadersubgraph");
    if is_shadergraph || entry.kind == "vfx" || lower_path.ends_with(".vfx") {
        return true;
    }
    if let Some(guid) = Guid::parse(&entry.guid)
        && let Some(asset) = asset_db.by_guid(guid)
    {
        if let Some((ref imp_guid, _)) = asset.info.scripted_importer
            && !imp_guid.eq_ignore_ascii_case(unbound_assets::meta::BUILTIN_SCRIPT_GUID)
        {
            return true;
        }
        if is_scripted_importer_meta(&asset.file) {
            return true;
        }
    }
    if !matches!(entry.kind.as_str(), "text" | "unknown" | "texture") {
        return false;
    }
    let src_path = project_root.join(&entry.unity_path);
    if is_scripted_importer_meta(&src_path) {
        return true;
    }
    entry.kind != "texture"
        && !src_path.is_file()
        && entry.unity_path.starts_with("Packages/")
        && !matches!(
            Path::new(&entry.unity_path)
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .as_deref(),
            Some("txt" | "json" | "xml" | "bytes" | "yaml" | "yml" | "csv" | "md")
        )
}

fn has_desktop_scripted_importer_assets(
    asset_db: &unbound_project::AssetDb,
    project_root: &Path,
    assets: &[DesktopPackedAsset],
) -> bool {
    assets
        .iter()
        .any(|entry| is_desktop_scripted_importer_entry(asset_db, project_root, entry))
}

fn ensure_editor_domain_for_bake(
    managed_runtime: &mut crate::execute_method::RuntimeHandle<'_>,
    editor_domain_prepared: &mut bool,
    project: &Project,
    callback_platform: &str,
) -> Result<bool> {
    if *editor_domain_prepared {
        return Ok(managed_runtime.as_ref().is_some());
    }
    if let crate::execute_method::RuntimeHandle::Owned(owned_slot) = managed_runtime {
        let prep = crate::build_callbacks::prepare_editor_build_callbacks(
            project,
            callback_platform,
            None,
            &[],
            true,
            false,
            false,
            owned_slot,
        )?;
        *editor_domain_prepared = prep.editor_domain_loaded;
    }
    Ok(*editor_domain_prepared && managed_runtime.as_ref().is_some())
}

fn compute_extensions_fingerprint(
    discovered: &crate::asset_discovery::DiscoveredAssets,
    asset_db: &unbound_project::AssetDb,
    exts: &[&str],
) -> String {
    let matches_ext = |path: &Path| {
        path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            let lower = e.to_ascii_lowercase();
            exts.iter().any(|x| *x == lower)
        })
    };

    let mut support_files: Vec<(String, PathBuf)> = Vec::new();
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    for p in &discovered.all_reachable_files {
        if p.is_file() && matches_ext(p) && seen.insert(p.clone()) {
            let name = discovered
                .path_to_unity
                .get(p)
                .cloned()
                .unwrap_or_else(|| p.to_string_lossy().into_owned());
            support_files.push((name, p.clone()));
        }
    }
    for asset in asset_db.iter() {
        if asset.file.is_file() && matches_ext(&asset.file) && seen.insert(asset.file.clone()) {
            support_files.push((asset.path.clone(), asset.file.clone()));
        }
    }
    support_files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let mut to_hash = Vec::with_capacity(support_files.len() * 2);
    for (_, p) in &support_files {
        to_hash.push(p.clone());
        let meta = PathBuf::from(format!("{}.meta", p.display()));
        if meta.is_file() {
            to_hash.push(meta);
        }
    }
    let hashes = hash_files_parallel(&to_hash);
    let mut h = blake3::Hasher::new();
    for (name, p) in support_files {
        h.update(name.as_bytes());
        h.update(b"\0");
        if let Some(d) = hashes.get(&p) {
            h.update(d.as_bytes());
        }
        h.update(b"\0");
        let meta = PathBuf::from(format!("{}.meta", p.display()));
        if let Some(d) = hashes.get(&meta) {
            h.update(d.as_bytes());
        }
        h.update(b"\0");
    }
    h.finalize().to_hex().to_string()
}

/// Copies the owned `GeneratedShaders/` files reported by `bake-scripted-assets` for one item
/// into `<work_dir>/generated-shaders/` and returns `rel_path -> blake3_hex`.
fn capture_owned_generated_shaders(
    unbound_dir: &Path,
    reported_rels: Option<&Vec<String>>,
    dest_dir: &Path,
) -> Result<BTreeMap<String, String>> {
    let Some(rels) = reported_rels else {
        return Ok(BTreeMap::new());
    };
    let live_gen_dir = unbound_dir.join("GeneratedShaders");
    let mut out = BTreeMap::new();
    for rel in rels {
        if rel.is_empty() || rel.contains("..") || Path::new(rel).is_absolute() {
            continue;
        }
        let src = live_gen_dir.join(rel);
        if !src.is_file() {
            continue;
        }
        let dst = dest_dir.join(rel);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(&src, &dst).with_context(|| {
            format!(
                "caching generated shader {} -> {}",
                src.display(),
                dst.display()
            )
        })?;
        let digest = hash_file_blake3(&dst)?;
        out.insert(rel.clone(), digest);
    }
    Ok(out)
}

/// Classifies the cached outcome for a single `ScriptedImporter` asset after `bake-scripted-assets`
/// completes, preserving owned `GeneratedShaders/` files for shader/compute-only importers (such as
/// `.urtshader` or custom `Shader`/`ComputeShader` importers) that emit neither SICO nor YAML.
fn classify_scripted_item_outcome(
    is_shadergraph: bool,
    work_dir: &Path,
    sico: Option<&crate::desktop_pack_helpers::BakedSicoAsset>,
    baked_yaml: bool,
    item_gen_shaders: BTreeMap<String, String>,
) -> CachedScriptedItemOutcome {
    if let Some(sico) = sico {
        let hier_rel = (!sico.hierarchy_path.is_empty()
            && Path::new(&sico.hierarchy_path).is_file())
        .then(|| "hierarchy.prefab.yaml".to_string());
        CachedScriptedItemOutcome::BakedSico {
            sico_rel_file: "baked.sico".to_string(),
            hierarchy_rel_file: hier_rel,
            main_file_id: sico.main_file_id,
            external_guids: sico.external_guids.clone(),
            generated_shaders: item_gen_shaders,
        }
    } else if is_shadergraph {
        let _ = fs::remove_file(work_dir.join("shadergraph.yaml"));
        CachedScriptedItemOutcome::BakedShaderGraph {
            generated_shaders: item_gen_shaders,
        }
    } else if baked_yaml && work_dir.join("baked.yaml").is_file() {
        let main_file_id = read_yaml_first_file_id(&work_dir.join("baked.yaml"));
        CachedScriptedItemOutcome::BakedYaml {
            rel_file: "baked.yaml".to_string(),
            main_file_id,
            generated_shaders: item_gen_shaders,
        }
    } else if !item_gen_shaders.is_empty() {
        CachedScriptedItemOutcome::BakedShaderGraph {
            generated_shaders: item_gen_shaders,
        }
    } else {
        CachedScriptedItemOutcome::Skipped
    }
}

/// Validates and loads a cached `ScriptedImporter` item outcome from `<entry_dir>/manifest.json`.
fn try_load_scripted_item_cache(entry_dir: &Path) -> Option<CachedScriptedItemOutcome> {
    let manifest_path = entry_dir.join("manifest.json");
    let gen_cache_dir = entry_dir.join("generated-shaders");
    fs::read_to_string(&manifest_path)
        .ok()
        .and_then(|s| serde_json::from_str::<CachedScriptedItemManifest>(&s).ok())
        .filter(|m| m.format_version == DESKTOP_SCRIPTED_IMPORTER_CACHE_VERSION)
        .filter(|m| match &m.outcome {
            CachedScriptedItemOutcome::Skipped => true,
            CachedScriptedItemOutcome::BakedYaml {
                rel_file,
                generated_shaders,
                ..
            } => {
                entry_dir.join(rel_file).is_file()
                    && generated_shaders
                        .keys()
                        .all(|rel| gen_cache_dir.join(rel).is_file())
            }
            CachedScriptedItemOutcome::BakedSico {
                sico_rel_file,
                hierarchy_rel_file,
                generated_shaders,
                ..
            } => {
                entry_dir.join(sico_rel_file).is_file()
                    && hierarchy_rel_file
                        .as_deref()
                        .is_none_or(|h| entry_dir.join(h).is_file())
                    && generated_shaders
                        .keys()
                        .all(|rel| gen_cache_dir.join(rel).is_file())
            }
            CachedScriptedItemOutcome::BakedShaderGraph { generated_shaders } => generated_shaders
                .keys()
                .all(|rel| gen_cache_dir.join(rel).is_file()),
        })
        .map(|m| m.outcome)
}

/// Content-hash-cached incremental version of Editor `ScriptedImporter` baking
/// (`.shadergraph`, `.inputactions`, `.vfx`, `.psb`, custom `ScriptedImporter` assets).
#[allow(clippy::too_many_arguments)]
fn bake_desktop_scripted_importer_assets_incremental(
    managed_runtime: &mut crate::execute_method::RuntimeHandle<'_>,
    editor_domain_prepared: &mut bool,
    callback_platform: &str,
    project: &Project,
    asset_db: &unbound_project::AssetDb,
    discovered: &crate::asset_discovery::DiscoveredAssets,
    data_dir: &Path,
    target: DesktopTarget,
    cache: &DesktopCacheLayout,
    editor_env_fp: &str,
    pack_result: &mut DesktopPackResult,
    extra_shader_files: &mut Vec<PathBuf>,
    sync: &mut BundleSyncSession,
) -> Result<HashMap<Guid, PathBuf>> {
    struct ScriptedCandidate {
        guid_lower: String,
        guid: String,
        is_shadergraph: bool,
        item_key: String,
        entry_dir: PathBuf,
    }

    let mut candidates = Vec::new();
    let mut has_any_graph_asset = false;
    let mut has_any_vfx = false;
    for entry in &pack_result.assets {
        if !is_desktop_scripted_importer_entry(asset_db, &project.root, entry) {
            continue;
        }
        let lower_path = entry.unity_path.to_ascii_lowercase();
        let is_shadergraph =
            lower_path.ends_with(".shadergraph") || lower_path.ends_with(".shadersubgraph");
        let is_vfx = entry.kind == "vfx" || lower_path.ends_with(".vfx");
        let is_urtshader = lower_path.ends_with(".urtshader");
        let writes_generated_shaders = is_shadergraph || is_vfx || is_urtshader;
        if !is_shadergraph && entry.pack_path.is_empty() {
            continue;
        }
        if writes_generated_shaders {
            has_any_graph_asset = true;
        }
        if is_vfx {
            has_any_vfx = true;
        }
        let src_path = if !entry.pack_path.is_empty() {
            pack_result.source_path_for(&entry.pack_path, data_dir)
        } else {
            resolve_unity_source_path(project, &entry.unity_path)
        };
        let meta_path = PathBuf::from(format!("{}.meta", src_path.display()));
        let src_hash = if src_path.is_file() {
            hash_file_blake3(&src_path).unwrap_or_default()
        } else {
            String::new()
        };
        let meta_hash = if meta_path.is_file() {
            hash_file_blake3(&meta_path).unwrap_or_default()
        } else {
            String::new()
        };
        candidates.push((
            entry,
            is_shadergraph,
            is_vfx,
            writes_generated_shaders,
            src_hash,
            meta_hash,
        ));
    }
    if candidates.is_empty() {
        sync_generated_shaders_dir(&project.unbound_dir(), &BTreeMap::new())?;
        return Ok(HashMap::new());
    }

    let graph_support_fp = if has_any_graph_asset {
        compute_extensions_fingerprint(
            discovered,
            asset_db,
            &["shadersubgraph", "hlsl", "cginc", "vfxoperator", "vfxblock"],
        )
    } else {
        String::new()
    };
    let vfx_shadergraph_fp = if has_any_vfx {
        compute_extensions_fingerprint(discovered, asset_db, &["shadergraph"])
    } else {
        String::new()
    };

    let items: Vec<ScriptedCandidate> = candidates
        .into_iter()
        .map(
            |(entry, is_shadergraph, is_vfx, writes_generated_shaders, src_hash, meta_hash)| {
                let mut h = blake3::Hasher::new();
                h.update(&DESKTOP_SCRIPTED_IMPORTER_CACHE_VERSION.to_le_bytes());
                h.update(target.as_str().as_bytes());
                h.update(b"\0");
                h.update(editor_env_fp.as_bytes());
                h.update(b"\0");
                h.update(entry.guid.to_ascii_lowercase().as_bytes());
                h.update(b"\0");
                h.update(entry.unity_path.as_bytes());
                h.update(b"\0");
                h.update(entry.kind.as_bytes());
                h.update(b"\0");
                h.update(src_hash.as_bytes());
                h.update(b"\0");
                h.update(meta_hash.as_bytes());
                if writes_generated_shaders {
                    h.update(b"\0graph_support\0");
                    h.update(graph_support_fp.as_bytes());
                }
                if is_vfx {
                    h.update(b"\0vfx_shadergraphs\0");
                    h.update(vfx_shadergraph_fp.as_bytes());
                }
                let item_key = h.finalize().to_hex()[..32].to_string();
                let entry_dir = cache.scripted_importers_dir.join(&item_key);
                ScriptedCandidate {
                    guid_lower: entry.guid.to_ascii_lowercase(),
                    guid: entry.guid.clone(),
                    is_shadergraph,
                    item_key,
                    entry_dir,
                }
            },
        )
        .collect();

    let mut resolved_outcomes: HashMap<String, (PathBuf, CachedScriptedItemOutcome)> =
        HashMap::new();
    let mut miss_indices: Vec<usize> = Vec::new();
    let mut cached_hits = 0usize;

    for (idx, cand) in items.iter().enumerate() {
        if let Some(outcome) = try_load_scripted_item_cache(&cand.entry_dir) {
            resolved_outcomes.insert(cand.guid_lower.clone(), (cand.entry_dir.clone(), outcome));
            cached_hits += 1;
        } else {
            miss_indices.push(idx);
        }
    }

    if !miss_indices.is_empty()
        && ensure_editor_domain_for_bake(
            managed_runtime,
            editor_domain_prepared,
            project,
            callback_platform,
        )?
        && let Some(rt) = managed_runtime.as_ref()
    {
        fs::create_dir_all(&cache.scripted_importers_dir)?;
        let scratch_base = cache
            .scripted_importers_dir
            .join(format!(".batch-tmp-{}", unique_tmp_suffix()));
        fs::create_dir_all(&scratch_base)?;

        // Run ALL missed ScriptedImporter items in one batch RPC so `BuildCallbacksHost.cs`
        // preserves `.shadersubgraph -> .shadergraph -> .vfx` ordering, reuses `s_Files` cleanly
        // without disturbing `<project-data>/GeneratedShaders/`, and reports each item's exact
        // owned generated shader files directly from `file.Objects.Values`.
        let mut req_items = Vec::with_capacity(miss_indices.len());
        for &idx in &miss_indices {
            let cand = &items[idx];
            let work_dir = scratch_base.join(&cand.item_key);
            fs::create_dir_all(&work_dir)?;
            let (out_path, sico_out, hier_out) = if cand.is_shadergraph {
                (
                    work_dir.join("shadergraph.yaml"),
                    String::new(),
                    String::new(),
                )
            } else {
                (
                    work_dir.join("baked.yaml"),
                    work_dir.join("baked.sico").to_string_lossy().into_owned(),
                    work_dir
                        .join("hierarchy.prefab.yaml")
                        .to_string_lossy()
                        .into_owned(),
                )
            };
            req_items.push(json!({
                "guid": cand.guid,
                "outputPath": out_path.to_string_lossy(),
                "sicoOutputPath": sico_out,
                "hierarchyOutputPath": hier_out,
            }));
        }

        let resp_res: Result<DesktopBakeScriptedAssetsResponse> = rt
            .call("bake-scripted-assets", &json!({ "assets": req_items }))
            .context("baking ScriptedImporter assets for desktop player");
        let resp = match resp_res {
            Ok(r) => r,
            Err(err) => {
                let _ = fs::remove_dir_all(&scratch_base);
                return Err(err);
            }
        };

        let baked_set: BTreeSet<String> = resp
            .baked_guids
            .into_iter()
            .map(|g| g.to_ascii_lowercase())
            .collect();
        let sico_by_guid: HashMap<String, crate::desktop_pack_helpers::BakedSicoAsset> = resp
            .baked_sico_assets
            .into_iter()
            .map(|s| (s.guid.trim().to_ascii_lowercase(), s))
            .collect();
        let gen_by_guid: HashMap<String, Vec<String>> = resp
            .generated_shaders_by_guid
            .into_iter()
            .map(|(g, files)| (g.trim().to_ascii_lowercase(), files))
            .collect();

        for &idx in &miss_indices {
            let cand = &items[idx];
            let work_dir = scratch_base.join(&cand.item_key);
            let item_gen_shaders = capture_owned_generated_shaders(
                &project.unbound_dir(),
                gen_by_guid.get(&cand.guid_lower),
                &work_dir.join("generated-shaders"),
            )?;

            let outcome = classify_scripted_item_outcome(
                cand.is_shadergraph,
                &work_dir,
                sico_by_guid.get(&cand.guid_lower),
                baked_set.contains(&cand.guid_lower),
                item_gen_shaders,
            );

            let manifest = CachedScriptedItemManifest {
                format_version: DESKTOP_SCRIPTED_IMPORTER_CACHE_VERSION,
                outcome: outcome.clone(),
            };
            write_bytes_atomic(
                &work_dir.join("manifest.json"),
                &serde_json::to_vec(&manifest)?,
            )?;
            publish_cache_dir_atomic(&work_dir, &cand.entry_dir, "manifest.json")?;
            resolved_outcomes.insert(cand.guid_lower.clone(), (cand.entry_dir.clone(), outcome));
        }

        let _ = fs::remove_dir_all(&scratch_base);
    }

    // Materialize the exact union of generated `.shader`/`.compute` files from all active items
    // into `<project-data>/GeneratedShaders/` and prune any orphans from deleted/edited graphs.
    let mut desired_gen_shaders: BTreeMap<String, (PathBuf, String)> = BTreeMap::new();
    for (entry_dir, outcome) in resolved_outcomes.values() {
        let gen_map = match outcome {
            CachedScriptedItemOutcome::BakedShaderGraph { generated_shaders }
            | CachedScriptedItemOutcome::BakedSico {
                generated_shaders, ..
            }
            | CachedScriptedItemOutcome::BakedYaml {
                generated_shaders, ..
            } => Some(generated_shaders),
            CachedScriptedItemOutcome::Skipped => None,
        };
        if let Some(gen_map) = gen_map {
            let gen_cache_dir = entry_dir.join("generated-shaders");
            for (rel, digest) in gen_map {
                desired_gen_shaders.insert(rel.clone(), (gen_cache_dir.join(rel), digest.clone()));
            }
        }
    }
    sync_generated_shaders_dir(&project.unbound_dir(), &desired_gen_shaders)?;

    let mut baked_yaml_count = 0usize;
    let mut baked_sico_list = Vec::new();
    for entry in pack_result.assets.iter_mut() {
        let lower = entry.guid.to_ascii_lowercase();
        let Some((entry_dir, outcome)) = resolved_outcomes.get(&lower) else {
            continue;
        };
        match outcome {
            CachedScriptedItemOutcome::BakedYaml {
                rel_file,
                main_file_id,
                generated_shaders: _,
            } => {
                if !entry.pack_path.is_empty() {
                    let cached_yaml = entry_dir.join(rel_file);
                    if cached_yaml.is_file() {
                        entry.kind = "yaml".to_string();
                        entry.main_file_id = *main_file_id;
                        pack_result
                            .staged_sources
                            .insert(entry.pack_path.clone(), cached_yaml);
                        baked_yaml_count += 1;
                    }
                }
            }
            CachedScriptedItemOutcome::BakedSico {
                sico_rel_file,
                hierarchy_rel_file,
                main_file_id,
                external_guids,
                generated_shaders: _,
            } => {
                let sico_path = entry_dir.join(sico_rel_file);
                let hierarchy_path = hierarchy_rel_file
                    .as_deref()
                    .map(|h| entry_dir.join(h).to_string_lossy().into_owned())
                    .unwrap_or_default();
                baked_sico_list.push(crate::desktop_pack_helpers::BakedSicoAsset {
                    guid: lower,
                    sico_path: sico_path.to_string_lossy().into_owned(),
                    hierarchy_path,
                    main_file_id: *main_file_id,
                    external_guids: external_guids.clone(),
                });
            }
            CachedScriptedItemOutcome::BakedShaderGraph { .. }
            | CachedScriptedItemOutcome::Skipped => {}
        }
    }

    if baked_yaml_count > 0 || cached_hits > 0 {
        println!(
            "Baked {} ScriptedImporter asset(s) for desktop player ({cached_hits} cached)",
            items.len()
        );
    }

    let has_vfx_assets = pack_result
        .assets
        .iter()
        .any(|a| a.kind == "vfx" || a.unity_path.to_ascii_lowercase().ends_with(".vfx"));
    if has_vfx_assets {
        stage_vfx_package_runtime_shaders(project, discovered, data_dir, pack_result, Some(sync))?;
    }

    let hierarchy_overrides = if baked_sico_list.is_empty() {
        HashMap::new()
    } else {
        crate::desktop_pack_helpers::apply_baked_sico_assets(
            project,
            asset_db,
            discovered,
            data_dir,
            &baked_sico_list,
            pack_result,
            extra_shader_files,
            Some(sync),
        )?
    };
    Ok(hierarchy_overrides)
}

/// Stages the Visual Effect Graph package's runtime helper compute shaders (indirect argument
/// filling, buffer copying, strip updates, and particle sorting) into `pack_result` so standalone
/// players can load them via `AssetDatabaseRuntime.TryInfoByPath` without `UnityEditor`.
fn stage_vfx_package_runtime_shaders(
    project: &Project,
    discovered: &crate::asset_discovery::DiscoveredAssets,
    data_dir: &Path,
    pack_result: &mut DesktopPackResult,
    mut sync: Option<&mut BundleSyncSession>,
) -> Result<()> {
    const VFX_HELPER_COMPUTE_SHADERS: &[&str] = &[
        "Shaders/VFXCopyBuffer.compute",
        "Shaders/VFXFillIndirectArgs.compute",
        "Shaders/UpdateStrips.compute",
        "Shaders/Sort.compute",
    ];
    let Some(vfx_pkg) = project
        .packages
        .iter()
        .find(|p| p.name == "com.unity.visualeffectgraph")
        .or_else(|| {
            project
                .packages
                .iter()
                .find(|p| p.matches_name("com.unity.visualeffectgraph"))
        })
    else {
        return Ok(());
    };
    let mut seen_guids: BTreeSet<String> = pack_result
        .assets
        .iter()
        .map(|a| a.guid.to_ascii_lowercase())
        .collect();
    let standalone_lighting = project.settings.lighting_encodings("Standalone");
    let mut staged = 0usize;
    for rel in VFX_HELPER_COMPUTE_SHADERS {
        let disk_path = vfx_pkg.root.join(rel);
        if !disk_path.is_file() {
            continue;
        }
        if stage_desktop_asset_entry(
            project,
            discovered,
            &disk_path,
            data_dir,
            standalone_lighting,
            &mut seen_guids,
            pack_result,
            sync.as_deref_mut(),
        )? {
            staged += 1;
        }
    }
    if staged > 0 {
        pack_result
            .assets
            .sort_by(|a, b| a.unity_path.cmp(&b.unity_path));
    }
    Ok(())
}

fn collect_rp_global_settings_guids(project: &Project) -> BTreeSet<String> {
    let graphics_path = project.root.join("ProjectSettings/GraphicsSettings.asset");
    let Ok(docs) = unbound_scene::read_documents(&graphics_path) else {
        return BTreeSet::new();
    };
    let mut global_guids: BTreeSet<String> = BTreeSet::new();
    for doc in &docs {
        if let Some(map) = doc
            .body
            .get("m_RenderPipelineGlobalSettingsMap")
            .and_then(unbound_yaml::Value::as_map)
        {
            for (_, val) in map.iter() {
                if let Some(g) = val
                    .get("guid")
                    .and_then(unbound_yaml::Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| s.len() == 32)
                {
                    global_guids.insert(g);
                }
            }
        }
    }
    global_guids
}

/// Content-hash-cached incremental version of `RenderPipelineGlobalSettings` population and
/// fallback synthesis.
#[allow(clippy::too_many_arguments)]
fn bake_desktop_rp_global_settings_incremental(
    managed_runtime: &mut crate::execute_method::RuntimeHandle<'_>,
    editor_domain_prepared: &mut bool,
    callback_platform: &str,
    project: &Project,
    asset_db: &unbound_project::AssetDb,
    discovered: &crate::asset_discovery::DiscoveredAssets,
    data_dir: &Path,
    target: DesktopTarget,
    cache: &DesktopCacheLayout,
    editor_env_fp: &str,
    pack_result: &mut DesktopPackResult,
    extra_shader_files: &mut Vec<PathBuf>,
    sync: &mut BundleSyncSession,
) -> Result<Vec<(String, String, i64)>> {
    let global_guids = collect_rp_global_settings_guids(project);
    let custom_rp_guids =
        crate::desktop_pack_helpers::collect_custom_render_pipeline_guids(project);
    let uses_custom_rp = !custom_rp_guids.is_empty();
    if global_guids.is_empty() && !uses_custom_rp {
        return Ok(Vec::new());
    }

    let mut matched_entries: Vec<(String, String)> = Vec::new();
    for entry in &pack_result.assets {
        let lower = entry.guid.to_ascii_lowercase();
        if global_guids.contains(&lower) && !entry.pack_path.is_empty() {
            matched_entries.push((lower, entry.pack_path.clone()));
        }
    }
    if matched_entries.is_empty() && !uses_custom_rp {
        return Ok(Vec::new());
    }

    // Compute content-hash cache key covering ProjectSettings, every RP global & custom pipeline
    // asset (+ `.meta`), target OS, and the Editor script/package environment fingerprint.
    let mut hash_inputs: Vec<PathBuf> = Vec::new();
    let graphics_path = project.root.join("ProjectSettings/GraphicsSettings.asset");
    let quality_path = project.root.join("ProjectSettings/QualitySettings.asset");
    if graphics_path.is_file() {
        hash_inputs.push(graphics_path.clone());
    }
    if quality_path.is_file() {
        hash_inputs.push(quality_path.clone());
    }
    for (_, pack_path) in &matched_entries {
        let src = pack_result.source_path_for(pack_path, data_dir);
        if src.is_file() {
            hash_inputs.push(src.clone());
            let meta = PathBuf::from(format!("{}.meta", src.display()));
            if meta.is_file() {
                hash_inputs.push(meta);
            }
        }
    }
    for rp_guid in &custom_rp_guids {
        if let Some(parsed) = Guid::parse(rp_guid)
            && let Some(p) = discovered
                .guid_to_path
                .get(&parsed)
                .or_else(|| asset_db.by_guid(parsed).map(|a| &a.file))
            && p.is_file()
        {
            hash_inputs.push(p.clone());
            let meta = PathBuf::from(format!("{}.meta", p.display()));
            if meta.is_file() {
                hash_inputs.push(meta);
            }
        }
    }
    let file_hashes = hash_files_parallel(&hash_inputs);

    let mut hasher = blake3::Hasher::new();
    hasher.update(&DESKTOP_RP_GLOBAL_CACHE_VERSION.to_le_bytes());
    hasher.update(target.as_str().as_bytes());
    hasher.update(b"\0");
    hasher.update(editor_env_fp.as_bytes());
    hasher.update(b"\0");
    for p in [&graphics_path, &quality_path] {
        if let Some(d) = file_hashes.get(p) {
            hasher.update(d.as_bytes());
        }
        hasher.update(b"\0");
    }
    let mut sorted_matched = matched_entries.clone();
    sorted_matched.sort();
    for (g, pack_path) in &sorted_matched {
        hasher.update(g.as_bytes());
        hasher.update(b"\0");
        let src = pack_result.source_path_for(pack_path, data_dir);
        if let Some(d) = file_hashes.get(&src) {
            hasher.update(d.as_bytes());
        }
        let meta = PathBuf::from(format!("{}.meta", src.display()));
        if let Some(d) = file_hashes.get(&meta) {
            hasher.update(d.as_bytes());
        }
        hasher.update(b"\0");
    }
    for rp_guid in &custom_rp_guids {
        hasher.update(rp_guid.as_bytes());
        hasher.update(b"\0");
        if let Some(parsed) = Guid::parse(rp_guid)
            && let Some(p) = discovered
                .guid_to_path
                .get(&parsed)
                .or_else(|| asset_db.by_guid(parsed).map(|a| &a.file))
        {
            if let Some(d) = file_hashes.get(p) {
                hasher.update(d.as_bytes());
            }
            let meta = PathBuf::from(format!("{}.meta", p.display()));
            if let Some(d) = file_hashes.get(&meta) {
                hasher.update(d.as_bytes());
            }
        }
        hasher.update(b"\0");
    }
    let rp_key = hasher.finalize().to_hex()[..32].to_string();
    let entry_dir = cache.rp_globals_dir.join(&rp_key);
    let manifest_path = entry_dir.join("manifest.json");

    let cached_manifest = fs::read_to_string(&manifest_path)
        .ok()
        .and_then(|s| serde_json::from_str::<CachedRpGlobalsManifest>(&s).ok())
        .filter(|m| m.format_version == DESKTOP_RP_GLOBAL_CACHE_VERSION)
        .filter(|m| {
            m.populated.values().all(|f| entry_dir.join(f).is_file())
                && m.synthesized
                    .iter()
                    .all(|s| entry_dir.join(&s.rel_file).is_file())
        });

    let (manifest, from_cache) = if let Some(m) = cached_manifest {
        (m, true)
    } else {
        if !ensure_editor_domain_for_bake(
            managed_runtime,
            editor_domain_prepared,
            project,
            callback_platform,
        )? {
            return Ok(Vec::new());
        }
        let Some(rt) = managed_runtime.as_ref() else {
            return Ok(Vec::new());
        };
        fs::create_dir_all(&cache.rp_globals_dir)?;
        let work_dir = cache
            .rp_globals_dir
            .join(format!("{rp_key}.tmp.{}", unique_tmp_suffix()));
        let pop_dir = work_dir.join("populated");
        let synth_dir = work_dir.join("synthesized");
        fs::create_dir_all(&pop_dir)?;
        fs::create_dir_all(&synth_dir)?;

        let mut req_items = Vec::with_capacity(matched_entries.len());
        for (guid_lower, _) in &matched_entries {
            let out_path = pop_dir.join(format!("{guid_lower}.asset"));
            req_items.push(json!({
                "guid": guid_lower,
                "outputPath": out_path.to_string_lossy(),
            }));
        }

        let resp_res: Result<DesktopBakeScriptedAssetsResponse> = rt
            .call(
                "bake-rp-global-settings",
                &json!({
                    "assets": req_items,
                    "fallbackOutputDir": synth_dir.to_string_lossy(),
                    "customPipelineGuids": custom_rp_guids,
                }),
            )
            .context("populating RenderPipelineGlobalSettings assets for desktop player");
        let resp = match resp_res {
            Ok(r) => r,
            Err(err) => {
                let _ = fs::remove_dir_all(&work_dir);
                return Err(err);
            }
        };

        let mut populated = BTreeMap::new();
        for g in &resp.baked_guids {
            let lower = g.trim().to_ascii_lowercase();
            let rel = format!("populated/{lower}.asset");
            if work_dir.join(&rel).is_file() {
                populated.insert(lower, rel);
            }
        }
        let mut synthesized = Vec::new();
        for s in &resp.synthesized_rp_globals {
            let src = PathBuf::from(&s.output_path);
            if !src.is_file() {
                continue;
            }
            if let Ok(rel) = src.strip_prefix(&work_dir) {
                synthesized.push(CachedSynthesizedRpGlobal {
                    pipeline_type: s.pipeline_type.clone(),
                    guid: s.guid.clone(),
                    file_id: s.file_id,
                    rel_file: rel.to_string_lossy().replace('\\', "/"),
                });
            }
        }

        let manifest = CachedRpGlobalsManifest {
            format_version: DESKTOP_RP_GLOBAL_CACHE_VERSION,
            populated,
            synthesized,
        };
        write_bytes_atomic(
            &work_dir.join("manifest.json"),
            &serde_json::to_vec(&manifest)?,
        )?;
        publish_cache_dir_atomic(&work_dir, &entry_dir, "manifest.json")?;
        (manifest, false)
    };

    if !manifest.populated.is_empty() {
        let mut ref_guids = Vec::new();
        for (guid_lower, pack_path) in &matched_entries {
            if let Some(rel) = manifest.populated.get(guid_lower) {
                let cached_path = entry_dir.join(rel);
                if cached_path.is_file() {
                    pack_result
                        .staged_sources
                        .insert(pack_path.clone(), cached_path.clone());
                    if let Ok(yaml) = fs::read_to_string(&cached_path) {
                        ref_guids.extend(scan_yaml_guid_references(&yaml));
                    }
                }
            }
        }
        let extra_staged = crate::desktop_pack_helpers::stage_transitive_guids(
            project,
            asset_db,
            discovered,
            data_dir,
            ref_guids,
            pack_result,
            extra_shader_files,
            Some(sync),
        )?;
        if extra_staged > 0 {
            pack_result
                .assets
                .sort_by(|a, b| a.unity_path.cmp(&b.unity_path));
        }
        println!(
            "Populated {} RenderPipelineGlobalSettings asset(s) (+{} resource(s)) for desktop player{}",
            manifest.populated.len(),
            extra_staged,
            if from_cache { " (cached)" } else { "" }
        );
    }

    if manifest.synthesized.is_empty() {
        return Ok(Vec::new());
    }
    let synth_items: Vec<crate::desktop_pack_helpers::SynthesizedRpGlobal> = manifest
        .synthesized
        .iter()
        .map(|s| crate::desktop_pack_helpers::SynthesizedRpGlobal {
            pipeline_type: s.pipeline_type.clone(),
            guid: s.guid.clone(),
            file_id: s.file_id,
            output_path: entry_dir.join(&s.rel_file).to_string_lossy().into_owned(),
        })
        .collect();
    crate::desktop_pack_helpers::stage_synthesized_rp_globals(
        project,
        asset_db,
        discovered,
        data_dir,
        &synth_items,
        pack_result,
        extra_shader_files,
        Some(sync),
    )
}

fn parse_desktop_texture_meta(
    asset_path: &Path,
    lighting: unbound_compat::LightingEncodings,
) -> Option<DesktopPackedTextureMeta> {
    let parsed = parse_texture_meta(asset_path, lighting, DESKTOP_TEXTURE_META_POLICY)?;
    Some(DesktopPackedTextureMeta {
        srgb: parsed.srgb,
        filter_mode: parsed.filter_mode,
        wrap_u: parsed.wrap_u,
        wrap_v: parsed.wrap_v,
        wrap_w: parsed.wrap_w,
        aniso_level: parsed.aniso_level,
        readable: parsed.readable,
        alpha_is_transparency: parsed.alpha_is_transparency,
        is_cubemap: parsed.is_cubemap,
        usage_mode: parsed.usage_mode,
        ignore_mipmap_limit: parsed.ignore_mipmap_limit,
        sprites: parsed
            .sprites
            .into_iter()
            .map(|s| DesktopPackedSpriteMeta {
                file_id: s.file_id,
                name: s.name,
                sprite_id: s.sprite_id,
                rect: s.rect,
                pivot: s.pivot,
                border: s.border,
                pixels_per_unit: s.pixels_per_unit,
                mesh_type: s.mesh_type,
                polygon: s.polygon,
            })
            .collect(),
        secondary_textures: parsed
            .secondary_textures
            .into_iter()
            .map(|t| DesktopPackedSecondaryTexture {
                name: t.name,
                guid: t.guid,
            })
            .collect(),
    })
}

#[cfg(test)]
fn bake_desktop_models(
    project: &Project,
    db: &unbound_project::AssetDb,
    data_dir: &Path,
    assets: &mut [DesktopPackedAsset],
) -> Result<()> {
    let cache_dir = project.unbound_dir().join("desktop-model-cache");
    bake_desktop_models_inner(
        project,
        db,
        data_dir,
        DesktopTarget::Linux,
        &cache_dir,
        assets,
        None,
    )
}

fn bake_desktop_models_inner(
    project: &Project,
    db: &unbound_project::AssetDb,
    data_dir: &Path,
    target: DesktopTarget,
    cache_dir: &Path,
    assets: &mut [DesktopPackedAsset],
    mut sync: Option<&mut BundleSyncSession>,
) -> Result<()> {
    use unbound_assets::Importer as _;

    struct ModelJob {
        index: usize,
        guid: Guid,
        unity_path: String,
        old_pack_path: String,
        source_path: PathBuf,
    }

    struct BakedModelResult {
        index: usize,
        new_pack_path: String,
        cache_file: PathBuf,
        input_key: String,
        main_file_id: i64,
    }

    let mut jobs = Vec::new();
    let mut model_guids = std::collections::HashSet::new();
    for (idx, entry) in assets.iter().enumerate() {
        if entry.kind != "model" {
            continue;
        }
        let Some(guid) = Guid::parse(&entry.guid) else {
            continue;
        };
        let source_path = resolve_unity_source_path(project, &entry.unity_path);
        if !source_path.is_file() {
            continue;
        }
        model_guids.insert(guid);
        jobs.push(ModelJob {
            index: idx,
            guid,
            unity_path: entry.unity_path.clone(),
            old_pack_path: entry.pack_path.clone(),
            source_path,
        });
    }
    if jobs.is_empty() {
        return Ok(());
    }

    let vertex_channel_compression_mask = project.settings.vertex_channel_compression_mask;
    let strip_plan = if project.settings.strip_unused_mesh_components {
        let mut yaml_files = Vec::new();
        for scene in &project.settings.build_scenes {
            if scene.enabled && !scene.path.is_empty() {
                yaml_files.push(resolve_unity_source_path(project, &scene.path));
            }
        }
        for entry in assets.iter() {
            if matches!(entry.kind.as_str(), "prefab" | "scene" | "yaml") {
                yaml_files.push(resolve_unity_source_path(project, &entry.unity_path));
            }
        }
        MeshChannelStripPlan::analyze(project, db, &yaml_files, &model_guids)
    } else {
        MeshChannelStripPlan::disabled()
    };

    fs::create_dir_all(cache_dir)?;
    let project_version = project.version.to_string();
    let db_fingerprint = {
        let mut entries: Vec<(&str, String)> = db
            .iter()
            .filter(|a| !a.is_folder)
            .map(|a| (a.path.as_str(), a.guid.to_string()))
            .collect();
        entries.sort_unstable_by(|a, b| a.0.cmp(b.0).then_with(|| a.1.cmp(&b.1)));
        let mut h = blake3::Hasher::new();
        for (p, g) in entries {
            h.update(p.as_bytes());
            h.update(b"\0");
            h.update(g.as_bytes());
            h.update(b"\0");
        }
        *h.finalize().as_bytes()
    };
    let importer = unbound_assets::ModelImporter::for_release(&project.version);
    let cached_hits = AtomicUsize::new(0);

    let results: Vec<Result<BakedModelResult>> = jobs
        .into_par_iter()
        .map(|job| {
            let src_hash = hash_file_blake3(&job.source_path)
                .with_context(|| format!("hashing model {}", job.source_path.display()))?;
            let meta_path = PathBuf::from(format!("{}.meta", job.source_path.display()));
            let meta_bytes = fs::read(&meta_path).unwrap_or_default();
            let strip_decision = strip_plan.decision_for(job.guid, &job.unity_path);

            let mut hasher = blake3::Hasher::new();
            hasher.update(&DESKTOP_UMESH_CACHE_VERSION.to_le_bytes());
            hasher.update(target.as_str().as_bytes());
            hasher.update(b"\0");
            hasher.update(&unbound_assets::ModelImporter::VERSION.to_le_bytes());
            hasher.update(&unbound_bundle::umesh::UMESH_FORMAT_VERSION.to_le_bytes());
            hasher.update(&unbound_scene::BINARY_FORMAT_VERSION.to_le_bytes());
            hasher.update(&vertex_channel_compression_mask.to_le_bytes());
            hasher.update(&strip_decision.cache_key_bytes());
            hasher.update(project_version.as_bytes());
            hasher.update(&db_fingerprint);
            hasher.update(job.unity_path.as_bytes());
            hasher.update(job.guid.to_string().as_bytes());
            hasher.update(src_hash.as_bytes());
            hasher.update(b"\0");
            hasher.update(&meta_bytes);
            let input_key = hasher.finalize().to_hex().to_string();
            let cache_file = cache_dir.join(format!("{input_key}.umesh"));

            let main_file_id =
                if let Ok(fid) = unbound_bundle::umesh::read_main_file_id_from_file(&cache_file) {
                    cached_hits.fetch_add(1, Ordering::Relaxed);
                    fid
                } else {
                    let source_bytes = fs::read(&job.source_path)
                        .with_context(|| format!("reading model {}", job.source_path.display()))?;
                    let meta_val = std::str::from_utf8(&meta_bytes)
                        .ok()
                        .and_then(|s| unbound_yaml::parse_meta_value(s).ok())
                        .unwrap_or(unbound_yaml::Value::Null);
                    let imported = importer
                        .import(&job.source_path, &source_bytes, &meta_val)
                        .with_context(|| format!("importing model {}", job.unity_path))?;
                    let pack_options = ModelPackOptions {
                        vertex_channel_compression_mask,
                        required_channels: strip_decision.resolve_for_imported(&imported),
                    };
                    let encoded = encode_imported_model_umesh_with_options(
                        job.guid,
                        &job.unity_path,
                        &imported,
                        db,
                        false,
                        false,
                        pack_options,
                    )?
                    .expect("skip_if_empty_docs=false always returns Some");
                    write_cache_bytes_atomic(&cache_file, &encoded.bytes)?;
                    encoded.main_file_id
                };
            let new_pack_path = format!("{}.umesh", job.old_pack_path);
            Ok(BakedModelResult {
                index: job.index,
                new_pack_path,
                cache_file,
                input_key,
                main_file_id,
            })
        })
        .collect();

    let mut baked = 0usize;
    for res in results {
        let item = res.context("baking model asset into desktop .umesh v3 blob")?;
        let new_file = data_dir.join(&item.new_pack_path);
        if let Some(ref mut s) = sync {
            if s.is_dest_up_to_date_for_input_key(&new_file, &item.input_key, false) {
                s.retain_unchanged(&new_file)?;
            } else {
                s.sync_file_from_source(&new_file, &item.cache_file, Some(item.input_key), false)?;
            }
        } else {
            if let Some(parent) = new_file.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&item.cache_file, &new_file)?;
        }
        assets[item.index].pack_path = item.new_pack_path;
        assets[item.index].main_file_id = item.main_file_id;
        baked += 1;
    }
    if baked > 0 {
        println!(
            "Baked {baked} model(s) into .umesh v3 blobs ({} cached)",
            cached_hits.load(Ordering::Relaxed)
        );
    }
    Ok(())
}

fn append_compat_desktop_asset_aliases(
    asset_db: &unbound_project::AssetDb,
    assets: &mut Vec<DesktopPackedAsset>,
    shader_guids: &mut BTreeMap<String, String>,
) {
    let by_primary_guid: HashMap<String, usize> = assets
        .iter()
        .enumerate()
        .map(|(idx, entry)| (entry.guid.to_ascii_lowercase(), idx))
        .collect();
    let mut existing_guids: BTreeSet<String> = by_primary_guid.keys().cloned().collect();
    let mut additions: Vec<DesktopPackedAsset> = Vec::new();
    for (alias_guid, target_asset) in asset_db.guid_aliases() {
        let alias_key = alias_guid.to_string().to_ascii_lowercase();
        let primary_key = target_asset.guid.to_string().to_ascii_lowercase();
        if let Some(shader_name) = shader_guids.get(&primary_key).cloned() {
            shader_guids.entry(alias_key.clone()).or_insert(shader_name);
        }
        if existing_guids.contains(&alias_key) {
            continue;
        }
        if let Some(&idx) = by_primary_guid.get(&primary_key) {
            let src = &assets[idx];
            additions.push(DesktopPackedAsset {
                guid: alias_key.clone(),
                unity_path: src.unity_path.clone(),
                pack_path: src.pack_path.clone(),
                kind: src.kind.clone(),
                main_file_id: src.main_file_id,
                main_name: src.main_name.clone(),
                shader_name: src.shader_name.clone(),
                texture: src.texture.clone(),
                audio: src.audio.clone(),
            });
            existing_guids.insert(alias_key);
        }
    }
    additions.sort_by(|a, b| a.unity_path.cmp(&b.unity_path).then(a.guid.cmp(&b.guid)));
    assets.extend(additions);
}

struct DesktopDocValidateCtx<'a, 'rt> {
    project: &'a Project,
    platform: &'a str,
    skip_scripts: bool,
    defer_initialize_on_load: bool,
    scripts_fingerprint: Option<&'a str>,
    managed_runtime: &'a mut crate::execute_method::RuntimeHandle<'rt>,
    editor_domain_prepared: &'a mut bool,
}

#[cfg(test)]
fn bake_desktop_yaml_documents(
    asset_db: &unbound_project::AssetDb,
    data_dir: &Path,
    sico_hierarchy_overrides: &HashMap<Guid, PathBuf>,
    packed_scenes: &mut [DesktopPackedScene],
    assets: &mut [DesktopPackedAsset],
) -> Result<()> {
    let empty_sources = HashMap::new();
    bake_desktop_yaml_documents_inner(
        asset_db,
        data_dir,
        sico_hierarchy_overrides,
        &empty_sources,
        None,
        packed_scenes,
        assets,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn bake_desktop_yaml_documents_inner(
    asset_db: &unbound_project::AssetDb,
    data_dir: &Path,
    sico_hierarchy_overrides: &HashMap<Guid, PathBuf>,
    staged_sources: &HashMap<String, PathBuf>,
    udoc_cache_dir: Option<&Path>,
    packed_scenes: &mut [DesktopPackedScene],
    assets: &mut [DesktopPackedAsset],
    mut sync: Option<&mut BundleSyncSession>,
    mut validate_ctx: Option<&mut DesktopDocValidateCtx<'_, '_>>,
) -> Result<()> {
    let mut by_guid: HashMap<Guid, PathBuf> = HashMap::with_capacity(assets.len());
    for entry in assets.iter() {
        if !entry.pack_path.is_empty()
            && let Some(guid) = Guid::parse(&entry.guid)
        {
            let resolved = staged_sources
                .get(&entry.pack_path)
                .cloned()
                .unwrap_or_else(|| data_dir.join(&entry.pack_path));
            by_guid.insert(guid, resolved);
        }
    }
    // Override baked SICO asset GUIDs with their exported GameObject hierarchy YAML so Prefab
    // Variants and scene instances targeting ScriptedImporter prefabs (e.g. `.psb`) flatten cleanly.
    for (guid, hierarchy_path) in sico_hierarchy_overrides {
        by_guid.insert(*guid, hierarchy_path.clone());
    }
    // Seed `unbound-compat.json` alias GUIDs into `by_guid` so PrefabInstance flattening resolves
    // references to replaced `com.unbound.*` packages via their original Unity GUIDs.
    for (alias_guid, target_asset) in asset_db.guid_aliases() {
        if let Some(path) = by_guid.get(&target_asset.guid).cloned() {
            by_guid.entry(alias_guid).or_insert(path);
        }
    }

    if let Some(cache_dir) = udoc_cache_dir {
        fs::create_dir_all(cache_dir)?;
    }

    let scene_sources: Vec<(usize, String, String, PathBuf)> = packed_scenes
        .iter()
        .enumerate()
        .map(|(idx, scene)| {
            let src = staged_sources
                .get(&scene.pack_path)
                .cloned()
                .unwrap_or_else(|| data_dir.join(&scene.pack_path));
            (idx, scene.unity_path.clone(), scene.pack_path.clone(), src)
        })
        .collect();

    let asset_jobs: Vec<(usize, String, String, String, PathBuf)> = assets
        .iter()
        .enumerate()
        .filter_map(|(idx, entry)| {
            if !matches!(entry.kind.as_str(), "yaml" | "prefab") {
                return None;
            }
            if entry.pack_path.is_empty()
                || entry.pack_path.ends_with(".udoc")
                || entry.pack_path.ends_with(".umesh")
            {
                return None;
            }
            let src = staged_sources
                .get(&entry.pack_path)
                .cloned()
                .unwrap_or_else(|| data_dir.join(&entry.pack_path));
            if !src.is_file() {
                return None;
            }
            Some((
                idx,
                entry.kind.clone(),
                entry.unity_path.clone(),
                entry.pack_path.clone(),
                src,
            ))
        })
        .collect();

    // Hash all source scenes/YAML assets and transitive prefab/model dependency files in parallel
    // once so per-asset `.udoc` cache validation is pure in-memory lookups.
    let (file_hashes, current_dep_hashes) = if udoc_cache_dir.is_some() {
        let mut to_hash: Vec<PathBuf> =
            Vec::with_capacity(by_guid.len() + scene_sources.len() + asset_jobs.len());
        for p in by_guid.values() {
            if p.is_file() {
                to_hash.push(p.clone());
            }
        }
        for (_, _, _, src) in &scene_sources {
            if src.is_file() {
                to_hash.push(src.clone());
            }
        }
        for (_, _, _, _, src) in &asset_jobs {
            to_hash.push(src.clone());
        }
        let fh = hash_files_parallel(&to_hash);
        let mut dep_map: HashMap<String, String> = HashMap::with_capacity(by_guid.len());
        for (g, p) in &by_guid {
            if let Some(h) = fh.get(p) {
                dep_map.insert(g.to_string().to_ascii_lowercase(), h.clone());
            }
        }
        (fh, dep_map)
    } else {
        (HashMap::new(), HashMap::new())
    };

    let loader = build_umesh_document_loader(Arc::new(by_guid));

    enum UdocPayloadSource {
        /// Destination in `BundleSyncSession` is already up to date for `input_key`; retain it
        /// without reading the cache payload bytes.
        RetainExisting,
        /// Freshly baked or integrity-verified cached `.udoc` payload bytes.
        Bytes(Vec<u8>),
    }

    struct BakedSceneResult {
        idx: usize,
        old_pack: String,
        new_pack: String,
        input_key: Option<String>,
        payload: UdocPayloadSource,
    }

    struct BakedAssetResult {
        idx: usize,
        old_pack: String,
        new_pack: String,
        input_key: Option<String>,
        payload: UdocPayloadSource,
        prefab_root_id: i64,
        prefab_root_name: Option<String>,
    }

    let validate_fp: Option<String> = validate_ctx
        .as_deref()
        .and_then(|ctx| ctx.scripts_fingerprint.map(str::to_owned));
    let validate_fp_ref = validate_fp.as_deref().unwrap_or("");

    let make_src_key = |tag: &str, unity_path: &str, src_hash: &str| -> String {
        let mut h = blake3::Hasher::new();
        h.update(&DESKTOP_UDOC_CACHE_VERSION.to_le_bytes());
        h.update(&unbound_scene::BINARY_FORMAT_VERSION.to_le_bytes());
        h.update(&unbound_bundle::udoc::UDOC_FORMAT_VERSION.to_le_bytes());
        h.update(tag.as_bytes());
        h.update(b"\0");
        h.update(unity_path.as_bytes());
        h.update(b"\0");
        h.update(src_hash.as_bytes());
        h.update(b"\0");
        h.update(validate_fp_ref.as_bytes());
        h.finalize().to_hex().to_string()
    };

    let build_sorted_deps = |dep_guids: &[Guid]| -> Vec<(String, Option<String>)> {
        let mut unique: BTreeSet<String> = BTreeSet::new();
        for g in dep_guids {
            unique.insert(g.to_string().to_ascii_lowercase());
        }
        unique
            .into_iter()
            .map(|g| {
                let h = current_dep_hashes.get(&g).cloned();
                (g, h)
            })
            .collect()
    };

    let cached_udoc_hits = AtomicUsize::new(0);

    struct PendingDesktopScene {
        idx: usize,
        guid: String,
        unity_path: String,
        old_pack: String,
        new_pack: String,
        cache_info: Option<(String, PathBuf)>,
        docs: Vec<unbound_yaml::Document>,
        dep_guids: Vec<Guid>,
        deps_tracked: bool,
    }

    enum DesktopScenePhase1 {
        Done(Option<BakedSceneResult>),
        Pending(PendingDesktopScene),
    }

    let scene_guids: Vec<String> = scene_sources
        .iter()
        .map(|(_, unity_path, _, _)| {
            asset_db
                .by_path(unity_path)
                .map(|a| a.guid.to_string().to_ascii_lowercase())
                .unwrap_or_default()
        })
        .collect();

    // 1. Pre-flatten scenes while all `.prefab` YAML sources are still present.
    let sync_ref = sync.as_deref();
    let mut scene_phase1: Vec<DesktopScenePhase1> = scene_sources
        .into_par_iter()
        .zip(scene_guids.into_par_iter())
        .map(|((idx, unity_path, old_pack, src), guid)| {
            let new_pack = format!("{old_pack}.udoc");
            let cache_info = udoc_cache_dir.and_then(|dir| {
                let src_hash = file_hashes.get(&src)?;
                let src_key = make_src_key("scene", &unity_path, src_hash);
                let cache_file = dir.join(format!("{src_key}.udoccache"));
                Some((src_key, cache_file))
            });

            if let Some((ref src_key, ref cache_file)) = cache_info
                && let Some((header, payload_offset)) = read_udoc_cache_header(cache_file)
                && let Some(combined_key) =
                    validate_udoc_deps_and_key(src_key, &header, &current_dep_hashes)
            {
                if header.is_empty_skip || header.is_lighting_skip {
                    cached_udoc_hits.fetch_add(1, Ordering::Relaxed);
                    return DesktopScenePhase1::Done(None);
                }
                let new_file = data_dir.join(&new_pack);
                if sync_ref.is_some_and(|s| {
                    s.is_dest_up_to_date_for_input_key(&new_file, &combined_key, false)
                }) {
                    cached_udoc_hits.fetch_add(1, Ordering::Relaxed);
                    return DesktopScenePhase1::Done(Some(BakedSceneResult {
                        idx,
                        old_pack,
                        new_pack,
                        input_key: Some(combined_key),
                        payload: UdocPayloadSource::RetainExisting,
                    }));
                }
                if let Some(verified_bytes) =
                    read_udoc_cache_payload(cache_file, payload_offset, &header)
                {
                    cached_udoc_hits.fetch_add(1, Ordering::Relaxed);
                    return DesktopScenePhase1::Done(Some(BakedSceneResult {
                        idx,
                        old_pack,
                        new_pack,
                        input_key: Some(combined_key),
                        payload: UdocPayloadSource::Bytes(verified_bytes),
                    }));
                }
            }

            let (docs, dep_guids, deps_tracked) = match load_documents_with_fallback(&loader, &src)
            {
                DocumentLoadOutcome::Loaded {
                    docs,
                    dep_guids,
                    deps_tracked,
                } => (docs, dep_guids, deps_tracked),
                DocumentLoadOutcome::EmptyTracked { dep_guids } => {
                    if let Some((_, ref cache_file)) = cache_info {
                        let header =
                            UdocCacheHeader::for_skip(false, true, build_sorted_deps(&dep_guids));
                        if let Ok(entry) = encode_udoc_cache_entry(&header, &[]) {
                            let _ = write_bytes_atomic(cache_file, &entry);
                        }
                    }
                    return DesktopScenePhase1::Done(None);
                }
                DocumentLoadOutcome::Unavailable => return DesktopScenePhase1::Done(None),
            };
            DesktopScenePhase1::Pending(PendingDesktopScene {
                idx,
                guid,
                unity_path,
                old_pack,
                new_pack,
                cache_info,
                docs,
                dep_guids,
                deps_tracked,
            })
        })
        .collect();

    struct PendingDesktopAsset {
        idx: usize,
        kind: String,
        guid: String,
        unity_path: String,
        old_pack: String,
        new_pack: String,
        cache_info: Option<(String, PathBuf)>,
        docs: Vec<unbound_yaml::Document>,
        dep_guids: Vec<Guid>,
        deps_tracked: bool,
    }

    enum DesktopAssetPhase1 {
        Done(Option<BakedAssetResult>),
        Pending(PendingDesktopAsset),
    }

    let asset_guids: Vec<String> = asset_jobs
        .iter()
        .map(|(idx, _, _, _, _)| assets[*idx].guid.to_ascii_lowercase())
        .collect();

    // 2. Pre-flatten YAML assets and prefabs in parallel.
    let mut asset_phase1: Vec<DesktopAssetPhase1> = asset_jobs
        .into_par_iter()
        .zip(asset_guids.into_par_iter())
        .map(|((idx, kind, unity_path, old_pack, src), guid)| {
            let new_pack = format!("{old_pack}.udoc");
            let cache_info = udoc_cache_dir.and_then(|dir| {
                let src_hash = file_hashes.get(&src)?;
                let src_key = make_src_key(&kind, &unity_path, src_hash);
                let cache_file = dir.join(format!("{src_key}.udoccache"));
                Some((src_key, cache_file))
            });

            if let Some((ref src_key, ref cache_file)) = cache_info
                && let Some((header, payload_offset)) = read_udoc_cache_header(cache_file)
                && let Some(combined_key) =
                    validate_udoc_deps_and_key(src_key, &header, &current_dep_hashes)
            {
                if header.is_empty_skip || header.is_lighting_skip {
                    cached_udoc_hits.fetch_add(1, Ordering::Relaxed);
                    return DesktopAssetPhase1::Done(None);
                }
                let new_file = data_dir.join(&new_pack);
                if sync_ref.is_some_and(|s| {
                    s.is_dest_up_to_date_for_input_key(&new_file, &combined_key, false)
                }) {
                    cached_udoc_hits.fetch_add(1, Ordering::Relaxed);
                    return DesktopAssetPhase1::Done(Some(BakedAssetResult {
                        idx,
                        old_pack,
                        new_pack,
                        input_key: Some(combined_key),
                        payload: UdocPayloadSource::RetainExisting,
                        prefab_root_id: header.prefab_root_id,
                        prefab_root_name: header.prefab_root_name,
                    }));
                }
                if let Some(verified_bytes) =
                    read_udoc_cache_payload(cache_file, payload_offset, &header)
                {
                    cached_udoc_hits.fetch_add(1, Ordering::Relaxed);
                    return DesktopAssetPhase1::Done(Some(BakedAssetResult {
                        idx,
                        old_pack,
                        new_pack,
                        input_key: Some(combined_key),
                        payload: UdocPayloadSource::Bytes(verified_bytes),
                        prefab_root_id: header.prefab_root_id,
                        prefab_root_name: header.prefab_root_name,
                    }));
                }
            }

            // Fast-path binary SerializedFile or YAML lighting `.asset` files (e.g.
            // `LightingData.asset`) before document flattening: warm the compact `ULGD` cache and
            // skip `.udoc` generation so multi-MB Enlighten blobs are never expanded into YAML docs.
            if let Some(udoc_dir) = udoc_cache_dir
                && src
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("asset"))
                && looks_like_lighting_or_probes_asset(&src)
                && compact_lighting_data_file_cached(
                    &src,
                    udoc_dir,
                    file_hashes.get(&src).map(String::as_str),
                )
                .is_some()
            {
                if let Some((_, ref cache_file)) = cache_info {
                    let header = UdocCacheHeader::for_skip(true, false, Vec::new());
                    if let Ok(entry) = encode_udoc_cache_entry(&header, &[]) {
                        let _ = write_bytes_atomic(cache_file, &entry);
                    }
                }
                return DesktopAssetPhase1::Done(None);
            }

            let (docs, dep_guids, deps_tracked) = match load_documents_with_fallback(&loader, &src)
            {
                DocumentLoadOutcome::Loaded {
                    docs,
                    dep_guids,
                    deps_tracked,
                } => (docs, dep_guids, deps_tracked),
                DocumentLoadOutcome::EmptyTracked { dep_guids } => {
                    if let Some((_, ref cache_file)) = cache_info {
                        let header =
                            UdocCacheHeader::for_skip(false, true, build_sorted_deps(&dep_guids));
                        if let Ok(entry) = encode_udoc_cache_entry(&header, &[]) {
                            let _ = write_bytes_atomic(cache_file, &entry);
                        }
                    }
                    return DesktopAssetPhase1::Done(None);
                }
                DocumentLoadOutcome::Unavailable => return DesktopAssetPhase1::Done(None),
            };

            // Keep LightingDataAsset (1120) and LightProbes (258) as raw YAML/binary so the
            // `lighting-data` native RPC parses them directly.
            if is_lighting_or_probes_doc(&docs) {
                if deps_tracked && let Some((_, ref cache_file)) = cache_info {
                    let header =
                        UdocCacheHeader::for_skip(true, false, build_sorted_deps(&dep_guids));
                    if let Ok(entry) = encode_udoc_cache_entry(&header, &[]) {
                        let _ = write_bytes_atomic(cache_file, &entry);
                    }
                }
                return DesktopAssetPhase1::Done(None);
            }

            DesktopAssetPhase1::Pending(PendingDesktopAsset {
                idx,
                kind,
                guid,
                unity_path,
                old_pack,
                new_pack,
                cache_info,
                docs,
                dep_guids,
                deps_tracked,
            })
        })
        .collect();

    // 2b. Run batched Editor-domain OnValidate() across all cache-missed scenes, prefabs, and
    //     ScriptableObject assets before binary `.udoc` encoding.
    if let Some(ctx) = validate_ctx.as_deref_mut() {
        let mut candidates: Vec<crate::pack::validate::ValidationCandidate<'_>> = Vec::new();
        for item in &mut scene_phase1 {
            if let DesktopScenePhase1::Pending(p) = item {
                candidates.push(crate::pack::validate::ValidationCandidate {
                    kind: "scene",
                    guid: p.guid.clone(),
                    unity_path: p.unity_path.clone(),
                    docs: &mut p.docs,
                });
            }
        }
        for item in &mut asset_phase1 {
            if let DesktopAssetPhase1::Pending(p) = item {
                let kind = if p.kind == "prefab" { "prefab" } else { "yaml" };
                candidates.push(crate::pack::validate::ValidationCandidate {
                    kind,
                    guid: p.guid.clone(),
                    unity_path: p.unity_path.clone(),
                    docs: &mut p.docs,
                });
            }
        }
        let fallback_scratch = std::env::temp_dir();
        let scratch_dir = udoc_cache_dir.unwrap_or(&fallback_scratch);
        let _ = crate::pack::validate::validate_documents_batch(
            ctx.project,
            ctx.platform,
            None,
            ctx.skip_scripts,
            ctx.defer_initialize_on_load,
            ctx.scripts_fingerprint,
            scratch_dir,
            ctx.managed_runtime,
            ctx.editor_domain_prepared,
            &mut candidates,
        )?;
    }

    // 3. Encode and cache all newly baked scenes and YAML assets in parallel.
    let scene_results: Vec<Option<BakedSceneResult>> = scene_phase1
        .into_par_iter()
        .map(|phase| match phase {
            DesktopScenePhase1::Done(done) => done,
            DesktopScenePhase1::Pending(mut p) => {
                unbound_scene::strip_standalone_editor_fields(&mut p.docs);
                let encoded =
                    unbound_bundle::udoc::encode_compact(&unbound_scene::encode_documents(&p.docs))
                        .ok()?;
                let input_key = if p.deps_tracked
                    && let Some((ref src_key, ref cache_file)) = p.cache_info
                {
                    let header = UdocCacheHeader::for_payload(
                        0,
                        None,
                        build_sorted_deps(&p.dep_guids),
                        &encoded,
                    );
                    let key = validate_udoc_deps_and_key(src_key, &header, &current_dep_hashes);
                    if let Ok(entry) = encode_udoc_cache_entry(&header, &encoded) {
                        let _ = write_bytes_atomic(cache_file, &entry);
                    }
                    key
                } else {
                    None
                };
                Some(BakedSceneResult {
                    idx: p.idx,
                    old_pack: p.old_pack,
                    new_pack: p.new_pack,
                    input_key,
                    payload: UdocPayloadSource::Bytes(encoded),
                })
            }
        })
        .collect();

    let asset_results: Vec<Option<BakedAssetResult>> = asset_phase1
        .into_par_iter()
        .map(|phase| match phase {
            DesktopAssetPhase1::Done(done) => done,
            DesktopAssetPhase1::Pending(mut p) => {
                let (prefab_root_id, prefab_root_name) = if p.kind == "prefab" {
                    extract_prefab_root_info(&p.unity_path, &p.docs)
                } else {
                    (0, None)
                };
                unbound_scene::strip_standalone_editor_fields_with_guid(&mut p.docs, Some(&p.guid));
                let encoded =
                    unbound_bundle::udoc::encode_compact(&unbound_scene::encode_documents(&p.docs))
                        .ok()?;
                let input_key = if p.deps_tracked
                    && let Some((ref src_key, ref cache_file)) = p.cache_info
                {
                    let header = UdocCacheHeader::for_payload(
                        prefab_root_id,
                        prefab_root_name.clone(),
                        build_sorted_deps(&p.dep_guids),
                        &encoded,
                    );
                    let key = validate_udoc_deps_and_key(src_key, &header, &current_dep_hashes);
                    if let Ok(entry) = encode_udoc_cache_entry(&header, &encoded) {
                        let _ = write_bytes_atomic(cache_file, &entry);
                    }
                    key
                } else {
                    None
                };
                Some(BakedAssetResult {
                    idx: p.idx,
                    old_pack: p.old_pack,
                    new_pack: p.new_pack,
                    input_key,
                    payload: UdocPayloadSource::Bytes(encoded),
                    prefab_root_id,
                    prefab_root_name,
                })
            }
        })
        .collect();

    let mut baked_scenes = 0usize;
    for item in scene_results.into_iter().flatten() {
        let new_file = data_dir.join(&item.new_pack);
        if let Some(ref mut s) = sync {
            match item.payload {
                UdocPayloadSource::RetainExisting => {
                    s.retain_unchanged(&new_file)?;
                }
                UdocPayloadSource::Bytes(bytes) => {
                    s.sync_file_from_bytes(&new_file, &bytes, item.input_key, false)?;
                }
            }
        } else if let UdocPayloadSource::Bytes(bytes) = item.payload {
            if let Some(parent) = new_file.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&new_file, &bytes)?;
            let _ = fs::remove_file(data_dir.join(&item.old_pack));
        }
        packed_scenes[item.idx].pack_path = item.new_pack;
        baked_scenes += 1;
    }

    let mut baked_assets = 0usize;
    for item in asset_results.into_iter().flatten() {
        let new_file = data_dir.join(&item.new_pack);
        if let Some(ref mut s) = sync {
            match item.payload {
                UdocPayloadSource::RetainExisting => {
                    s.retain_unchanged(&new_file)?;
                }
                UdocPayloadSource::Bytes(bytes) => {
                    s.sync_file_from_bytes(&new_file, &bytes, item.input_key, false)?;
                }
            }
        } else if let UdocPayloadSource::Bytes(bytes) = item.payload {
            if let Some(parent) = new_file.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&new_file, &bytes)?;
            let _ = fs::remove_file(data_dir.join(&item.old_pack));
        }
        assets[item.idx].pack_path = item.new_pack;
        if item.prefab_root_id != 0 {
            assets[item.idx].main_file_id = item.prefab_root_id;
            assets[item.idx].main_name = item.prefab_root_name;
        }
        baked_assets += 1;
    }
    if baked_scenes > 0 || baked_assets > 0 {
        println!(
            "Baked {baked_scenes} scene(s) and {baked_assets} YAML asset(s) into .udoc binaries ({} cached)",
            cached_udoc_hits.load(Ordering::Relaxed)
        );
    }
    Ok(())
}

#[cfg(test)]
fn bake_desktop_textures(
    project: &Project,
    data_dir: &Path,
    assets: &mut [DesktopPackedAsset],
) -> Result<()> {
    let cache_dir = project.unbound_dir().join("desktop-tex-cache");
    bake_desktop_textures_inner(
        project,
        data_dir,
        DesktopTarget::Linux,
        &cache_dir,
        assets,
        None,
    )
}

fn bake_desktop_textures_inner(
    project: &Project,
    data_dir: &Path,
    target: DesktopTarget,
    cache_dir: &Path,
    assets: &mut [DesktopPackedAsset],
    mut sync: Option<&mut BundleSyncSession>,
) -> Result<()> {
    use unbound_assets::Importer;
    use unbound_assets::texture::{
        BlockFormat, TextureFormat, TextureImporter, TextureSettings, TextureType,
    };
    use unbound_bundle::utex::{UTEX_FORMAT_VERSION, UtexDimension, UtexFormat};

    let lighting = project.settings.lighting_encodings("Standalone");
    let gamma = !crate::shader_precompile::project_uses_linear_color_space(project);
    let measured_import_encoders =
        unbound_compat::TextureCompressionRules::for_version(project.version)
            .measured_import_encoders;

    struct TexJob {
        index: usize,
        old_pack_path: String,
        source_path: PathBuf,
    }

    struct BakedTexResult {
        index: usize,
        new_pack_path: String,
        cache_file: PathBuf,
        input_key: String,
    }

    let mut jobs = Vec::new();
    for (idx, entry) in assets.iter().enumerate() {
        if entry.kind != "texture" {
            continue;
        }
        let source_path = resolve_unity_source_path(project, &entry.unity_path);
        if !source_path.is_file() {
            continue;
        }
        jobs.push(TexJob {
            index: idx,
            old_pack_path: entry.pack_path.clone(),
            source_path,
        });
    }
    if jobs.is_empty() {
        return Ok(());
    }

    fs::create_dir_all(cache_dir)?;
    let cached_hits = AtomicUsize::new(0);
    let total_packed_bytes = AtomicUsize::new(0);

    let results: Vec<Option<BakedTexResult>> = jobs
        .into_par_iter()
        .map(|job| {
            let src_hash = hash_file_blake3(&job.source_path).ok()?;
            let meta_path = PathBuf::from(format!("{}.meta", job.source_path.display()));
            let meta_bytes = fs::read(&meta_path).unwrap_or_default();

            let src_ext = job
                .source_path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let mut hasher = blake3::Hasher::new();
            hasher.update(&DESKTOP_UTEX_CACHE_VERSION.to_le_bytes());
            hasher.update(&TextureImporter::VERSION.to_le_bytes());
            hasher.update(target.as_str().as_bytes());
            hasher.update(b"\0");
            hasher.update(src_ext.as_bytes());
            hasher.update(b"\0");
            hasher.update(&UTEX_FORMAT_VERSION.to_le_bytes());
            hasher.update(&[
                hdr_encoding_tag(lighting.lightmap),
                hdr_encoding_tag(lighting.cubemap),
                u8::from(gamma),
                u8::from(measured_import_encoders),
            ]);
            hasher.update(src_hash.as_bytes());
            if !meta_bytes.is_empty() {
                hasher.update(b"\0meta\0");
                hasher.update(&meta_bytes);
            }
            let input_key = hasher.finalize().to_hex().to_string();
            let cache_file = cache_dir.join(format!("{input_key}.utex"));

            if let Some(packed_len) = is_valid_utex_cache_file(&cache_file) {
                cached_hits.fetch_add(1, Ordering::Relaxed);
                total_packed_bytes.fetch_add(packed_len as usize, Ordering::Relaxed);
            } else {
                let source_bytes = fs::read(&job.source_path).ok()?;
                let meta_val = std::str::from_utf8(&meta_bytes)
                    .ok()
                    .and_then(|t| unbound_yaml::parse_meta_value(t).ok())
                    .unwrap_or(unbound_yaml::Value::Null);
                let mut settings = TextureSettings::read(&meta_val, "Standalone");
                let allow_compression = !settings.uncompressed && settings.compression != 0;
                settings.uncompressed = true;
                settings.gamma_hdr = settings.resolve_gamma_hdr(gamma, measured_import_encoders);
                settings.hdr_encoding = settings.resolve_hdr_encoding(lighting);
                let is_normal_map = settings.texture_type == TextureType::NormalMap;

                let mut imported = match unbound_assets::texture::import_texture(
                    &job.source_path,
                    &source_bytes,
                    &meta_val,
                    settings,
                ) {
                    Ok(img) => img,
                    Err(err) => {
                        tracing::warn!(
                            "desktop .utex import failed for {}: {err:#}",
                            job.source_path.display()
                        );
                        return None;
                    }
                };
                unbound_assets::texture::encode_lighting(&mut imported);
                let top = imported.mips.first()?;
                let tw = top.width.max(1);
                let th = top.height.max(1);
                let (dim, layer_count, mip_count, flat_subs) =
                    match flatten_imported_subresources(&imported) {
                        Ok(v) => v,
                        Err(err) => {
                            tracing::warn!(
                                "desktop .utex layout failed for {}: {err:#}",
                                job.source_path.display()
                            );
                            return None;
                        }
                    };
                let wrap_u = imported.wrap_u as u32;
                let wrap_v = imported.wrap_v as u32;
                let wrap_w = imported.wrap_w as u32;
                let filter_mode = imported.filter as u32;

                let encoded = if imported.format == TextureFormat::Rgba32F {
                    encode_hdr_subresources_rgba16f(
                        dim,
                        tw,
                        th,
                        layer_count,
                        mip_count,
                        wrap_u,
                        wrap_v,
                        wrap_w,
                        filter_mode,
                        &flat_subs,
                    )
                    .ok()?
                    .0
                } else {
                    let opaque = !is_normal_map && is_all_subresources_opaque(&flat_subs);
                    let can_bcn = dim != UtexDimension::Tex3D
                        && allow_compression
                        && !imported.is_readable
                        && tw >= 4
                        && th >= 4
                        && tw % 4 == 0
                        && th % 4 == 0;
                    let (fmt, subs): (UtexFormat, Vec<(u32, u32, Vec<u8>)>) = if can_bcn {
                        let (block_fmt, utex_fmt) = if is_normal_map || !opaque {
                            (BlockFormat::Bc3, UtexFormat::Bc3)
                        } else {
                            (BlockFormat::Bc1, UtexFormat::Bc1)
                        };
                        let mut out_subs = Vec::with_capacity(flat_subs.len());
                        for &(mw, mh, _level_idx, slice_data) in &flat_subs {
                            let oriented =
                                orient_subresource_for_block_compression(dim, mh, slice_data);
                            let compressed = unbound_assets::texture::compress_bcn_level(
                                oriented.as_ref(),
                                mw,
                                mh,
                                block_fmt,
                            )?;
                            out_subs.push((mw, mh, compressed));
                        }
                        (utex_fmt, out_subs)
                    } else {
                        let out_subs = flat_subs
                            .iter()
                            .map(|&(mw, mh, _, d)| (mw, mh, d.to_vec()))
                            .collect();
                        (UtexFormat::Rgba8, out_subs)
                    };
                    unbound_bundle::utex::encode_layered(
                        fmt,
                        imported.srgb,
                        dim,
                        tw,
                        th,
                        layer_count,
                        mip_count,
                        wrap_u,
                        wrap_v,
                        wrap_w,
                        filter_mode,
                        &subs,
                    )
                    .ok()?
                };

                let encoded = unbound_bundle::utex::compress_envelope(encoded);
                total_packed_bytes.fetch_add(encoded.len(), Ordering::Relaxed);
                write_cache_bytes_atomic(&cache_file, &encoded).ok()?;
            }
            let new_pack_path = format!("{}.utex", job.old_pack_path);
            Some(BakedTexResult {
                index: job.index,
                new_pack_path,
                cache_file,
                input_key,
            })
        })
        .collect();

    let mut baked = 0usize;
    let mut baked_indices: BTreeSet<usize> = BTreeSet::new();
    for item in results.into_iter().flatten() {
        let new_file = data_dir.join(&item.new_pack_path);
        if let Some(ref mut s) = sync {
            if s.is_dest_up_to_date_for_input_key(&new_file, &item.input_key, false) {
                s.retain_unchanged(&new_file)?;
            } else {
                s.sync_file_from_source(&new_file, &item.cache_file, Some(item.input_key), false)?;
            }
        } else {
            if let Some(parent) = new_file.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&item.cache_file, &new_file)?;
        }
        assets[item.index].pack_path = item.new_pack_path;
        baked_indices.insert(item.index);
        baked += 1;
    }
    // Any texture that could not be pre-baked into `.utex` gets its raw source staged to its
    // `pack_path` so `pack_index.json` never points to a missing file and runtime decode works.
    let mut stripped_png_count = 0usize;
    let mut stripped_src_bytes = 0u64;
    let mut stripped_out_bytes = 0u64;
    for (idx, entry) in assets.iter().enumerate() {
        if entry.kind != "texture" || baked_indices.contains(&idx) || entry.pack_path.is_empty() {
            continue;
        }
        let dest = data_dir.join(&entry.pack_path);
        let src = resolve_unity_source_path(project, &entry.unity_path);
        if !src.is_file() {
            if dest.is_file() && sync.is_none() {
                continue;
            }
            bail!(
                "texture '{}' failed .utex baking and source '{}' is missing",
                entry.unity_path,
                src.display()
            );
        }
        let (effective_src, was_stripped) =
            if !crate::asset_discovery::is_streaming_assets_unity_path(&entry.unity_path)
                && src
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("png"))
                && let Some(stripped) = crate::png_strip::strip_png_file_cached(&src, cache_dir)
            {
                stripped_png_count += 1;
                stripped_src_bytes += stripped.source_bytes;
                stripped_out_bytes += stripped.stripped_bytes;
                (stripped.path, true)
            } else {
                (src, false)
            };
        if let Some(ref mut s) = sync {
            s.sync_file_from_source(&dest, &effective_src, None, false)?;
        } else if !dest.is_file() || was_stripped {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&effective_src, &dest).with_context(|| {
                format!(
                    "staging raw fallback texture '{}' after .utex bake skip",
                    effective_src.display()
                )
            })?;
        }
    }
    if baked > 0 {
        let packed_mb = total_packed_bytes.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
        println!(
            "Baked {baked} desktop texture(s) into .utex v3 ({packed_mb:.1} MB packed, {} cached)",
            cached_hits.load(Ordering::Relaxed)
        );
    }
    if stripped_png_count > 0 {
        let src_mb = stripped_src_bytes as f64 / (1024.0 * 1024.0);
        let out_mb = stripped_out_bytes as f64 / (1024.0 * 1024.0);
        println!(
            "Stripped metadata from {stripped_png_count} PNG(s) ({src_mb:.2} MB -> {out_mb:.2} MB)"
        );
    }
    Ok(())
}

const AUDIO_CACHE_MAGIC: &[u8; 4] = b"UAC1";

fn encode_audio_cache_entry(
    meta: &DesktopPackedAudioMeta,
    ext_suffix: &str,
    payload: &[u8],
) -> Result<Vec<u8>> {
    let meta_json = serde_json::to_vec(meta)?;
    let meta_len: u32 = meta_json
        .len()
        .try_into()
        .context("audio cache metadata exceeds u32::MAX")?;
    let ext_bytes = ext_suffix.as_bytes();
    let ext_len: u16 = ext_bytes
        .len()
        .try_into()
        .context("audio cache suffix exceeds u16::MAX")?;
    let mut out = Vec::with_capacity(4 + 4 + meta_json.len() + 2 + ext_bytes.len() + payload.len());
    out.extend_from_slice(AUDIO_CACHE_MAGIC);
    out.extend_from_slice(&meta_len.to_le_bytes());
    out.extend_from_slice(&meta_json);
    out.extend_from_slice(&ext_len.to_le_bytes());
    out.extend_from_slice(ext_bytes);
    out.extend_from_slice(payload);
    Ok(out)
}

#[cfg(test)]
fn decode_audio_cache_entry(bytes: &[u8]) -> Option<(DesktopPackedAudioMeta, String, Vec<u8>)> {
    if bytes.len() < 10 || &bytes[..4] != AUDIO_CACHE_MAGIC {
        return None;
    }
    let meta_len = u32::from_le_bytes(bytes[4..8].try_into().ok()?) as usize;
    let meta_end = 8usize.checked_add(meta_len)?;
    let meta_slice = bytes.get(8..meta_end)?;
    let meta: DesktopPackedAudioMeta = serde_json::from_slice(meta_slice).ok()?;
    let ext_len_end = meta_end.checked_add(2)?;
    let ext_len = u16::from_le_bytes(bytes.get(meta_end..ext_len_end)?.try_into().ok()?) as usize;
    let ext_end = ext_len_end.checked_add(ext_len)?;
    let ext_suffix = std::str::from_utf8(bytes.get(ext_len_end..ext_end)?)
        .ok()?
        .to_string();
    let payload = bytes.get(ext_end..)?.to_vec();
    Some((meta, ext_suffix, payload))
}

fn encode_desktop_audio_payload(
    source_path: &Path,
    source_bytes: &[u8],
    imported: &unbound_assets::audio::ImportedAudio,
) -> (String, Vec<u8>) {
    if imported.is_tracker {
        return (String::new(), source_bytes.to_vec());
    }
    let channels = usize::from(imported.channels.max(1));
    let rate = imported.sample_rate;
    let frames = imported.frames();
    let fmt = imported.settings.sample.compression_format;
    let transformed =
        imported.settings.force_to_mono || imported.settings.sample.sample_rate_setting == 2;
    let ext_lower = source_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());

    if fmt == 0 {
        // PCM: compact 16-bit FSB5 PCM16 honoring forceToMono & sampleRateOverride.
        // Keep already-compressed sources (`.mp3`/`.ogg`/`.flac`) verbatim when no sample
        // transform was requested so `compressionFormat == 0` does not inflate them ~5x on disk.
        let encoded = unbound_bundle::fsb5::encode_pcm16(channels, rate, &imported.samples);
        let source_is_compressed = matches!(ext_lower.as_deref(), Some("mp3" | "ogg" | "flac"));
        if source_is_compressed
            && !transformed
            && !source_bytes.is_empty()
            && source_bytes.len() < encoded.len()
        {
            return (String::new(), source_bytes.to_vec());
        }
        return (".fsb".to_string(), encoded);
    }
    if fmt == 2 {
        // ADPCM: 4:1 FMOD-compatible IMA ADPCM blocks decoded natively by unbound_bundle::fsb5.
        let encoded = unbound_bundle::fsb5::encode_ima_adpcm(channels, rate, &imported.samples);
        return (".fsb".to_string(), encoded);
    }
    // Vorbis (compressionFormat == 1, default) and other compressed formats: encode to Ogg Vorbis.
    let q = unbound_bundle::vorbis::unity_quality_to_libvorbis(imported.settings.sample.quality);
    if frames > 0
        && let Ok(ogg) = unbound_bundle::vorbis::encode_ogg(channels, rate, q, &imported.samples)
    {
        if ext_lower.as_deref() == Some("ogg") && !transformed && source_bytes.len() <= ogg.len() {
            return (String::new(), source_bytes.to_vec());
        }
        return (".ogg".to_string(), ogg);
    }
    // Fallback for zero-frame clips or unsupported Vorbis sample rates/channel counts.
    if frames > 0 && rate > 0 {
        let encoded = unbound_bundle::fsb5::encode_pcm16(channels, rate, &imported.samples);
        return (".fsb".to_string(), encoded);
    }
    (String::new(), source_bytes.to_vec())
}

fn bake_desktop_audio_inner(
    project: &Project,
    data_dir: &Path,
    target: DesktopTarget,
    cache_dir: &Path,
    output_sample_rate: u32,
    assets: &mut [DesktopPackedAsset],
    mut sync: Option<&mut BundleSyncSession>,
) -> Result<()> {
    use unbound_assets::Importer as _;
    use unbound_assets::audio::LoadType;

    struct AudioJob {
        index: usize,
        guid: String,
        unity_path: String,
        old_pack_path: String,
        source_path: PathBuf,
    }

    enum BakedAudioOutcome {
        CacheHit {
            index: usize,
            new_pack_path: String,
            meta: DesktopPackedAudioMeta,
            cache_file: PathBuf,
            payload_offset: u64,
            input_key: String,
        },
        Baked {
            index: usize,
            new_pack_path: String,
            meta: DesktopPackedAudioMeta,
            payload: Vec<u8>,
            input_key: String,
        },
        RawFallback {
            index: usize,
            pack_path: String,
            source_path: PathBuf,
        },
    }

    let mut jobs = Vec::new();
    for (idx, entry) in assets.iter().enumerate() {
        if entry.kind != "audio" {
            continue;
        }
        let source_path = resolve_unity_source_path(project, &entry.unity_path);
        if !source_path.is_file() {
            if !data_dir.join(&entry.pack_path).is_file() {
                bail!(
                    "missing audio source file {} for packed asset {}",
                    source_path.display(),
                    entry.unity_path
                );
            }
            continue;
        }
        jobs.push(AudioJob {
            index: idx,
            guid: entry.guid.clone(),
            unity_path: entry.unity_path.clone(),
            old_pack_path: entry.pack_path.clone(),
            source_path,
        });
    }
    if jobs.is_empty() {
        return Ok(());
    }

    fs::create_dir_all(cache_dir)?;
    let guid_only_section = unbound_compat::MeasuredFamily::of(project.version).is_some();
    let importer = unbound_assets::audio::AudioImporter {
        build_target: "Standalone".into(),
        guid_only_section,
        output_sample_rate: if output_sample_rate == 0 {
            48_000
        } else {
            output_sample_rate
        },
    };
    let cached_hits = AtomicUsize::new(0);
    let total_source_bytes = AtomicUsize::new(0);
    let total_packed_bytes = AtomicUsize::new(0);

    let results: Vec<Result<BakedAudioOutcome>> = jobs
        .into_par_iter()
        .map(|job| {
            let src_len = fs::metadata(&job.source_path).map(|m| m.len()).unwrap_or(0);
            total_source_bytes.fetch_add(src_len as usize, Ordering::Relaxed);
            let src_hash = hash_file_blake3(&job.source_path)
                .with_context(|| format!("hashing audio {}", job.source_path.display()))?;
            let meta_path = PathBuf::from(format!("{}.meta", job.source_path.display()));
            let meta_bytes = fs::read(&meta_path).unwrap_or_default();

            let mut hasher = blake3::Hasher::new();
            hasher.update(&DESKTOP_AUDIO_CACHE_VERSION.to_le_bytes());
            hasher.update(target.as_str().as_bytes());
            hasher.update(b"\0");
            hasher.update(&unbound_assets::audio::AudioImporter::VERSION.to_le_bytes());
            hasher.update(&importer.output_sample_rate.to_le_bytes());
            hasher.update(&[u8::from(guid_only_section)]);
            hasher.update(job.unity_path.as_bytes());
            hasher.update(job.guid.as_bytes());
            hasher.update(src_hash.as_bytes());
            hasher.update(b"\0");
            hasher.update(&meta_bytes);
            let input_key = hasher.finalize().to_hex().to_string();
            let cache_file = cache_dir.join(format!("{input_key}.uac"));

            if let Some((meta, ext_suffix, payload_offset)) =
                read_audio_cache_header(&cache_file, AUDIO_CACHE_MAGIC)
            {
                cached_hits.fetch_add(1, Ordering::Relaxed);
                let cache_len = fs::metadata(&cache_file).map(|m| m.len()).unwrap_or(0);
                total_packed_bytes.fetch_add(
                    cache_len.saturating_sub(payload_offset) as usize,
                    Ordering::Relaxed,
                );
                let new_pack_path = if ext_suffix.is_empty() {
                    job.old_pack_path
                } else {
                    format!("{}{}", job.old_pack_path, ext_suffix)
                };
                return Ok(BakedAudioOutcome::CacheHit {
                    index: job.index,
                    new_pack_path,
                    meta,
                    cache_file,
                    payload_offset,
                    input_key,
                });
            }

            let source_bytes = fs::read(&job.source_path)
                .with_context(|| format!("reading audio {}", job.source_path.display()))?;
            let meta_val = std::str::from_utf8(&meta_bytes)
                .ok()
                .and_then(|s| unbound_yaml::parse_meta_value(s).ok())
                .unwrap_or(unbound_yaml::Value::Null);
            let imported = match importer.import(&job.source_path, &source_bytes, &meta_val) {
                Ok(imp) => imp,
                Err(err) => {
                    tracing::warn!(
                        "desktop audio bake: skipping compression for {} ({err:#}); copying raw source",
                        job.unity_path
                    );
                    total_packed_bytes.fetch_add(source_bytes.len(), Ordering::Relaxed);
                    return Ok(BakedAudioOutcome::RawFallback {
                        index: job.index,
                        pack_path: job.old_pack_path,
                        source_path: job.source_path,
                    });
                }
            };
            let meta = DesktopPackedAudioMeta {
                frames: imported.frames() as i32,
                channels: i32::from(imported.channels),
                frequency: imported.sample_rate as i32,
                load_type: match imported.settings.sample.load_type {
                    LoadType::DecompressOnLoad => 0,
                    LoadType::CompressedInMemory => 1,
                    LoadType::Streaming => 2,
                },
                preload: i32::from(imported.settings.sample.preload_audio_data),
                load_in_background: i32::from(imported.settings.load_in_background),
                ambisonic: i32::from(imported.settings.ambisonic),
                compression_format: imported.settings.sample.compression_format,
                is_tracker: i32::from(imported.is_tracker),
            };
            let (ext_suffix, payload) =
                encode_desktop_audio_payload(&job.source_path, &source_bytes, &imported);
            if let Ok(encoded_cache) = encode_audio_cache_entry(&meta, &ext_suffix, &payload) {
                let _ = write_cache_bytes_atomic(&cache_file, &encoded_cache);
            }
            total_packed_bytes.fetch_add(payload.len(), Ordering::Relaxed);
            let new_pack_path = if ext_suffix.is_empty() {
                job.old_pack_path
            } else {
                format!("{}{}", job.old_pack_path, ext_suffix)
            };
            Ok(BakedAudioOutcome::Baked {
                index: job.index,
                new_pack_path,
                meta,
                payload,
                input_key,
            })
        })
        .collect();

    let mut baked = 0usize;
    for res in results {
        match res.context("baking audio asset for desktop standalone pack")? {
            BakedAudioOutcome::CacheHit {
                index: idx,
                new_pack_path: new_pack,
                meta,
                cache_file,
                payload_offset,
                input_key,
            } => {
                let new_file = data_dir.join(&new_pack);
                if let Some(ref mut s) = sync {
                    if s.is_dest_up_to_date_for_input_key(&new_file, &input_key, false) {
                        s.retain_unchanged(&new_file)?;
                    } else {
                        let bytes = read_audio_cache_payload(&cache_file, payload_offset)?;
                        s.sync_file_from_bytes(&new_file, &bytes, Some(input_key), false)?;
                    }
                } else {
                    let bytes = read_audio_cache_payload(&cache_file, payload_offset)?;
                    if let Some(parent) = new_file.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(&new_file, &bytes)?;
                }
                assets[idx].pack_path = new_pack;
                assets[idx].main_file_id = unbound_assets::audio::AUDIO_CLIP_FILE_ID;
                assets[idx].audio = Some(meta);
                baked += 1;
            }
            BakedAudioOutcome::Baked {
                index: idx,
                new_pack_path: new_pack,
                meta,
                payload: bytes,
                input_key,
            } => {
                let new_file = data_dir.join(&new_pack);
                if let Some(ref mut s) = sync {
                    s.sync_file_from_bytes(&new_file, &bytes, Some(input_key), false)?;
                } else {
                    if let Some(parent) = new_file.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(&new_file, &bytes)?;
                }
                assets[idx].pack_path = new_pack;
                assets[idx].main_file_id = unbound_assets::audio::AUDIO_CLIP_FILE_ID;
                assets[idx].audio = Some(meta);
                baked += 1;
            }
            BakedAudioOutcome::RawFallback {
                index: idx,
                pack_path,
                source_path,
            } => {
                let raw_file = data_dir.join(&pack_path);
                if let Some(ref mut s) = sync {
                    s.sync_file_from_source(&raw_file, &source_path, None, false)?;
                } else {
                    if let Some(parent) = raw_file.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::copy(&source_path, &raw_file)?;
                }
                assets[idx].pack_path = pack_path;
                assets[idx].audio = None;
            }
        }
    }
    if baked > 0 {
        let src_mb = total_source_bytes.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
        let packed_mb = total_packed_bytes.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
        println!(
            "Baked {baked} desktop audio clip(s) ({packed_mb:.1} MB packed vs {src_mb:.1} MB source, {} cached)",
            cached_hits.load(Ordering::Relaxed)
        );
    }
    Ok(())
}

/// Syncs every remaining non-baked scene or asset (fonts, UXML/USS/TSS, TextAssets, raw shaders,
/// LightingDataAsset, LightProbes, etc.) from its authoritative source into `<Data>/`.
fn sync_remaining_raw_desktop_assets(
    pack_result: &DesktopPackResult,
    data_dir: &Path,
    png_strip_cache_dir: &Path,
    lighting_cache_dir: &Path,
    sync: &mut BundleSyncSession,
) -> Result<()> {
    let mut pending: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut seen_dest: BTreeSet<PathBuf> = BTreeSet::new();
    let mut stripped_png_count = 0usize;
    let mut stripped_src_bytes = 0u64;
    let mut stripped_out_bytes = 0u64;
    let mut compacted_lighting_count = 0usize;
    let mut compacted_lighting_src_bytes = 0u64;
    let mut compacted_lighting_out_bytes = 0u64;

    for scene in &pack_result.scenes {
        if scene.pack_path.is_empty() {
            continue;
        }
        let dest = data_dir.join(&scene.pack_path);
        if sync.has_staged(&dest) || !seen_dest.insert(dest.clone()) {
            continue;
        }
        let src = pack_result.source_path_for(&scene.pack_path, data_dir);
        if src.is_file() {
            pending.push((dest, src));
        }
    }
    for asset in &pack_result.assets {
        if asset.pack_path.is_empty() {
            continue;
        }
        let dest = data_dir.join(&asset.pack_path);
        if sync.has_staged(&dest) || !seen_dest.insert(dest.clone()) {
            continue;
        }
        let src = pack_result.source_path_for(&asset.pack_path, data_dir);
        if src.is_file() {
            let effective_src =
                if !crate::asset_discovery::is_streaming_assets_unity_path(&asset.unity_path)
                    && src
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("png"))
                    && let Some(stripped) =
                        crate::png_strip::strip_png_file_cached(&src, png_strip_cache_dir)
                {
                    stripped_png_count += 1;
                    stripped_src_bytes += stripped.source_bytes;
                    stripped_out_bytes += stripped.stripped_bytes;
                    stripped.path
                } else if !crate::asset_discovery::is_streaming_assets_unity_path(&asset.unity_path)
                    && src
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("asset"))
                    && let Some(compacted) =
                        compact_lighting_data_file_cached(&src, lighting_cache_dir, None)
                {
                    compacted_lighting_count += 1;
                    compacted_lighting_src_bytes += compacted.source_bytes;
                    compacted_lighting_out_bytes += compacted.compacted_bytes;
                    compacted.path
                } else {
                    src
                };
            pending.push((dest, effective_src));
        }
    }

    if stripped_png_count > 0 {
        let src_mb = stripped_src_bytes as f64 / (1024.0 * 1024.0);
        let out_mb = stripped_out_bytes as f64 / (1024.0 * 1024.0);
        println!(
            "Stripped metadata from {stripped_png_count} PNG(s) ({src_mb:.2} MB -> {out_mb:.2} MB)"
        );
    }
    if compacted_lighting_count > 0 {
        let src_mb = compacted_lighting_src_bytes as f64 / (1024.0 * 1024.0);
        let out_mb = compacted_lighting_out_bytes as f64 / (1024.0 * 1024.0);
        println!(
            "Compacted {compacted_lighting_count} desktop lighting data asset(s) to ULGD ({src_mb:.2} MB -> {out_mb:.2} MB)"
        );
    }

    if pending.is_empty() {
        return Ok(());
    }
    let srcs: Vec<PathBuf> = pending.iter().map(|(_, s)| s.clone()).collect();
    let hashes = hash_files_parallel(&srcs);
    for (dest, src) in pending {
        if let Some(h) = hashes.get(&src) {
            sync.sync_file_from_source_with_hash(&dest, &src, h, None, false)?;
        } else {
            sync.sync_file_from_source(&dest, &src, None, false)?;
        }
    }
    Ok(())
}

fn bake_project_settings_docs_incremental(
    project_root: &Path,
    data_dir: &Path,
    cache: &DesktopCacheLayout,
    sync: &mut BundleSyncSession,
) -> Result<BTreeMap<String, String>> {
    let src_dir = project_root.join("ProjectSettings");
    let dst_dir = data_dir.join("ProjectSettings");
    fs::create_dir_all(&dst_dir)?;
    fs::create_dir_all(&cache.project_settings_dir)?;
    let mut map = BTreeMap::new();
    for name in ESSENTIAL_PROJECT_SETTINGS_FILES {
        let src = src_dir.join(name);
        if !src.is_file() {
            continue;
        }
        let src_hash = hash_file_blake3(&src)?;
        let mut hasher = blake3::Hasher::new();
        hasher.update(&DESKTOP_PROJECT_SETTINGS_CACHE_VERSION.to_le_bytes());
        hasher.update(&unbound_scene::BINARY_FORMAT_VERSION.to_le_bytes());
        hasher.update(&unbound_bundle::udoc::UDOC_FORMAT_VERSION.to_le_bytes());
        hasher.update(name.as_bytes());
        hasher.update(b"\0");
        hasher.update(src_hash.as_bytes());
        let input_key = hasher.finalize().to_hex().to_string();

        let rel = format!("ProjectSettings/{name}.udoc");
        let dest = data_dir.join(&rel);
        let cache_file = cache.project_settings_dir.join(format!("{input_key}.udoc"));
        let skip_sentinel = cache.project_settings_dir.join(format!("{input_key}.skip"));

        if sync.is_dest_up_to_date_for_input_key(&dest, &input_key, false) {
            sync.retain_unchanged(&dest)?;
            map.insert((*name).to_string(), rel);
            continue;
        }
        if skip_sentinel.is_file() {
            continue;
        }
        if cache_file.is_file() {
            sync.sync_file_from_source(&dest, &cache_file, Some(input_key), false)?;
            map.insert((*name).to_string(), rel);
            continue;
        }

        let Ok(docs) = unbound_scene::read_documents(&src) else {
            let _ = write_cache_bytes_atomic(&skip_sentinel, b"skip");
            continue;
        };
        if docs.is_empty() {
            let _ = write_cache_bytes_atomic(&skip_sentinel, b"empty");
            continue;
        }
        let encoded =
            unbound_bundle::udoc::encode_compact(&unbound_scene::encode_documents(&docs))?;
        let _ = write_cache_bytes_atomic(&cache_file, &encoded);
        sync.sync_file_from_bytes(&dest, &encoded, Some(input_key), false)?;
        map.insert((*name).to_string(), rel);
    }
    Ok(map)
}

fn stage_builtin_legacy_font_incremental(
    project: &Project,
    data_dir: &Path,
    cache: &DesktopCacheLayout,
    sync: &mut BundleSyncSession,
) -> Result<()> {
    let dest = data_dir.join("Resources/LegacyRuntime.ttf");
    // Mirror `unbound_runtime::fonts::default_resource_files` (PlaybackEngines first, then
    // Resources) plus direct `Resources/LegacyRuntime.ttf` so installing/updating a PlaybackEngine
    // module or switching `--unity` always invalidates both cached `.ttf` and `.none` sentinels.
    let mut candidate_sources: Vec<PathBuf> =
        unbound_project::install::playback_engines(&project.install.data)
            .into_iter()
            .flat_map(|dir| WalkDir::new(dir).max_depth(8))
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file() && e.file_name() == "unity default resources")
            .map(|e| e.into_path())
            .collect();
    candidate_sources.sort();
    candidate_sources.push(project.install.data.join("Resources/LegacyRuntime.ttf"));
    candidate_sources.push(
        project
            .install
            .data
            .join("Resources/unity default resources"),
    );
    candidate_sources.push(
        project
            .install
            .data
            .join("Data/Resources/unity default resources"),
    );

    let mut to_hash = Vec::with_capacity(candidate_sources.len() * 2);
    for src in &candidate_sources {
        if src.is_file() {
            to_hash.push(src.clone());
            let meta = PathBuf::from(format!("{}.meta", src.display()));
            if meta.is_file() {
                to_hash.push(meta);
            }
        }
    }
    let hashes = hash_files_parallel(&to_hash);
    let canonical_install =
        fs::canonicalize(&project.install.data).unwrap_or_else(|_| project.install.data.clone());

    let mut hasher = blake3::Hasher::new();
    hasher.update(&DESKTOP_RESOURCE_CACHE_VERSION.to_le_bytes());
    hasher.update(b"legacy_runtime_ttf\0");
    hasher.update(project.version.to_string().as_bytes());
    hasher.update(b"\0");
    hasher.update(canonical_install.to_string_lossy().as_bytes());
    hasher.update(b"\0");
    for src in &candidate_sources {
        if let Some(h) = hashes.get(src) {
            hasher.update(src.to_string_lossy().as_bytes());
            hasher.update(b"=");
            hasher.update(h.as_bytes());
            hasher.update(b"\0");
            let meta = PathBuf::from(format!("{}.meta", src.display()));
            if let Some(mh) = hashes.get(&meta) {
                hasher.update(b"meta=");
                hasher.update(mh.as_bytes());
                hasher.update(b"\0");
            }
        }
    }
    let input_key = hasher.finalize().to_hex().to_string();

    if sync.is_dest_up_to_date_for_input_key(&dest, &input_key, false) {
        sync.retain_unchanged(&dest)?;
        return Ok(());
    }
    let cache_file = cache
        .resources_dir
        .join(format!("legacy-font-{input_key}.ttf"));
    let none_sentinel = cache
        .resources_dir
        .join(format!("legacy-font-{input_key}.none"));
    if cache_file.is_file() {
        sync.sync_file_from_source(&dest, &cache_file, Some(input_key), false)?;
        return Ok(());
    }
    if none_sentinel.is_file() {
        return Ok(());
    }
    if let Some(bytes) =
        unbound_runtime::fonts::extract_builtin_legacy_runtime_ttf(&project.install.data)
    {
        let _ = write_cache_bytes_atomic(&cache_file, &bytes);
        sync.sync_file_from_bytes(&dest, &bytes, Some(input_key), false)?;
    } else {
        let _ = write_cache_bytes_atomic(&none_sentinel, b"none");
    }
    Ok(())
}

fn collect_additional_streaming_assets(
    entries: &[crate::build_callbacks::AdditionalStreamingAsset],
    streaming_assets_root: &Path,
    dest_to_src: &mut BTreeMap<PathBuf, PathBuf>,
) -> usize {
    let collected = collect_additional_streaming_assets_rel(entries);
    let added = collected.len();
    for (rel_under_sa, src) in collected {
        dest_to_src.insert(streaming_assets_root.join(rel_under_sa), src);
    }
    added
}

fn stage_desktop_streaming_assets_incremental(
    project_root: &Path,
    project: &Project,
    target: DesktopTarget,
    additional: &[crate::build_callbacks::AdditionalStreamingAsset],
    streaming_dst: &Path,
    sync: &mut BundleSyncSession,
) -> Result<usize> {
    let mut dest_to_src: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    let streaming_src = project_root.join("Assets/StreamingAssets");
    if streaming_src.is_dir() {
        let mut files = Vec::new();
        collect_tree_filtered(
            project_root,
            &streaming_src,
            streaming_dst,
            false,
            true,
            &mut files,
        )?;
        for (src, dst) in files {
            dest_to_src.insert(dst, src);
        }
    }
    let extra = collect_additional_streaming_assets(additional, streaming_dst, &mut dest_to_src);
    if extra > 0 {
        println!("Staged {extra} additional StreamingAssets file(s) from build processors");
    }
    let aa_settings = streaming_dst.join("aa/settings.json");
    if !dest_to_src.contains_key(&aa_settings) {
        let aa_sub = target.addressables_subdir();
        let fallback_candidates = [
            project
                .unbound_dir()
                .join(format!("Library/com.unity.addressables/aa/{aa_sub}")),
            project
                .root
                .join(format!("Library/com.unity.addressables/aa/{aa_sub}")),
        ];
        if let Some(src) = fallback_candidates
            .into_iter()
            .find(|p| p.join("settings.json").is_file())
        {
            collect_additional_streaming_assets(
                &[crate::build_callbacks::AdditionalStreamingAsset {
                    source_path: src,
                    target_relative_path: "aa".to_string(),
                }],
                streaming_dst,
                &mut dest_to_src,
            );
        }
    }
    let count = dest_to_src.len();
    if count > 0 {
        let srcs: Vec<PathBuf> = dest_to_src.values().cloned().collect();
        let hashes = hash_files_parallel(&srcs);
        for (dst, src) in dest_to_src {
            if let Some(h) = hashes.get(&src) {
                sync.sync_file_from_source_with_hash(&dst, &src, h, None, false)?;
            } else {
                sync.sync_file_from_source(&dst, &src, None, false)?;
            }
        }
    }
    Ok(count)
}

#[allow(clippy::too_many_arguments)]
fn compile_and_stage_desktop_managed(
    project: &Project,
    asset_db: &unbound_project::AssetDb,
    target: DesktopTarget,
    development: bool,
    extra_scripting_defines: &[String],
    paths: &DesktopOutputPaths,
    playback_managed_dir: &Path,
    cache: &DesktopCacheLayout,
    sync: &mut BundleSyncSession,
    managed_runtime: &mut crate::execute_method::RuntimeHandle<'_>,
) -> Result<(
    Vec<DesktopAssemblyEntry>,
    Vec<String>,
    bool,
    Vec<(String, String, String)>,
    Vec<String>,
    Vec<String>,
    BTreeMap<String, String>,
)> {
    let plugins = unbound_runtime::prepare_plugins(project);
    let graph = project.script_graph_with_plugins(
        CompileMode::Player,
        target.build_target_name(),
        &plugins,
    )?;
    let mut graph_sources = crate::package_gate::collect_graph_source_paths(&graph);
    let runtime = managed_runtime
        .get_or_init()
        .context("starting CoreCLR to compile standalone player scripts")?;

    // 1. Stage UnityEngine module facades (`<Data>/facades/`) via incremental diff-sync.
    let mut facade_cache_dir = None;
    let mut facade_files: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(facades) = unbound_runtime::config::ensure_facades(project, runtime) {
        facade_cache_dir = Some(facades.output_dir.clone());
        fs::create_dir_all(&paths.facades_dir)?;
        for entry in fs::read_dir(&facades.output_dir)?.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.ends_with(".dll")
                && (name.starts_with("UnityEngine") || name == "netstandard.dll")
                && name != "UnityEngine.CoreModule.dll"
            {
                facade_files.push((name.to_string(), p));
            }
        }
        facade_files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let fpaths: Vec<PathBuf> = facade_files.iter().map(|(_, p)| p.clone()).collect();
        let fhashes = hash_files_parallel(&fpaths);
        for (name, p) in &facade_files {
            let dst = paths.facades_dir.join(name);
            if let Some(h) = fhashes.get(p) {
                sync.sync_file_from_source_with_hash(&dst, p, h, None, false)?;
            } else {
                sync.sync_file_from_source(&dst, p, None, false)?;
            }
        }
    }

    // 2. Compile game script assemblies for Standalone Player mode (Roslyn incremental cache).
    let mut desktop_assemblies: Vec<DesktopAssemblyEntry> = Vec::new();
    let mut compiled_names: Vec<String> = Vec::new();
    let mut input_dlls: BTreeMap<String, (PathBuf, bool)> = BTreeMap::new();
    let mut dev_pdbs: BTreeMap<String, PathBuf> = BTreeMap::new();
    if !graph.assemblies.is_empty() {
        let mut request = project.compile_request(
            &graph,
            CompileMode::Player,
            false,
            if development {
                CodeOptimization::Debug
            } else {
                CodeOptimization::Release
            },
        );
        for asm in &mut request.assemblies {
            normalize_standalone_target_defines(
                &mut asm.defines,
                target,
                development,
                extra_scripting_defines,
            );
        }

        if !request.assemblies.is_empty() {
            let compile_cache = project
                .unbound_dir()
                .join("DesktopPlayerScriptAssemblies")
                .join(target.as_str())
                .join(if development { "dev" } else { "release" });
            fs::create_dir_all(&compile_cache)?;
            request.cache_dir = compile_cache;

            println!(
                "Compiling {} managed player assembly(ies) for {}...",
                request.assemblies.len(),
                target.as_str()
            );
            let compiled: CompileResponse = runtime.call("compile", &request)?;
            if compiled.failed > 0 {
                let mut message = String::new();
                for asm in compiled.assemblies.iter().filter(|a| a.status == "failed") {
                    message.push_str(&format!("\n{}:", asm.name));
                    for err in asm.errors.iter().take(12) {
                        message.push_str(&format!("\n  {err}"));
                    }
                }
                bail!("standalone player script compilation failed:{message}");
            }

            let editor_only_assemblies: BTreeSet<String> = graph
                .assemblies
                .iter()
                .filter(|a| a.editor_only)
                .map(|a| a.name.to_ascii_lowercase())
                .collect();

            let file_aliases = project.compat_guid_aliases_by_file();
            for asm in &compiled.assemblies {
                let simple = asm.name.trim_end_matches(".dll");
                if is_excluded_player_assembly(simple)
                    || editor_only_assemblies.contains(&simple.to_ascii_lowercase())
                {
                    continue;
                }
                let Some(dll) = &asm.dll else {
                    continue;
                };
                if !dll.is_file() {
                    continue;
                }
                let file_name = if asm.name.ends_with(".dll") {
                    asm.name.clone()
                } else {
                    format!("{}.dll", asm.name)
                };
                input_dlls.insert(file_name.clone(), (dll.clone(), false));
                if development
                    && let Some(pdb) = &asm.pdb
                    && pdb.is_file()
                {
                    let pdb_name = format!("{}.pdb", file_name.trim_end_matches(".dll"));
                    dev_pdbs.insert(pdb_name, pdb.clone());
                }
                compiled_names.push(asm.name.clone());

                let mut scripts = Vec::new();
                if let Some(graph_asm) = graph.assemblies.iter().find(|a| a.name == asm.name) {
                    for src in &graph_asm.sources {
                        let Some(stem) = src.file.file_stem().and_then(|s| s.to_str()) else {
                            continue;
                        };
                        let meta_path = PathBuf::from(format!("{}.meta", src.file.display()));
                        let meta_text = fs::read_to_string(&meta_path).ok();
                        let Some(guid) = meta_text.as_deref().and_then(parse_meta_guid) else {
                            continue;
                        };
                        let execution_order = meta_text
                            .as_deref()
                            .and_then(|t| unbound_yaml::parse_meta_value(t).ok())
                            .and_then(|v| {
                                v.get("MonoImporter")
                                    .and_then(|m| m.get("executionOrder"))
                                    .and_then(|x| x.as_i64())
                                    .map(|n| n as i32)
                            })
                            .unwrap_or(0);
                        let class = unbound_project::script_class::read_source_text(&src.file)
                            .and_then(|text| {
                                unbound_project::script_class::script_class(&text, stem)
                            });
                        let (namespace, class_name) = match class {
                            Some((ns, name)) => (Some(ns), name),
                            None => (None, stem.to_string()),
                        };
                        let primary_guid = guid.to_string();
                        if let Some(aliases) = file_aliases
                            .get(&src.file)
                            .or_else(|| file_aliases.get(&unbound_project::landing(&src.file)))
                        {
                            for alias in aliases {
                                if alias != &primary_guid {
                                    scripts.push(DesktopScriptEntry {
                                        file_name: stem.to_string(),
                                        class_name: Some(class_name.clone()),
                                        guid: alias.clone(),
                                        namespace: namespace.clone(),
                                        execution_order,
                                    });
                                }
                            }
                        }
                        scripts.push(DesktopScriptEntry {
                            file_name: stem.to_string(),
                            class_name: Some(class_name),
                            guid: primary_guid,
                            namespace,
                            execution_order,
                        });
                    }
                }
                desktop_assemblies.push(DesktopAssemblyEntry {
                    name: asm.name.clone(),
                    dll_file_name: file_name,
                    plugin_guid: None,
                    has_prebaked_identity: false,
                    identity_name: String::new(),
                    identity_version: String::new(),
                    is_reference_assembly: false,
                    scripts,
                    has_prebaked_plugin_scripts: false,
                    plugin_scripts: Vec::new(),
                });
            }
        }
    }

    // 3. Collect desktop-compatible precompiled managed plugin DLLs.
    let plugin_platform = target.plugin_platform();
    let eligible_managed_plugins: Vec<&unbound_project::plugins::Plugin> = plugins
        .iter()
        .filter(|plugin| {
            if plugin.analyzer
                || !plugin.compatible_with(plugin_platform)
                || is_editor_path(&plugin.file)
                || !plugin.file.is_file()
                || !plugin
                    .file
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("dll"))
            {
                return false;
            }
            let file_name = plugin.file_name();
            let asm_stem = file_name.trim_end_matches(".dll");
            !file_name.is_empty() && !is_excluded_player_assembly(asm_stem)
        })
        .collect();
    let selected_managed = unbound_project::assemblies::select_staged_plugins(
        eligible_managed_plugins,
        &graph,
        &project.profile,
    );
    let mut plugin_dll_names = Vec::new();
    for plugin in selected_managed {
        graph_sources.push(plugin.file.clone());
        let name_str = plugin.file_name().to_string();
        let asm_name = name_str.trim_end_matches(".dll").to_string();
        input_dlls.insert(name_str.clone(), (plugin.file.clone(), true));
        plugin_dll_names.push(name_str.clone());
        let plugin_meta = PathBuf::from(format!("{}.meta", plugin.file.display()));
        let plugin_guid = fs::read_to_string(&plugin_meta)
            .ok()
            .and_then(|t| parse_meta_guid(&t))
            .map(|g| g.to_string());
        if !desktop_assemblies.iter().any(|a| a.name == asm_name) {
            desktop_assemblies.push(DesktopAssemblyEntry {
                name: asm_name,
                dll_file_name: name_str,
                plugin_guid,
                has_prebaked_identity: false,
                identity_name: String::new(),
                identity_version: String::new(),
                is_reference_assembly: false,
                scripts: Vec::new(),
                has_prebaked_plugin_scripts: false,
                plugin_scripts: Vec::new(),
            });
        }
    }

    // 4. Content-hash-cached Cecil IL passes + PE normalization + prebaked boot metadata.
    //    Use `facade_cache_dir` (clean current build facades) instead of unpruned
    //    `paths.facades_dir` so stale facades from earlier builds can never shadow current ones.
    let mut has_boot_meta = false;
    let mut runtime_initializers: Vec<(String, String, String)> = Vec::new();
    let mut search_dirs: Vec<PathBuf> = Vec::new();
    if let Some(ref fdir) = facade_cache_dir {
        search_dirs.push(fdir.clone());
    }
    let local_player_managed = unbound_host::player_managed_dir().ok();
    if let Some(ref managed_player) = local_player_managed {
        search_dirs.push(managed_player.clone());
    }
    if playback_managed_dir.is_dir() && !search_dirs.iter().any(|d| d == playback_managed_dir) {
        search_dirs.push(playback_managed_dir.to_path_buf());
    }

    let input_paths: Vec<PathBuf> = input_dlls.values().map(|(p, _)| p.clone()).collect();
    let input_hashes = hash_files_parallel(&input_paths);
    let facades_fp = facade_cache_dir
        .as_deref()
        .and_then(|d| fingerprint_dll_directory(d).ok())
        .unwrap_or_default();
    let playback_managed_fp = fingerprint_dll_directory(playback_managed_dir).unwrap_or_default();
    let local_managed_fp = local_player_managed
        .as_deref()
        .filter(|d| *d != playback_managed_dir)
        .and_then(|d| fingerprint_dll_directory(d).ok())
        .unwrap_or_default();
    let host_managed_fp = unbound_host::managed_dir()
        .ok()
        .and_then(|d| fingerprint_dll_directory(&d).ok())
        .unwrap_or_default();

    let mut il_hasher = blake3::Hasher::new();
    il_hasher.update(&DESKTOP_IL_CACHE_VERSION.to_le_bytes());
    il_hasher.update(target.as_str().as_bytes());
    il_hasher.update(b"\0");
    il_hasher.update(project.version.to_string().as_bytes());
    il_hasher.update(b"\0");
    il_hasher.update(&target.pe_machine().unwrap_or(0).to_le_bytes());
    il_hasher.update(facades_fp.as_bytes());
    il_hasher.update(b"\0");
    il_hasher.update(playback_managed_fp.as_bytes());
    il_hasher.update(b"\0");
    il_hasher.update(local_managed_fp.as_bytes());
    il_hasher.update(b"\0");
    il_hasher.update(host_managed_fp.as_bytes());
    il_hasher.update(b"\0");
    for (fname, (src_path, is_plugin)) in &input_dlls {
        il_hasher.update(fname.as_bytes());
        il_hasher.update(b"\0");
        il_hasher.update(&[u8::from(*is_plugin)]);
        if let Some(d) = input_hashes.get(src_path) {
            il_hasher.update(d.as_bytes());
        }
        il_hasher.update(b"\0");
    }
    let il_key = il_hasher.finalize().to_hex()[..32].to_string();
    let il_entry_dir = cache.il_passes_dir.join(&il_key);

    let (report, cached_manifest, cached_dlls_dir) =
        if let Some((manifest, dlls_dir)) = try_load_il_cache_entry(&il_entry_dir) {
            println!(
                "Reused cached IL-rewritten desktop assemblies ({} DLL(s))",
                manifest.output_dlls.len()
            );
            (manifest.to_report(), manifest, dlls_dir)
        } else {
            fs::create_dir_all(&cache.il_passes_dir)?;
            let work_dir = cache
                .il_passes_dir
                .join(format!("{il_key}.tmp.{}", unique_tmp_suffix()));
            let work_dlls_dir = work_dir.join("dlls");
            fs::create_dir_all(&work_dlls_dir)?;

            for (fname, (src_path, _)) in &input_dlls {
                fs::copy(src_path, work_dlls_dir.join(fname)).with_context(|| {
                    format!(
                        "staging input assembly {} for IL passes",
                        src_path.display()
                    )
                })?;
            }

            let report_res = crate::il_passes::rewrite_mobile_assemblies(
                runtime,
                target.as_str(),
                &work_dlls_dir,
                facade_cache_dir.as_deref(),
                &project.version.to_string(),
                &search_dirs,
                &plugin_dll_names,
            );
            let report = match report_res {
                Ok(r) => r,
                Err(err) => {
                    let _ = fs::remove_dir_all(&work_dir);
                    return Err(err);
                }
            };
            let _ = normalize_staged_game_dlls(&work_dlls_dir, target.pe_machine());

            let mut out_files: Vec<(String, PathBuf)> = Vec::new();
            for entry in fs::read_dir(&work_dlls_dir)?.flatten() {
                let p = entry.path();
                if p.is_file()
                    && let Some(name) = p.file_name().and_then(|n| n.to_str())
                    && name.to_ascii_lowercase().ends_with(".dll")
                {
                    out_files.push((name.to_string(), p));
                }
            }
            let out_paths: Vec<PathBuf> = out_files.iter().map(|(_, p)| p.clone()).collect();
            let out_hashes = hash_files_parallel(&out_paths);
            let mut output_dlls = BTreeMap::new();
            for (name, p) in out_files {
                if let Some(d) = out_hashes.get(&p) {
                    output_dlls.insert(name, d.clone());
                }
            }

            let manifest = CachedIlPassManifest::from_report(&report, output_dlls);
            write_bytes_atomic(
                &work_dir.join("manifest.json"),
                &serde_json::to_vec(&manifest)?,
            )?;
            publish_cache_dir_atomic(&work_dir, &il_entry_dir, "manifest.json")?;
            let final_dlls_dir = il_entry_dir.join("dlls");
            (report, manifest, final_dlls_dir)
        };

    // Diff-sync the rewritten DLLs and optional dev PDBs into `<Data>/Assemblies/`.
    for (fname, digest) in &cached_manifest.output_dlls {
        let src = cached_dlls_dir.join(fname);
        let dst = paths.assemblies_dir.join(fname);
        sync.sync_file_from_source_with_hash(
            &dst,
            &src,
            digest,
            Some(format!("{il_key}:{fname}")),
            false,
        )?;
    }
    if !dev_pdbs.is_empty() {
        let pdb_paths: Vec<PathBuf> = dev_pdbs.values().cloned().collect();
        let pdb_hashes = hash_files_parallel(&pdb_paths);
        for (pdb_name, src) in dev_pdbs {
            let dst = paths.assemblies_dir.join(&pdb_name);
            if let Some(h) = pdb_hashes.get(&src) {
                let _ = sync.sync_file_from_source_with_hash(&dst, &src, h, None, false);
            } else {
                let _ = sync.sync_file_from_source(&dst, &src, None, false);
            }
        }
    }

    if let Some(engine_math_file) = report.engine_math_dll {
        let name = engine_math_file.trim_end_matches(".dll").to_string();
        if !desktop_assemblies.iter().any(|a| a.name == name) {
            desktop_assemblies.push(DesktopAssemblyEntry {
                name,
                dll_file_name: engine_math_file,
                plugin_guid: None,
                has_prebaked_identity: false,
                identity_name: String::new(),
                identity_version: String::new(),
                is_reference_assembly: false,
                scripts: Vec::new(),
                has_prebaked_plugin_scripts: false,
                plugin_scripts: Vec::new(),
            });
        }
    }
    if report.has_boot_metadata {
        has_boot_meta = true;
        let mut meta_by_lower: HashMap<String, &crate::il_passes::MobileAssemblyBootMetadata> =
            HashMap::with_capacity(report.assembly_metadata.len());
        for (fname, meta) in &report.assembly_metadata {
            meta_by_lower.insert(fname.to_ascii_lowercase(), meta);
        }
        for asm in &mut desktop_assemblies {
            if let Some(meta) = meta_by_lower.get(&asm.dll_file_name.to_ascii_lowercase()) {
                if !meta.identity_name.is_empty() {
                    asm.has_prebaked_identity = true;
                    asm.identity_name = meta.identity_name.clone();
                    asm.identity_version = meta.identity_version.clone();
                }
                asm.is_reference_assembly = meta.is_reference_assembly;
                if asm.plugin_guid.is_some() {
                    asm.has_prebaked_plugin_scripts = true;
                    asm.plugin_scripts = meta
                        .plugin_scripts
                        .iter()
                        .map(|ps| DesktopPluginScriptEntry {
                            file_id: ps.file_id,
                            type_full_name: ps.type_full_name.clone(),
                            is_script_class: ps.is_script_class,
                            is_plugin_asset: ps.is_plugin_asset,
                            is_nested: ps.is_nested,
                        })
                        .collect();
                }
            }
        }
        for init in &report.runtime_init_methods {
            let asm_name = meta_by_lower
                .get(&init.assembly_file_name.to_ascii_lowercase())
                .filter(|m| !m.identity_name.is_empty())
                .map(|m| m.identity_name.clone())
                .unwrap_or_else(|| init.assembly_file_name.trim_end_matches(".dll").to_string());
            runtime_initializers.push((
                asm_name,
                init.type_full_name.clone(),
                init.method_name.clone(),
            ));
        }
    }

    // 5. Stage target-OS desktop native plugins (`.so` / `.dylib` / `.bundle` / native `.dll`).
    const ALL_DESKTOP_NATIVE_EXTS: &[&str] = &["so", "dylib", "bundle", "dll"];
    let target_native_exts = target.native_plugin_extensions();
    let mut native_plugins = Vec::new();
    let mut preloaded_native_plugins = Vec::new();
    let mut native_dest_to_src: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    for asset in asset_db.iter() {
        if asset.is_root() {
            continue;
        }
        let path = asset.file.as_path();
        let ext_lower = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase());
        let is_native_ext = ext_lower
            .as_deref()
            .is_some_and(|e| target_native_exts.contains(&e));
        if !is_native_ext || is_editor_path(path) {
            continue;
        }
        // On Windows, managed `.dll` plugins are staged in `Assemblies/` above; only native DLLs
        // belong in `Plugins/`.
        if target == DesktopTarget::Windows
            && path.is_file()
            && unbound_project::plugins::is_managed_assembly(path)
        {
            continue;
        }
        let inside_native_bundle = Path::new(&asset.path)
            .parent()
            .into_iter()
            .flat_map(Path::ancestors)
            .any(|ancestor| {
                ancestor
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_lowercase())
                    .is_some_and(|e| ALL_DESKTOP_NATIVE_EXTS.contains(&e.as_str()))
            });
        if inside_native_bundle
            || unbound_project::assetdb::is_special_default_imported_folder(&asset.path)
        {
            continue;
        }
        let Some(plugin) = unbound_project::plugins::native_plugin(path, &asset.path) else {
            continue;
        };
        if !plugin.compatible_with(plugin_platform) || !plugin_matches_desktop_cpu(&plugin, target)
        {
            continue;
        }
        let Some(library) = unbound_project::plugins::native_library_file(path) else {
            continue;
        };
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        graph_sources.push(path.to_path_buf());
        if path.is_dir() {
            let dst_dir = paths.plugins_dir.join(file_name);
            let mut files = Vec::new();
            collect_tree_filtered(path, path, &dst_dir, false, true, &mut files)?;
            for (src, dst) in files {
                native_dest_to_src.entry(dst).or_insert(src);
            }
            let rel_lib = library
                .strip_prefix(path)
                .map(|r| Path::new(file_name).join(r))
                .unwrap_or_else(|_| PathBuf::from(file_name));
            let rel_str = rel_lib.to_string_lossy().replace('\\', "/");
            if !native_plugins.contains(&rel_str) {
                native_plugins.push(rel_str.clone());
            }
            if plugin.is_preloaded() && !preloaded_native_plugins.contains(&rel_str) {
                preloaded_native_plugins.push(rel_str);
            }
        } else if path.is_file() {
            let dst = paths.plugins_dir.join(file_name);
            native_dest_to_src.insert(dst, path.to_path_buf());
            let rel_str = file_name.to_string();
            if !native_plugins.contains(&rel_str) {
                native_plugins.push(rel_str.clone());
            }
            if plugin.is_preloaded() && !preloaded_native_plugins.contains(&rel_str) {
                preloaded_native_plugins.push(rel_str);
            }
        }
    }
    if !native_dest_to_src.is_empty() {
        let srcs: Vec<PathBuf> = native_dest_to_src.values().cloned().collect();
        let hashes = hash_files_parallel(&srcs);
        for (dst, src) in native_dest_to_src {
            if let Some(h) = hashes.get(&src) {
                sync.sync_file_from_source_with_hash(&dst, &src, h, None, false)?;
            } else {
                sync.sync_file_from_source(&dst, &src, None, false)?;
            }
        }
    }

    crate::package_gate::verify_player_outputs(project, &graph_sources)?;

    Ok((
        desktop_assemblies,
        compiled_names,
        has_boot_meta,
        runtime_initializers,
        native_plugins,
        preloaded_native_plugins,
        cached_manifest.output_dlls,
    ))
}

fn plugin_matches_desktop_cpu(
    plugin: &unbound_project::plugins::Plugin,
    target: DesktopTarget,
) -> bool {
    let Some(cpu) = plugin.desktop_cpu(target.plugin_platform()) else {
        return true;
    };
    let trimmed = cpu.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("AnyCPU")
        || trimmed.eq_ignore_ascii_case(target.plugin_cpu())
}

struct DesktopPlaybackPayload {
    player_binary: PathBuf,
    managed_dir: PathBuf,
    dotnet_dir: PathBuf,
    from_template: bool,
}

fn validate_managed_payload_ready(managed_dir: &Path, target: DesktopTarget) -> Result<()> {
    if managed_dir.join("Unbound.PlayerHost.dll").is_file() {
        return Ok(());
    }
    let _ = unbound_host::player_managed_dir().with_context(|| {
        format!(
            "PlaybackEngine template managed directory '{}' lacks Unbound.PlayerHost.dll \
             and no local slim managed-player/ host was found to bridge it",
            managed_dir.display()
        )
    })?;
    let target_physx = managed_dir.join(target.physx_library_name());
    if !target_physx.is_file() {
        bail!(
            "legacy PlaybackEngine template managed directory '{}' is missing target native library '{}'",
            managed_dir.display(),
            target.physx_library_name()
        );
    }
    Ok(())
}

fn resolve_desktop_playback_payload(
    target: DesktopTarget,
    playback_engine_dir: Option<&Path>,
) -> Result<DesktopPlaybackPayload> {
    let platform = PlaybackPlatform::from_desktop_target(target);
    let has_env_override = std::env::var_os(PLAYBACK_ENGINES_ENV).is_some_and(|v| !v.is_empty());

    // Surface an explicit but broken `UNBOUND_PLAYER_BIN` override immediately rather than
    // falling through silently to a different PlaybackEngine binary.
    if target.is_current_host()
        && playback_engine_dir.is_none()
        && !has_env_override
        && let Some(explicit) = std::env::var_os("UNBOUND_PLAYER_BIN").filter(|v| !v.is_empty())
    {
        let p = PathBuf::from(explicit);
        if !p.is_file() {
            bail!(
                "UNBOUND_PLAYER_BIN points to '{}', which does not exist",
                p.display()
            );
        }
    }

    // Fast local dev path when targeting the current host OS with no explicit PlaybackEngine
    // override (falls back to `desktop_templates::resolve_playback_engine` when running from a
    // packaged release without a local Cargo dev target).
    if target.is_current_host()
        && playback_engine_dir.is_none()
        && !has_env_override
        && let (Ok(player_binary), Ok(managed_dir), Ok(dotnet_dir)) = (
            locate_local_player_binary(),
            unbound_host::player_managed_dir(),
            unbound_host::dotnet_root(),
        )
    {
        return Ok(DesktopPlaybackPayload {
            player_binary,
            managed_dir,
            dotnet_dir,
            from_template: false,
        });
    }

    let mut opts = TemplateResolveOptions::for_platform(platform);
    opts.override_dir = playback_engine_dir.map(Path::to_path_buf);
    let template = resolve_playback_engine(&opts)?;
    validate_managed_payload_ready(&template.managed_dir, target)?;
    let dotnet_dir = match template.dotnet_dir {
        Some(dir) => dir,
        None if target.is_current_host() => unbound_host::dotnet_root().with_context(|| {
            format!(
                "locating host .NET runtime for PlaybackEngine template at {}",
                template.root.display()
            )
        })?,
        None => bail!(
            "PlaybackEngine template {} for {} is missing self-contained dotnet/ runtime",
            template.root.display(),
            platform
        ),
    };
    Ok(DesktopPlaybackPayload {
        player_binary: template.player_binary,
        managed_dir: template.managed_dir,
        dotnet_dir,
        from_template: template.source != TemplateSource::DevTargetDir,
    })
}

fn locate_local_player_binary() -> Result<PathBuf> {
    let bin_name = if cfg!(windows) {
        "unbound-player.exe"
    } else {
        "unbound-player"
    };
    if let Some(explicit) = std::env::var_os("UNBOUND_PLAYER_BIN").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Ok(p);
        }
        bail!(
            "UNBOUND_PLAYER_BIN points to '{}', which does not exist",
            p.display()
        );
    }

    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("../player-release").join(bin_name));
            candidates.push(dir.join(bin_name));
            candidates.push(dir.join("../Resources").join(bin_name));
        }
        if let Ok(canon) = fs::canonicalize(&exe)
            && canon != exe
            && let Some(dir) = canon.parent()
        {
            candidates.push(dir.join("../player-release").join(bin_name));
            candidates.push(dir.join(bin_name));
            candidates.push(dir.join("../Resources").join(bin_name));
        }
    }
    if let Some(target_dir) = std::env::var_os("CARGO_TARGET_DIR") {
        let t = PathBuf::from(target_dir);
        candidates.push(t.join("player-release").join(bin_name));
        candidates.push(t.join("release").join(bin_name));
        candidates.push(t.join("debug").join(bin_name));
    }
    let workspace_target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    candidates.push(workspace_target.join("player-release").join(bin_name));
    candidates.push(workspace_target.join("release").join(bin_name));
    candidates.push(workspace_target.join("debug").join(bin_name));

    candidates
        .into_iter()
        .find(|p| p.is_file())
        .with_context(|| {
            format!(
                "slim standalone player binary '{bin_name}' was not found next to `unbound`; \
                 build it with `cargo build --release -p unbound-player`, set UNBOUND_PLAYER_BIN, \
                 or pass --playback-engine <dir>"
            )
        })
}

/// Returns `true` when the staged player executable should be stripped on this host.
///
/// Only local host release builds built outside a pre-packaged PlaybackEngine template are
/// stripped: cross-OS binaries cannot be passed to the host `strip` tool, development builds
/// retain debug data, and pre-packaged templates are already stripped by `tools/release/package.py`
/// (re-stripping a macOS template binary would invalidate its ad-hoc Mach-O code signature).
fn should_strip_staged_binary(
    target: DesktopTarget,
    development: bool,
    from_template: bool,
) -> bool {
    !development && !from_template && target.is_current_host()
}

#[cfg(test)]
fn stage_player_binary(
    paths: &DesktopOutputPaths,
    target: DesktopTarget,
    player_src: &Path,
    development: bool,
    from_template: bool,
) -> Result<()> {
    let player_src = fs::canonicalize(player_src).unwrap_or_else(|_| player_src.to_path_buf());
    if let Some(parent) = paths.executable_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(&player_src, &paths.executable_path).with_context(|| {
        format!(
            "copying slim player binary {} -> {}",
            player_src.display(),
            paths.executable_path.display()
        )
    })?;
    if target != DesktopTarget::Windows {
        set_executable(&paths.executable_path)?;
    }

    if should_strip_staged_binary(target, development, from_template) {
        strip_staged_binary(&paths.executable_path)?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn stage_player_binary_incremental(
    project_root: &Path,
    project: &Project,
    paths: &DesktopOutputPaths,
    target: DesktopTarget,
    player_src: &Path,
    product_name: &str,
    version: &str,
    development: bool,
    from_template: bool,
    cache: &DesktopCacheLayout,
    sync: &mut BundleSyncSession,
) -> Result<String> {
    let player_src = fs::canonicalize(player_src).unwrap_or_else(|_| player_src.to_path_buf());
    let src_hash = hash_file_blake3(&player_src)?;
    let will_strip = should_strip_staged_binary(target, development, from_template);
    let will_patch_pe = target == DesktopTarget::Windows;
    let executable = target != DesktopTarget::Windows;

    let win_icon_path = if will_patch_pe {
        project
            .settings
            .default_icon_guid
            .as_deref()
            .and_then(|guid| resolve_icon_path_by_guid(project_root, guid))
    } else {
        None
    };
    let win_icon_hash = win_icon_path
        .as_deref()
        .and_then(|p| hash_file_blake3(p).ok())
        .unwrap_or_default();
    let company_name = if project.settings.company_name.trim().is_empty() {
        "DefaultCompany"
    } else {
        project.settings.company_name.trim()
    };

    let mut hasher = blake3::Hasher::new();
    hasher.update(&DESKTOP_PLAYER_BIN_CACHE_VERSION.to_le_bytes());
    hasher.update(b"player\0");
    hasher.update(target.as_str().as_bytes());
    hasher.update(&[
        u8::from(development),
        u8::from(from_template),
        u8::from(will_strip),
    ]);
    hasher.update(src_hash.as_bytes());
    if will_patch_pe {
        hasher.update(b"\0win_pe\0");
        hasher.update(product_name.as_bytes());
        hasher.update(b"\0");
        hasher.update(company_name.as_bytes());
        hasher.update(b"\0");
        hasher.update(version.as_bytes());
        hasher.update(b"\0");
        hasher.update(paths.executable_name.as_bytes());
        hasher.update(b"\0");
        hasher.update(win_icon_hash.as_bytes());
    }
    let input_key = hasher.finalize().to_hex().to_string();

    if sync.is_dest_up_to_date_for_input_key(&paths.executable_path, &input_key, executable) {
        sync.retain_unchanged(&paths.executable_path)?;
        return Ok(input_key);
    }

    if !will_strip && !will_patch_pe {
        sync.sync_file_from_source_with_hash(
            &paths.executable_path,
            &player_src,
            &src_hash,
            Some(input_key.clone()),
            executable,
        )?;
        return Ok(input_key);
    }

    fs::create_dir_all(&cache.player_bin_dir)?;
    let cache_file = cache.player_bin_dir.join(format!("player-{input_key}.bin"));
    if !cache_file.is_file() {
        let tmp = cache
            .player_bin_dir
            .join(format!("player-{input_key}.tmp.{}", unique_tmp_suffix()));
        if will_patch_pe {
            let mut version_info =
                PeVersionInfo::new(product_name, company_name, version, product_name);
            version_info.original_filename = Some(format!("{}.exe", paths.executable_name));
            version_info.internal_name = Some(paths.executable_name.clone());
            let ico_bytes = match win_icon_path {
                Some(ref src_icon) => match build_ico_from_path(src_icon) {
                    Ok(bytes) => Some(bytes),
                    Err(err) => {
                        tracing::warn!(
                            "failed to encode Windows .ico from {}: {err:#}; continuing without embedded icon",
                            src_icon.display()
                        );
                        None
                    }
                },
                None => None,
            };
            let pe_bytes = fs::read(&player_src).with_context(|| {
                format!("reading Windows player binary {}", player_src.display())
            })?;
            let patched = patch_pe_resources(
                &pe_bytes,
                &PePatchOptions {
                    ico_bytes,
                    version_info: Some(version_info),
                    subsystem: Some(if development {
                        PeSubsystem::WindowsCui
                    } else {
                        PeSubsystem::WindowsGui
                    }),
                },
            )
            .with_context(|| {
                format!(
                    "patching PE32+ icon/metadata resources on {}",
                    paths.executable_path.display()
                )
            })?;
            write_cache_bytes_atomic(&cache_file, &patched)?;
        } else {
            fs::copy(&player_src, &tmp).with_context(|| {
                format!(
                    "copying slim player binary {} -> {}",
                    player_src.display(),
                    tmp.display()
                )
            })?;
            if executable {
                set_executable(&tmp)?;
            }
            if will_strip {
                strip_staged_binary(&tmp)?;
            }
            publish_cache_file_atomic(&tmp, &cache_file)?;
        }
    }

    sync.sync_file_from_source(
        &paths.executable_path,
        &cache_file,
        Some(input_key.clone()),
        executable,
    )?;
    Ok(input_key)
}

#[cfg(target_os = "macos")]
fn ad_hoc_codesign_macos(path: &Path, label: &str) -> Result<()> {
    let output = Command::new("codesign")
        .args(["--force", "--sign", "-"])
        .arg(path)
        .output()
        .with_context(|| format!("invoking `codesign` for {label} at {}", path.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if !stderr.trim().is_empty() {
            stderr.trim()
        } else {
            stdout.trim()
        };
        bail!(
            "`codesign --force --sign -` failed for {label} at {} (status: {}){}",
            path.display(),
            output.status,
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            }
        );
    }
    Ok(())
}

/// Ad-hoc signs a staged macOS `.app` bundle on macOS hosts so `Contents/MacOS/<Executable>`,
/// `Info.plist`, and `Contents/Resources/**` are sealed into `Contents/_CodeSignature/CodeResources`
/// without touching nested already-signed `.NET` dylibs.
fn sign_macos_app_bundle(bundle_root: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        ad_hoc_codesign_macos(bundle_root, "macOS .app bundle")?;
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = bundle_root;
    }
    Ok(())
}

fn strip_staged_binary(path: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        match Command::new("strip").arg("-x").arg(path).status() {
            Ok(status) if status.success() => {
                ad_hoc_codesign_macos(path, "stripped player executable")?;
            }
            Ok(status) => {
                tracing::warn!(
                    "strip -x failed for {} (status: {status}); leaving executable unstripped",
                    path.display()
                );
            }
            Err(err) => {
                tracing::warn!(
                    "failed to invoke `strip -x` for {}: {err}; leaving executable unstripped",
                    path.display()
                );
            }
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let ok = Command::new("strip")
            .arg("-s")
            .arg(path)
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            let _ = Command::new("llvm-strip").arg("-s").arg(path).status();
        }
    }
    #[cfg(windows)]
    {
        let _ = path;
    }
    Ok(())
}

fn is_physx_native_library(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    lower == "unbound_physx.dll"
        || lower == "libunbound_physx.so"
        || lower == "libunbound_physx.dylib"
}

fn runtime_rid_matches_target(rid: &str, target: DesktopTarget) -> bool {
    let lower = rid.to_ascii_lowercase();
    if lower == "win" || lower.starts_with("win-") {
        return target == DesktopTarget::Windows;
    }
    if lower == "osx" || lower.starts_with("osx-") {
        return target == DesktopTarget::Macos;
    }
    if lower == "linux" || lower.starts_with("linux-") {
        return target == DesktopTarget::Linux;
    }
    if lower == "unix" || lower.starts_with("unix-") {
        return target != DesktopTarget::Windows;
    }
    true
}

fn managed_rel_matches_target(rel: &Path, target: DesktopTarget) -> bool {
    let mut comps = rel.components();
    if let Some(std::path::Component::Normal(first)) = comps.next()
        && first.to_string_lossy().eq_ignore_ascii_case("runtimes")
        && let Some(std::path::Component::Normal(rid)) = comps.next()
    {
        return runtime_rid_matches_target(&rid.to_string_lossy(), target);
    }
    true
}

fn stage_managed_player_incremental(
    paths: &DesktopOutputPaths,
    target: DesktopTarget,
    managed_src: &Path,
    development: bool,
    from_template: bool,
    cache: &DesktopCacheLayout,
    sync: &mut BundleSyncSession,
) -> Result<()> {
    let mut rel_to_src: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    if managed_src.join("Unbound.PlayerHost.dll").is_file() {
        let mut files = Vec::new();
        collect_tree_filtered(
            managed_src,
            managed_src,
            &paths.managed_dir,
            false,
            !development,
            &mut files,
        )?;
        for (src, dst) in files {
            if let Ok(rel) = dst.strip_prefix(&paths.managed_dir)
                && managed_rel_matches_target(rel, target)
            {
                rel_to_src.insert(rel.to_path_buf(), src);
            }
        }
    } else if let Ok(local_player_managed) = unbound_host::player_managed_dir() {
        // Compatibility bridge for PlaybackEngine templates whose `managed/` contains legacy
        // `Unbound.Host.dll` + the target OS's native `unbound_physx.*`: stage the AnyCPU
        // `Unbound.PlayerHost` assemblies locally and overlay the target OS's native physx library
        // from the PlaybackEngine template.
        let mut files = Vec::new();
        collect_tree_filtered(
            &local_player_managed,
            &local_player_managed,
            &paths.managed_dir,
            false,
            !development,
            &mut files,
        )?;
        for (src, dst) in files {
            if let Ok(rel) = dst.strip_prefix(&paths.managed_dir) {
                let is_root_physx = rel.components().count() == 1
                    && rel
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(is_physx_native_library);
                if !is_root_physx && managed_rel_matches_target(rel, target) {
                    rel_to_src.insert(rel.to_path_buf(), src);
                }
            }
        }
        let target_physx_name = target.physx_library_name();
        let target_physx = managed_src.join(target_physx_name);
        if !target_physx.is_file() {
            bail!(
                "legacy PlaybackEngine managed directory '{}' is missing target native library '{}'",
                managed_src.display(),
                target_physx_name
            );
        }
        rel_to_src.insert(PathBuf::from(target_physx_name), target_physx);
    } else {
        bail!(
            "PlaybackEngine managed directory '{}' is missing Unbound.PlayerHost.dll",
            managed_src.display()
        );
    }

    let srcs: Vec<PathBuf> = rel_to_src.values().cloned().collect();
    let hashes = hash_files_parallel(&srcs);
    let strip_physx = should_strip_staged_binary(target, development, from_template);
    let physx_name = target.physx_library_name();

    for (rel, src) in rel_to_src {
        let dest = paths.managed_dir.join(&rel);
        let src_hash = hashes
            .get(&src)
            .cloned()
            .map(Ok)
            .unwrap_or_else(|| hash_file_blake3(&src))?;

        if strip_physx && rel == Path::new(physx_name) {
            let mut hasher = blake3::Hasher::new();
            hasher.update(&DESKTOP_PLAYER_BIN_CACHE_VERSION.to_le_bytes());
            hasher.update(b"physx\0");
            hasher.update(target.as_str().as_bytes());
            hasher.update(b"\0");
            hasher.update(src_hash.as_bytes());
            let physx_key = hasher.finalize().to_hex().to_string();

            let src_exec = {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::metadata(&src)
                        .map(|m| (m.permissions().mode() & 0o111) != 0)
                        .unwrap_or(false)
                }
                #[cfg(not(unix))]
                {
                    false
                }
            };
            if sync.is_dest_up_to_date_for_input_key(&dest, &physx_key, src_exec) {
                sync.retain_unchanged(&dest)?;
                continue;
            }
            fs::create_dir_all(&cache.player_bin_dir)?;
            let cache_file = cache.player_bin_dir.join(format!("physx-{physx_key}.bin"));
            if !cache_file.is_file() {
                let tmp = cache
                    .player_bin_dir
                    .join(format!("physx-{physx_key}.tmp.{}", unique_tmp_suffix()));
                fs::copy(&src, &tmp)?;
                strip_staged_binary(&tmp)?;
                publish_cache_file_atomic(&tmp, &cache_file)?;
            }
            sync.sync_file_from_source(&dest, &cache_file, Some(physx_key), false)?;
        } else {
            sync.sync_file_from_source_with_hash(&dest, &src, &src_hash, None, false)?;
        }
    }

    if !paths.managed_dir.join("Unbound.PlayerHost.dll").is_file() {
        bail!(
            "staged managed directory '{}' is missing Unbound.PlayerHost.dll",
            paths.managed_dir.display()
        );
    }
    Ok(())
}

fn pick_latest_semver_subdir(
    parent: &Path,
    required_major: Option<u32>,
    min_major: Option<u32>,
) -> Result<(String, PathBuf)> {
    let mut versions: Vec<(Vec<u32>, String, PathBuf)> = fs::read_dir(parent)
        .with_context(|| format!("reading {}", parent.display()))?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|ft| ft.is_dir()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let nums: Vec<u32> = name
                .split(['.', '-'])
                .map_while(|p| p.parse::<u32>().ok())
                .collect();
            let major = *nums.first()?;
            if let Some(req) = required_major
                && major != req
            {
                return None;
            }
            if let Some(min) = min_major
                && major < min
            {
                return None;
            }
            Some((nums, name, e.path()))
        })
        .collect();
    versions.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let (_, name, path) = versions.pop().with_context(|| {
        format!(
            "no compatible .NET runtime version directory found in {}",
            parent.display()
        )
    })?;
    Ok((name, path))
}

fn is_skippable_dotnet_runtime_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "createdump"
        || lower == "createdump.exe"
        || lower.starts_with("libmscordaccore.")
        || lower == "mscordaccore.dll"
        || lower.starts_with("libmscordbi.")
        || lower == "mscordbi.dll"
        || lower.starts_with("libcoreclrtraceptprovider.")
        // Optional standalone GC libraries (`DOTNET_GCName`); CoreCLR's built-in GC lives inside
        // `libcoreclr.so` / `libcoreclr.dylib` / `coreclr.dll`.
        || lower.starts_with("libclrgc.")
        || lower == "clrgc.dll"
        || lower.starts_with("libclrgcexp.")
        || lower == "clrgcexp.dll"
        || lower.ends_with(".pdb")
        || lower.ends_with(".xml")
        || lower.ends_with(".dbg")
        || lower.ends_with(".dwarf")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StripReadyToRunReport {
    #[serde(default)]
    stripped: usize,
    #[serde(default)]
    failed: usize,
    #[serde(default)]
    bytes_before: u64,
    #[serde(default)]
    bytes_after: u64,
}

fn compute_dotnet_app_fingerprint(
    app_src: &Path,
    target: DesktopTarget,
    app_ver: &str,
) -> Result<String> {
    let mut entries: Vec<(String, PathBuf)> = fs::read_dir(app_src)
        .with_context(|| format!("reading .NET runtime directory {}", app_src.display()))?
        .filter_map(|e| {
            let p = e.ok()?.path();
            if !p.is_file() {
                return None;
            }
            let name = p.file_name()?.to_str()?.to_string();
            if is_skippable_dotnet_runtime_file(&name)
                || !name.to_ascii_lowercase().ends_with(".dll")
            {
                return None;
            }
            Some((name, p))
        })
        .collect();
    entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));

    let hashed: Vec<Result<(String, u64, [u8; 32])>> = entries
        .into_par_iter()
        .map(|(name, path)| {
            let mut f =
                fs::File::open(&path).with_context(|| format!("hashing {}", path.display()))?;
            let mut file_hasher = blake3::Hasher::new();
            let bytes_len = std::io::copy(&mut f, &mut file_hasher)
                .with_context(|| format!("reading {}", path.display()))?;
            Ok((name, bytes_len, *file_hasher.finalize().as_bytes()))
        })
        .collect();

    let mut h = blake3::Hasher::new();
    h.update(&DESKTOP_DOTNET_IL_CACHE_VERSION.to_le_bytes());
    h.update(target.as_str().as_bytes());
    h.update(b"\0");
    h.update(app_ver.as_bytes());
    h.update(b"\0");
    for item in hashed {
        let (name, bytes_len, digest) = item?;
        h.update(name.as_bytes());
        h.update(b"\0");
        h.update(&bytes_len.to_le_bytes());
        h.update(&digest);
    }
    Ok(h.finalize().to_hex()[..24].to_string())
}

fn ensure_cached_il_dotnet_dlls(
    app_src: &Path,
    target: DesktopTarget,
    app_ver: &str,
    managed_runtime: &mut crate::execute_method::RuntimeHandle<'_>,
) -> Result<PathBuf> {
    let key = compute_dotnet_app_fingerprint(app_src, target, app_ver)?;
    let cache_dir = unbound_project::cache_root()
        .join("desktop-dotnet-il-cache")
        .join(format!(
            "v{DESKTOP_DOTNET_IL_CACHE_VERSION}-{}-{app_ver}-{key}",
            target.as_str()
        ));
    let sentinel = cache_dir.join(".ready");
    if sentinel.is_file() {
        return Ok(cache_dir);
    }

    let tmp_dir = cache_dir.with_file_name(format!(
        "{}.tmp.{}",
        cache_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("dotnet-il"),
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir)?;

    let runtime = managed_runtime
        .get_or_init()
        .context("starting CoreCLR to strip ReadyToRun native code from bundled .NET BCL")?;
    let report: StripReadyToRunReport = runtime
        .call(
            "strip-r2r-dotnet",
            &json!({
                "sourceDir": app_src.to_string_lossy(),
                "outputDir": tmp_dir.to_string_lossy(),
            }),
        )
        .context("stripping ReadyToRun native images from bundled .NET BCL assemblies")?;
    if report.failed > 0 {
        tracing::warn!(
            "R2R stripper fell back to verbatim copy for {} bundled .NET BCL assembly(ies)",
            report.failed
        );
    }
    fs::write(tmp_dir.join(".ready"), b"ok")?;

    if let Some(parent) = cache_dir.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::rename(&tmp_dir, &cache_dir).is_err() {
        let _ = fs::remove_dir_all(&tmp_dir);
        if !sentinel.is_file() {
            bail!(
                "failed to populate IL-only .NET cache at {}",
                cache_dir.display()
            );
        }
    } else if report.stripped > 0 {
        let saved_mb =
            report.bytes_before.saturating_sub(report.bytes_after) as f64 / (1024.0 * 1024.0);
        println!(
            "Slimmed {} bundled .NET BCL assembly(ies) to IL-only ({:.1} MB -> {:.1} MB, saved {saved_mb:.1} MB)",
            report.stripped,
            report.bytes_before as f64 / (1024.0 * 1024.0),
            report.bytes_after as f64 / (1024.0 * 1024.0),
        );
    }
    Ok(cache_dir)
}

/// Incrementally stages a minimal self-contained `.NET` CoreCLR runtime (`host/fxr/<ver>/` +
/// `shared/Microsoft.NETCore.App/<ver>/`) for `target` from `dotnet_src` into `<Data>/dotnet/`,
/// skipping every unchanged file across rebuilds.
fn stage_bundled_dotnet_incremental(
    dotnet_src: &Path,
    target: DesktopTarget,
    dotnet_dst: &Path,
    strip_r2r: bool,
    managed_runtime: Option<&mut crate::execute_method::RuntimeHandle<'_>>,
    sync: &mut BundleSyncSession,
) -> Result<()> {
    let major = unbound_host::DOTNET_MAJOR;
    let fxr_parent = dotnet_src.join("host/fxr");
    let (fxr_ver, fxr_src) = pick_latest_semver_subdir(&fxr_parent, Some(major), None)
        .or_else(|_| pick_latest_semver_subdir(&fxr_parent, None, Some(major)))?;
    let (app_ver, app_src) = pick_latest_semver_subdir(
        &dotnet_src.join("shared/Microsoft.NETCore.App"),
        Some(major),
        None,
    )?;

    let fxr_dst = dotnet_dst.join("host/fxr").join(&fxr_ver);
    let app_dst = dotnet_dst
        .join("shared/Microsoft.NETCore.App")
        .join(&app_ver);
    fs::create_dir_all(&fxr_dst)?;
    fs::create_dir_all(&app_dst)?;

    let mut pairs: Vec<(PathBuf, PathBuf)> = Vec::new();
    let expected_fxr = PlaybackPlatform::from_desktop_target(target).hostfxr_filename();
    let mut has_expected_fxr = false;

    for entry in fs::read_dir(&fxr_src)?.flatten() {
        let src = entry.path();
        if !src.is_file() {
            continue;
        }
        let Some(name) = src.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if is_skippable_dotnet_runtime_file(name) {
            continue;
        }
        if name == expected_fxr {
            has_expected_fxr = true;
        }
        pairs.push((fxr_dst.join(name), src));
    }

    if !has_expected_fxr {
        bail!(
            "bundled .NET runtime from {} is missing {} for {}",
            dotnet_src.display(),
            expected_fxr,
            target.as_str()
        );
    }

    let il_cache_dir = if strip_r2r && let Some(rt) = managed_runtime {
        match ensure_cached_il_dotnet_dlls(&app_src, target, &app_ver, rt) {
            Ok(dir) => Some(dir),
            Err(err) => {
                tracing::warn!(
                    "skipping ReadyToRun strip for bundled .NET runtime ({}): {err:#}",
                    app_src.display()
                );
                None
            }
        }
    } else {
        None
    };

    for entry in fs::read_dir(&app_src)?.flatten() {
        let src = entry.path();
        if !src.is_file() {
            continue;
        }
        let Some(name) = src.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if is_skippable_dotnet_runtime_file(name) {
            continue;
        }
        if let Some(ref il_dir) = il_cache_dir
            && name.to_ascii_lowercase().ends_with(".dll")
        {
            let cached = il_dir.join(name);
            if cached.is_file() {
                pairs.push((app_dst.join(name), cached));
                continue;
            }
        }
        pairs.push((app_dst.join(name), src));
    }

    let srcs: Vec<PathBuf> = pairs.iter().map(|(_, s)| s.clone()).collect();
    let hashes = hash_files_parallel(&srcs);
    for (dst, src) in pairs {
        if let Some(h) = hashes.get(&src) {
            sync.sync_file_from_source_with_hash(&dst, &src, h, None, false)?;
        } else {
            sync.sync_file_from_source(&dst, &src, None, false)?;
        }
    }
    Ok(())
}

fn stage_window_icon_incremental(
    project_root: &Path,
    project: &Project,
    data_dir: &Path,
    cache: &DesktopCacheLayout,
    sync: &mut BundleSyncSession,
) {
    let Some(guid) = project.settings.default_icon_guid.as_deref() else {
        return;
    };
    let Some(src_icon) = resolve_icon_path_by_guid(project_root, guid) else {
        return;
    };
    let Ok(src_hash) = hash_file_blake3(&src_icon) else {
        return;
    };
    let mut hasher = blake3::Hasher::new();
    hasher.update(&DESKTOP_ICON_CACHE_VERSION.to_le_bytes());
    hasher.update(b"window_icon_256\0");
    hasher.update(src_hash.as_bytes());
    let input_key = hasher.finalize().to_hex().to_string();

    let dest = data_dir.join("app_icon.png");
    if sync.is_dest_up_to_date_for_input_key(&dest, &input_key, false) {
        let _ = sync.retain_unchanged(&dest);
        return;
    }
    let cache_file = cache.icons_dir.join(format!("app_icon-{input_key}.png"));
    if cache_file.is_file() {
        let _ = sync.sync_file_from_source(&dest, &cache_file, Some(input_key), false);
        return;
    }
    let _ = fs::create_dir_all(&cache.icons_dir);
    let tmp = cache.icons_dir.join(format!(
        "app_icon-{input_key}.tmp.{}.png",
        unique_tmp_suffix()
    ));
    if resize_icon_to_png(&src_icon, &tmp, 256, false).is_ok() {
        if publish_cache_file_atomic(&tmp, &cache_file).is_ok() {
            let _ = sync.sync_file_from_source(&dest, &cache_file, Some(input_key), false);
        }
    } else {
        let _ = fs::remove_file(&tmp);
    }
}

/// Content-hash-cached incremental generator for `<ProductName>.app/Contents/Resources/AppIcon.icns`.
fn stage_macos_app_icon_incremental(
    project_root: &Path,
    project: &Project,
    resources_dir: &Path,
    cache: &DesktopCacheLayout,
    sync: &mut BundleSyncSession,
) -> Option<String> {
    let guid = project.settings.default_icon_guid.as_deref()?;
    let src_icon = resolve_icon_path_by_guid(project_root, guid)?;
    let src_hash = hash_file_blake3(&src_icon).ok()?;

    let mut hasher = blake3::Hasher::new();
    hasher.update(&DESKTOP_ICON_CACHE_VERSION.to_le_bytes());
    hasher.update(b"macos_icns\0");
    hasher.update(src_hash.as_bytes());
    let input_key = hasher.finalize().to_hex().to_string();

    let icns_path = resources_dir.join("AppIcon.icns");
    if sync.is_dest_up_to_date_for_input_key(&icns_path, &input_key, false)
        && sync.retain_unchanged(&icns_path).is_ok()
    {
        return Some("AppIcon".to_string());
    }

    let cache_file = cache.icons_dir.join(format!("AppIcon-{input_key}.icns"));
    if cache_file.is_file() {
        return sync
            .sync_file_from_source(&icns_path, &cache_file, Some(input_key), false)
            .ok()
            .map(|_| "AppIcon".to_string());
    }

    let _ = fs::create_dir_all(&cache.icons_dir);
    let tmp = cache.icons_dir.join(format!(
        "AppIcon-{input_key}.tmp.{}.icns",
        unique_tmp_suffix()
    ));
    match write_icns_from_path(&src_icon, &tmp) {
        Ok(()) => {
            if publish_cache_file_atomic(&tmp, &cache_file).is_ok()
                && sync
                    .sync_file_from_source(&icns_path, &cache_file, Some(input_key), false)
                    .is_ok()
            {
                return Some("AppIcon".to_string());
            }
            None
        }
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            tracing::warn!(
                "failed to encode macOS AppIcon.icns from {}: {err:#}",
                src_icon.display()
            );
            None
        }
    }
}

/// Writes macOS `.app` bundle metadata (`Contents/Info.plist` and `Contents/PkgInfo`).
pub fn write_macos_bundle_metadata(
    paths: &DesktopOutputPaths,
    plist_meta: &MacosPlistMetadata,
) -> Result<()> {
    let contents = paths
        .contents_dir
        .as_ref()
        .ok_or_else(|| anyhow!("missing Contents directory for macOS bundle"))?;
    fs::create_dir_all(contents)?;
    fs::write(
        contents.join("Info.plist"),
        generate_macos_info_plist(plist_meta),
    )?;
    fs::write(contents.join("PkgInfo"), b"APPL????")?;
    Ok(())
}

fn write_macos_bundle_metadata_incremental(
    paths: &DesktopOutputPaths,
    plist_meta: &MacosPlistMetadata,
    sync: &mut BundleSyncSession,
) -> Result<()> {
    let contents = paths
        .contents_dir
        .as_ref()
        .ok_or_else(|| anyhow!("missing Contents directory for macOS bundle"))?;
    fs::create_dir_all(contents)?;
    sync.sync_file_from_bytes(
        &contents.join("Info.plist"),
        generate_macos_info_plist(plist_meta).as_bytes(),
        None,
        false,
    )?;
    sync.sync_file_from_bytes(&contents.join("PkgInfo"), b"APPL????", None, false)?;
    Ok(())
}

fn collect_tree_filtered(
    allowed_root: &Path,
    src_dir: &Path,
    dst_dir: &Path,
    skip_editor_and_tests: bool,
    skip_meta_and_pdb: bool,
    out: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<()> {
    let canon_root = fs::canonicalize(allowed_root).unwrap_or_else(|_| allowed_root.to_path_buf());
    for entry in WalkDir::new(src_dir)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let Ok(rel) = path.strip_prefix(src_dir) else {
            continue;
        };
        ensure_safe_relative_path(rel)?;
        if skip_meta_and_pdb
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("meta") || e.eq_ignore_ascii_case("pdb"))
        {
            continue;
        }
        if skip_editor_and_tests {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if has_editor_segment(&rel_str) || has_test_segment(&rel_str, true) {
                continue;
            }
        }
        if let Ok(canon_file) = fs::canonicalize(path)
            && !canon_file.starts_with(&canon_root)
        {
            continue;
        }
        out.push((path.to_path_buf(), dst_dir.join(rel)));
    }
    Ok(())
}

fn set_executable(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms)?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

/// Helper used by tests or tooling to inspect a staged bundle's `manifest.json`.
pub fn read_bundle_manifest(
    bundle_root: &Path,
    target: DesktopTarget,
) -> Result<BTreeMap<String, serde_json::Value>> {
    let manifest_path = match target {
        DesktopTarget::Macos => bundle_root.join("Contents/Resources/Data/manifest.json"),
        DesktopTarget::Linux | DesktopTarget::Windows => {
            let mut found = None;
            if let Ok(entries) = fs::read_dir(bundle_root) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_dir()
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.ends_with("_Data"))
                    {
                        let cand = p.join("manifest.json");
                        if cand.is_file() {
                            found = Some(cand);
                            break;
                        }
                    }
                }
            }
            found.unwrap_or_else(|| bundle_root.join("Data/manifest.json"))
        }
    };
    let text = fs::read_to_string(&manifest_path)?;
    Ok(serde_json::from_str(&text)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_info_plist_contains_required_keys_and_escapes_xml() {
        let plist = generate_macos_info_plist(&MacosPlistMetadata {
            product_name: "Star & Blade <Demo>".into(),
            executable_name: "Star-Blade-Demo".into(),
            bundle_id: "com.acme.starblade".into(),
            version: "2.3.4".into(),
            min_macos_version: "13.0".into(),
            icon_file: Some("AppIcon".into()),
        });
        assert!(
            plist.contains(
                "<key>CFBundleName</key>\n\t<string>Star &amp; Blade &lt;Demo&gt;</string>"
            )
        );
        assert!(plist.contains(
            "<key>CFBundleDisplayName</key>\n\t<string>Star &amp; Blade &lt;Demo&gt;</string>"
        ));
        assert!(
            plist.contains("<key>CFBundleExecutable</key>\n\t<string>Star-Blade-Demo</string>")
        );
        assert!(
            plist.contains("<key>CFBundleIdentifier</key>\n\t<string>com.acme.starblade</string>")
        );
        assert!(plist.contains("<key>CFBundleShortVersionString</key>\n\t<string>2.3.4</string>"));
        assert!(plist.contains("<key>CFBundlePackageType</key>\n\t<string>APPL</string>"));
        assert!(plist.contains("<key>LSMinimumSystemVersion</key>\n\t<string>13.0</string>"));
        assert!(plist.contains("<key>NSHighResolutionCapable</key>\n\t<true/>"));
        assert!(plist.contains("<key>CFBundleIconFile</key>\n\t<string>AppIcon</string>"));

        let no_icon = generate_macos_info_plist(&MacosPlistMetadata {
            product_name: "Minimal".into(),
            executable_name: "Minimal".into(),
            bundle_id: "com.acme.minimal".into(),
            version: "1.0.0".into(),
            min_macos_version: "13.0".into(),
            icon_file: None,
        });
        assert!(!no_icon.contains("CFBundleIconFile"));
    }

    #[test]
    fn sanitize_names_prevent_path_traversal_and_special_chars() {
        assert_eq!(sanitize_bundle_name("../Evil/App"), "Evil_App");
        assert_eq!(sanitize_bundle_name(".."), "UnboundPlayer");
        assert_eq!(sanitize_bundle_name("   ...  "), "UnboundPlayer");
        assert_eq!(sanitize_bundle_name("My Cool Game"), "My Cool Game");

        assert_eq!(
            sanitize_executable_name("../Evil/App; rm -rf /"),
            "Evil-App-rm-rf"
        );
        assert_eq!(sanitize_executable_name("My Cool Game"), "My-Cool-Game");
        assert_eq!(sanitize_executable_name("///"), "UnboundPlayer");
    }

    #[test]
    fn resolve_output_paths_matches_v2_native_unity_layouts() {
        let mac_dir =
            resolve_desktop_output_paths(DesktopTarget::Macos, Path::new("/tmp/out"), "My Game")
                .unwrap();
        assert_eq!(mac_dir.bundle_root, PathBuf::from("/tmp/out/My Game.app"));
        assert_eq!(
            mac_dir.executable_path,
            PathBuf::from("/tmp/out/My Game.app/Contents/MacOS/My-Game")
        );
        assert_eq!(
            mac_dir.data_dir,
            PathBuf::from("/tmp/out/My Game.app/Contents/Resources/Data")
        );
        assert_eq!(
            mac_dir.managed_dir,
            PathBuf::from("/tmp/out/My Game.app/Contents/Resources/Data/managed")
        );
        assert_eq!(
            mac_dir.assemblies_dir,
            PathBuf::from("/tmp/out/My Game.app/Contents/Resources/Data/Assemblies")
        );
        assert_eq!(
            mac_dir.dotnet_dir,
            PathBuf::from("/tmp/out/My Game.app/Contents/Resources/Data/dotnet")
        );

        let mac_explicit = resolve_desktop_output_paths(
            DesktopTarget::Macos,
            Path::new("/tmp/out/Custom.app"),
            "My Game",
        )
        .unwrap();
        assert_eq!(
            mac_explicit.bundle_root,
            PathBuf::from("/tmp/out/Custom.app")
        );

        let linux =
            resolve_desktop_output_paths(DesktopTarget::Linux, Path::new("/tmp/out"), "My Game")
                .unwrap();
        assert_eq!(linux.bundle_root, PathBuf::from("/tmp/out/My Game"));
        assert_eq!(
            linux.executable_path,
            PathBuf::from("/tmp/out/My Game/My-Game")
        );
        assert_eq!(
            linux.data_dir,
            PathBuf::from("/tmp/out/My Game/My-Game_Data")
        );
        assert_eq!(
            linux.managed_dir,
            PathBuf::from("/tmp/out/My Game/My-Game_Data/managed")
        );
        assert_eq!(
            linux.dotnet_dir,
            PathBuf::from("/tmp/out/My Game/My-Game_Data/dotnet")
        );

        let win =
            resolve_desktop_output_paths(DesktopTarget::Windows, Path::new("/tmp/out"), "My Game")
                .unwrap();
        assert_eq!(win.bundle_root, PathBuf::from("/tmp/out/My Game"));
        assert_eq!(
            win.executable_path,
            PathBuf::from("/tmp/out/My Game/My-Game.exe")
        );
        assert_eq!(win.data_dir, PathBuf::from("/tmp/out/My Game/My-Game_Data"));
    }

    #[test]
    fn write_macos_bundle_metadata_creates_plist_and_pkginfo() {
        let base = std::env::temp_dir().join(format!(
            "unbound-desktop-v2-layout-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let paths = resolve_desktop_output_paths(DesktopTarget::Macos, &base, "Test Game").unwrap();
        let meta = MacosPlistMetadata {
            product_name: "Test Game".into(),
            executable_name: paths.executable_name.clone(),
            bundle_id: "com.unbound.testgame".into(),
            version: "1.2.0".into(),
            min_macos_version: "13.0".into(),
            icon_file: None,
        };
        write_macos_bundle_metadata(&paths, &meta).unwrap();

        let plist =
            fs::read_to_string(paths.contents_dir.as_ref().unwrap().join("Info.plist")).unwrap();
        assert!(plist.contains("com.unbound.testgame"));
        assert!(plist.contains("Test-Game"));
        assert_eq!(
            fs::read(paths.contents_dir.as_ref().unwrap().join("PkgInfo")).unwrap(),
            b"APPL????"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn output_path_guard_blocks_project_source_trees() {
        let base = std::env::temp_dir().join(format!(
            "unbound-desktop-outguard-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let proj = base.join("Proj");
        fs::create_dir_all(proj.join("Assets")).unwrap();
        fs::create_dir_all(proj.join("Packages")).unwrap();
        fs::create_dir_all(proj.join("ProjectSettings")).unwrap();

        assert!(validate_output_not_inside_project_sources(&proj, &proj).is_err());
        assert!(validate_output_not_inside_project_sources(&proj, &base).is_err());
        assert!(
            validate_output_not_inside_project_sources(&proj, &proj.join("Assets/Out.app"))
                .is_err()
        );
        assert!(
            validate_output_not_inside_project_sources(
                &proj,
                &proj.join("nonexistent/../Assets/Out.app")
            )
            .is_err()
        );
        assert!(
            validate_output_not_inside_project_sources(&proj, &proj.join("Packages/Out.app"))
                .is_err()
        );
        assert!(
            validate_output_not_inside_project_sources(
                &proj,
                &proj.join("ProjectSettings/Out.app")
            )
            .is_err()
        );

        #[cfg(unix)]
        {
            let link_proj = base.join("ProjLink");
            std::os::unix::fs::symlink(&proj, &link_proj).unwrap();
            assert!(
                validate_output_not_inside_project_sources(
                    &proj,
                    &link_proj.join("nonexistent/../Assets/Out.app")
                )
                .is_err()
            );
        }

        assert!(
            validate_output_not_inside_project_sources(
                &proj,
                &unbound_project::unbound_dir_at(&proj, None).join("Builds/Out.app")
            )
            .is_ok()
        );
        assert!(
            validate_output_not_inside_project_sources(&proj, &base.join("Out/Game.app")).is_ok()
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn scene_override_validation_rejects_traversal() {
        assert!(validate_relative_unity_path("../Secret.unity").is_err());
        assert!(validate_relative_unity_path("/etc/passwd").is_err());
        assert!(validate_relative_unity_path("").is_err());
        assert_eq!(
            validate_relative_unity_path("Assets\\Scenes\\Main.unity").unwrap(),
            "Assets/Scenes/Main.unity"
        );
    }

    #[test]
    fn skippable_dotnet_runtime_files_excludes_diagnostics_and_keeps_coreclr() {
        assert!(is_skippable_dotnet_runtime_file("createdump"));
        assert!(is_skippable_dotnet_runtime_file("libmscordaccore.so"));
        assert!(is_skippable_dotnet_runtime_file("libmscordbi.so"));
        assert!(is_skippable_dotnet_runtime_file(
            "libcoreclrtraceptprovider.so"
        ));
        assert!(is_skippable_dotnet_runtime_file(
            "System.Private.CoreLib.pdb"
        ));
        assert!(!is_skippable_dotnet_runtime_file("libcoreclr.so"));
        assert!(!is_skippable_dotnet_runtime_file("libclrjit.so"));
        assert!(!is_skippable_dotnet_runtime_file(
            "System.Private.CoreLib.dll"
        ));
        assert!(!is_skippable_dotnet_runtime_file("libhostfxr.so"));
    }

    #[test]
    fn desktop_pack_excludes_raw_sources_and_bakes_udoc() {
        let base = std::env::temp_dir().join(format!(
            "unbound-desktop-v2-pack-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let proj_dir = base.join("Proj");
        fs::create_dir_all(proj_dir.join("Assets/Scenes")).unwrap();
        fs::create_dir_all(proj_dir.join("Assets/Materials")).unwrap();
        fs::create_dir_all(proj_dir.join("Assets/Scripts")).unwrap();
        fs::create_dir_all(proj_dir.join("Assets/Shaders")).unwrap();
        fs::create_dir_all(proj_dir.join("Packages")).unwrap();
        fs::create_dir_all(proj_dir.join("ProjectSettings")).unwrap();

        fs::write(
            proj_dir.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            proj_dir.join("Packages/manifest.json"),
            r#"{"dependencies":{}}"#,
        )
        .unwrap();

        let guid_scene = "11111111111111111111111111111111";
        let guid_mat = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let guid_shader = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let guid_script = "cccccccccccccccccccccccccccccccc";

        fs::write(
            proj_dir.join("ProjectSettings/EditorBuildSettings.asset"),
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n    guid: {guid_scene}\n"
            ),
        )
        .unwrap();
        fs::write(
            proj_dir.join("Assets/Scenes/Main.unity"),
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &10\nGameObject:\n  m_Name: Root\n  m_Material: {{fileID: 2100000, guid: {guid_mat}, type: 2}}\n  m_Script: {{fileID: 11500000, guid: {guid_script}, type: 3}}\n"
            ),
        )
        .unwrap();
        fs::write(
            proj_dir.join("Assets/Scenes/Main.unity.meta"),
            format!("fileFormatVersion: 2\nguid: {guid_scene}\n"),
        )
        .unwrap();
        fs::write(
            proj_dir.join("Assets/Materials/Demo.mat"),
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!21 &2100000\nMaterial:\n  m_Name: Demo\n  m_Shader: {{fileID: 4800000, guid: {guid_shader}, type: 3}}\n"
            ),
        )
        .unwrap();
        fs::write(
            proj_dir.join("Assets/Materials/Demo.mat.meta"),
            format!("fileFormatVersion: 2\nguid: {guid_mat}\n"),
        )
        .unwrap();
        fs::write(
            proj_dir.join("Assets/Shaders/Demo.shader"),
            "Shader \"Custom/Demo\" { Properties {} SubShader { Pass {} } }\n",
        )
        .unwrap();
        fs::write(
            proj_dir.join("Assets/Shaders/Demo.shader.meta"),
            format!("fileFormatVersion: 2\nguid: {guid_shader}\n"),
        )
        .unwrap();
        fs::write(
            proj_dir.join("Assets/Scripts/Demo.cs"),
            "public class Demo : UnityEngine.MonoBehaviour {}\n",
        )
        .unwrap();
        fs::write(
            proj_dir.join("Assets/Scripts/Demo.cs.meta"),
            format!("fileFormatVersion: 2\nguid: {guid_script}\n"),
        )
        .unwrap();

        let project = Project::open(&proj_dir).unwrap();
        let asset_db = project.asset_db();
        let discovered = discover_mobile_assets_with_scenes(
            &project,
            &asset_db,
            AssetDiscoveryOptions {
                exclude_builtin_packages: false,
                exclude_samples: false,
                seed_shaders: true,
                seed_streaming_assets: true,
                seed_project_settings: true,
            },
            None,
        );
        let scenes =
            resolve_default_build_scenes(&proj_dir, &project, &asset_db, &discovered.scenes);
        let data_dir = base.join("Data");
        fs::create_dir_all(&data_dir).unwrap();

        let mut packed =
            stage_desktop_scenes_and_assets(&project, &discovered, &scenes, &data_dir).unwrap();
        bake_desktop_models(&project, &asset_db, &data_dir, &mut packed.assets).unwrap();
        bake_desktop_yaml_documents(
            &asset_db,
            &data_dir,
            &HashMap::new(),
            &mut packed.scenes,
            &mut packed.assets,
        )
        .unwrap();
        bake_desktop_textures(&project, &data_dir, &mut packed.assets).unwrap();

        assert_eq!(packed.scenes.len(), 1);
        assert!(packed.scenes[0].pack_path.ends_with(".unity.udoc"));
        assert!(data_dir.join(&packed.scenes[0].pack_path).is_file());
        assert!(!data_dir.join("scenes/0.unity").exists());

        let mat = packed
            .assets
            .iter()
            .find(|a| a.guid == guid_mat)
            .expect("material packed");
        assert!(mat.pack_path.ends_with(".mat.udoc"));
        assert!(data_dir.join(&mat.pack_path).is_file());
        assert!(!data_dir.join("assets/Assets/Materials/Demo.mat").exists());

        // Shader metadata is preserved while raw .shader source is never written.
        assert_eq!(
            packed.shader_guids.get(guid_shader).map(String::as_str),
            Some("Custom/Demo")
        );
        assert!(!data_dir.join("assets/Assets/Shaders/Demo.shader").exists());

        // Raw .cs scripts are never written into `<Data>/`.
        assert!(!data_dir.join("assets/Assets/Scripts/Demo.cs").exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn extract_compute_kernel_pragmas_keeps_only_kernel_declarations() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-desktop-compute-pragma-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Test.compute");
        fs::write(
            &file,
            "// comment\n#pragma kernel CSMain\n  #pragma kernel CSSetup ENABLE_DEBUG\n#pragma multi_compile _ FOO\n[numthreads(8,8,1)]\nvoid CSMain() {}\n",
        )
        .unwrap();

        let stub = extract_compute_kernel_pragmas(&file);
        assert_eq!(
            stub,
            "#pragma kernel CSMain\n#pragma kernel CSSetup ENABLE_DEBUG\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bake_desktop_textures_encodes_hdr_lightmap_for_gamma_vs_linear_color_space() {
        let base =
            std::env::temp_dir().join(format!("unbound-desktop-gamma-hdr-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let proj_dir = base.join("Project");
        fs::create_dir_all(proj_dir.join("Assets")).unwrap();
        fs::create_dir_all(proj_dir.join("Packages")).unwrap();
        fs::create_dir_all(proj_dir.join("ProjectSettings")).unwrap();
        fs::write(
            proj_dir.join("Packages/manifest.json"),
            "{\"dependencies\":{}}\n",
        )
        .unwrap();
        fs::write(
            proj_dir.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();

        let exr_pixels: Vec<f32> = [0.10f32, 0.25, 0.50, 1.0].repeat(4 * 4);
        let exr_bytes =
            unbound_assets::image_io::encode_rgba_f32(4, 4, &exr_pixels, false).unwrap();
        let lm_guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1";
        fs::write(
            proj_dir.join("Assets/Lightmap-0_comp_light.exr"),
            &exr_bytes,
        )
        .unwrap();
        fs::write(
            proj_dir.join("Assets/Lightmap-0_comp_light.exr.meta"),
            format!(
                "fileFormatVersion: 2\nguid: {lm_guid}\nTextureImporter:\n  mipmaps:\n    enableMipMap: 0\n    sRGBTexture: 1\n  textureType: 6\n  textureShape: 1\n"
            ),
        )
        .unwrap();

        let decode_first_rgb = |data_dir: &Path, pack_path: &str| -> [f32; 3] {
            let bytes = fs::read(data_dir.join(pack_path)).unwrap();
            let decoded = unbound_bundle::utex::decode(&bytes).unwrap();
            assert_eq!(decoded.format, unbound_bundle::utex::UtexFormat::Rgba16F);
            assert!(!decoded.srgb);
            let hdr_f32 = unbound_bundle::utex::decode_to_rgba32f(
                decoded.format,
                decoded.width,
                decoded.height,
                decoded.blocks(),
            )
            .unwrap();
            let ch = |i: usize| f32::from_le_bytes(hdr_f32[i * 4..i * 4 + 4].try_into().unwrap());
            [ch(0), ch(1), ch(2)]
        };

        let make_asset = || DesktopPackedAsset {
            guid: lm_guid.to_string(),
            unity_path: "Assets/Lightmap-0_comp_light.exr".to_string(),
            pack_path: "assets/Assets/Lightmap-0_comp_light.exr".to_string(),
            kind: "texture".to_string(),
            main_file_id: 2800000,
            main_name: Some("Lightmap-0_comp_light".to_string()),
            shader_name: None,
            texture: None,
            audio: None,
        };

        // 1. Default Gamma color space (no ProjectSettings.asset -> m_ActiveColorSpace = 0):
        //    linear EXR radiance must be gamma-encoded (~0.351, ~0.537, ~0.735).
        let data_gamma = base.join("DataGamma");
        fs::create_dir_all(data_gamma.join("assets/Assets")).unwrap();
        fs::write(
            data_gamma.join("assets/Assets/Lightmap-0_comp_light.exr"),
            &exr_bytes,
        )
        .unwrap();
        let project_gamma = Project::open(&proj_dir).unwrap();
        let mut assets_gamma = vec![make_asset()];
        bake_desktop_textures(&project_gamma, &data_gamma, &mut assets_gamma).unwrap();
        assert!(assets_gamma[0].pack_path.ends_with(".utex"));
        let gamma_rgb = decode_first_rgb(&data_gamma, &assets_gamma[0].pack_path);
        assert!(
            gamma_rgb[0] > 0.30 && gamma_rgb[1] > 0.48 && gamma_rgb[2] > 0.68,
            "Gamma-space desktop lightmap should gamma-encode linear EXR values, got {gamma_rgb:?}"
        );

        // 2. Control: Linear color space (m_ActiveColorSpace: 1) keeps linear EXR radiance (~0.10, ~0.25, ~0.50).
        fs::write(
            proj_dir.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  m_ActiveColorSpace: 1\n",
        )
        .unwrap();
        let data_linear = base.join("DataLinear");
        fs::create_dir_all(data_linear.join("assets/Assets")).unwrap();
        fs::write(
            data_linear.join("assets/Assets/Lightmap-0_comp_light.exr"),
            &exr_bytes,
        )
        .unwrap();
        let project_linear = Project::open(&proj_dir).unwrap();
        let mut assets_linear = vec![make_asset()];
        bake_desktop_textures(&project_linear, &data_linear, &mut assets_linear).unwrap();
        let linear_rgb = decode_first_rgb(&data_linear, &assets_linear[0].pack_path);
        assert!(
            (linear_rgb[0] - 0.10).abs() < 0.01
                && (linear_rgb[1] - 0.25).abs() < 0.01
                && (linear_rgb[2] - 0.50).abs() < 0.01,
            "Linear-space desktop lightmap control should preserve linear EXR values, got {linear_rgb:?}"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn scan_yaml_guid_references_finds_exact_32_hex_guids() {
        let yaml = "\
m_Shader: {fileID: 4800000, guid: A1B2C3D4E5F60718293A4B5C6D7E8F90, type: 3}
m_Tex: {fileID: 2800000, guid: 0123456789abcdef0123456789abcdef, type: 3}
m_TooShort: {guid: 12345}
m_TooLong: {guid: 0123456789abcdef0123456789abcdef0}
m_NonHex: {guid: z123456789abcdef0123456789abcdef}
";
        let guids = scan_yaml_guid_references(yaml);
        assert_eq!(guids.len(), 2);
        assert!(guids.contains("a1b2c3d4e5f60718293a4b5c6d7e8f90"));
        assert!(guids.contains("0123456789abcdef0123456789abcdef"));
    }

    #[test]
    fn pick_latest_semver_subdir_filters_by_major_version() {
        let dir =
            std::env::temp_dir().join(format!("unbound-desktop-dotnet-ver-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("9.0.12")).unwrap();
        fs::create_dir_all(dir.join("10.0.1")).unwrap();
        fs::create_dir_all(dir.join("10.0.5")).unwrap();
        fs::create_dir_all(dir.join("11.0.0")).unwrap();

        let (exact_ver, _) = pick_latest_semver_subdir(&dir, Some(10), None).unwrap();
        assert_eq!(exact_ver, "10.0.5");

        let (min_ver, _) = pick_latest_semver_subdir(&dir, None, Some(10)).unwrap();
        assert_eq!(min_ver, "11.0.0");

        assert!(pick_latest_semver_subdir(&dir, Some(12), None).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    fn write_sample_icon_png(path: &Path, size: u32) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let mut img = image::RgbaImage::new(size, size);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = image::Rgba([
                ((x * 255) / size.max(1)) as u8,
                ((y * 255) / size.max(1)) as u8,
                160,
                255,
            ]);
        }
        img.save(path).unwrap();
    }

    fn write_cross_os_project_fixture(
        proj_dir: &Path,
        product_name: &str,
        company_name: &str,
        bundle_version: &str,
        with_icon: bool,
    ) {
        fs::create_dir_all(proj_dir.join("Assets/Scenes")).unwrap();
        fs::create_dir_all(proj_dir.join("Assets/Scripts")).unwrap();
        fs::create_dir_all(proj_dir.join("Packages")).unwrap();
        fs::create_dir_all(proj_dir.join("ProjectSettings")).unwrap();

        fs::write(
            proj_dir.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            proj_dir.join("Packages/manifest.json"),
            r#"{"dependencies":{}}"#,
        )
        .unwrap();

        let guid_scene = "11111111111111111111111111111111";
        let guid_icon = "22222222222222222222222222222222";
        let guid_script = "33333333333333333333333333333333";

        let icon_yaml = if with_icon {
            write_sample_icon_png(&proj_dir.join("Assets/Icons/AppIcon.png"), 64);
            fs::write(
                proj_dir.join("Assets/Icons/AppIcon.png.meta"),
                format!("fileFormatVersion: 2\nguid: {guid_icon}\n"),
            )
            .unwrap();
            format!(
                "  m_BuildTargetIcons:\n  - m_BuildTarget: \n    m_Icons:\n    - m_Icon: {{fileID: 2800000, guid: {guid_icon}, type: 3}}\n      m_Width: 0\n      m_Height: 0\n      m_Kind: 0\n"
            )
        } else {
            String::new()
        };

        fs::write(
            proj_dir.join("ProjectSettings/ProjectSettings.asset"),
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  companyName: {company_name}\n  productName: {product_name}\n  bundleVersion: {bundle_version}\n{icon_yaml}"
            ),
        )
        .unwrap();
        fs::write(
            proj_dir.join("ProjectSettings/EditorBuildSettings.asset"),
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n    guid: {guid_scene}\n"
            ),
        )
        .unwrap();
        fs::write(
            proj_dir.join("Assets/Scenes/Main.unity"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &10\nGameObject:\n  m_Name: Root\n",
        )
        .unwrap();
        fs::write(
            proj_dir.join("Assets/Scenes/Main.unity.meta"),
            format!("fileFormatVersion: 2\nguid: {guid_scene}\n"),
        )
        .unwrap();
        fs::write(
            proj_dir.join("Assets/Scripts/Hello.cs"),
            "public class Hello : UnityEngine.MonoBehaviour {}\n",
        )
        .unwrap();
        fs::write(
            proj_dir.join("Assets/Scripts/Hello.cs.meta"),
            format!("fileFormatVersion: 2\nguid: {guid_script}\n"),
        )
        .unwrap();
    }

    fn write_synthetic_playback_engine(
        template_dir: &Path,
        platform: PlaybackPlatform,
        player_bytes: &[u8],
    ) {
        let version = env!("CARGO_PKG_VERSION");
        fs::create_dir_all(template_dir.join("bin")).unwrap();
        fs::create_dir_all(template_dir.join("managed")).unwrap();
        fs::create_dir_all(template_dir.join("dotnet/host/fxr/10.0.12")).unwrap();
        fs::create_dir_all(template_dir.join("dotnet/shared/Microsoft.NETCore.App/10.0.12"))
            .unwrap();

        fs::write(
            template_dir.join("bin").join(platform.player_binary_name()),
            player_bytes,
        )
        .unwrap();
        fs::write(
            template_dir.join("managed/Unbound.PlayerHost.dll"),
            b"PLAYER_HOST_DLL",
        )
        .unwrap();
        fs::write(
            template_dir.join("managed/Unbound.PlayerHost.runtimeconfig.json"),
            b"{}",
        )
        .unwrap();
        fs::write(
            template_dir.join("managed/UnityEngine.CoreModule.dll"),
            b"CORE_MODULE_DLL",
        )
        .unwrap();
        let physx_name = match platform {
            PlaybackPlatform::MacosArm64 => "libunbound_physx.dylib",
            PlaybackPlatform::LinuxX86_64 => "libunbound_physx.so",
            PlaybackPlatform::WindowsX86_64 => "unbound_physx.dll",
        };
        fs::write(template_dir.join("managed").join(physx_name), b"PHYSX").unwrap();
        fs::write(
            template_dir
                .join("dotnet/host/fxr/10.0.12")
                .join(platform.hostfxr_filename()),
            b"HOSTFXR",
        )
        .unwrap();
        fs::write(
            template_dir
                .join("dotnet/shared/Microsoft.NETCore.App/10.0.12/System.Private.CoreLib.dll"),
            b"CORELIB",
        )
        .unwrap();
        fs::write(template_dir.join("VERSION"), format!("{version}\n")).unwrap();
        let manifest = crate::desktop_templates::PlaybackEngineManifest {
            platform: platform.as_str().to_string(),
            version: version.to_string(),
            format: crate::desktop_templates::PLAYBACK_ENGINE_FORMAT.to_string(),
            dotnet_rid: Some(platform.dotnet_rid().to_string()),
            dotnet_runtime_version: Some("10.0.12".to_string()),
        };
        fs::write(
            template_dir.join("manifest.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
    }

    fn contains_utf16le(haystack: &[u8], needle: &str) -> bool {
        let encoded: Vec<u8> = needle
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        haystack.windows(encoded.len()).any(|w| w == encoded)
    }

    #[test]
    fn cross_build_windows_bundle_from_any_host_injects_pe_icon_version_and_win_defines() {
        let base =
            std::env::temp_dir().join(format!("unbound-ds04-cross-win-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let proj_dir = base.join("Proj");
        let tpl_dir = base.join("Templates/windows-x86_64");
        let out_release = base.join("OutRelease");
        let out_dev = base.join("OutDev");

        write_cross_os_project_fixture(&proj_dir, "Cross Win App", "Unbound Studio", "2.4.7", true);
        let minimal_pe =
            crate::desktop_pe::tests::build_minimal_pe32_plus(PeSubsystem::WindowsCui, true, true);
        write_synthetic_playback_engine(&tpl_dir, PlaybackPlatform::WindowsX86_64, &minimal_pe);

        // 1. Release Windows cross-build (GUI subsystem + icon + VS_VERSION_INFO).
        let report = build_desktop(&DesktopBuildArgs {
            target: DesktopTarget::Windows,
            project: proj_dir.clone(),
            out: out_release.clone(),
            release: true,
            development: false,
            bundle_id: None,
            product_name: None,
            min_macos_version: None,
            playback_engine_dir: Some(base.join("Templates")),
            scenes: Vec::new(),
            skip_scripts: true,
            extra_scripting_defines: vec!["CUSTOM_WIN_FLAG".into()],
            no_build_player_handler: true,
            run_build_callbacks: false,
            no_build_callbacks: true,
            clean: false,
        })
        .unwrap();

        let exe = report.executable_path;
        assert!(exe.is_file(), "expected {}", exe.display());
        assert_eq!(
            exe.file_name().and_then(|n| n.to_str()),
            Some("Cross-Win-App.exe")
        );
        let data_dir = report.artifact_path.join("Cross-Win-App_Data");
        assert!(data_dir.join("boot.ubc").is_file());
        assert!(data_dir.join("pack_index.json").is_file());
        assert!(data_dir.join("shaders.ushader").is_file());
        assert!(data_dir.join("manifest.json").is_file());
        assert!(data_dir.join("managed/Unbound.PlayerHost.dll").is_file());
        assert!(data_dir.join("managed/unbound_physx.dll").is_file());
        assert!(
            data_dir
                .join("dotnet/host/fxr/10.0.12/hostfxr.dll")
                .is_file()
        );

        // Inspect patched PE32+ binary: valid invariants, GUI subsystem, icon, VS_VERSION_INFO,
        // and preserved RT_MANIFEST.
        let patched_pe = fs::read(&exe).unwrap();
        crate::desktop_pe::validate_pe_invariants(&patched_pe).unwrap();
        let pe_info = crate::desktop_pe::inspect_pe(&patched_pe).unwrap();
        assert_eq!(pe_info.subsystem, PeSubsystem::WindowsGui);
        let tree = crate::desktop_pe::parse_pe_resources(&patched_pe).unwrap();
        assert!(tree.contains_key(&crate::desktop_pe::ResourceKey::Id(
            crate::desktop_pe::RT_GROUP_ICON
        )));
        let icons = tree
            .get(&crate::desktop_pe::ResourceKey::Id(
                crate::desktop_pe::RT_ICON,
            ))
            .expect("RT_ICON entries");
        assert_eq!(icons.len(), crate::desktop_pe::STANDARD_ICO_SIZES.len());
        assert!(tree.contains_key(&crate::desktop_pe::ResourceKey::Id(
            crate::desktop_pe::RT_MANIFEST
        )));
        let ver_leaf = &tree[&crate::desktop_pe::ResourceKey::Id(crate::desktop_pe::RT_VERSION)]
            [&crate::desktop_pe::ResourceKey::Id(1)]
            [&crate::desktop_pe::ResourceKey::Id(crate::desktop_pe::LANG_EN_US)];
        assert!(contains_utf16le(&ver_leaf.data, "Cross Win App"));
        assert!(contains_utf16le(&ver_leaf.data, "Unbound Studio"));
        assert!(contains_utf16le(&ver_leaf.data, "2.4.7"));

        // Verify boot.ubc defines & graphics backend.
        let boot =
            DesktopBootConfig::decode_ubc1(&fs::read(data_dir.join("boot.ubc")).unwrap()).unwrap();
        assert_eq!(boot.target_os, "windows");
        assert_eq!(boot.graphics_device, "Vulkan");
        assert!(
            boot.scripting_defines
                .iter()
                .any(|d| d == "UNITY_STANDALONE_WIN")
        );
        assert!(
            boot.scripting_defines
                .iter()
                .any(|d| d == "UNITY_STANDALONE")
        );
        assert!(boot.scripting_defines.iter().any(|d| d == "UNITY_64"));
        assert!(
            boot.scripting_defines
                .iter()
                .any(|d| d == "CUSTOM_WIN_FLAG")
        );
        assert!(
            !boot
                .scripting_defines
                .iter()
                .any(|d| d == "UNITY_STANDALONE_LINUX")
        );
        assert!(
            !boot
                .scripting_defines
                .iter()
                .any(|d| d == "UNITY_STANDALONE_OSX")
        );
        assert!(
            boot.shader_defines
                .iter()
                .any(|d| d == "SHADER_API_DESKTOP")
        );

        // Zero wrapper scripts or raw Unity source files anywhere in the bundle.
        for entry in WalkDir::new(&report.artifact_path)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
        {
            let ext = entry
                .path()
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            assert!(
                !matches!(
                    ext.as_str(),
                    "cmd" | "bat" | "sh" | "cs" | "unity" | "shader"
                ),
                "unexpected wrapper or raw source file in Windows bundle: {}",
                entry.path().display()
            );
        }

        // 2. Development Windows cross-build keeps CUI subsystem for live console/log behavior.
        let dev_report = build_desktop(&DesktopBuildArgs {
            target: DesktopTarget::Windows,
            project: proj_dir.clone(),
            out: out_dev,
            release: false,
            development: true,
            bundle_id: None,
            product_name: None,
            min_macos_version: None,
            playback_engine_dir: Some(tpl_dir),
            scenes: Vec::new(),
            skip_scripts: true,
            extra_scripting_defines: Vec::new(),
            no_build_player_handler: true,
            run_build_callbacks: false,
            no_build_callbacks: true,
            clean: false,
        })
        .unwrap();
        let dev_pe = fs::read(&dev_report.executable_path).unwrap();
        assert_eq!(
            crate::desktop_pe::inspect_pe(&dev_pe).unwrap().subsystem,
            PeSubsystem::WindowsCui
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn cross_build_macos_app_bundle_from_any_host_generates_icns_plist_and_osx_defines() {
        let base =
            std::env::temp_dir().join(format!("unbound-ds04-cross-mac-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let proj_dir = base.join("Proj");
        let tpl_dir = base.join("Templates/macos-arm64");
        let out_dir = base.join("Out");

        write_cross_os_project_fixture(&proj_dir, "Cross Mac App", "Unbound Studio", "3.1.0", true);
        let macos_player_bytes: Vec<u8> = {
            #[cfg(target_os = "macos")]
            {
                // On macOS hosts `build_desktop` ad-hoc signs the resulting `.app` bundle via
                // `codesign`, which requires a valid Mach-O executable.
                fs::read(std::env::current_exe().unwrap()).unwrap()
            }
            #[cfg(not(target_os = "macos"))]
            {
                b"\xCF\xFA\xED\xFEMACH_O_ARM64_PLAYER".to_vec()
            }
        };
        write_synthetic_playback_engine(
            &tpl_dir,
            PlaybackPlatform::MacosArm64,
            &macos_player_bytes,
        );

        let report = build_desktop(&DesktopBuildArgs {
            target: DesktopTarget::Macos,
            project: proj_dir,
            out: out_dir,
            release: true,
            development: false,
            bundle_id: Some("com.unbound.crossmac".into()),
            product_name: None,
            min_macos_version: Some("14.0".into()),
            playback_engine_dir: Some(base.join("Templates")),
            scenes: Vec::new(),
            skip_scripts: true,
            extra_scripting_defines: Vec::new(),
            no_build_player_handler: true,
            run_build_callbacks: false,
            no_build_callbacks: true,
            clean: false,
        })
        .unwrap();

        assert_eq!(
            report.artifact_path.file_name().and_then(|n| n.to_str()),
            Some("Cross Mac App.app")
        );
        let contents = report.artifact_path.join("Contents");
        let plist = fs::read_to_string(contents.join("Info.plist")).unwrap();
        assert!(plist.contains("<key>CFBundleExecutable</key>\n\t<string>Cross-Mac-App</string>"));
        assert!(
            plist
                .contains("<key>CFBundleIdentifier</key>\n\t<string>com.unbound.crossmac</string>")
        );
        assert!(plist.contains("<key>CFBundleIconFile</key>\n\t<string>AppIcon</string>"));
        assert!(plist.contains("<key>LSMinimumSystemVersion</key>\n\t<string>14.0</string>"));
        assert_eq!(fs::read(contents.join("PkgInfo")).unwrap(), b"APPL????");

        let macos_exec = contents.join("MacOS/Cross-Mac-App");
        assert!(macos_exec.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&macos_exec).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o755, "macOS executable must have 0o755 permissions");
        }
        #[cfg(not(target_os = "macos"))]
        assert_eq!(
            fs::read(&macos_exec).unwrap(),
            macos_player_bytes,
            "cross-OS macOS template binary bytes must be preserved verbatim"
        );
        #[cfg(target_os = "macos")]
        {
            assert!(
                contents.join("_CodeSignature/CodeResources").is_file(),
                "macOS host build must ad-hoc sign the .app bundle"
            );
            let verify = Command::new("codesign")
                .args(["--verify", "--deep", "--strict"])
                .arg(&report.artifact_path)
                .output()
                .unwrap();
            assert!(
                verify.status.success(),
                "codesign --verify --deep --strict failed: {}",
                String::from_utf8_lossy(&verify.stderr)
            );
        }

        // Pure-Rust .icns generated cleanly without iconutil.
        let icns_path = contents.join("Resources/AppIcon.icns");
        assert!(icns_path.is_file());
        let icns_bytes = fs::read(&icns_path).unwrap();
        let chunks = crate::desktop_icns::parse_icns(&icns_bytes).unwrap();
        assert_eq!(chunks.len(), crate::desktop_icns::STANDARD_ICNS_SPECS.len());
        assert!(
            chunks
                .iter()
                .all(|c| crate::desktop_icns::is_png_payload(&c.data))
        );

        let data_dir = contents.join("Resources/Data");
        assert!(data_dir.join("boot.ubc").is_file());
        assert!(data_dir.join("pack_index.json").is_file());
        assert!(data_dir.join("shaders.ushader").is_file());
        assert!(data_dir.join("managed/Unbound.PlayerHost.dll").is_file());
        assert!(data_dir.join("managed/libunbound_physx.dylib").is_file());
        assert!(
            data_dir
                .join("dotnet/host/fxr/10.0.12/libhostfxr.dylib")
                .is_file()
        );

        let boot =
            DesktopBootConfig::decode_ubc1(&fs::read(data_dir.join("boot.ubc")).unwrap()).unwrap();
        assert_eq!(boot.target_os, "macos");
        assert_eq!(boot.graphics_device, "Metal");
        assert!(
            boot.scripting_defines
                .iter()
                .any(|d| d == "UNITY_STANDALONE_OSX")
        );
        assert!(
            boot.scripting_defines
                .iter()
                .any(|d| d == "UNITY_STANDALONE")
        );
        assert!(boot.scripting_defines.iter().any(|d| d == "UNITY_64"));
        assert!(
            !boot
                .scripting_defines
                .iter()
                .any(|d| d == "UNITY_STANDALONE_LINUX")
        );
        assert!(
            !boot
                .scripting_defines
                .iter()
                .any(|d| d == "UNITY_STANDALONE_WIN")
        );
        assert!(
            boot.shader_defines
                .iter()
                .any(|d| d == "SHADER_API_DESKTOP")
        );
        assert!(
            boot.shader_defines
                .iter()
                .any(|d| d == "UNITY_FRAMEBUFFER_FETCH_AVAILABLE")
        );

        // Zero wrapper scripts or raw source leaks in the .app bundle.
        for entry in WalkDir::new(&report.artifact_path)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
        {
            let ext = entry
                .path()
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            assert!(
                !matches!(
                    ext.as_str(),
                    "sh" | "cmd" | "bat" | "cs" | "unity" | "shader"
                ),
                "unexpected wrapper or raw source file in macOS bundle: {}",
                entry.path().display()
            );
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn cross_os_script_graph_selects_target_defines_and_asmdefs() {
        let base =
            std::env::temp_dir().join(format!("unbound-ds04-script-graph-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let proj_dir = base.join("Proj");
        write_cross_os_project_fixture(&proj_dir, "Graph App", "Unbound", "1.0.0", false);

        for (dir, asm_name, platform, define_constraint) in [
            (
                "Assets/WinOnly",
                "WinOnly",
                "WindowsStandalone64",
                "UNITY_STANDALONE_WIN",
            ),
            (
                "Assets/MacOnly",
                "MacOnly",
                "macOSStandalone",
                "UNITY_STANDALONE_OSX",
            ),
            (
                "Assets/LinuxOnly",
                "LinuxOnly",
                "LinuxStandalone64",
                "UNITY_STANDALONE_LINUX",
            ),
        ] {
            let d = proj_dir.join(dir);
            fs::create_dir_all(&d).unwrap();
            fs::write(
                d.join(format!("{asm_name}.asmdef")),
                serde_json::json!({
                    "name": asm_name,
                    "includePlatforms": [platform],
                    "defineConstraints": [define_constraint]
                })
                .to_string(),
            )
            .unwrap();
            fs::write(
                d.join(format!("{asm_name}.cs")),
                format!("public class {asm_name} {{}}\n"),
            )
            .unwrap();
        }

        let project = Project::open(&proj_dir).unwrap();
        let plugins = unbound_runtime::prepare_plugins(&project);

        let win_graph = project
            .script_graph_with_plugins(
                CompileMode::Player,
                DesktopTarget::Windows.build_target_name(),
                &plugins,
            )
            .unwrap();
        let win_names: Vec<&str> = win_graph
            .assemblies
            .iter()
            .map(|a| a.name.as_str())
            .collect();
        assert!(win_names.contains(&"WinOnly"), "{win_names:?}");
        assert!(!win_names.contains(&"MacOnly"), "{win_names:?}");
        assert!(!win_names.contains(&"LinuxOnly"), "{win_names:?}");
        let win_asm = win_graph
            .assemblies
            .iter()
            .find(|a| a.name == "WinOnly")
            .unwrap();
        assert!(win_asm.defines.iter().any(|d| d == "UNITY_STANDALONE_WIN"));
        assert!(win_asm.defines.iter().any(|d| d == "UNITY_STANDALONE"));
        assert!(win_asm.defines.iter().any(|d| d == "UNITY_64"));
        assert!(
            !win_asm
                .defines
                .iter()
                .any(|d| d == "UNITY_STANDALONE_LINUX")
        );

        let mac_graph = project
            .script_graph_with_plugins(
                CompileMode::Player,
                DesktopTarget::Macos.build_target_name(),
                &plugins,
            )
            .unwrap();
        let mac_names: Vec<&str> = mac_graph
            .assemblies
            .iter()
            .map(|a| a.name.as_str())
            .collect();
        assert!(mac_names.contains(&"MacOnly"), "{mac_names:?}");
        assert!(!mac_names.contains(&"WinOnly"), "{mac_names:?}");
        assert!(!mac_names.contains(&"LinuxOnly"), "{mac_names:?}");

        let linux_graph = project
            .script_graph_with_plugins(
                CompileMode::Player,
                DesktopTarget::Linux.build_target_name(),
                &plugins,
            )
            .unwrap();
        let linux_names: Vec<&str> = linux_graph
            .assemblies
            .iter()
            .map(|a| a.name.as_str())
            .collect();
        assert!(linux_names.contains(&"LinuxOnly"), "{linux_names:?}");
        assert!(!linux_names.contains(&"WinOnly"), "{linux_names:?}");
        assert!(!linux_names.contains(&"MacOnly"), "{linux_names:?}");

        assert_eq!(DesktopTarget::Windows.native_plugin_extensions(), &["dll"]);
        assert_eq!(DesktopTarget::Linux.native_plugin_extensions(), &["so"]);
        assert_eq!(
            DesktopTarget::Macos.native_plugin_extensions(),
            &["bundle", "dylib"]
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn build_desktop_enforces_strict_unbound_package_gate() {
        let base =
            std::env::temp_dir().join(format!("unbound-ds04-pkg-gate-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let proj_dir = base.join("Proj");
        let tpl_dir = base.join("Templates/windows-x86_64");
        let out_dir = base.join("Out");

        write_cross_os_project_fixture(&proj_dir, "Gated App", "Unbound", "1.0.0", false);
        // Add an unresolved non-module com.unity.* runtime package and enable strict unbound provider.
        fs::write(
            proj_dir.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.unity.nonexistent.runtime":"1.2.3"}}"#,
        )
        .unwrap();
        let cached_unity_pkg =
            proj_dir.join("Library/PackageCache/com.unity.nonexistent.runtime@1.2.3");
        fs::create_dir_all(cached_unity_pkg.join("Runtime")).unwrap();
        fs::write(
            cached_unity_pkg.join("package.json"),
            r#"{"name":"com.unity.nonexistent.runtime","version":"1.2.3"}"#,
        )
        .unwrap();
        fs::write(
            cached_unity_pkg.join("Runtime/Stub.cs"),
            "public class Stub {}\n",
        )
        .unwrap();

        let unbound_dir = unbound_project::unbound_dir_at(&proj_dir, None);
        fs::create_dir_all(&unbound_dir).unwrap();
        fs::write(
            unbound_dir.join(unbound_project::packages::PROJECT_PROVIDER_CONFIG),
            "provider = \"unbound\"\n",
        )
        .unwrap();

        let minimal_pe = crate::desktop_pe::tests::build_minimal_pe32_plus(
            PeSubsystem::WindowsCui,
            false,
            false,
        );
        write_synthetic_playback_engine(&tpl_dir, PlaybackPlatform::WindowsX86_64, &minimal_pe);

        let err = build_desktop(&DesktopBuildArgs {
            target: DesktopTarget::Windows,
            project: proj_dir,
            out: out_dir,
            release: true,
            development: false,
            bundle_id: None,
            product_name: None,
            min_macos_version: None,
            playback_engine_dir: Some(tpl_dir),
            scenes: Vec::new(),
            skip_scripts: true,
            extra_scripting_defines: Vec::new(),
            no_build_player_handler: true,
            run_build_callbacks: false,
            no_build_callbacks: true,
            clean: false,
        })
        .unwrap_err()
        .to_string();

        assert!(
            err.contains("strict --package-provider=unbound publication gate failed"),
            "unexpected error: {err}"
        );
        assert!(
            err.contains("com.unity.nonexistent.runtime"),
            "error should name offending package: {err}"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn desktop_build_strict_unbound_skips_editor_ide_test_packages_with_zero_unity_runtime_leak() {
        let base = std::env::temp_dir().join(format!(
            "unbound-ds04-strict-skip-non-player-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let proj_dir = base.join("Proj");
        let tpl_dir = base.join("Templates/windows-x86_64");
        let out_dir = base.join("Out");

        write_cross_os_project_fixture(&proj_dir, "Clean Unbound App", "Unbound", "1.0.0", false);

        // Declare the 5 standard editor/IDE/test-only Unity packages plus a custom Editor-only
        // package and a custom TestAssemblies-only package.
        fs::write(
            proj_dir.join("Packages/manifest.json"),
            r#"{
  "dependencies": {
    "com.unity.ide.visualstudio": "2.0.22",
    "com.unity.memoryprofiler": "1.1.1",
    "com.unity.settings-manager": "2.1.0",
    "com.unity.test-framework": "1.6.0",
    "com.unity.test-framework.performance": "3.2.0",
    "com.unity.custom.editoronly": "1.0.0",
    "com.unity.custom.testonly": "1.0.0"
  }
}"#,
        )
        .unwrap();
        fs::write(
            proj_dir.join("Packages/packages-lock.json"),
            r#"{
  "dependencies": {
    "com.unity.ide.visualstudio": { "version": "2.0.22", "source": "registry" },
    "com.unity.memoryprofiler": { "version": "1.1.1", "source": "registry" },
    "com.unity.settings-manager": { "version": "2.1.0", "source": "registry" },
    "com.unity.test-framework": { "version": "1.6.0", "source": "registry" },
    "com.unity.test-framework.performance": { "version": "3.2.0", "source": "registry" },
    "com.unity.custom.editoronly": { "version": "1.0.0", "source": "registry" },
    "com.unity.custom.testonly": { "version": "1.0.0", "source": "registry" }
  }
}"#,
        )
        .unwrap();

        // Populate local PackageCache with realistic layouts to verify structural classification
        // AND prove none of their files leak into the built player output.
        let pkg_cache = proj_dir.join("Library/PackageCache");
        let editor_only_dir = pkg_cache.join("com.unity.custom.editoronly@1.0.0");
        fs::create_dir_all(editor_only_dir.join("Editor")).unwrap();
        fs::write(
            editor_only_dir.join("package.json"),
            r#"{"name":"com.unity.custom.editoronly","version":"1.0.0"}"#,
        )
        .unwrap();
        fs::write(editor_only_dir.join("ValidationConfig.json"), "{}").unwrap();
        fs::write(
            editor_only_dir.join("Editor/CustomEditor.asmdef"),
            r#"{"name":"CustomEditor","includePlatforms":["Editor"]}"#,
        )
        .unwrap();
        fs::write(
            editor_only_dir.join("Editor/CustomTool.cs"),
            "public class CustomTool {}\n",
        )
        .unwrap();

        let test_only_dir = pkg_cache.join("com.unity.custom.testonly@1.0.0");
        fs::create_dir_all(test_only_dir.join("Tests")).unwrap();
        fs::write(
            test_only_dir.join("package.json"),
            r#"{"name":"com.unity.custom.testonly","version":"1.0.0"}"#,
        )
        .unwrap();
        fs::write(
            test_only_dir.join("Tests/CustomTests.asmdef"),
            r#"{"name":"CustomTests","includePlatforms":[],"optionalUnityReferences":["TestAssemblies"]}"#,
        )
        .unwrap();
        fs::write(
            test_only_dir.join("Tests/CustomTests.cs"),
            "public class CustomTests {}\n",
        )
        .unwrap();

        let mem_dir = pkg_cache.join("com.unity.memoryprofiler@1.1.1");
        fs::create_dir_all(mem_dir.join("Runtime")).unwrap();
        fs::write(
            mem_dir.join("package.json"),
            r#"{"name":"com.unity.memoryprofiler","version":"1.1.1"}"#,
        )
        .unwrap();
        fs::write(
            mem_dir.join("Runtime/Unity.MemoryProfiler.asmdef"),
            r#"{"name":"Unity.MemoryProfiler","includePlatforms":[]}"#,
        )
        .unwrap();
        fs::write(
            mem_dir.join("Runtime/MetadataInjector.cs"),
            "public class MetadataInjector {}\n",
        )
        .unwrap();

        let unbound_dir = unbound_project::unbound_dir_at(&proj_dir, None);
        fs::create_dir_all(&unbound_dir).unwrap();
        fs::write(
            unbound_dir.join(unbound_project::packages::PROJECT_PROVIDER_CONFIG),
            "provider = \"unbound\"\n",
        )
        .unwrap();

        let minimal_pe = crate::desktop_pe::tests::build_minimal_pe32_plus(
            PeSubsystem::WindowsCui,
            false,
            false,
        );
        write_synthetic_playback_engine(&tpl_dir, PlaybackPlatform::WindowsX86_64, &minimal_pe);

        let report = build_desktop(&DesktopBuildArgs {
            target: DesktopTarget::Windows,
            project: proj_dir.clone(),
            out: out_dir.clone(),
            release: true,
            development: false,
            bundle_id: None,
            product_name: None,
            min_macos_version: None,
            playback_engine_dir: Some(tpl_dir),
            scenes: Vec::new(),
            skip_scripts: true,
            extra_scripting_defines: Vec::new(),
            no_build_player_handler: true,
            run_build_callbacks: false,
            no_build_callbacks: true,
            clean: false,
        })
        .expect("strict unbound player build must skip non-player com.unity.* packages");

        assert!(report.artifact_path.exists());
        // Verify ZERO proprietary com.unity.* artifacts entered the built output directory.
        for entry in walkdir::WalkDir::new(&out_dir).into_iter().flatten() {
            let p = entry.path().to_string_lossy();
            assert!(
                !p.contains("com.unity.")
                    && !p.contains("MemoryProfiler")
                    && !p.contains("TestRunner")
                    && !p.contains("PerformanceTesting")
                    && !p.contains("CustomTool")
                    && !p.contains("CustomTests"),
                "unexpected Unity package artifact leaked into player output: {p}"
            );
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn windows_pe_patching_tolerates_unsupported_icon_format_and_keeps_version_info() {
        let base =
            std::env::temp_dir().join(format!("unbound-ds04-win-psd-icon-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let proj_dir = base.join("Proj");
        let tpl_dir = base.join("Templates/windows-x86_64");
        let out_dir = base.join("Out");

        write_cross_os_project_fixture(&proj_dir, "Psd Icon App", "Unbound", "1.5.0", false);
        let guid_psd = "44444444444444444444444444444444";
        fs::create_dir_all(proj_dir.join("Assets/Icons")).unwrap();
        fs::write(proj_dir.join("Assets/Icons/AppIcon.psd"), b"8BPS_FAKE_PSD").unwrap();
        fs::write(
            proj_dir.join("Assets/Icons/AppIcon.psd.meta"),
            format!("fileFormatVersion: 2\nguid: {guid_psd}\n"),
        )
        .unwrap();
        fs::write(
            proj_dir.join("ProjectSettings/ProjectSettings.asset"),
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  companyName: Unbound\n  productName: Psd Icon App\n  bundleVersion: 1.5.0\n  m_BuildTargetIcons:\n  - m_BuildTarget: \n    m_Icons:\n    - m_Icon: {{fileID: 2800000, guid: {guid_psd}, type: 3}}\n      m_Width: 0\n      m_Height: 0\n      m_Kind: 0\n"
            ),
        )
        .unwrap();

        let minimal_pe =
            crate::desktop_pe::tests::build_minimal_pe32_plus(PeSubsystem::WindowsCui, true, false);
        write_synthetic_playback_engine(&tpl_dir, PlaybackPlatform::WindowsX86_64, &minimal_pe);

        let report = build_desktop(&DesktopBuildArgs {
            target: DesktopTarget::Windows,
            project: proj_dir,
            out: out_dir,
            release: true,
            development: false,
            bundle_id: None,
            product_name: None,
            min_macos_version: None,
            playback_engine_dir: Some(tpl_dir),
            scenes: Vec::new(),
            skip_scripts: true,
            extra_scripting_defines: Vec::new(),
            no_build_player_handler: true,
            run_build_callbacks: false,
            no_build_callbacks: true,
            clean: false,
        })
        .unwrap();

        let patched = fs::read(&report.executable_path).unwrap();
        crate::desktop_pe::validate_pe_invariants(&patched).unwrap();
        assert_eq!(
            crate::desktop_pe::inspect_pe(&patched).unwrap().subsystem,
            PeSubsystem::WindowsGui
        );
        let tree = crate::desktop_pe::parse_pe_resources(&patched).unwrap();
        assert!(tree.contains_key(&crate::desktop_pe::ResourceKey::Id(
            crate::desktop_pe::RT_VERSION
        )));
        assert!(!tree.contains_key(&crate::desktop_pe::ResourceKey::Id(
            crate::desktop_pe::RT_GROUP_ICON
        )));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn desktop_native_plugin_cpu_filter_rejects_foreign_arch() {
        let make_plugin = |path: &str, platform: &str, cpu: &str| {
            let meta_yaml = format!(
                "fileFormatVersion: 2\nguid: 1234567890abcdef1234567890abcdef\nPluginImporter:\n  platformData:\n    Any:\n      enabled: 0\n      settings: {{}}\n    {platform}:\n      enabled: 1\n      settings:\n        CPU: {cpu}\n"
            );
            let meta = unbound_yaml::parse_meta_value(&meta_yaml).unwrap();
            unbound_project::plugins::native_plugin_from_meta(Path::new(path), path, &meta)
        };

        let win_x64 = make_plugin("Assets/Plugins/x86_64/foo.dll", "Win64", "x86_64");
        let win_arm64 = make_plugin("Assets/Plugins/ARM64/foo.dll", "Win64", "ARM64");
        let win_any = make_plugin("Assets/Plugins/foo.dll", "Win64", "AnyCPU");
        assert!(plugin_matches_desktop_cpu(&win_x64, DesktopTarget::Windows));
        assert!(!plugin_matches_desktop_cpu(
            &win_arm64,
            DesktopTarget::Windows
        ));
        assert!(plugin_matches_desktop_cpu(&win_any, DesktopTarget::Windows));

        let mac_arm64 = make_plugin("Assets/Plugins/ARM64/libfoo.dylib", "OSXUniversal", "ARM64");
        let mac_x64 = make_plugin(
            "Assets/Plugins/x86_64/libfoo.dylib",
            "OSXUniversal",
            "x86_64",
        );
        assert!(plugin_matches_desktop_cpu(&mac_arm64, DesktopTarget::Macos));
        assert!(!plugin_matches_desktop_cpu(&mac_x64, DesktopTarget::Macos));

        let linux_x64 = make_plugin("Assets/Plugins/x86_64/libfoo.so", "Linux64", "x86_64");
        let linux_arm64 = make_plugin("Assets/Plugins/ARM64/libfoo.so", "Linux64", "ARM64");
        assert!(plugin_matches_desktop_cpu(&linux_x64, DesktopTarget::Linux));
        assert!(!plugin_matches_desktop_cpu(
            &linux_arm64,
            DesktopTarget::Linux
        ));
    }

    #[test]
    fn validate_managed_payload_ready_fails_fast_when_legacy_template_lacks_target_physx() {
        let dir =
            std::env::temp_dir().join(format!("unbound-ds04-legacy-physx-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("Unbound.Host.dll"), b"HOST").unwrap();
        fs::write(dir.join("Unbound.Host.runtimeconfig.json"), b"{}").unwrap();
        fs::write(dir.join("UnityEngine.CoreModule.dll"), b"CORE").unwrap();

        let err = validate_managed_payload_ready(&dir, DesktopTarget::Windows)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("unbound_physx.dll") || err.contains("Unbound.PlayerHost.dll"),
            "unexpected error: {err}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn should_strip_staged_binary_only_runs_for_local_host_release_builds() {
        let all_targets = [
            DesktopTarget::Macos,
            DesktopTarget::Linux,
            DesktopTarget::Windows,
        ];
        let host_target = all_targets
            .into_iter()
            .find(|t| t.is_current_host())
            .expect("current host OS must map to a supported DesktopTarget");

        // Local host release build: strip runs.
        assert!(should_strip_staged_binary(host_target, false, false));

        // Development builds never strip.
        assert!(!should_strip_staged_binary(host_target, true, false));
        assert!(!should_strip_staged_binary(host_target, true, true));

        // Pre-packaged PlaybackEngine templates never re-strip (preserves macOS ad-hoc signature).
        assert!(!should_strip_staged_binary(host_target, false, true));

        // Cross-OS targets never run host `strip`.
        for other in all_targets.into_iter().filter(|t| *t != host_target) {
            assert!(!should_strip_staged_binary(other, false, false));
            assert!(!should_strip_staged_binary(other, false, true));
            assert!(!should_strip_staged_binary(other, true, false));
            assert!(!should_strip_staged_binary(other, true, true));
        }
    }

    #[test]
    fn stage_player_binary_preserves_template_bytes_verbatim_in_release_builds() {
        let host_target = [
            DesktopTarget::Macos,
            DesktopTarget::Linux,
            DesktopTarget::Windows,
        ]
        .into_iter()
        .find(|t| t.is_current_host())
        .expect("current host OS must map to a supported DesktopTarget");

        let base =
            std::env::temp_dir().join(format!("unbound-ds07-stage-player-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let current_exe = std::env::current_exe().unwrap();
        let src_bytes = fs::read(&current_exe).unwrap();

        // 1. Pre-packaged PlaybackEngine template: release staging must preserve bytes verbatim
        //    without running `strip`.
        let tpl_out = base.join("from-template");
        let tpl_paths = resolve_desktop_output_paths(host_target, &tpl_out, "TemplateApp").unwrap();
        stage_player_binary(&tpl_paths, host_target, &current_exe, false, true).unwrap();
        assert_eq!(
            fs::read(&tpl_paths.executable_path).unwrap(),
            src_bytes,
            "staging a pre-packaged PlaybackEngine template binary must not modify its bytes"
        );

        // 2. Local host release build control (`from_template = false`): stripping runs and on
        //    macOS the stripped executable is immediately ad-hoc re-signed.
        let local_out = base.join("from-local");
        let local_paths =
            resolve_desktop_output_paths(host_target, &local_out, "LocalApp").unwrap();
        stage_player_binary(&local_paths, host_target, &current_exe, false, false).unwrap();
        assert!(local_paths.executable_path.is_file());
        #[cfg(target_os = "macos")]
        {
            let verify = Command::new("codesign")
                .args(["--verify", "--strict"])
                .arg(&local_paths.executable_path)
                .output()
                .unwrap();
            assert!(
                verify.status.success(),
                "locally stripped macOS player binary must retain a valid ad-hoc signature: {}",
                String::from_utf8_lossy(&verify.stderr)
            );
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn desktop_audio_baking_honors_compression_formats_and_cache_envelope() {
        use unbound_assets::audio::{AudioSettings, ImportedAudio, LoadType, SampleSettings};

        let rate = 44_100u32;
        let frames = 16_384usize;
        let mut samples = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let s = (2.0 * std::f32::consts::PI * 330.0 * (i as f32 / rate as f32)).sin() * 0.4;
            samples.push(s);
            samples.push(s * 0.7);
        }
        let mk = |compression_format: i32, quality: f32, is_tracker: bool| ImportedAudio {
            name: "clip".into(),
            channels: 2,
            sample_rate: rate,
            samples: samples.clone(),
            settings: AudioSettings {
                force_to_mono: false,
                normalize: true,
                load_in_background: false,
                ambisonic: false,
                sample: SampleSettings {
                    load_type: LoadType::DecompressOnLoad,
                    sample_rate_setting: 0,
                    sample_rate_override: 44_100,
                    compression_format,
                    quality,
                    preload_audio_data: true,
                },
            },
            is_tracker,
        };

        let wav_path = Path::new("Assets/clip.wav");
        let (ext_vorbis, vorbis_bytes) =
            encode_desktop_audio_payload(wav_path, &[], &mk(1, 0.7, false));
        assert_eq!(ext_vorbis, ".ogg");
        assert!(vorbis_bytes.starts_with(b"OggS"));

        let (ext_adpcm, adpcm_bytes) =
            encode_desktop_audio_payload(wav_path, &[], &mk(2, 1.0, false));
        assert_eq!(ext_adpcm, ".fsb");
        assert!(adpcm_bytes.starts_with(b"FSB5"));

        let (ext_pcm, pcm_bytes) = encode_desktop_audio_payload(wav_path, &[], &mk(0, 1.0, false));
        assert_eq!(ext_pcm, ".fsb");
        assert!(pcm_bytes.starts_with(b"FSB5"));
        assert!(vorbis_bytes.len() < adpcm_bytes.len());
        assert!(adpcm_bytes.len() < pcm_bytes.len());

        // Control: compressed `.mp3` with PCM setting stays compact verbatim unless transformed.
        let fake_mp3 = vec![0xFFu8, 0xFB, 0x90, 0x00, 0xAA, 0xBB];
        let (ext_mp3, mp3_bytes) = encode_desktop_audio_payload(
            Path::new("Assets/music.mp3"),
            &fake_mp3,
            &mk(0, 1.0, false),
        );
        assert!(ext_mp3.is_empty());
        assert_eq!(mp3_bytes, fake_mp3);
        let mut forced_mono = mk(0, 1.0, false);
        forced_mono.settings.force_to_mono = true;
        let (ext_mp3_mono, mp3_mono_bytes) =
            encode_desktop_audio_payload(Path::new("Assets/music.mp3"), &fake_mp3, &forced_mono);
        assert_eq!(ext_mp3_mono, ".fsb");
        assert!(mp3_mono_bytes.starts_with(b"FSB5"));

        // Control: tracker modules stay verbatim.
        let raw_mod = b"TRACKER_RAW_BYTES";
        let (ext_tr, tr_bytes) =
            encode_desktop_audio_payload(Path::new("Assets/song.xm"), raw_mod, &mk(1, 1.0, true));
        assert!(ext_tr.is_empty());
        assert_eq!(tr_bytes, raw_mod);

        // Cache envelope round-trip.
        let meta = DesktopPackedAudioMeta {
            frames: frames as i32,
            channels: 2,
            frequency: rate as i32,
            load_type: 1,
            preload: 1,
            load_in_background: 1,
            ambisonic: 0,
            compression_format: 1,
            is_tracker: 0,
        };
        let encoded = encode_audio_cache_entry(&meta, ".ogg", &vorbis_bytes).unwrap();
        let (dec_meta, dec_ext, dec_payload) = decode_audio_cache_entry(&encoded).unwrap();
        assert_eq!(dec_meta, meta);
        assert_eq!(dec_ext, ".ogg");
        assert_eq!(dec_payload, vorbis_bytes);
        assert!(decode_audio_cache_entry(b"BAD!").is_none());
    }

    #[test]
    fn slim_dotnet_and_managed_runtime_pruning_rules() {
        assert!(is_skippable_dotnet_runtime_file("libclrgc.so"));
        assert!(is_skippable_dotnet_runtime_file("libclrgcexp.so"));
        assert!(is_skippable_dotnet_runtime_file("clrgc.dll"));
        assert!(is_skippable_dotnet_runtime_file("clrgcexp.dll"));
        assert!(!is_skippable_dotnet_runtime_file("libcoreclr.so"));
        assert!(!is_skippable_dotnet_runtime_file("System.Text.Json.dll"));

        assert!(!runtime_rid_matches_target("win", DesktopTarget::Linux));
        assert!(!runtime_rid_matches_target("win-x64", DesktopTarget::Macos));
        assert!(runtime_rid_matches_target("win", DesktopTarget::Windows));
        assert!(runtime_rid_matches_target(
            "linux-x64",
            DesktopTarget::Linux
        ));
        assert!(!runtime_rid_matches_target(
            "osx-arm64",
            DesktopTarget::Linux
        ));
        assert!(!runtime_rid_matches_target("unix", DesktopTarget::Windows));
        assert!(runtime_rid_matches_target("unix", DesktopTarget::Linux));

        assert!(!managed_rel_matches_target(
            Path::new("runtimes/win/lib/net10.0/WinOnly.dll"),
            DesktopTarget::Linux
        ));
        assert!(managed_rel_matches_target(
            Path::new("runtimes/linux-x64/native/libfoo.so"),
            DesktopTarget::Linux
        ));
        assert!(managed_rel_matches_target(
            Path::new("Unbound.PlayerHost.dll"),
            DesktopTarget::Linux
        ));
        assert!(!managed_rel_matches_target(
            Path::new("runtimes/osx-arm64/native/libbar.dylib"),
            DesktopTarget::Windows
        ));
    }

    #[test]
    fn parse_desktop_texture_meta_preserves_sprite_secondary_textures() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_desktop_sprite_secondary_meta_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let lit_png = dir.join("Lit.png");
        let plain_png = dir.join("Plain.png");
        // Valid 1x1 PNG bytes so guid_only_image_size reads dimensions cleanly.
        let mut png_bytes = Vec::new();
        {
            let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 255, 255, 255]));
            image::DynamicImage::ImageRgba8(img)
                .write_to(
                    &mut std::io::Cursor::new(&mut png_bytes),
                    image::ImageFormat::Png,
                )
                .unwrap();
        }
        fs::write(&lit_png, &png_bytes).unwrap();
        fs::write(&plain_png, &png_bytes).unwrap();

        let norm_guid = "bd51d1c95d93f4c4ea80ec06b313d738";
        let mask_guid = "b43702050f984184a89e05e555594533";
        fs::write(
            format!("{}.meta", lit_png.display()),
            format!(
                "fileFormatVersion: 2\nguid: 766d1de694d1c5d4689a03f8ff725194\nTextureImporter:\n  textureType: 8\n  spriteMode: 1\n  spritePixelsToUnits: 128\n  spriteSheet:\n    sprites: []\n    secondaryTextures:\n    - texture: {{fileID: 2800000, guid: {norm_guid}, type: 3}}\n      name: _NormalMap\n    - texture: {{fileID: 2800000, guid: {mask_guid}, type: 3}}\n      name: _MaskTex\n"
            ),
        )
        .unwrap();
        fs::write(
            format!("{}.meta", plain_png.display()),
            "fileFormatVersion: 2\nguid: 1234567890abcdef1234567890abcdef\nTextureImporter:\n  textureType: 8\n  spriteMode: 1\n  spritePixelsToUnits: 100\n  spriteSheet:\n    sprites: []\n    secondaryTextures: []\n",
        )
        .unwrap();

        let lighting = unbound_compat::LightingEncodings::default();
        let lit_meta = parse_desktop_texture_meta(&lit_png, lighting).unwrap();
        assert_eq!(lit_meta.sprites.len(), 1);
        assert_eq!(lit_meta.secondary_textures.len(), 2);
        assert_eq!(lit_meta.secondary_textures[0].name, "_NormalMap");
        assert_eq!(lit_meta.secondary_textures[0].guid, norm_guid);
        assert_eq!(lit_meta.secondary_textures[1].name, "_MaskTex");
        assert_eq!(lit_meta.secondary_textures[1].guid, mask_guid);

        let plain_meta = parse_desktop_texture_meta(&plain_png, lighting).unwrap();
        assert_eq!(plain_meta.sprites.len(), 1);
        assert!(plain_meta.secondary_textures.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn is_desktop_scripted_importer_entry_includes_vfx_and_excludes_regular_assets() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_desktop_vfx_scripted_check_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let make = |unity_path: &str, kind: &str| DesktopPackedAsset {
            guid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
            unity_path: unity_path.to_string(),
            pack_path: format!("assets/{unity_path}"),
            kind: kind.to_string(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        };

        let empty_db = unbound_project::AssetDb::default();
        assert!(is_desktop_scripted_importer_entry(
            &empty_db,
            &dir,
            &make("Assets/VFX/Flame.vfx", "vfx")
        ));
        assert!(is_desktop_scripted_importer_entry(
            &empty_db,
            &dir,
            &make("Assets/Shaders/Lit2D.shadergraph", "shader")
        ));
        assert!(!is_desktop_scripted_importer_entry(
            &empty_db,
            &dir,
            &make("Assets/Textures/Wall.png", "texture")
        ));
        assert!(!is_desktop_scripted_importer_entry(
            &empty_db,
            &dir,
            &make("Assets/Materials/Wall.mat", "yaml")
        ));
        assert!(!is_desktop_scripted_importer_entry(
            &empty_db,
            &dir,
            &make("Assets/Prefabs/Prop.prefab", "prefab")
        ));

        let _ = fs::remove_dir_all(&dir);
    }

    fn snapshot_bundle_tree_blake3(root: &Path) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for entry in WalkDir::new(root)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let rel = entry
                .path()
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let digest = hash_file_blake3(entry.path()).unwrap();
            out.insert(rel, digest);
        }
        out
    }

    fn snapshot_bundle_mtimes(root: &Path) -> BTreeMap<String, std::time::SystemTime> {
        let mut out = BTreeMap::new();
        for entry in WalkDir::new(root)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let rel = entry
                .path()
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            // On macOS hosts, Darwin `codesign` writes external signature files under
            // `Contents/_CodeSignature/` (including `CodeDirectory`, `CodeRequirements`,
            // `CodeResources`, and `CodeSignature` for synthetic non-Mach-O test binaries)
            // and re-stamps them when re-signing a `.app` bundle even when all staged
            // payload files are reused unchanged.
            if rel.starts_with("Contents/_CodeSignature/") {
                continue;
            }
            let mtime = entry.metadata().unwrap().modified().unwrap();
            out.insert(rel, mtime);
        }
        out
    }

    fn assert_no_incremental_metadata_leaked(bundle_root: &Path) {
        for entry in WalkDir::new(bundle_root)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            let rel = entry
                .path()
                .strip_prefix(bundle_root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            assert!(
                !rel.contains("desktop-build")
                    && !rel.ends_with(".udoccache")
                    && !rel.ends_with(".uac")
                    && !rel.contains(".tmp."),
                "incremental cache/manifest artifact leaked into shipped bundle: {rel}"
            );
        }
    }

    fn write_rich_incremental_fixture(proj_dir: &Path) {
        write_cross_os_project_fixture(proj_dir, "Inc Demo", "Unbound", "1.0.0", true);

        // Add a prefab instantiated by the scene, a texture, TagManager, and StreamingAssets.
        let prefab_guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let tex_guid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let mat_guid = "cccccccccccccccccccccccccccccccc";

        fs::create_dir_all(proj_dir.join("Assets/Prefabs")).unwrap();
        fs::create_dir_all(proj_dir.join("Assets/Textures")).unwrap();
        fs::create_dir_all(proj_dir.join("Assets/Materials")).unwrap();
        fs::create_dir_all(proj_dir.join("Assets/StreamingAssets/sub")).unwrap();

        fs::write(
            proj_dir.join("Assets/Prefabs/Hero.prefab"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &100\nGameObject:\n  m_Name: HeroV1\n  m_Component:\n  - component: {fileID: 101}\n--- !u!4 &101\nTransform:\n  m_GameObject: {fileID: 100}\n  m_LocalPosition: {x: 1, y: 2, z: 3}\n",
        )
        .unwrap();
        fs::write(
            proj_dir.join("Assets/Prefabs/Hero.prefab.meta"),
            format!("fileFormatVersion: 2\nguid: {prefab_guid}\n"),
        )
        .unwrap();

        let mut png_bytes = Vec::new();
        {
            let img = image::RgbaImage::from_pixel(16, 16, image::Rgba([200, 40, 20, 255]));
            image::DynamicImage::ImageRgba8(img)
                .write_to(
                    &mut std::io::Cursor::new(&mut png_bytes),
                    image::ImageFormat::Png,
                )
                .unwrap();
        }
        fs::write(proj_dir.join("Assets/Textures/Albedo.png"), &png_bytes).unwrap();
        fs::write(
            proj_dir.join("Assets/Textures/Albedo.png.meta"),
            format!(
                "fileFormatVersion: 2\nguid: {tex_guid}\nTextureImporter:\n  sRGBTexture: 1\n  filterMode: 1\n  textureCompression: 1\n"
            ),
        )
        .unwrap();

        fs::write(
            proj_dir.join("Assets/Materials/HeroMat.mat"),
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!21 &2100000\nMaterial:\n  m_Name: HeroMat\n  m_SavedProperties:\n    m_TexEnvs:\n    - _MainTex:\n        m_Texture: {{fileID: 2800000, guid: {tex_guid}, type: 3}}\n"
            ),
        )
        .unwrap();
        fs::write(
            proj_dir.join("Assets/Materials/HeroMat.mat.meta"),
            format!("fileFormatVersion: 2\nguid: {mat_guid}\n"),
        )
        .unwrap();

        fs::write(
            proj_dir.join("Assets/Scenes/Main.unity"),
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &10\nGameObject:\n  m_Name: Root\n--- !u!23 &20\nMeshRenderer:\n  m_GameObject: {{fileID: 10}}\n  m_Materials:\n  - {{fileID: 2100000, guid: {mat_guid}, type: 2}}\n--- !u!1001 &30\nPrefabInstance:\n  m_SourcePrefab: {{fileID: 100100000, guid: {prefab_guid}, type: 3}}\n  m_Modification:\n    m_Modifications: []\n"
            ),
        )
        .unwrap();

        fs::write(
            proj_dir.join("ProjectSettings/TagManager.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!78 &1\nTagManager:\n  tags:\n  - Player\n",
        )
        .unwrap();
        fs::write(proj_dir.join("Assets/StreamingAssets/keep.txt"), b"keep-v1").unwrap();
        fs::write(
            proj_dir.join("Assets/StreamingAssets/sub/stale.txt"),
            b"stale-v1",
        )
        .unwrap();
    }

    #[test]
    fn incremental_desktop_build_noop_invalidation_pruning_and_clean_equivalence() {
        let base =
            std::env::temp_dir().join(format!("unbound-inc-desktop-e2e-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let proj_dir = base.join("Proj");
        let tpl_dir = base.join("Templates/windows-x86_64");
        let out_inc = base.join("OutInc");
        let out_clean = base.join("OutClean");

        write_rich_incremental_fixture(&proj_dir);
        let minimal_pe =
            crate::desktop_pe::tests::build_minimal_pe32_plus(PeSubsystem::WindowsCui, true, false);
        write_synthetic_playback_engine(&tpl_dir, PlaybackPlatform::WindowsX86_64, &minimal_pe);

        let make_args = |out: &Path, clean: bool| DesktopBuildArgs {
            target: DesktopTarget::Windows,
            project: proj_dir.clone(),
            out: out.to_path_buf(),
            release: true,
            development: false,
            bundle_id: None,
            product_name: None,
            min_macos_version: None,
            playback_engine_dir: Some(tpl_dir.clone()),
            scenes: Vec::new(),
            skip_scripts: true,
            extra_scripting_defines: Vec::new(),
            no_build_player_handler: true,
            run_build_callbacks: false,
            no_build_callbacks: true,
            clean,
        };

        // 1. Cold incremental build.
        let r1 = build_desktop(&make_args(&out_inc, false)).unwrap();
        let bundle_inc = r1.artifact_path.clone();
        assert_no_incremental_metadata_leaked(&bundle_inc);
        let manifests_dir = unbound_project::unbound_dir(&proj_dir)
            .join("desktop-build")
            .join("manifests");
        assert!(
            fs::read_dir(&manifests_dir).unwrap().flatten().any(|e| e
                .path()
                .extension()
                .and_then(|s| s.to_str())
                == Some("json")),
            "expected bundle manifest inside <project-data>/desktop-build/manifests/"
        );

        let mtimes_cold = snapshot_bundle_mtimes(&bundle_inc);
        let hashes_cold = snapshot_bundle_tree_blake3(&bundle_inc);

        // 2. No-op incremental rebuild: ZERO files rewritten (every mtime preserved) + identical tree.
        std::thread::sleep(std::time::Duration::from_millis(30));
        build_desktop(&make_args(&out_inc, false)).unwrap();
        let mtimes_noop = snapshot_bundle_mtimes(&bundle_inc);
        let hashes_noop = snapshot_bundle_tree_blake3(&bundle_inc);
        assert_eq!(
            hashes_cold, hashes_noop,
            "no-op rebuild changed file contents"
        );
        assert_eq!(
            mtimes_cold, mtimes_noop,
            "no-op rebuild rewrote files unnecessarily"
        );

        // 3. Prefab edit: invalidates transitive scene .udoc + prefab .udoc, leaves unrelated files untouched.
        std::thread::sleep(std::time::Duration::from_millis(30));
        fs::write(
            proj_dir.join("Assets/Prefabs/Hero.prefab"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &100\nGameObject:\n  m_Name: HeroV2\n  m_Component:\n  - component: {fileID: 101}\n--- !u!4 &101\nTransform:\n  m_GameObject: {fileID: 100}\n  m_LocalPosition: {x: 9, y: 8, z: 7}\n",
        )
        .unwrap();
        build_desktop(&make_args(&out_inc, false)).unwrap();
        let mtimes_prefab = snapshot_bundle_mtimes(&bundle_inc);
        let hashes_prefab = snapshot_bundle_tree_blake3(&bundle_inc);
        let scene_key = "Inc-Demo_Data/scenes/0.unity.udoc";
        let prefab_key = "Inc-Demo_Data/assets/Assets/Prefabs/Hero.prefab.udoc";
        let tex_key = "Inc-Demo_Data/assets/Assets/Textures/Albedo.png.utex";
        let exe_key = "Inc-Demo.exe";
        let keep_sa_key = "Inc-Demo_Data/StreamingAssets/keep.txt";
        assert_ne!(
            hashes_cold.get(scene_key),
            hashes_prefab.get(scene_key),
            "scene .udoc must invalidate when referenced prefab changes"
        );
        assert_ne!(
            hashes_cold.get(prefab_key),
            hashes_prefab.get(prefab_key),
            "prefab .udoc must invalidate when prefab changes"
        );
        assert_eq!(
            mtimes_noop.get(tex_key),
            mtimes_prefab.get(tex_key),
            "unchanged texture .utex should not be rewritten on prefab edit"
        );
        assert_eq!(
            mtimes_noop.get(exe_key),
            mtimes_prefab.get(exe_key),
            "unchanged player binary should not be rewritten on prefab edit"
        );
        assert_eq!(
            mtimes_noop.get(keep_sa_key),
            mtimes_prefab.get(keep_sa_key),
            "unchanged StreamingAsset should not be rewritten on prefab edit"
        );

        // 4. Texture .meta edit: invalidates .utex + pack_index.json, leaves scene & player binary untouched.
        std::thread::sleep(std::time::Duration::from_millis(30));
        fs::write(
            proj_dir.join("Assets/Textures/Albedo.png.meta"),
            "fileFormatVersion: 2\nguid: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\nTextureImporter:\n  sRGBTexture: 0\n  filterMode: 0\n  textureCompression: 0\n",
        )
        .unwrap();
        build_desktop(&make_args(&out_inc, false)).unwrap();
        let mtimes_meta = snapshot_bundle_mtimes(&bundle_inc);
        let hashes_meta = snapshot_bundle_tree_blake3(&bundle_inc);
        assert_ne!(
            hashes_prefab.get(tex_key),
            hashes_meta.get(tex_key),
            "texture .utex must invalidate when .meta changes"
        );
        assert_eq!(
            mtimes_prefab.get(scene_key),
            mtimes_meta.get(scene_key),
            "scene .udoc should stay untouched when only texture .meta changes"
        );
        assert_eq!(
            mtimes_prefab.get(exe_key),
            mtimes_meta.get(exe_key),
            "player binary should stay untouched when only texture .meta changes"
        );

        // 5. ProjectSettings edit (TagManager + bundleVersion): updates TagManager.asset.udoc + Windows PE version info.
        std::thread::sleep(std::time::Duration::from_millis(30));
        fs::write(
            proj_dir.join("ProjectSettings/TagManager.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!78 &1\nTagManager:\n  tags:\n  - Player\n  - Boss\n",
        )
        .unwrap();
        let ps_path = proj_dir.join("ProjectSettings/ProjectSettings.asset");
        let ps_updated = fs::read_to_string(&ps_path)
            .unwrap()
            .replace("bundleVersion: 1.0.0", "bundleVersion: 2.3.4");
        fs::write(&ps_path, ps_updated).unwrap();
        build_desktop(&make_args(&out_inc, false)).unwrap();
        let hashes_settings = snapshot_bundle_tree_blake3(&bundle_inc);
        let mtimes_settings = snapshot_bundle_mtimes(&bundle_inc);
        let tag_key = "Inc-Demo_Data/ProjectSettings/TagManager.asset.udoc";
        assert_ne!(
            hashes_meta.get(tag_key),
            hashes_settings.get(tag_key),
            "ProjectSettings/TagManager.asset.udoc must invalidate on edit"
        );
        assert_ne!(
            hashes_meta.get(exe_key),
            hashes_settings.get(exe_key),
            "Windows PE player binary must re-patch when bundleVersion changes"
        );
        assert_eq!(
            mtimes_meta.get(tex_key),
            mtimes_settings.get(tex_key),
            "unchanged texture .utex must not be rewritten on ProjectSettings edit"
        );

        // 6. Deletion & stale file pruning + external tamper recovery.
        fs::remove_file(proj_dir.join("Assets/StreamingAssets/sub/stale.txt")).unwrap();
        fs::remove_dir(proj_dir.join("Assets/StreamingAssets/sub")).unwrap();
        let rogue_file = bundle_inc.join("Inc-Demo_Data/rogue_dir/rogue.txt");
        fs::create_dir_all(rogue_file.parent().unwrap()).unwrap();
        fs::write(&rogue_file, b"should-be-pruned").unwrap();
        // Tamper with keep.txt inside the output bundle and verify incremental sync restores it.
        fs::write(bundle_inc.join(keep_sa_key), b"CORRUPTED-LENGTH").unwrap();

        build_desktop(&make_args(&out_inc, false)).unwrap();
        assert!(
            !bundle_inc
                .join("Inc-Demo_Data/StreamingAssets/sub/stale.txt")
                .exists(),
            "deleted StreamingAsset must be pruned from bundle"
        );
        assert!(
            !bundle_inc
                .join("Inc-Demo_Data/StreamingAssets/sub")
                .exists(),
            "empty parent directory of deleted StreamingAsset must be pruned"
        );
        assert!(!rogue_file.exists(), "rogue stale file must be pruned");
        assert!(
            !bundle_inc.join("Inc-Demo_Data/rogue_dir").exists(),
            "empty rogue directory must be pruned"
        );
        assert_eq!(
            fs::read(bundle_inc.join(keep_sa_key)).unwrap(),
            b"keep-v1",
            "externally tampered bundle file must be restored"
        );

        // 7. Exact file-tree & BLAKE3 equivalence between incremental bundle and fresh `--clean` bundle.
        let r_clean = build_desktop(&make_args(&out_clean, true)).unwrap();
        assert_no_incremental_metadata_leaked(&bundle_inc);
        assert_no_incremental_metadata_leaked(&r_clean.artifact_path);
        let inc_tree = snapshot_bundle_tree_blake3(&bundle_inc);
        let clean_tree = snapshot_bundle_tree_blake3(&r_clean.artifact_path);
        assert_eq!(
            inc_tree, clean_tree,
            "incremental desktop bundle must be byte-for-byte identical to a fresh --clean build"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn incremental_desktop_build_isolates_cross_target_caches_and_clean_is_target_scoped() {
        let base = std::env::temp_dir().join(format!(
            "unbound-inc-desktop-cross-target-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let proj_dir = base.join("Proj");
        let tpl_root = base.join("Templates");
        let out_win = base.join("OutWin");
        let out_mac = base.join("OutMac");

        write_rich_incremental_fixture(&proj_dir);
        let minimal_pe =
            crate::desktop_pe::tests::build_minimal_pe32_plus(PeSubsystem::WindowsCui, true, false);
        write_synthetic_playback_engine(
            &tpl_root.join("windows-x86_64"),
            PlaybackPlatform::WindowsX86_64,
            &minimal_pe,
        );
        write_synthetic_playback_engine(
            &tpl_root.join("macos-arm64"),
            PlaybackPlatform::MacosArm64,
            b"\xcf\xfa\xed\xfeMACOS_FAKE_BIN",
        );

        let win_args = |clean: bool| DesktopBuildArgs {
            target: DesktopTarget::Windows,
            project: proj_dir.clone(),
            out: out_win.clone(),
            release: true,
            development: false,
            bundle_id: None,
            product_name: None,
            min_macos_version: None,
            playback_engine_dir: Some(tpl_root.clone()),
            scenes: Vec::new(),
            skip_scripts: true,
            extra_scripting_defines: Vec::new(),
            no_build_player_handler: true,
            run_build_callbacks: false,
            no_build_callbacks: true,
            clean,
        };
        let mac_args = DesktopBuildArgs {
            target: DesktopTarget::Macos,
            project: proj_dir.clone(),
            out: out_mac.clone(),
            release: true,
            development: false,
            bundle_id: Some("com.unbound.incmac".into()),
            product_name: None,
            min_macos_version: Some("14.0".into()),
            playback_engine_dir: Some(tpl_root.clone()),
            scenes: Vec::new(),
            skip_scripts: true,
            extra_scripting_defines: Vec::new(),
            no_build_player_handler: true,
            run_build_callbacks: false,
            no_build_callbacks: true,
            clean: false,
        };

        let r_win = build_desktop(&win_args(false)).unwrap();
        let r_mac = build_desktop(&mac_args).unwrap();
        assert_no_incremental_metadata_leaked(&r_win.artifact_path);
        assert_no_incremental_metadata_leaked(&r_mac.artifact_path);

        let cache_root = unbound_project::unbound_dir(&proj_dir)
            .join("desktop-build")
            .join("cache");
        assert!(cache_root.join("windows").is_dir());
        assert!(cache_root.join("macos").is_dir());

        // Add a sentinel inside macOS cache dir to confirm `--clean` on Windows only wipes Windows.
        let mac_sentinel = cache_root.join("macos/keep-sentinel");
        fs::write(&mac_sentinel, b"ok").unwrap();
        let mac_mtimes_before = snapshot_bundle_mtimes(&r_mac.artifact_path);

        std::thread::sleep(std::time::Duration::from_millis(30));
        build_desktop(&win_args(true)).unwrap();
        assert!(
            mac_sentinel.is_file(),
            "`--clean` for Windows must not wipe macOS target cache"
        );

        // Rebuild macOS incrementally and verify its bundle was untouched.
        build_desktop(&mac_args).unwrap();
        let mac_mtimes_after = snapshot_bundle_mtimes(&r_mac.artifact_path);
        assert_eq!(
            mac_mtimes_before, mac_mtimes_after,
            "macOS incremental build should remain fully warm after Windows --clean"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn udoc_cache_dep_validation_invalidates_on_change_addition_and_removal() {
        let header = UdocCacheHeader::for_payload(
            100,
            None,
            vec![
                ("aaaa".to_string(), Some("hash1".to_string())),
                ("bbbb".to_string(), None),
            ],
            b"UDOC\x01\x00\x00\x00payload",
        );
        let mut current: HashMap<String, String> = HashMap::new();
        current.insert("aaaa".to_string(), "hash1".to_string());
        let k1 = validate_udoc_deps_and_key("src1", &header, &current);
        assert!(k1.is_some());

        // Modifying existing dependency invalidates.
        let mut modified = current.clone();
        modified.insert("aaaa".to_string(), "hash2".to_string());
        assert!(validate_udoc_deps_and_key("src1", &header, &modified).is_none());

        // Deleting existing dependency invalidates.
        let empty = HashMap::new();
        assert!(validate_udoc_deps_and_key("src1", &header, &empty).is_none());

        // Adding a previously missing dependency invalidates.
        let mut added = current;
        added.insert("bbbb".to_string(), "now_present".to_string());
        assert!(validate_udoc_deps_and_key("src1", &header, &added).is_none());
    }

    #[test]
    fn desktop_udoc_cache_rejects_truncation_and_bitflip_and_preserves_empty_skip_records() {
        let base = std::env::temp_dir().join(format!(
            "unbound-desktop-udoc-cache-integrity-{}",
            unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&base);
        let proj_dir = base.join("Proj");
        let tpl_dir = base.join("Templates/windows-x86_64");
        let out_inc = base.join("OutInc");
        let out_clean = base.join("OutClean");

        write_rich_incremental_fixture(&proj_dir);
        // Add an empty YAML asset under `Assets/Resources/` so it is packed, triggers
        // `DocumentLoadOutcome::EmptyTracked`, and stores an explicit `is_empty_skip: true` cache
        // record with a 0-byte body.
        fs::create_dir_all(proj_dir.join("Assets/Resources")).unwrap();
        fs::write(
            proj_dir.join("Assets/Resources/EmptyYaml.asset"),
            b"%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n",
        )
        .unwrap();
        fs::write(
            proj_dir.join("Assets/Resources/EmptyYaml.asset.meta"),
            "fileFormatVersion: 2\nguid: dddddddddddddddddddddddddddddddd\n",
        )
        .unwrap();

        let minimal_pe =
            crate::desktop_pe::tests::build_minimal_pe32_plus(PeSubsystem::WindowsCui, true, false);
        write_synthetic_playback_engine(&tpl_dir, PlaybackPlatform::WindowsX86_64, &minimal_pe);

        let make_args = |out: &Path, clean: bool| DesktopBuildArgs {
            target: DesktopTarget::Windows,
            project: proj_dir.clone(),
            out: out.to_path_buf(),
            release: true,
            development: false,
            bundle_id: None,
            product_name: None,
            min_macos_version: None,
            playback_engine_dir: Some(tpl_dir.clone()),
            scenes: Vec::new(),
            skip_scripts: true,
            extra_scripting_defines: Vec::new(),
            no_build_player_handler: true,
            run_build_callbacks: false,
            no_build_callbacks: true,
            clean,
        };

        // 1. Cold build populates both output bundle and `.udoccache` directory.
        let r_inc = build_desktop(&make_args(&out_inc, false)).unwrap();
        let bundle_inc = r_inc.artifact_path.clone();
        let r_clean = build_desktop(&make_args(&out_clean, true)).unwrap();
        let clean_tree = snapshot_bundle_tree_blake3(&r_clean.artifact_path);

        let scene_out = bundle_inc.join("Inc-Demo_Data/scenes/0.unity.udoc");
        let prefab_out = bundle_inc.join("Inc-Demo_Data/assets/Assets/Prefabs/Hero.prefab.udoc");
        let mat_out = bundle_inc.join("Inc-Demo_Data/assets/Assets/Materials/HeroMat.mat.udoc");
        let clean_scene_bytes = fs::read(
            r_clean
                .artifact_path
                .join("Inc-Demo_Data/scenes/0.unity.udoc"),
        )
        .unwrap();
        let clean_prefab_bytes = fs::read(
            r_clean
                .artifact_path
                .join("Inc-Demo_Data/assets/Assets/Prefabs/Hero.prefab.udoc"),
        )
        .unwrap();
        let clean_mat_bytes = fs::read(
            r_clean
                .artifact_path
                .join("Inc-Demo_Data/assets/Assets/Materials/HeroMat.mat.udoc"),
        )
        .unwrap();

        let udoc_cache_dir =
            unbound_project::unbound_dir(&proj_dir).join("desktop-build/cache/windows/udoc");
        let cache_files: Vec<PathBuf> = fs::read_dir(&udoc_cache_dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("udoccache"))
            .collect();
        assert!(
            !cache_files.is_empty(),
            "expected populated .udoccache entries"
        );

        let mut payload_caches = Vec::new();
        let mut empty_skip_caches = Vec::new();
        for p in &cache_files {
            let (hdr, offset) = read_udoc_cache_header(p)
                .expect("every freshly written .udoccache entry must parse cleanly");
            assert_eq!(&fs::read(p).unwrap()[..4], b"UDC2");
            if hdr.is_empty_skip {
                assert_eq!(hdr.payload_len, 0);
                empty_skip_caches.push((p.clone(), hdr, offset));
            } else if !hdr.is_lighting_skip {
                assert!(hdr.payload_len >= 8);
                assert!(read_udoc_cache_payload(p, offset, &hdr).is_some());
                payload_caches.push((p.clone(), hdr, offset));
            }
        }
        // Legacy `UDC1` magic must be rejected cleanly so pre-v7 cache files never bypass integrity.
        let legacy_probe = base.join("legacy-udc1.udoccache");
        let mut legacy_bytes = fs::read(&payload_caches[0].0).unwrap();
        legacy_bytes[..4].copy_from_slice(b"UDC1");
        fs::write(&legacy_probe, &legacy_bytes).unwrap();
        assert!(
            read_udoc_cache_header(&legacy_probe).is_none(),
            "legacy UDC1 cache magic must be rejected"
        );
        assert_eq!(
            payload_caches.len(),
            3,
            "expected scene + prefab + material payload cache entries"
        );
        assert!(
            !empty_skip_caches.is_empty(),
            "expected explicit empty skip cache record for EmptyYaml.asset"
        );

        // 2. Delete output .udoc files while cache is intact -> restores cleanly from verified cache.
        fs::remove_file(&scene_out).unwrap();
        fs::remove_file(&prefab_out).unwrap();
        fs::remove_file(&mat_out).unwrap();
        build_desktop(&make_args(&out_inc, false)).unwrap();
        assert_eq!(fs::read(&scene_out).unwrap(), clean_scene_bytes);
        assert_eq!(fs::read(&prefab_out).unwrap(), clean_prefab_bytes);
        assert_eq!(fs::read(&mat_out).unwrap(), clean_mat_bytes);
        assert_eq!(snapshot_bundle_tree_blake3(&bundle_inc), clean_tree);

        // 3. Truncate every payload cache file by 1 byte + delete outputs -> must treat as cache
        //    miss, re-bake cleanly, repair cache, and match clean build byte-for-byte.
        for (p, _, _) in &payload_caches {
            let mut bytes = fs::read(p).unwrap();
            bytes.pop();
            fs::write(p, &bytes).unwrap();
            assert!(
                read_udoc_cache_header(p).is_none(),
                "1-byte truncated cache file must be rejected"
            );
        }
        fs::remove_file(&scene_out).unwrap();
        fs::remove_file(&prefab_out).unwrap();
        fs::remove_file(&mat_out).unwrap();
        build_desktop(&make_args(&out_inc, false)).unwrap();
        assert_eq!(fs::read(&scene_out).unwrap(), clean_scene_bytes);
        assert_eq!(fs::read(&prefab_out).unwrap(), clean_prefab_bytes);
        assert_eq!(fs::read(&mat_out).unwrap(), clean_mat_bytes);
        assert_eq!(snapshot_bundle_tree_blake3(&bundle_inc), clean_tree);
        for (p, _, _) in &payload_caches {
            let (hdr, offset) =
                read_udoc_cache_header(p).expect("re-baked cache entry must be repaired on disk");
            assert!(read_udoc_cache_payload(p, offset, &hdr).is_some());
        }

        // 4. Truncate every payload cache body to 0 bytes (valid header, 0-byte body) and verify
        //    a 7-byte body is also rejected -> must treat as cache miss, re-bake cleanly, and match
        //    clean build.
        for (p, _, offset) in &payload_caches {
            let mut bytes = fs::read(p).unwrap();
            let mut seven_byte_body = bytes.clone();
            seven_byte_body.truncate((*offset as usize) + 7);
            fs::write(p, &seven_byte_body).unwrap();
            assert!(
                read_udoc_cache_header(p).is_none(),
                "7-byte-body non-skip cache file must be rejected"
            );

            bytes.truncate(*offset as usize);
            fs::write(p, &bytes).unwrap();
            assert!(
                read_udoc_cache_header(p).is_none(),
                "0-byte-body non-skip cache file must be rejected"
            );
        }
        fs::remove_file(&scene_out).unwrap();
        fs::remove_file(&prefab_out).unwrap();
        fs::remove_file(&mat_out).unwrap();
        build_desktop(&make_args(&out_inc, false)).unwrap();
        assert_eq!(fs::read(&scene_out).unwrap(), clean_scene_bytes);
        assert_eq!(fs::read(&prefab_out).unwrap(), clean_prefab_bytes);
        assert_eq!(fs::read(&mat_out).unwrap(), clean_mat_bytes);
        assert_eq!(snapshot_bundle_tree_blake3(&bundle_inc), clean_tree);

        // 5. Flip 1 byte inside every payload cache body (preserving exact file length & valid
        //    header!) + delete outputs -> must detect BLAKE3 mismatch on restore, re-bake cleanly,
        //    repair cache, and match clean build byte-for-byte.
        for (p, _, offset) in &payload_caches {
            let mut bytes = fs::read(p).unwrap();
            let flip_idx = (*offset as usize) + 8.min(bytes.len() - (*offset as usize) - 1);
            bytes[flip_idx] ^= 0x01;
            fs::write(p, &bytes).unwrap();
            let (hdr, off) = read_udoc_cache_header(p).unwrap();
            assert!(
                read_udoc_cache_payload(p, off, &hdr).is_none(),
                "1-byte bit-flipped payload must fail BLAKE3 verification"
            );
        }
        fs::remove_file(&scene_out).unwrap();
        fs::remove_file(&prefab_out).unwrap();
        fs::remove_file(&mat_out).unwrap();
        build_desktop(&make_args(&out_inc, false)).unwrap();
        assert_eq!(fs::read(&scene_out).unwrap(), clean_scene_bytes);
        assert_eq!(fs::read(&prefab_out).unwrap(), clean_prefab_bytes);
        assert_eq!(fs::read(&mat_out).unwrap(), clean_mat_bytes);
        assert_eq!(snapshot_bundle_tree_blake3(&bundle_inc), clean_tree);
        for (p, _, _) in &payload_caches {
            let (hdr, offset) = read_udoc_cache_header(p).unwrap();
            assert!(
                read_udoc_cache_payload(p, offset, &hdr).is_some(),
                "re-baked cache entry must overwrite bit-flipped cache file"
            );
        }

        // 6. Explicit empty skip record remains valid on rebuild, and appending stray bytes to it
        //    invalidates it cleanly.
        for (p, _, _) in &empty_skip_caches {
            let (hdr, off) =
                read_udoc_cache_header(p).expect("explicit empty skip record must stay valid");
            assert!(hdr.is_empty_skip);
            assert_eq!(read_udoc_cache_payload(p, off, &hdr), Some(Vec::new()));

            let mut tampered = fs::read(p).unwrap();
            tampered.push(0xAA);
            fs::write(p, &tampered).unwrap();
            assert!(
                read_udoc_cache_header(p).is_none(),
                "empty skip record with unexpected trailing bytes must be rejected"
            );
        }
        build_desktop(&make_args(&out_inc, false)).unwrap();
        for (p, _, _) in &empty_skip_caches {
            let (hdr, _) = read_udoc_cache_header(p)
                .expect("empty skip record must be cleanly rewritten after corruption");
            assert!(hdr.is_empty_skip);
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn bundle_sync_session_handles_codesign_rerecord_tamper_target_dev_switch_and_overwrite_edge_cases()
     {
        let base = std::env::temp_dir().join(format!(
            "unbound-bundle-sync-edge-test-{}",
            unique_tmp_suffix()
        ));
        let unbound_dir = base.join("pdata");
        let bundle_root = base.join("Demo.app");
        let cache = DesktopCacheLayout::new(&unbound_dir, DesktopTarget::Macos);
        let canonical = resolve_lexically_against_existing_ancestor(&bundle_root).unwrap();

        // 1. Initial macOS build + simulated in-place codesign mutating the executable and writing
        //    `Contents/_CodeSignature/CodeResources`.
        let exe = bundle_root.join("Contents/MacOS/Demo");
        let codesig = bundle_root.join("Contents/_CodeSignature/CodeResources");
        let data_file = bundle_root.join("Contents/Resources/Data/test.bin");
        {
            let mut sync = BundleSyncSession::open(
                &cache,
                &bundle_root,
                &canonical,
                DesktopTarget::Macos,
                "Demo",
                "Demo",
                false,
                "6000.0.71f1",
                false,
            )
            .unwrap();
            sync.sync_file_from_bytes(&exe, b"macho-unsigned", Some("exe-k1".into()), true)
                .unwrap();
            sync.sync_file_from_bytes(&data_file, b"payload-v1", None, false)
                .unwrap();
            // Simulate `codesign --force --sign -` rewriting the executable and creating CodeResources.
            std::thread::sleep(std::time::Duration::from_millis(20));
            fs::write(&exe, b"macho-signed-longer-payload").unwrap();
            set_executable(&exe).unwrap();
            fs::create_dir_all(codesig.parent().unwrap()).unwrap();
            fs::write(&codesig, b"<plist>sig-v1</plist>").unwrap();
            sync.record_written_file(&exe, Some("exe-k1".into()), true)
                .unwrap();
            sync.record_written_file(&codesig, None, false).unwrap();
            sync.save_manifest().unwrap();
        }

        // 2. Next no-op build must recognize BOTH the post-signed executable (by `exe-k1`) AND
        //    unchanged `CodeResources` without mutating the bundle.
        {
            let mut sync = BundleSyncSession::open(
                &cache,
                &bundle_root,
                &canonical,
                DesktopTarget::Macos,
                "Demo",
                "Demo",
                false,
                "6000.0.71f1",
                false,
            )
            .unwrap();
            assert!(sync.is_dest_up_to_date_for_input_key(&exe, "exe-k1", true));
            assert!(sync.is_dest_unchanged_on_disk(&codesig));
            sync.retain_unchanged(&exe).unwrap();
            sync.sync_file_from_bytes(&data_file, b"payload-v1", None, false)
                .unwrap();
            assert!(!sync.bundle_mutated());
            sync.retain_unchanged(&codesig).unwrap();
            sync.save_manifest().unwrap();
        }

        // 3. External tampering of `CodeResources` must be detected by `is_dest_unchanged_on_disk`.
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&codesig, b"<plist>TAMPERED</plist>").unwrap();
        {
            let sync = BundleSyncSession::open(
                &cache,
                &bundle_root,
                &canonical,
                DesktopTarget::Macos,
                "Demo",
                "Demo",
                false,
                "6000.0.71f1",
                false,
            )
            .unwrap();
            assert!(
                !sync.is_dest_unchanged_on_disk(&codesig),
                "tampered CodeResources must invalidate signature reuse"
            );
        }

        // 4. Overwriting a read-only file, a directory at a file path, and (on Unix) a symlink.
        let ro_file = bundle_root.join("Contents/Resources/Data/ro.bin");
        let dir_to_file = bundle_root.join("Contents/Resources/Data/was_dir");
        fs::create_dir_all(&dir_to_file).unwrap();
        fs::write(dir_to_file.join("child.txt"), b"nested").unwrap();
        fs::write(&ro_file, b"old-ro").unwrap();
        let mut perms = fs::metadata(&ro_file).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&ro_file, perms).unwrap();
        #[cfg(unix)]
        let sym_file = {
            let p = bundle_root.join("Contents/Resources/Data/was_symlink");
            std::os::unix::fs::symlink(&ro_file, &p).unwrap();
            p
        };
        {
            let mut sync = BundleSyncSession::open(
                &cache,
                &bundle_root,
                &canonical,
                DesktopTarget::Macos,
                "Demo",
                "Demo",
                false,
                "6000.0.71f1",
                false,
            )
            .unwrap();
            assert!(
                sync.sync_file_from_bytes(&ro_file, b"new-writable", None, false)
                    .unwrap()
            );
            assert!(
                sync.sync_file_from_bytes(&dir_to_file, b"now-a-file", None, false)
                    .unwrap()
            );
            #[cfg(unix)]
            {
                assert!(
                    sync.sync_file_from_bytes(&sym_file, b"regular-file", None, false)
                        .unwrap()
                );
                assert!(
                    !fs::symlink_metadata(&sym_file)
                        .unwrap()
                        .file_type()
                        .is_symlink()
                );
                assert_eq!(fs::read(&sym_file).unwrap(), b"regular-file");
            }
            assert_eq!(fs::read(&ro_file).unwrap(), b"new-writable");
            assert_eq!(fs::read(&dir_to_file).unwrap(), b"now-a-file");
            sync.save_manifest().unwrap();
        }

        // 5. Switching `development` mode into the same `bundle_root` reuses unchanged asset files
        //    while diff-syncing changed files and pruning dev-only files (such as `.pdb`s) when
        //    switching back to release.
        let dev_pdb = bundle_root.join("Contents/Resources/Data/Assemblies/Game.pdb");
        {
            let mut sync = BundleSyncSession::open(
                &cache,
                &bundle_root,
                &canonical,
                DesktopTarget::Macos,
                "Demo",
                "Demo",
                true,
                "6000.0.71f1",
                false,
            )
            .unwrap();
            assert!(sync.is_incremental_reuse());
            assert!(
                !sync
                    .sync_file_from_bytes(&ro_file, b"new-writable", None, false)
                    .unwrap()
            );
            assert!(
                sync.sync_file_from_bytes(&dev_pdb, b"pdb-debug-data-v1", None, false)
                    .unwrap()
            );
            sync.prune_stale_files(&[], &[]).unwrap();
            sync.save_manifest().unwrap();
        }
        assert!(dev_pdb.is_file());
        {
            let mut sync = BundleSyncSession::open(
                &cache,
                &bundle_root,
                &canonical,
                DesktopTarget::Macos,
                "Demo",
                "Demo",
                false,
                "6000.0.71f1",
                false,
            )
            .unwrap();
            assert!(sync.is_incremental_reuse());
            assert!(
                !sync
                    .sync_file_from_bytes(&ro_file, b"new-writable", None, false)
                    .unwrap()
            );
            sync.prune_stale_files(&[], &[]).unwrap();
            assert!(
                !dev_pdb.exists(),
                "switching from development back to release must prune dev-only PDB files"
            );
            sync.save_manifest().unwrap();
        }

        // 6. Switching `DesktopTarget` into the same `bundle_root` wipes the prior bundle.
        fs::create_dir_all(&bundle_root).unwrap();
        let marker = bundle_root.join("stale_mac_file");
        fs::write(&marker, b"stale").unwrap();
        {
            let linux_cache = DesktopCacheLayout::new(&unbound_dir, DesktopTarget::Linux);
            let sync = BundleSyncSession::open(
                &linux_cache,
                &bundle_root,
                &canonical,
                DesktopTarget::Linux,
                "Demo",
                "Demo",
                true,
                "6000.0.71f1",
                false,
            )
            .unwrap();
            assert!(!sync.is_incremental_reuse());
            assert!(
                !marker.exists(),
                "switching target into same bundle_root must wipe previous bundle_root"
            );
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn il_cache_manifest_roundtrip_and_atomic_cache_dir_publication() {
        let base = std::env::temp_dir().join(format!(
            "unbound-il-cache-publish-test-{}",
            unique_tmp_suffix()
        ));
        let entry_dir = base.join("entry-abc");
        let work_dir = base.join("work-1");
        fs::create_dir_all(work_dir.join("dlls")).unwrap();
        fs::write(work_dir.join("dlls/Game.dll"), b"dll-bytes").unwrap();

        let mut output_dlls = BTreeMap::new();
        output_dlls.insert("Game.dll".to_string(), "deadbeef".to_string());
        let report = crate::il_passes::MobileIlRewriteReport {
            rewritten: 1,
            passes_executed: vec!["PassA".to_string()],
            engine_math_dll: None,
            has_boot_metadata: true,
            assembly_metadata: BTreeMap::new(),
            runtime_init_methods: vec![crate::il_passes::MobileRuntimeInitMethodMetadata {
                assembly_file_name: "Game.dll".to_string(),
                type_full_name: "Game.Boot".to_string(),
                method_name: "Init".to_string(),
            }],
        };
        let manifest = CachedIlPassManifest::from_report(&report, output_dlls);
        write_bytes_atomic(
            &work_dir.join("manifest.json"),
            &serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();

        // Publish into a fresh target directory.
        publish_cache_dir_atomic(&work_dir, &entry_dir, "manifest.json").unwrap();
        let (loaded, dlls_dir) = try_load_il_cache_entry(&entry_dir).expect("valid IL cache hit");
        assert_eq!(loaded.rewritten, 1);
        assert_eq!(loaded.to_report().runtime_init_methods.len(), 1);
        assert!(dlls_dir.join("Game.dll").is_file());

        // Concurrent second publish must preserve the winning complete entry without deleting it.
        let work_dir2 = base.join("work-2");
        fs::create_dir_all(work_dir2.join("dlls")).unwrap();
        fs::write(work_dir2.join("dlls/Game.dll"), b"other-bytes").unwrap();
        fs::write(work_dir2.join("manifest.json"), b"{}").unwrap();
        publish_cache_dir_atomic(&work_dir2, &entry_dir, "manifest.json").unwrap();
        assert!(!work_dir2.exists());
        assert_eq!(
            fs::read(entry_dir.join("dlls/Game.dll")).unwrap(),
            b"dll-bytes",
            "concurrent publish must not clobber an already complete entry"
        );

        // Missing output DLL must invalidate `try_load_il_cache_entry`.
        fs::remove_file(entry_dir.join("dlls/Game.dll")).unwrap();
        assert!(try_load_il_cache_entry(&entry_dir).is_none());

        // Incomplete entry (missing sentinel) must be replaced cleanly on publish.
        fs::remove_file(entry_dir.join("manifest.json")).unwrap();
        let work_dir3 = base.join("work-3");
        fs::create_dir_all(work_dir3.join("dlls")).unwrap();
        fs::write(work_dir3.join("dlls/Game.dll"), b"recovered-bytes").unwrap();
        write_bytes_atomic(
            &work_dir3.join("manifest.json"),
            &serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        publish_cache_dir_atomic(&work_dir3, &entry_dir, "manifest.json").unwrap();
        assert_eq!(
            fs::read(entry_dir.join("dlls/Game.dll")).unwrap(),
            b"recovered-bytes"
        );

        // GeneratedShaders sync must materialize files and prune orphans.
        let unbound_dir = base.join("pdata");
        let gen_src_dir = base.join("gen-src");
        fs::create_dir_all(&gen_src_dir).unwrap();
        let s1 = gen_src_dir.join("a.shader");
        fs::write(&s1, b"shader A").unwrap();
        let h1 = hash_file_blake3(&s1).unwrap();
        let mut desired = BTreeMap::new();
        desired.insert("a.shader".to_string(), (s1, h1));
        sync_generated_shaders_dir(&unbound_dir, &desired).unwrap();
        assert_eq!(
            fs::read(unbound_dir.join("GeneratedShaders/a.shader")).unwrap(),
            b"shader A"
        );
        // Orphaned file is pruned when removed from desired.
        sync_generated_shaders_dir(&unbound_dir, &BTreeMap::new()).unwrap();
        assert!(!unbound_dir.join("GeneratedShaders/a.shader").exists());

        // `capture_owned_generated_shaders` captures ONLY the reported owned shader files,
        // ignoring unrelated files already in `GeneratedShaders/` and rejecting path traversal.
        fs::create_dir_all(unbound_dir.join("GeneratedShaders")).unwrap();
        fs::write(
            unbound_dir.join("GeneratedShaders/owned.shader"),
            b"owned-shader",
        )
        .unwrap();
        fs::write(
            unbound_dir.join("GeneratedShaders/other.shader"),
            b"other-shader",
        )
        .unwrap();
        let captured_dir = base.join("captured-gen");
        let reported = vec![
            "owned.shader".to_string(),
            "../escape.shader".to_string(),
            "missing.shader".to_string(),
        ];
        let captured =
            capture_owned_generated_shaders(&unbound_dir, Some(&reported), &captured_dir).unwrap();
        assert_eq!(captured.len(), 1);
        assert!(captured.contains_key("owned.shader"));
        assert!(captured_dir.join("owned.shader").is_file());
        assert!(!captured_dir.join("other.shader").exists());

        // `write_bytes_atomic` is strict on mutable paths (errors when target is a directory),
        // while `write_cache_bytes_atomic` publishes content-addressed files cleanly.
        let strict_dir = base.join("cannot-replace-dir");
        fs::create_dir_all(&strict_dir).unwrap();
        assert!(write_bytes_atomic(&strict_dir, b"v2").is_err());
        let cache_blob = base.join("immutable.blob");
        write_cache_bytes_atomic(&cache_blob, b"blob-v1").unwrap();
        assert_eq!(fs::read(&cache_blob).unwrap(), b"blob-v1");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn build_desktop_prunes_stale_generated_shaders_when_no_scripted_assets_remain() {
        let base = std::env::temp_dir().join(format!(
            "unbound-prune-gen-shaders-test-{}",
            unique_tmp_suffix()
        ));
        let proj_dir = base.join("proj");
        let tpl_dir = base.join("tpl-win");
        let out_dir = base.join("out");
        write_cross_os_project_fixture(&proj_dir, "GenCleanDemo", "Unbound", "1.0.0", false);
        let minimal_pe =
            crate::desktop_pe::tests::build_minimal_pe32_plus(PeSubsystem::WindowsCui, true, false);
        write_synthetic_playback_engine(&tpl_dir, PlaybackPlatform::WindowsX86_64, &minimal_pe);

        // Pre-seed a stale generated shader left behind after deleting the last `.shadergraph`.
        let stale_gen =
            unbound_project::unbound_dir(&proj_dir).join("GeneratedShaders/deleted_graph.shader");
        fs::create_dir_all(stale_gen.parent().unwrap()).unwrap();
        fs::write(
            &stale_gen,
            b"Shader \"Hidden/Stale\" { SubShader { Pass {} } }",
        )
        .unwrap();
        assert!(stale_gen.is_file());

        let make_args = |clean: bool| DesktopBuildArgs {
            target: DesktopTarget::Windows,
            project: proj_dir.clone(),
            out: out_dir.clone(),
            release: true,
            development: false,
            bundle_id: None,
            product_name: Some("GenCleanDemo".to_string()),
            min_macos_version: None,
            playback_engine_dir: Some(tpl_dir.clone()),
            scenes: Vec::new(),
            skip_scripts: true,
            extra_scripting_defines: Vec::new(),
            no_build_player_handler: true,
            run_build_callbacks: false,
            no_build_callbacks: true,
            clean,
        };

        // Incremental build when no scripted assets remain must prune stale GeneratedShaders.
        build_desktop(&make_args(false)).unwrap();
        assert!(
            !stale_gen.exists(),
            "stale GeneratedShaders file must be pruned when no scripted assets remain"
        );

        // `--clean` must also prune stale GeneratedShaders before shader precompilation.
        fs::create_dir_all(stale_gen.parent().unwrap()).unwrap();
        fs::write(
            &stale_gen,
            b"Shader \"Hidden/Stale2\" { SubShader { Pass {} } }",
        )
        .unwrap();
        build_desktop(&make_args(true)).unwrap();
        assert!(
            !stale_gen.exists(),
            "`--clean` must prune stale GeneratedShaders before shader precompilation"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn classify_scripted_item_outcome_preserves_shader_only_importers_and_syncs() {
        let base = std::env::temp_dir().join(format!(
            "unbound-shader-only-importer-test-{}",
            unique_tmp_suffix()
        ));
        let work_dir = base.join("work");
        let entry_dir = base.join("cache-entry");
        let unbound_dir = base.join("pdata");
        fs::create_dir_all(work_dir.join("generated-shaders")).unwrap();
        let gen_file = work_dir.join("generated-shaders/custom_rt.compute");
        fs::write(&gen_file, b"#pragma kernel CSMain\n").unwrap();
        let digest = hash_file_blake3(&gen_file).unwrap();
        let mut owned = BTreeMap::new();
        owned.insert("custom_rt.compute".to_string(), digest.clone());

        // Non-`.shadergraph` shader/compute-only ScriptedImporter (e.g. `.urtshader` or custom
        // `ShaderUtil.CreateComputeShaderAsset` importer) with no SICO and no YAML output must
        // keep its generated shaders instead of being classified as `Skipped` and pruned.
        let outcome = classify_scripted_item_outcome(false, &work_dir, None, false, owned);
        match &outcome {
            CachedScriptedItemOutcome::BakedShaderGraph { generated_shaders } => {
                assert_eq!(
                    generated_shaders
                        .get("custom_rt.compute")
                        .map(String::as_str),
                    Some(digest.as_str())
                );
            }
            other => {
                panic!("expected BakedShaderGraph preserving generated shaders, got {other:?}")
            }
        }

        // Round-trip through the cache manifest + loader + GeneratedShaders materialization.
        let manifest = CachedScriptedItemManifest {
            format_version: DESKTOP_SCRIPTED_IMPORTER_CACHE_VERSION,
            outcome,
        };
        write_bytes_atomic(
            &work_dir.join("manifest.json"),
            &serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        publish_cache_dir_atomic(&work_dir, &entry_dir, "manifest.json").unwrap();
        let loaded = try_load_scripted_item_cache(&entry_dir).expect("cache hit expected");
        let mut desired = BTreeMap::new();
        if let CachedScriptedItemOutcome::BakedShaderGraph { generated_shaders } = loaded {
            for (rel, h) in generated_shaders {
                desired.insert(
                    rel.clone(),
                    (entry_dir.join("generated-shaders").join(&rel), h),
                );
            }
        } else {
            panic!("expected BakedShaderGraph on reload");
        }
        sync_generated_shaders_dir(&unbound_dir, &desired).unwrap();
        assert_eq!(
            fs::read(unbound_dir.join("GeneratedShaders/custom_rt.compute")).unwrap(),
            b"#pragma kernel CSMain\n"
        );

        // Truly empty outcome (no SICO, no YAML, not shadergraph, no generated shaders) -> Skipped.
        let empty_outcome = classify_scripted_item_outcome(
            false,
            &base.join("empty"),
            None,
            false,
            BTreeMap::new(),
        );
        assert!(matches!(empty_outcome, CachedScriptedItemOutcome::Skipped));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn sync_remaining_raw_desktop_assets_strips_non_streaming_png_metadata() {
        use image::codecs::png::PngEncoder;
        use image::{ColorType, ImageEncoder};

        let base = std::env::temp_dir().join(format!(
            "unbound_desktop_png_strip_test_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&base);
        let src_dir = base.join("src");
        let bundle_root = base.join("bundle");
        let data_dir = bundle_root.join("data");
        let cache = DesktopCacheLayout::new(&base.join("unbound_cache"), DesktopTarget::Linux);
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&cache.utex_dir).unwrap();

        let rgba = [10u8, 20, 30, 255].repeat(37);
        let mut clean = Vec::new();
        PngEncoder::new(&mut clean)
            .write_image(&rgba, 1, 37, ColorType::Rgba8.into())
            .unwrap();
        let ihdr_len = u32::from_be_bytes(clean[8..12].try_into().unwrap()) as usize;
        let ihdr_end = 8 + 8 + ihdr_len + 4;
        let mut xmp = b"XML:com.adobe.xmp\0\0\0\0\0".to_vec();
        xmp.resize(150_000, b'Z');
        let mut crc: u32 = 0xFFFF_FFFF;
        for &b in b"iTXt".iter().chain(xmp.iter()) {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if (crc & 1) != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        crc = !crc;
        let mut bloated = Vec::with_capacity(clean.len() + 12 + xmp.len());
        bloated.extend_from_slice(&clean[..ihdr_end]);
        bloated.extend_from_slice(&(xmp.len() as u32).to_be_bytes());
        bloated.extend_from_slice(b"iTXt");
        bloated.extend_from_slice(&xmp);
        bloated.extend_from_slice(&crc.to_be_bytes());
        bloated.extend_from_slice(&clean[ihdr_end..]);

        let raw_png = src_dir.join("Strip.png");
        let sa_png = src_dir.join("StreamingStrip.png");
        fs::write(&raw_png, &bloated).unwrap();
        fs::write(&sa_png, &bloated).unwrap();

        let mut staged_sources = HashMap::new();
        staged_sources.insert("assets/Assets/Strip.png".to_string(), raw_png);
        staged_sources.insert(
            "assets/Assets/StreamingAssets/StreamingStrip.png".to_string(),
            sa_png,
        );
        let pack_result = DesktopPackResult {
            scenes: Vec::new(),
            assets: vec![
                DesktopPackedAsset {
                    guid: "1".into(),
                    unity_path: "Assets/Strip.png".into(),
                    pack_path: "assets/Assets/Strip.png".into(),
                    kind: "unknown".into(),
                    main_file_id: 0,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
                DesktopPackedAsset {
                    guid: "2".into(),
                    unity_path: "Assets/StreamingAssets/StreamingStrip.png".into(),
                    pack_path: "assets/Assets/StreamingAssets/StreamingStrip.png".into(),
                    kind: "unknown".into(),
                    main_file_id: 0,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
            ],
            shader_guids: BTreeMap::new(),
            shader_headers: BTreeMap::new(),
            staged_sources,
        };

        let mut sync = BundleSyncSession::open(
            &cache,
            &bundle_root,
            &bundle_root,
            DesktopTarget::Linux,
            "Test",
            "Test",
            false,
            "6000.0.71f1",
            true,
        )
        .unwrap();
        sync_remaining_raw_desktop_assets(
            &pack_result,
            &data_dir,
            &cache.utex_dir,
            &cache.udoc_dir,
            &mut sync,
        )
        .unwrap();

        let staged_regular = fs::read(data_dir.join("assets/Assets/Strip.png")).unwrap();
        let staged_streaming =
            fs::read(data_dir.join("assets/Assets/StreamingAssets/StreamingStrip.png")).unwrap();
        assert_eq!(
            staged_regular, clean,
            "non-StreamingAssets raw PNG must be stripped"
        );
        assert_eq!(
            staged_streaming, bloated,
            "StreamingAssets PNG must stay byte-identical"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn sync_remaining_raw_desktop_assets_compacts_non_streaming_lighting_data_to_ulgd() {
        let base = std::env::temp_dir().join(format!(
            "unbound_desktop_ulgd_test_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&base);
        let src_dir = base.join("src");
        let bundle_root = base.join("bundle");
        let data_dir = bundle_root.join("data");
        let cache = DesktopCacheLayout::new(&base.join("unbound_cache"), DesktopTarget::Linux);
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&cache.utex_dir).unwrap();
        fs::create_dir_all(&cache.udoc_dir).unwrap();

        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/realtimegi/Assets/Scenes/RoomTurned/LightingData.asset");
        let raw = fs::read(&fixture).unwrap();
        let regular_src = src_dir.join("LightingData.asset");
        let sa_src = src_dir.join("StreamingLightingData.asset");
        fs::write(&regular_src, &raw).unwrap();
        fs::write(&sa_src, &raw).unwrap();

        let mut staged_sources = HashMap::new();
        staged_sources.insert(
            "assets/Assets/Scenes/RoomTurned/LightingData.asset".to_string(),
            regular_src,
        );
        staged_sources.insert(
            "assets/Assets/StreamingAssets/LightingData.asset".to_string(),
            sa_src,
        );
        let pack_result = DesktopPackResult {
            scenes: Vec::new(),
            assets: vec![
                DesktopPackedAsset {
                    guid: "1".into(),
                    unity_path: "Assets/Scenes/RoomTurned/LightingData.asset".into(),
                    pack_path: "assets/Assets/Scenes/RoomTurned/LightingData.asset".into(),
                    kind: "yaml".into(),
                    main_file_id: 0,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
                DesktopPackedAsset {
                    guid: "2".into(),
                    unity_path: "Assets/StreamingAssets/LightingData.asset".into(),
                    pack_path: "assets/Assets/StreamingAssets/LightingData.asset".into(),
                    kind: "yaml".into(),
                    main_file_id: 0,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
            ],
            shader_guids: BTreeMap::new(),
            shader_headers: BTreeMap::new(),
            staged_sources,
        };

        let mut sync = BundleSyncSession::open(
            &cache,
            &bundle_root,
            &bundle_root,
            DesktopTarget::Linux,
            "Test",
            "Test",
            false,
            "6000.0.71f1",
            true,
        )
        .unwrap();
        sync_remaining_raw_desktop_assets(
            &pack_result,
            &data_dir,
            &cache.utex_dir,
            &cache.udoc_dir,
            &mut sync,
        )
        .unwrap();

        let staged_regular =
            fs::read(data_dir.join("assets/Assets/Scenes/RoomTurned/LightingData.asset")).unwrap();
        let staged_streaming =
            fs::read(data_dir.join("assets/Assets/StreamingAssets/LightingData.asset")).unwrap();
        assert!(unbound_bundle::lighting::is_ulgd_bytes(&staged_regular));
        assert!(staged_regular.len() * 20 < raw.len());
        assert_eq!(
            unbound_bundle::lighting::lighting_data_to_json(
                &unbound_bundle::lighting::try_read_lighting_data_bytes(&raw, 112_000_000)
                    .unwrap()
                    .unwrap(),
                "11111111111111111111111111111111",
                None
            )
            .to_string(),
            unbound_bundle::lighting::lighting_data_to_json(
                &unbound_bundle::lighting::try_read_lighting_data_bytes(
                    &staged_regular,
                    112_000_000
                )
                .unwrap()
                .unwrap(),
                "11111111111111111111111111111111",
                None
            )
            .to_string()
        );
        assert_eq!(
            staged_streaming, raw,
            "StreamingAssets LightingData.asset must stay byte-identical"
        );

        let _ = fs::remove_dir_all(&base);
    }
}
