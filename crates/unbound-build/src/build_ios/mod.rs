//! `unbound build ios`: standalone iOS Xcode project, `.app`, and `.ipa` builder.
//!
//! Generates a self-contained `Unity-iPhone.xcodeproj`, `UnityAppController.h/.mm`, `main.mm`,
//! `Info.plist` (with project overrides merged), `LaunchScreen.storyboard`, `Podfile` (from EDM4U
//! `*Dependencies.xml` `<iosPods>`), integrates `Assets/Plugins/iOS/` (`__Internal` static
//! linking, `.a`, `.framework`, `.xcframework`, `.m`, `.mm`, `.c`, `.cpp`, `.swift`, `.h`,
//! `.bundle`, `.dylib`) and `GoogleService-Info.plist`, cross-compiles `crates/unbound-ios` into
//! `libunbound_ios.a`, runs Unity Editor iOS build callbacks, and invokes `xcodebuild`.

mod aot;
mod finalize;
mod macho;
mod macho_reloc;
mod pbxproj_sanitize;
mod physx;
mod pipeline;
mod plugins;
mod pods;
mod resources;
mod scripts;
mod trim_roots;
mod xcode_project;

#[cfg(test)]
mod tests;

pub use finalize::build_exported_ios_libs;
pub use physx::stage_ios_physx;
pub use pipeline::{IosScriptEntry, build_ios};
pub use plugins::{
    IosPluginEntry, IosPluginKind, scan_ios_plugins, scan_ios_plugins_with_packages,
};
pub use pods::{
    EdmIosResolution, IosPodSpec, generate_podfile, generate_podfile_for_project,
    generate_podfile_with_local_overrides, parse_edm4u_ios_xml_into, scan_edm4u_ios_pods,
    scan_edm4u_ios_pods_with_packages,
};
pub use resources::{
    find_google_service_info_plist, generate_merged_info_plist, parse_plist_top_level_dict,
};
pub use trim_roots::{
    UnityLinkAssemblyRule, UnityLinkRules, generate_nativeaot_trim_descriptor,
    parse_unity_link_xml_into, scan_unity_link_xml,
};

pub(crate) use finalize::finalize_ios_xcode_project;
#[allow(unused_imports)]
pub(crate) use finalize::stage_ios_native_libs_from_template;
#[allow(unused_imports)]
pub(crate) use pipeline::build_ios_with_runtime;
pub(crate) use pipeline::{IosXcodeFinalizePlan, generate_ios_xcode_project};
#[allow(unused_imports)]
pub(crate) use pods::{pbxproj_has_native_target, reconcile_postprocess_podfile};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

/// CLI arguments for `unbound build ios`.
#[derive(Debug, Clone)]
pub struct IosBuildArgs {
    pub project: PathBuf,
    pub out: PathBuf,
    pub simulator: bool,
    pub device: bool,
    pub ipa: bool,
    pub release: bool,
    pub bundle_id: Option<String>,
    pub deployment_target: Option<String>,
    pub team_id: Option<String>,
    pub skip_scripts: bool,
    /// Export a portable, ready-to-build Xcode project on any host OS (Linux, Windows, or macOS)
    /// without invoking `xcodebuild` or requiring Apple iOS SDKs locally.
    pub export_xcode: bool,
    pub no_xcodebuild: bool,
    pub pod_install: bool,
    pub no_pod_install: bool,
    pub run_build_callbacks: bool,
    pub no_build_callbacks: bool,
    /// Optional explicit build scene paths (`Assets/.../*.unity`; defaults to enabled
    /// `EditorBuildSettings.scenes`).
    pub scenes: Vec<String>,
    /// Extra C# preprocessor defines forwarded from `BuildPlayerOptions.extraScriptingDefines`.
    pub extra_scripting_defines: Vec<String>,
    /// Skip invoking registered `BuildPlayerWindow` handlers (set automatically during re-entrant
    /// `BuildPipeline.BuildPlayer` execution).
    pub no_build_player_handler: bool,
    /// Optional explicit iOS PlaybackEngine template directory (`<dir>` or `<dir>/ios`).
    pub playback_engine_dir: Option<PathBuf>,
    /// Force a clean rebuild by wiping iOS build caches and output directories before building.
    pub clean: bool,
}

/// CLI arguments for `unbound build ios --build-exported-libs <XCODE_DIR>` on macOS.
#[derive(Debug, Clone)]
pub struct IosExportedLibsArgs {
    pub xcode_dir: PathBuf,
    pub simulator: bool,
    pub device: bool,
    pub release: Option<bool>,
    pub playback_engine_dir: Option<PathBuf>,
    /// Force a clean rebuild of exported static libraries (disables AOT fingerprint skip).
    pub clean: bool,
}

/// Selected execution mode for `unbound build ios`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IosBuildMode {
    /// Portable Xcode project export that runs on Linux, Windows, and macOS without requiring
    /// Xcode or Apple iOS SDKs locally.
    ExportXcodeProject,
    /// Full macOS build that cross-compiles native iOS static libraries and invokes `xcodebuild`
    /// (unless `args.no_xcodebuild` is set).
    FullMacOsBuild,
}

/// Validates host-OS requirements for an iOS build invocation and selects export vs full build mode.
pub(crate) fn validate_ios_build_host(host_os: &str, args: &IosBuildArgs) -> Result<IosBuildMode> {
    let normalized = match host_os.trim() {
        "darwin" | "osx" => "macos",
        other => other,
    };
    let is_macos = normalized == "macos";
    let out_is_ipa = args
        .out
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("ipa"));
    let wants_ipa = args.ipa || out_is_ipa;
    let export_mode = args.export_xcode || (!is_macos && args.no_xcodebuild);

    if export_mode {
        if wants_ipa {
            bail!(
                "Cannot package an iOS `.ipa` archive in Xcode export mode (`--export-xcode`). \
                 Pass a directory to `--out` to export a ready-to-build Xcode project, then \
                 compile and archive the `.ipa` on macOS with Xcode."
            );
        }
        if args.pod_install && !is_macos {
            bail!(
                "`--pod-install` requires CocoaPods on macOS (current host: {normalized}). \
                 Omit `--pod-install` to export the Xcode project and `Podfile`, then run \
                 `pod install` on macOS."
            );
        }
        return Ok(IosBuildMode::ExportXcodeProject);
    }

    if !is_macos {
        bail!(
            "Compiling and signing iOS .app/.ipa bundles via `xcodebuild` requires a macOS host \
             with Xcode installed (current host: {normalized}).\n\
             To export a ready-to-build Xcode project from {normalized} and build it on macOS, \
             pass `--export-xcode` (`unbound build ios --export-xcode -p <project> -o <out_dir>`) \
             or use `--target ios-xcode`."
        );
    }

    Ok(IosBuildMode::FullMacOsBuild)
}

/// Portable metadata written to `UnboundManaged/export-manifest.json` inside exported Xcode
/// projects so macOS builds (via Xcode Run Script or `unbound build ios --build-exported-libs`)
/// materialize the exact matching native & NativeAOT static libraries.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IosExportManifest {
    pub schema_version: u32,
    pub export_host_os: String,
    pub product_name: String,
    pub bundle_identifier: String,
    pub sdk: String,
    pub configuration: String,
    pub deployment_target: String,
    pub has_managed_aot: bool,
    pub has_physx: bool,
    pub precompiled_native_libs: bool,
    pub required_libraries: Vec<String>,
    pub managed_assemblies: Vec<String>,
}

/// Target iOS SDK (`iphonesimulator` vs `iphoneos`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IosSdk {
    Simulator,
    Device,
}

impl IosSdk {
    pub fn xcode_sdk_name(self) -> &'static str {
        match self {
            Self::Simulator => "iphonesimulator",
            Self::Device => "iphoneos",
        }
    }

    pub fn unity_sdk_version(self) -> &'static str {
        match self {
            Self::Simulator => "SimulatorSDK",
            Self::Device => "DeviceSDK",
        }
    }

    pub fn rust_target(self) -> &'static str {
        match self {
            Self::Simulator => "aarch64-apple-ios-sim",
            Self::Device => "aarch64-apple-ios",
        }
    }

    pub fn dotnet_rid(self) -> &'static str {
        match self {
            Self::Simulator => "iossimulator-arm64",
            Self::Device => "ios-arm64",
        }
    }

    pub fn build_products_subdir(self, config: &str) -> String {
        format!("{config}-{}", self.xcode_sdk_name())
    }
}

/// Discovered macOS / Xcode iOS build toolchain.
#[derive(Debug, Clone)]
pub struct IosToolchain {
    pub xcode_version: String,
    pub sdk_path: PathBuf,
    pub pod_bin: Option<PathBuf>,
    /// Optional Rust `cargo` binary (only required when compiling `unbound-ios` from a local source checkout).
    pub cargo_bin: Option<PathBuf>,
    pub dotnet_bin: Option<PathBuf>,
}

impl IosToolchain {
    pub fn discover(sdk: IosSdk) -> Result<Self> {
        let xcode_out = Command::new("xcodebuild")
            .arg("-version")
            .output()
            .context("running `xcodebuild -version` (Xcode is required for iOS builds)")?;
        if !xcode_out.status.success() {
            bail!(
                "`xcodebuild -version` failed: {}",
                String::from_utf8_lossy(&xcode_out.stderr).trim()
            );
        }
        let xcode_version = String::from_utf8_lossy(&xcode_out.stdout)
            .lines()
            .next()
            .unwrap_or("Xcode")
            .trim()
            .to_string();

        let sdk_out = Command::new("xcrun")
            .args(["--sdk", sdk.xcode_sdk_name(), "--show-sdk-path"])
            .output()
            .with_context(|| format!("resolving {} SDK via xcrun", sdk.xcode_sdk_name()))?;
        if !sdk_out.status.success() {
            bail!(
                "iOS SDK '{}' not found via xcrun: {}",
                sdk.xcode_sdk_name(),
                String::from_utf8_lossy(&sdk_out.stderr).trim()
            );
        }
        let sdk_path = PathBuf::from(String::from_utf8_lossy(&sdk_out.stdout).trim());
        let pod_bin = crate::build_ios_assets::find_pod_executable();
        let cargo_bin = find_cargo().ok();
        let dotnet_bin = find_dotnet();

        Ok(Self {
            xcode_version,
            sdk_path,
            pod_bin,
            cargo_bin,
            dotnet_bin,
        })
    }
}

fn dir_size(dir: &Path) -> Result<u64> {
    let mut total = 0u64;
    for entry in WalkDir::new(dir).into_iter().filter_map(|e| e.ok()) {
        if entry.file_type().is_file() {
            total += entry.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    Ok(total)
}

fn find_on_path(bin: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        let candidate = dir.join(bin);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn find_cargo() -> Result<PathBuf> {
    if let Some(p) = find_on_path("cargo") {
        return Ok(p);
    }
    if let Some(home) = std::env::var_os("HOME") {
        let p = PathBuf::from(home).join(".cargo/bin/cargo");
        if p.is_file() {
            return Ok(p);
        }
    }
    bail!("could not locate `cargo` executable")
}

fn find_dotnet() -> Option<PathBuf> {
    if let Some(root) = std::env::var_os("DOTNET_ROOT") {
        let p = PathBuf::from(root).join("dotnet");
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let p = PathBuf::from(home).join(".dotnet/dotnet");
        if p.is_file() {
            return Some(p);
        }
    }
    for candidate in ["/usr/local/share/dotnet/dotnet", "/opt/homebrew/bin/dotnet"] {
        let p = PathBuf::from(candidate);
        if p.is_file() {
            return Some(p);
        }
    }
    find_on_path("dotnet")
}

pub(crate) fn sanitize_bundle_id(company: &str, product: &str) -> String {
    let clean = |s: &str, fallback: &str| -> String {
        let filtered: String = s
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        if filtered.is_empty() {
            fallback.to_string()
        } else {
            filtered
        }
    };
    format!(
        "com.{}.{}",
        clean(company, "unbound"),
        clean(product, "app")
    )
}

fn sanitize_filename(name: &str) -> String {
    let filtered: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if filtered.is_empty() {
        "UnboundApp".to_string()
    } else {
        filtered
    }
}

fn orientation_label(orientation: i64) -> &'static str {
    match orientation {
        0 => "Portrait",
        1 => "PortraitUpsideDown",
        2 => "LandscapeRight",
        3 => "LandscapeLeft",
        _ => "AutoRotation",
    }
}

fn supported_orientations(default_orientation: i64, autorotate: [bool; 4]) -> Vec<&'static str> {
    // UIKit UIInterfaceOrientationLandscapeLeft == UIDeviceOrientationLandscapeRight (Unity LandscapeRight = 2),
    // and UIInterfaceOrientationLandscapeRight == UIDeviceOrientationLandscapeLeft (Unity LandscapeLeft = 3).
    match default_orientation {
        0 => vec!["UIInterfaceOrientationPortrait"],
        1 => vec!["UIInterfaceOrientationPortraitUpsideDown"],
        2 => vec!["UIInterfaceOrientationLandscapeLeft"],
        3 => vec!["UIInterfaceOrientationLandscapeRight"],
        _ => {
            let all = [
                (autorotate[0], "UIInterfaceOrientationPortrait"),
                (autorotate[1], "UIInterfaceOrientationPortraitUpsideDown"),
                (autorotate[2], "UIInterfaceOrientationLandscapeLeft"),
                (autorotate[3], "UIInterfaceOrientationLandscapeRight"),
            ];
            let list: Vec<&'static str> = all
                .into_iter()
                .filter_map(|(ok, name)| ok.then_some(name))
                .collect();
            if list.is_empty() {
                vec![
                    "UIInterfaceOrientationPortrait",
                    "UIInterfaceOrientationLandscapeRight",
                    "UIInterfaceOrientationLandscapeLeft",
                ]
            } else {
                list
            }
        }
    }
}

fn tail_lines(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}
