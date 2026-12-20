//! Unified PlaybackEngine module contract, discovery, installation, removal, and external
//! build toolchain management (OpenJDK 17 LTS, Android SDK/NDK, Xcode/CocoaPods detection).
//!
//! Covers all 5 target PlaybackEngine modules:
//! - `linux-x86_64`   -> `unbound-player-linux-x86_64.tar.gz`   (`unbound-playback-engine-v1`)
//! - `windows-x86_64` -> `unbound-player-windows-x86_64.zip`    (`unbound-playback-engine-v1`)
//! - `macos-arm64`    -> `unbound-player-macos-arm64.tar.gz`    (`unbound-playback-engine-v1`)
//! - `android`        -> `unbound-player-android.tar.gz`        (`unbound-android-playback-v1`)
//! - `ios`            -> `unbound-player-ios.tar.gz`            (`unbound-ios-playback-v1`)
//!
//! Default module installs write to the versioned global cache:
//! `<cache>/unbound/playback-engines/v1/<version>/<module>/`,
//! so Hub Engine Repair (which atomically replaces `<engine-dir>`) never wipes installed modules.
//! Adjacent `<engine-dir>/playback-engines/<module>/` remains supported as a read-only lookup path.

use crate::build_android::AndroidAbi;
use crate::build_android_gradle::{
    extract_xml_attr, extract_xml_elements, inner_xml_text, opening_tag_slice, strip_xml_comments,
};
use crate::build_ios::{IosSdk, IosToolchain};
use crate::desktop_templates::{
    ACCEPT_PLAYBACK_DOWNLOAD_ENV, CACHE_FORMAT_VERSION, DEFAULT_RELEASE_BASE_URL,
    MAX_ARCHIVE_BYTES, MAX_ARCHIVE_ENTRIES, MAX_EXTRACTED_BYTES, MAX_SHA256_FILE_BYTES,
    OFFLINE_ENV, PLAYBACK_ENGINE_FORMAT, PLAYBACK_ENGINES_ENV, PlaybackPlatform, TemplateSource,
    extract_tar_gz_with_prefixes, extract_zip_with_prefixes, parse_sha256_sidecar,
    prompt_stderr_stdin, validate_template_dir, verify_sha256,
};
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

/// Format identifier expected in Android PlaybackEngine `manifest.json`.
pub const ANDROID_PLAYBACK_FORMAT: &str = "unbound-android-playback-v1";

/// Format identifier expected in iOS PlaybackEngine `manifest.json`.
pub const IOS_PLAYBACK_FORMAT: &str = "unbound-ios-playback-v1";

/// Environment variable accepting the Google Android SDK license non-interactively
/// (any non-empty value other than `"0"`).
pub const ACCEPT_ANDROID_LICENSE_ENV: &str = "UNBOUND_ACCEPT_ANDROID_LICENSE";

/// Environment variable forcing local `cargo build` / `dotnet publish` for Android inside a source checkout.
pub const FORCE_LOCAL_ANDROID_BUILD_ENV: &str = "UNBOUND_FORCE_LOCAL_ANDROID_BUILD";

/// Environment variable forcing local `cargo build` / `dotnet publish` for iOS inside a source checkout.
pub const FORCE_LOCAL_IOS_BUILD_ENV: &str = "UNBOUND_FORCE_LOCAL_IOS_BUILD";

/// Official Adoptium API endpoint for Eclipse Temurin 17 LTS metadata + SHA-256 checksums.
pub const ADOPTIUM_METADATA_BASE_URL: &str = "https://api.adoptium.net/v3/assets/latest/17/hotspot";

/// Official Google Android SDK repository XML index (provides exact cmdline-tools URL + checksum).
pub const GOOGLE_ANDROID_REPO_XML_URL: &str =
    "https://dl.google.com/android/repository/repository2-3.xml";

/// Base URL for relative `<url>` paths inside Google's `repository2-3.xml`.
pub const GOOGLE_ANDROID_REPO_BASE_URL: &str = "https://dl.google.com/android/repository";

/// Google Android SDK Terms and Conditions URL displayed to users before accepting.
pub const ANDROID_SDK_LICENSE_URL: &str = "https://developer.android.com/studio/terms";

/// Default Android SDK packages installed by `unbound modules install android-tools` / `android-sdk`.
pub const DEFAULT_ANDROID_BUILD_TOOLS: &str = "build-tools;35.0.0";
pub const DEFAULT_ANDROID_PLATFORM: &str = "platforms;android-35";
pub const DEFAULT_ANDROID_NDK_PACKAGE: &str = "ndk;27.2.12479018";

/// Hard upper bound on external metadata JSON/XML responses (16 MiB).
const MAX_METADATA_BYTES: u64 = 16 << 20;

/// Unified identifier for all 5 target PlaybackEngine modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BuildModule {
    LinuxX86_64,
    WindowsX86_64,
    MacosArm64,
    Android,
    Ios,
}

impl BuildModule {
    pub const ALL: &'static [Self] = &[
        Self::LinuxX86_64,
        Self::WindowsX86_64,
        Self::MacosArm64,
        Self::Android,
        Self::Ios,
    ];

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "linux-x86_64" | "linux-x64" | "linux" => Ok(Self::LinuxX86_64),
            "windows-x86_64" | "win-x64" | "win64" | "windows" | "win" => Ok(Self::WindowsX86_64),
            "macos-arm64" | "osx-arm64" | "darwin-arm64" | "macos" | "darwin" | "osx" | "mac" => {
                Ok(Self::MacosArm64)
            }
            "android" => Ok(Self::Android),
            "ios" | "ios-device" | "ios-sim" | "iphoneos" | "iphonesimulator" => Ok(Self::Ios),
            other => bail!(
                "unsupported build module '{other}': expected one of linux-x86_64, windows-x86_64, macos-arm64, android, ios"
            ),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::LinuxX86_64 => "linux-x86_64",
            Self::WindowsX86_64 => "windows-x86_64",
            Self::MacosArm64 => "macos-arm64",
            Self::Android => "android",
            Self::Ios => "ios",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::LinuxX86_64 => "Linux (x86_64) PlaybackEngine",
            Self::WindowsX86_64 => "Windows (x86_64) PlaybackEngine",
            Self::MacosArm64 => "macOS (arm64) PlaybackEngine",
            Self::Android => "Android PlaybackEngine",
            Self::Ios => "iOS PlaybackEngine",
        }
    }

    pub fn desktop_platform(self) -> Option<PlaybackPlatform> {
        match self {
            Self::LinuxX86_64 => Some(PlaybackPlatform::LinuxX86_64),
            Self::WindowsX86_64 => Some(PlaybackPlatform::WindowsX86_64),
            Self::MacosArm64 => Some(PlaybackPlatform::MacosArm64),
            Self::Android | Self::Ios => None,
        }
    }

    pub fn archive_ext(self) -> &'static str {
        match self {
            Self::WindowsX86_64 => "zip",
            Self::LinuxX86_64 | Self::MacosArm64 | Self::Android | Self::Ios => "tar.gz",
        }
    }

    pub fn archive_filename(self) -> String {
        format!("unbound-player-{}.{}", self.as_str(), self.archive_ext())
    }

    pub fn expected_format(self) -> &'static str {
        match self {
            Self::LinuxX86_64 | Self::WindowsX86_64 | Self::MacosArm64 => PLAYBACK_ENGINE_FORMAT,
            Self::Android => ANDROID_PLAYBACK_FORMAT,
            Self::Ios => IOS_PLAYBACK_FORMAT,
        }
    }

    pub fn release_archive_url(self, base_url: &str, version: &str) -> String {
        let base = base_url.trim_end_matches('/');
        format!("{base}/v{version}/{}", self.archive_filename())
    }

    pub fn release_sha256_url(self, base_url: &str, version: &str) -> String {
        format!("{}.sha256", self.release_archive_url(base_url, version))
    }

    pub fn archive_top_dir(self) -> String {
        format!("unbound-player-{}", self.as_str())
    }
}

impl fmt::Display for BuildModule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Targets accepted by `unbound modules install` and `unbound modules remove`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InstallTarget {
    Playback(BuildModule),
    Jdk,
    AndroidSdk,
    AndroidTools,
    AndroidNdk,
}

impl InstallTarget {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "jdk" | "openjdk" | "java" => Ok(Self::Jdk),
            "android-sdk" => Ok(Self::AndroidSdk),
            "android-tools" => Ok(Self::AndroidTools),
            "android-ndk" | "ndk" => Ok(Self::AndroidNdk),
            other => BuildModule::parse(other)
                .map(Self::Playback)
                .map_err(|_| {
                    anyhow!(
                        "unsupported module target '{other}': expected one of linux, windows, macos, android, ios, android-tools, android-sdk, android-ndk, jdk"
                    )
                }),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Playback(m) => m.as_str(),
            Self::Jdk => "jdk",
            Self::AndroidSdk => "android-sdk",
            Self::AndroidTools => "android-tools",
            Self::AndroidNdk => "android-ndk",
        }
    }
}

impl fmt::Display for InstallTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Validates and normalizes a release version string used in cache paths and GitHub Release URLs.
///
/// Strips a single optional leading `v`/`V` when followed by an ASCII digit (e.g. `v6.0.7` -> `6.0.7`),
/// and rejects empty strings, path separators, `..`, leading dots, NUL bytes, or whitespace so
/// `--version` can never escape `<cache>/playback-engines/v1/` or produce malformed URLs.
pub fn normalize_and_validate_version(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    let normalized = match trimmed.as_bytes() {
        [b'v' | b'V', next, ..] if next.is_ascii_digit() => &trimmed[1..],
        _ => trimmed,
    };
    if normalized.is_empty()
        || normalized.starts_with('.')
        || normalized.contains("..")
        || normalized.contains('/')
        || normalized.contains('\\')
        || !normalized
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'))
    {
        bail!(
            "invalid Unbound version '{raw}': expected a single version identifier such as '6.0.7'"
        );
    }
    Ok(normalized.to_string())
}

/// Returns the versioned global cache directory for any PlaybackEngine module:
/// `<cache_root>/playback-engines/v1/<version>/<module>`.
pub fn cache_module_dir(cache_root: &Path, version: &str, module: BuildModule) -> PathBuf {
    cache_root
        .join("playback-engines")
        .join(format!("v{CACHE_FORMAT_VERSION}"))
        .join(version)
        .join(module.as_str())
}

/// Returns the managed toolchains directory: `<cache_root>/toolchains`.
pub fn managed_toolchains_dir(cache_root: &Path) -> PathBuf {
    cache_root.join("toolchains")
}

/// Returns the managed JDK installation directory: `<cache_root>/toolchains/jdk`.
pub fn managed_jdk_dir(cache_root: &Path) -> PathBuf {
    managed_toolchains_dir(cache_root).join("jdk")
}

/// Returns the managed Android SDK directory: `<cache_root>/toolchains/android-sdk`.
pub fn managed_android_sdk_dir(cache_root: &Path) -> PathBuf {
    managed_toolchains_dir(cache_root).join("android-sdk")
}

fn exe_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

fn has_valid_jdk_home(dir: &Path) -> bool {
    let bin = dir.join("bin");
    bin.join(exe_name("java")).is_file()
        && bin.join(exe_name("javac")).is_file()
        && bin.join(exe_name("keytool")).is_file()
}

fn is_system_shim_root(dir: &Path) -> bool {
    matches!(dir.to_str(), Some("/") | Some("/usr") | Some("/usr/local"))
}

/// Derives a real `JAVA_HOME` from a `javac` executable path on `PATH` by canonicalizing symlinks
/// and rejecting system shim roots such as `/usr` (macOS `/usr/bin/javac` stub or Debian symlink).
pub(crate) fn resolve_jdk_home_from_javac(javac: &Path) -> Option<PathBuf> {
    let canonical = fs::canonicalize(javac).ok()?;
    let home = canonical.parent()?.parent()?;
    if is_system_shim_root(home) || !has_valid_jdk_home(home) {
        return None;
    }
    Some(home.to_path_buf())
}

fn probe_macos_java_home() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("/usr/libexec/java_home")
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if raw.is_empty() {
            return None;
        }
        let home = PathBuf::from(raw);
        if has_valid_jdk_home(&home) {
            return Some(home);
        }
    }
    None
}

/// Resolves the actual `JAVA_HOME` inside a managed JDK root (supporting direct layout,
/// macOS `Contents/Home`, and single extracted `jdk-*` subdirectories).
pub fn resolve_managed_jdk_home(jdk_dir: &Path) -> Option<PathBuf> {
    if !jdk_dir.is_dir() {
        return None;
    }
    if has_valid_jdk_home(jdk_dir) {
        return Some(jdk_dir.to_path_buf());
    }
    let mac_home = jdk_dir.join("Contents/Home");
    if has_valid_jdk_home(&mac_home) {
        return Some(mac_home);
    }
    let mut subdirs: Vec<PathBuf> = fs::read_dir(jdk_dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    subdirs.sort();
    for sub in subdirs {
        if has_valid_jdk_home(&sub) {
            return Some(sub);
        }
        let sub_mac = sub.join("Contents/Home");
        if has_valid_jdk_home(&sub_mac) {
            return Some(sub_mac);
        }
    }
    None
}

/// Resolves the managed Android SDK root if `platforms/` and `build-tools/` exist.
pub fn resolve_managed_android_sdk(sdk_dir: &Path) -> Option<PathBuf> {
    if sdk_dir.join("platforms").is_dir() && sdk_dir.join("build-tools").is_dir() {
        Some(sdk_dir.to_path_buf())
    } else {
        None
    }
}

/// JSON metadata written to `unbound-player-android/manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AndroidPlaybackManifest {
    pub platform: String,
    pub version: String,
    pub format: String,
    pub abis: Vec<String>,
}

/// Validated precompiled Android PlaybackEngine template on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AndroidPlaybackTemplate {
    pub version: String,
    pub root: PathBuf,
    pub abis: Vec<AndroidAbi>,
    pub source: TemplateSource,
}

impl AndroidPlaybackTemplate {
    pub fn abi_libunbound_so(&self, abi: AndroidAbi) -> PathBuf {
        self.root
            .join("lib")
            .join(abi.android_name())
            .join("libunbound.so")
    }

    pub fn abi_physx_so(&self, abi: AndroidAbi) -> Option<PathBuf> {
        let p = self
            .root
            .join("lib")
            .join(abi.android_name())
            .join("libunbound_physx.so");
        p.is_file().then_some(p)
    }

    pub fn abi_cpp_shared_so(&self, abi: AndroidAbi) -> Option<PathBuf> {
        let p = self
            .root
            .join("lib")
            .join(abi.android_name())
            .join("libc++_shared.so");
        p.is_file().then_some(p)
    }

    pub fn abi_dotnet_dir(&self, abi: AndroidAbi) -> PathBuf {
        self.root.join("dotnet").join(abi.android_name())
    }

    pub fn supports_all(&self, requested: &[AndroidAbi]) -> bool {
        requested.iter().all(|a| self.abis.contains(a))
    }
}

/// JSON metadata written to `unbound-player-ios/manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IosPlaybackManifest {
    pub platform: String,
    pub version: String,
    pub format: String,
    pub sdks: Vec<String>,
}

/// Validated precompiled iOS PlaybackEngine template on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IosPlaybackTemplate {
    pub version: String,
    pub root: PathBuf,
    pub sdks: Vec<IosSdk>,
    pub managed_dir: PathBuf,
    pub source: TemplateSource,
}

impl IosPlaybackTemplate {
    pub fn sdk_subdir(sdk: IosSdk) -> &'static str {
        match sdk {
            IosSdk::Device => "device",
            IosSdk::Simulator => "simulator",
        }
    }

    pub fn libunbound_ios_a(&self, sdk: IosSdk) -> PathBuf {
        self.root
            .join(Self::sdk_subdir(sdk))
            .join("libunbound_ios.a")
    }

    pub fn libunbound_physx_a(&self, sdk: IosSdk) -> Option<PathBuf> {
        let p = self
            .root
            .join(Self::sdk_subdir(sdk))
            .join("libunbound_physx.a");
        p.is_file().then_some(p)
    }

    pub fn ios_host_csproj(&self) -> PathBuf {
        self.managed_dir
            .join("Unbound.IosHost/Unbound.IosHost.csproj")
    }

    pub fn supports_sdk(&self, sdk: IosSdk) -> bool {
        self.sdks.contains(&sdk)
    }
}

/// Validates an Android PlaybackEngine template directory on disk.
pub fn validate_android_template_dir(
    root: &Path,
    expected_version: Option<&str>,
    required_abis: &[AndroidAbi],
    source: TemplateSource,
) -> Result<AndroidPlaybackTemplate> {
    if !root.is_dir() {
        bail!(
            "Android PlaybackEngine template directory does not exist: {}",
            root.display()
        );
    }

    let manifest_path = root.join("manifest.json");
    let manifest_text = fs::read_to_string(&manifest_path).with_context(|| {
        format!(
            "Android PlaybackEngine template {} is missing manifest.json",
            root.display()
        )
    })?;
    let manifest: AndroidPlaybackManifest =
        serde_json::from_str(&manifest_text).with_context(|| {
            format!(
                "invalid Android PlaybackEngine manifest {}",
                manifest_path.display()
            )
        })?;

    if manifest.format != ANDROID_PLAYBACK_FORMAT {
        bail!(
            "unsupported Android PlaybackEngine format '{}' in {} (expected '{}')",
            manifest.format,
            manifest_path.display(),
            ANDROID_PLAYBACK_FORMAT
        );
    }
    if manifest.platform != "android" {
        bail!(
            "Android PlaybackEngine platform mismatch in {}: found '{}', expected 'android'",
            manifest_path.display(),
            manifest.platform
        );
    }
    if manifest.version.trim().is_empty() {
        bail!(
            "Android PlaybackEngine manifest {} has an empty version",
            manifest_path.display()
        );
    }
    if let Some(expected) = expected_version
        && manifest.version != expected
    {
        bail!(
            "Android PlaybackEngine version mismatch in {}: found '{}', expected '{}'",
            manifest_path.display(),
            manifest.version,
            expected
        );
    }

    let version_path = root.join("VERSION");
    let version_file = fs::read_to_string(&version_path).with_context(|| {
        format!(
            "Android PlaybackEngine template {} is missing VERSION file",
            root.display()
        )
    })?;
    if version_file.trim() != manifest.version {
        bail!(
            "Android PlaybackEngine VERSION ('{}') does not match manifest.json version ('{}') in {}",
            version_file.trim(),
            manifest.version,
            root.display()
        );
    }

    if manifest.abis.is_empty() {
        bail!(
            "Android PlaybackEngine manifest {} lists no ABIs",
            manifest_path.display()
        );
    }

    let mut parsed_abis = Vec::new();
    for raw_abi in &manifest.abis {
        let abi = AndroidAbi::parse(raw_abi)?;
        let abi_name = abi.android_name();
        let lib_so = root.join("lib").join(abi_name).join("libunbound.so");
        if !lib_so.is_file() {
            bail!(
                "Android PlaybackEngine template {} is missing {}",
                root.display(),
                lib_so.display()
            );
        }
        let dotnet_dir = root.join("dotnet").join(abi_name);
        if !dotnet_dir.is_dir() {
            bail!(
                "Android PlaybackEngine template {} is missing dotnet/{abi_name}/",
                root.display()
            );
        }
        for required_file in [
            "libcoreclr.so",
            "Unbound.AndroidHost.dll",
            "UnityEngine.CoreModule.dll",
        ] {
            let path = dotnet_dir.join(required_file);
            if !path.is_file() {
                bail!(
                    "Android PlaybackEngine template {} is missing dotnet/{abi_name}/{required_file}",
                    root.display()
                );
            }
        }
        if !parsed_abis.contains(&abi) {
            parsed_abis.push(abi);
        }
    }

    for &req in required_abis {
        if !parsed_abis.contains(&req) {
            bail!(
                "Android PlaybackEngine template {} does not include requested ABI '{}' (available: {})",
                root.display(),
                req.android_name(),
                manifest.abis.join(", ")
            );
        }
    }

    Ok(AndroidPlaybackTemplate {
        version: manifest.version,
        root: root.to_path_buf(),
        abis: parsed_abis,
        source,
    })
}

/// Validates an iOS PlaybackEngine template directory on disk.
pub fn validate_ios_template_dir(
    root: &Path,
    expected_version: Option<&str>,
    required_sdk: Option<IosSdk>,
    source: TemplateSource,
) -> Result<IosPlaybackTemplate> {
    if !root.is_dir() {
        bail!(
            "iOS PlaybackEngine template directory does not exist: {}",
            root.display()
        );
    }

    let manifest_path = root.join("manifest.json");
    let manifest_text = fs::read_to_string(&manifest_path).with_context(|| {
        format!(
            "iOS PlaybackEngine template {} is missing manifest.json",
            root.display()
        )
    })?;
    let manifest: IosPlaybackManifest =
        serde_json::from_str(&manifest_text).with_context(|| {
            format!(
                "invalid iOS PlaybackEngine manifest {}",
                manifest_path.display()
            )
        })?;

    if manifest.format != IOS_PLAYBACK_FORMAT {
        bail!(
            "unsupported iOS PlaybackEngine format '{}' in {} (expected '{}')",
            manifest.format,
            manifest_path.display(),
            IOS_PLAYBACK_FORMAT
        );
    }
    if manifest.platform != "ios" {
        bail!(
            "iOS PlaybackEngine platform mismatch in {}: found '{}', expected 'ios'",
            manifest_path.display(),
            manifest.platform
        );
    }
    if manifest.version.trim().is_empty() {
        bail!(
            "iOS PlaybackEngine manifest {} has an empty version",
            manifest_path.display()
        );
    }
    if let Some(expected) = expected_version
        && manifest.version != expected
    {
        bail!(
            "iOS PlaybackEngine version mismatch in {}: found '{}', expected '{}'",
            manifest_path.display(),
            manifest.version,
            expected
        );
    }

    let version_path = root.join("VERSION");
    let version_file = fs::read_to_string(&version_path).with_context(|| {
        format!(
            "iOS PlaybackEngine template {} is missing VERSION file",
            root.display()
        )
    })?;
    if version_file.trim() != manifest.version {
        bail!(
            "iOS PlaybackEngine VERSION ('{}') does not match manifest.json version ('{}') in {}",
            version_file.trim(),
            manifest.version,
            root.display()
        );
    }

    if manifest.sdks.is_empty() {
        bail!(
            "iOS PlaybackEngine manifest {} lists no SDKs",
            manifest_path.display()
        );
    }

    let mut parsed_sdks = Vec::new();
    for raw_sdk in &manifest.sdks {
        let sdk = match raw_sdk.trim().to_ascii_lowercase().as_str() {
            "iphoneos" | "device" => IosSdk::Device,
            "iphonesimulator" | "simulator" => IosSdk::Simulator,
            other => bail!(
                "unsupported iOS SDK '{other}' in {} (expected 'iphoneos' or 'iphonesimulator')",
                manifest_path.display()
            ),
        };
        let lib_a = root
            .join(IosPlaybackTemplate::sdk_subdir(sdk))
            .join("libunbound_ios.a");
        if !lib_a.is_file() {
            bail!(
                "iOS PlaybackEngine template {} is missing {}",
                root.display(),
                lib_a.display()
            );
        }
        if !parsed_sdks.contains(&sdk) {
            parsed_sdks.push(sdk);
        }
    }

    if let Some(req) = required_sdk
        && !parsed_sdks.contains(&req)
    {
        bail!(
            "iOS PlaybackEngine template {} does not include requested SDK '{}' (available: {})",
            root.display(),
            req.xcode_sdk_name(),
            manifest.sdks.join(", ")
        );
    }

    let managed_dir = root.join("managed");
    if !managed_dir.is_dir() {
        bail!(
            "iOS PlaybackEngine template {} is missing managed/ directory",
            root.display()
        );
    }
    for rel in [
        "Unbound.IosHost/Unbound.IosHost.csproj",
        "UnityEngine.CoreModule.dll",
        "TrimRoots.xml",
        "BinaryFormatterRd.xml",
    ] {
        let path = managed_dir.join(rel);
        if !path.is_file() {
            bail!(
                "iOS PlaybackEngine template {} is missing managed/{rel}",
                root.display()
            );
        }
    }

    Ok(IosPlaybackTemplate {
        version: manifest.version,
        root: root.to_path_buf(),
        sdks: parsed_sdks,
        managed_dir,
        source,
    })
}

/// Validates any of the 5 PlaybackEngine modules in `root`.
pub fn validate_module_dir(
    module: BuildModule,
    root: &Path,
    expected_version: Option<&str>,
    source: TemplateSource,
) -> Result<String> {
    match module {
        BuildModule::LinuxX86_64 | BuildModule::WindowsX86_64 | BuildModule::MacosArm64 => {
            let platform = module.desktop_platform().unwrap();
            let tpl = validate_template_dir(root, platform, expected_version, source)?;
            Ok(tpl.version)
        }
        BuildModule::Android => {
            let tpl = validate_android_template_dir(root, expected_version, &[], source)?;
            Ok(tpl.version)
        }
        BuildModule::Ios => {
            let tpl = validate_ios_template_dir(root, expected_version, None, source)?;
            Ok(tpl.version)
        }
    }
}

/// Extracts a verified PlaybackEngine archive for any of the 5 modules into `dest_dir`.
pub fn extract_module_archive_safe(
    archive_bytes: &[u8],
    dest_dir: &Path,
    module: BuildModule,
) -> Result<usize> {
    let top = module.archive_top_dir();
    let prefixes = [top.as_str(), "unbound-player"];
    match module.archive_ext() {
        "tar.gz" => extract_tar_gz_with_prefixes(
            archive_bytes,
            dest_dir,
            &prefixes,
            MAX_EXTRACTED_BYTES,
            MAX_ARCHIVE_ENTRIES,
            false,
        ),
        "zip" => extract_zip_with_prefixes(
            archive_bytes,
            dest_dir,
            &prefixes,
            MAX_EXTRACTED_BYTES,
            MAX_ARCHIVE_ENTRIES,
        ),
        other => bail!("unsupported archive extension '{other}'"),
    }
}

/// Options for resolving a mobile PlaybackEngine module.
#[derive(Debug, Clone)]
pub struct MobileResolveOptions {
    pub version: String,
    pub override_dir: Option<PathBuf>,
    pub release_base_url: String,
}

impl Default for MobileResolveOptions {
    fn default() -> Self {
        Self {
            version: env!("CARGO_PKG_VERSION").to_string(),
            override_dir: None,
            release_base_url: DEFAULT_RELEASE_BASE_URL.to_string(),
        }
    }
}

/// Injectable environment hooks for offline unit testing of mobile module resolution and installation.
pub struct ModuleResolveEnv<'a> {
    pub env_override_dir: Option<PathBuf>,
    pub current_exe: Option<PathBuf>,
    pub cache_root: PathBuf,
    pub has_local_source_checkout: bool,
    pub offline: bool,
    pub accept_download: bool,
    pub interactive: bool,
    pub prompt: &'a mut dyn FnMut(&str) -> io::Result<String>,
    /// Downloads `(url, max_bytes)` -> raw bytes.
    pub fetch_bytes: &'a mut dyn FnMut(&str, u64) -> Result<Vec<u8>>,
}

fn live_fetch_bytes(url: &str, limit: u64) -> Result<Vec<u8>> {
    unbound_project::net::get(url, |mut response| {
        let mut buf = Vec::new();
        let reader = response.body_mut().as_reader();
        let mut limited = reader.take(limit.saturating_add(1));
        limited.read_to_end(&mut buf)?;
        if buf.len() as u64 > limit {
            bail!("{url}: response exceeded limit of {limit} bytes");
        }
        Ok(buf)
    })
    .with_context(|| format!("downloading {url}"))
}

fn env_flag_enabled(var: &str) -> bool {
    std::env::var_os(var).is_some_and(|v| !v.is_empty() && v != "0")
}

/// Returns true when the current process is running inside a local Unbound source checkout
/// containing `crates/unbound-android/Cargo.toml` (or `crates/unbound-ios/Cargo.toml`).
pub fn has_local_source_checkout(crate_name: &str) -> bool {
    let rel = format!("crates/{crate_name}/Cargo.toml");
    for var in ["UNBOUND_WORKSPACE_ROOT", "UNBOUND_REPO_ROOT"] {
        if let Some(explicit) = std::env::var_os(var).filter(|v| !v.is_empty())
            && PathBuf::from(explicit).join(&rel).is_file()
        {
            return true;
        }
    }
    // Check current working directory and executable ancestors (never rely solely on compile-time
    // `CARGO_MANIFEST_DIR` because an installed release binary copied onto a build machine or a
    // dev machine must detect whether *this* invocation is in a checkout, not where CI built it).
    if let Ok(cwd) = std::env::current_dir()
        && cwd.join(&rel).is_file()
    {
        return true;
    }
    if let Ok(exe) = std::env::current_exe() {
        let resolved = unbound_project::canonical(&exe).unwrap_or(exe);
        for ancestor in resolved.ancestors() {
            if ancestor.join(&rel).is_file() {
                return true;
            }
        }
    }
    false
}

fn adjacent_module_candidates(current_exe: Option<&Path>, module: BuildModule) -> Vec<PathBuf> {
    let Some(exe) = current_exe else {
        return Vec::new();
    };
    let Some(exe_dir) = exe.parent() else {
        return Vec::new();
    };
    vec![
        exe_dir.join("playback-engines").join(module.as_str()),
        exe_dir.join("../playback-engines").join(module.as_str()),
        exe_dir
            .join("../Resources/playback-engines")
            .join(module.as_str()),
    ]
}

fn decide_module_download(
    module: BuildModule,
    version: &str,
    url: &str,
    dest: &Path,
    accepted: bool,
    interactive: bool,
    ask: impl FnOnce(&str) -> io::Result<String>,
) -> Result<()> {
    if accepted {
        return Ok(());
    }
    let instead = format!(
        "run `unbound modules install {module}`, pass --playback-engine <dir>, set \
         {PLAYBACK_ENGINES_ENV}, or set {ACCEPT_PLAYBACK_DOWNLOAD_ENV}=1 to download automatically"
    );
    if !interactive {
        bail!(
            "Unbound {version} {module} playback engine is not installed, and downloading {url} \
             needs your consent, which cannot be asked without a terminal: {instead}"
        );
    }
    let question = format!(
        "Unbound {version} {module} playback engine is not installed. Download {url} into {}?",
        dest.display()
    );
    let answer = ask(&question).context("reading download confirmation")?;
    if matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        Ok(())
    } else {
        bail!("declined downloading {module} playback engine: {instead}")
    }
}

/// Downloads, SHA-256 verifies, safely extracts, validates, and atomically publishes a
/// PlaybackEngine module into `dest_dir` (writing `.complete`).
///
/// When `force_reinstall` is `false` (on-demand resolution), re-checks `.complete` after
/// acquiring `.lock-<module>` so concurrent builds on a cold cache reuse the peer's download
/// instead of deleting `dest_dir` while it is in use.
pub fn download_and_install_module_into<F>(
    module: BuildModule,
    version: &str,
    release_base_url: &str,
    dest_dir: &Path,
    force_reinstall: bool,
    fetch_bytes: &mut dyn FnMut(&str, u64) -> Result<Vec<u8>>,
    mut on_progress: F,
) -> Result<PathBuf>
where
    F: FnMut(&ModuleProgressEvent),
{
    let version = normalize_and_validate_version(version)?;
    let archive_url = module.release_archive_url(release_base_url, &version);
    let sha256_url = module.release_sha256_url(release_base_url, &version);

    let parent = dest_dir
        .parent()
        .context("module install directory has no parent")?;
    fs::create_dir_all(parent)?;

    let lock_path = parent.join(format!(".lock-{}", module.as_str()));
    let lock = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .with_context(|| format!("opening lock {}", lock_path.display()))?;
    lock.lock()
        .with_context(|| format!("locking {}", lock_path.display()))?;

    if !force_reinstall
        && dest_dir.join(".complete").is_file()
        && validate_module_dir(
            module,
            dest_dir,
            Some(&version),
            TemplateSource::GlobalCache,
        )
        .is_ok()
    {
        return Ok(dest_dir.to_path_buf());
    }

    on_progress(&ModuleProgressEvent::stage(
        "progress",
        module.as_str(),
        "verify",
        format!("Fetching SHA-256 checksum from {sha256_url}"),
    ));
    let sha_bytes = fetch_bytes(&sha256_url, MAX_SHA256_FILE_BYTES)
        .with_context(|| format!("fetching SHA-256 checksum from {sha256_url}"))?;
    let sha_text =
        String::from_utf8(sha_bytes).with_context(|| format!("{sha256_url} is not valid UTF-8"))?;
    let expected_sha = parse_sha256_sidecar(&sha_text, &module.archive_filename())
        .with_context(|| format!("parsing {sha256_url}"))?;

    on_progress(&ModuleProgressEvent::stage(
        "progress",
        module.as_str(),
        "download",
        format!(
            "Downloading {} from {archive_url}",
            module.archive_filename()
        ),
    ));
    tracing::info!("downloading Unbound {version} playback engine for {module} from {archive_url}");
    let archive_bytes = fetch_bytes(&archive_url, MAX_ARCHIVE_BYTES)
        .with_context(|| format!("fetching playback engine archive from {archive_url}"))?;

    on_progress(&ModuleProgressEvent::bytes(
        "progress",
        module.as_str(),
        "verify",
        archive_bytes.len() as u64,
        Some(archive_bytes.len() as u64),
        format!("Verifying SHA-256 for {}", module.archive_filename()),
    ));
    verify_sha256(&archive_bytes, &expected_sha, &archive_url)?;

    static UNPACK_SEQ: AtomicU64 = AtomicU64::new(0);
    let temp = parent.join(format!(
        ".unpacking-{}-{}-{}",
        module.as_str(),
        std::process::id(),
        UNPACK_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    if temp.exists() {
        fs::remove_dir_all(&temp)?;
    }

    on_progress(&ModuleProgressEvent::stage(
        "progress",
        module.as_str(),
        "extract",
        format!(
            "Extracting {} into {}",
            module.archive_filename(),
            dest_dir.display()
        ),
    ));

    let unpack_result = (|| -> Result<()> {
        extract_module_archive_safe(&archive_bytes, &temp, module)
            .with_context(|| format!("extracting {archive_url}"))?;
        validate_module_dir(module, &temp, Some(&version), TemplateSource::Downloaded)
            .with_context(|| format!("validating extracted archive from {archive_url}"))?;
        fs::write(temp.join(".complete"), b"")?;
        Ok(())
    })();

    if let Err(e) = unpack_result {
        let _ = fs::remove_dir_all(&temp);
        return Err(e);
    }

    if dest_dir.exists() {
        fs::remove_dir_all(dest_dir)?;
    }
    if let Err(e) = fs::rename(&temp, dest_dir) {
        let _ = fs::remove_dir_all(&temp);
        return Err(e)
            .with_context(|| format!("publishing {module} module to {}", dest_dir.display()));
    }

    Ok(dest_dir.to_path_buf())
}

/// Resolves a precompiled Android PlaybackEngine template using the live process environment.
///
/// Returns `Ok(None)` ONLY when running inside a local Unbound source checkout without an
/// installed precompiled template (allowing the caller to fall back to `cargo build` / `dotnet publish`),
/// or when `UNBOUND_FORCE_LOCAL_ANDROID_BUILD=1` is set inside a source checkout.
/// Outside a source checkout, downloads on demand (with consent & SHA-256 verification) or returns
/// a clear error guiding the user to `unbound modules install android`.
pub fn resolve_android_playback_engine(
    options: &MobileResolveOptions,
    required_abis: &[AndroidAbi],
) -> Result<Option<AndroidPlaybackTemplate>> {
    let has_checkout = has_local_source_checkout("unbound-android");
    if options.override_dir.is_none()
        && has_checkout
        && env_flag_enabled(FORCE_LOCAL_ANDROID_BUILD_ENV)
    {
        return Ok(None);
    }
    let env_override_dir = std::env::var_os(PLAYBACK_ENGINES_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let current_exe = std::env::current_exe()
        .ok()
        .map(|p| unbound_project::canonical(&p).unwrap_or(p));
    let offline = std::env::var_os(OFFLINE_ENV).is_some();
    let accept_download = env_flag_enabled(ACCEPT_PLAYBACK_DOWNLOAD_ENV);
    let interactive = io::stdin().is_terminal() && io::stderr().is_terminal();

    let mut prompt = prompt_stderr_stdin;
    let mut fetch_bytes = live_fetch_bytes;
    let mut env = ModuleResolveEnv {
        env_override_dir,
        current_exe,
        cache_root: unbound_project::cache_root(),
        has_local_source_checkout: has_checkout,
        offline,
        accept_download,
        interactive,
        prompt: &mut prompt,
        fetch_bytes: &mut fetch_bytes,
    };
    resolve_android_playback_engine_with(options, required_abis, &mut env)
}

/// Resolves a precompiled Android PlaybackEngine template with injectable environment hooks.
pub fn resolve_android_playback_engine_with(
    options: &MobileResolveOptions,
    required_abis: &[AndroidAbi],
    env: &mut ModuleResolveEnv<'_>,
) -> Result<Option<AndroidPlaybackTemplate>> {
    let version = normalize_and_validate_version(&options.version)?;
    let version = version.as_str();

    // 1. Explicit override: `--playback-engine <dir>` takes precedence over `UNBOUND_PLAYBACK_ENGINES`.
    if let Some(override_dir) = options
        .override_dir
        .as_deref()
        .or(env.env_override_dir.as_deref())
    {
        let sub = override_dir.join(BuildModule::Android.as_str());
        let candidate = if sub.is_dir() {
            sub
        } else {
            override_dir.to_path_buf()
        };
        let tpl = validate_android_template_dir(
            &candidate,
            None,
            required_abis,
            TemplateSource::ExplicitOverride,
        )
        .with_context(|| {
            format!(
                "explicit playback engine override '{}' is not a valid Android template",
                override_dir.display()
            )
        })?;
        return Ok(Some(tpl));
    }

    // 2. Adjacent installed template next to `current_exe()`.
    for candidate in adjacent_module_candidates(env.current_exe.as_deref(), BuildModule::Android) {
        if candidate.is_dir() {
            match validate_android_template_dir(
                &candidate,
                Some(version),
                required_abis,
                TemplateSource::InstalledAdjacent,
            ) {
                Ok(tpl) => return Ok(Some(tpl)),
                Err(e) => {
                    tracing::debug!(
                        "skipping adjacent Android playback engine candidate {}: {e:#}",
                        candidate.display()
                    );
                }
            }
        }
    }

    // 3. Global cache: `<cache>/unbound/playback-engines/v1/<version>/android/`.
    let cached_root = cache_module_dir(&env.cache_root, version, BuildModule::Android);
    if cached_root.join(".complete").is_file() {
        let tpl = validate_android_template_dir(
            &cached_root,
            Some(version),
            required_abis,
            TemplateSource::GlobalCache,
        )
        .with_context(|| {
            if env.has_local_source_checkout {
                format!(
                    "cached Android playback engine at {} is invalid or missing requested ABI(s); \
                     run `unbound modules remove android && unbound modules install android` to reinstall, \
                     or set {FORCE_LOCAL_ANDROID_BUILD_ENV}=1 to compile locally",
                    cached_root.display()
                )
            } else {
                format!(
                    "cached Android playback engine at {} is invalid or missing requested ABI(s); \
                     run `unbound modules remove android && unbound modules install android` to reinstall",
                    cached_root.display()
                )
            }
        })?;
        return Ok(Some(tpl));
    }

    // 4. Dev fallback ONLY inside a local Unbound source checkout.
    if env.has_local_source_checkout {
        return Ok(None);
    }

    // 5. On-demand download from GitHub Releases (outside a source checkout).
    let archive_url = BuildModule::Android.release_archive_url(&options.release_base_url, version);
    if env.offline {
        bail!(
            "Unbound {version} Android playback engine is not installed ({} is missing) and \
             {OFFLINE_ENV} forbids downloading {archive_url}; run `unbound modules install android` \
             when online, or pass --playback-engine <dir> / {PLAYBACK_ENGINES_ENV}",
            cached_root.display()
        );
    }

    decide_module_download(
        BuildModule::Android,
        version,
        &archive_url,
        &cached_root,
        env.accept_download,
        env.interactive,
        |q| (env.prompt)(q),
    )?;

    download_and_install_module_into(
        BuildModule::Android,
        version,
        &options.release_base_url,
        &cached_root,
        false,
        env.fetch_bytes,
        |_| {},
    )?;

    let tpl = validate_android_template_dir(
        &cached_root,
        Some(version),
        required_abis,
        TemplateSource::Downloaded,
    )?;
    Ok(Some(tpl))
}

/// Resolves a precompiled iOS PlaybackEngine template using the live process environment.
///
/// Returns `Ok(None)` ONLY inside a local Unbound source checkout when no precompiled template
/// is installed (or when `UNBOUND_FORCE_LOCAL_IOS_BUILD=1` is set).
pub fn resolve_ios_playback_engine(
    options: &MobileResolveOptions,
    required_sdk: IosSdk,
) -> Result<Option<IosPlaybackTemplate>> {
    let has_checkout = has_local_source_checkout("unbound-ios");
    if options.override_dir.is_none() && has_checkout && env_flag_enabled(FORCE_LOCAL_IOS_BUILD_ENV)
    {
        return Ok(None);
    }
    let env_override_dir = std::env::var_os(PLAYBACK_ENGINES_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let current_exe = std::env::current_exe()
        .ok()
        .map(|p| unbound_project::canonical(&p).unwrap_or(p));
    let offline = std::env::var_os(OFFLINE_ENV).is_some();
    let accept_download = env_flag_enabled(ACCEPT_PLAYBACK_DOWNLOAD_ENV);
    let interactive = io::stdin().is_terminal() && io::stderr().is_terminal();

    let mut prompt = prompt_stderr_stdin;
    let mut fetch_bytes = live_fetch_bytes;
    let mut env = ModuleResolveEnv {
        env_override_dir,
        current_exe,
        cache_root: unbound_project::cache_root(),
        has_local_source_checkout: has_checkout,
        offline,
        accept_download,
        interactive,
        prompt: &mut prompt,
        fetch_bytes: &mut fetch_bytes,
    };
    resolve_ios_playback_engine_with(options, required_sdk, &mut env)
}

/// Resolves a precompiled iOS PlaybackEngine template with injectable environment hooks.
pub fn resolve_ios_playback_engine_with(
    options: &MobileResolveOptions,
    required_sdk: IosSdk,
    env: &mut ModuleResolveEnv<'_>,
) -> Result<Option<IosPlaybackTemplate>> {
    let version = normalize_and_validate_version(&options.version)?;
    let version = version.as_str();

    // 1. Explicit override.
    if let Some(override_dir) = options
        .override_dir
        .as_deref()
        .or(env.env_override_dir.as_deref())
    {
        let sub = override_dir.join(BuildModule::Ios.as_str());
        let candidate = if sub.is_dir() {
            sub
        } else {
            override_dir.to_path_buf()
        };
        let tpl = validate_ios_template_dir(
            &candidate,
            None,
            Some(required_sdk),
            TemplateSource::ExplicitOverride,
        )
        .with_context(|| {
            format!(
                "explicit playback engine override '{}' is not a valid iOS template",
                override_dir.display()
            )
        })?;
        return Ok(Some(tpl));
    }

    // 2. Adjacent installed template.
    for candidate in adjacent_module_candidates(env.current_exe.as_deref(), BuildModule::Ios) {
        if candidate.is_dir() {
            match validate_ios_template_dir(
                &candidate,
                Some(version),
                Some(required_sdk),
                TemplateSource::InstalledAdjacent,
            ) {
                Ok(tpl) => return Ok(Some(tpl)),
                Err(e) => {
                    tracing::debug!(
                        "skipping adjacent iOS playback engine candidate {}: {e:#}",
                        candidate.display()
                    );
                }
            }
        }
    }

    // 3. Global cache.
    let cached_root = cache_module_dir(&env.cache_root, version, BuildModule::Ios);
    if cached_root.join(".complete").is_file() {
        let tpl = validate_ios_template_dir(
            &cached_root,
            Some(version),
            Some(required_sdk),
            TemplateSource::GlobalCache,
        )
        .with_context(|| {
            format!(
                "cached iOS playback engine at {} is invalid; \
                 run `unbound modules remove ios && unbound modules install ios` to reinstall",
                cached_root.display()
            )
        })?;
        return Ok(Some(tpl));
    }

    // 4. Dev fallback ONLY inside a local Unbound source checkout.
    if env.has_local_source_checkout {
        return Ok(None);
    }

    // 5. On-demand download from GitHub Releases.
    let archive_url = BuildModule::Ios.release_archive_url(&options.release_base_url, version);
    if env.offline {
        bail!(
            "Unbound {version} iOS playback engine is not installed ({} is missing) and \
             {OFFLINE_ENV} forbids downloading {archive_url}; run `unbound modules install ios` \
             when online, or pass --playback-engine <dir> / {PLAYBACK_ENGINES_ENV}",
            cached_root.display()
        );
    }

    decide_module_download(
        BuildModule::Ios,
        version,
        &archive_url,
        &cached_root,
        env.accept_download,
        env.interactive,
        |q| (env.prompt)(q),
    )?;

    download_and_install_module_into(
        BuildModule::Ios,
        version,
        &options.release_base_url,
        &cached_root,
        false,
        env.fetch_bytes,
        |_| {},
    )?;

    let tpl = validate_ios_template_dir(
        &cached_root,
        Some(version),
        Some(required_sdk),
        TemplateSource::Downloaded,
    )?;
    Ok(Some(tpl))
}

// =============================================================================
// Status Reporting (`unbound modules list [--json]`)
// =============================================================================

/// Machine-readable status for a single PlaybackEngine module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleStatus {
    pub id: String,
    pub display_name: String,
    pub version: String,
    pub installed: bool,
    pub source: Option<String>,
    pub path: Option<PathBuf>,
    pub archive_filename: String,
    pub archive_url: String,
    pub archive_size: Option<u64>,
}

/// Machine-readable status for an external build toolchain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolchainStatus {
    pub id: String,
    pub display_name: String,
    pub installed: bool,
    pub managed: bool,
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    pub license_required: bool,
    pub install_hint: String,
}

/// Full report returned by `unbound modules list --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModulesStatusReport {
    pub version: String,
    pub modules: Vec<ModuleStatus>,
    pub toolchains: Vec<ToolchainStatus>,
}

fn dir_disk_size(root: &Path) -> u64 {
    walkdir::WalkDir::new(root)
        .into_iter()
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

fn probe_module_status(
    module: BuildModule,
    version: &str,
    release_base_url: &str,
    env_override: Option<&Path>,
    current_exe: Option<&Path>,
    cache_root: &Path,
) -> ModuleStatus {
    let archive_filename = module.archive_filename();
    let archive_url = module.release_archive_url(release_base_url, version);

    // 1. Explicit env override (`UNBOUND_PLAYBACK_ENGINES`).
    if let Some(ov) = env_override {
        let sub = ov.join(module.as_str());
        let candidate = if sub.is_dir() { sub } else { ov.to_path_buf() };
        if let Ok(found_ver) =
            validate_module_dir(module, &candidate, None, TemplateSource::ExplicitOverride)
        {
            return ModuleStatus {
                id: module.as_str().to_string(),
                display_name: module.display_name().to_string(),
                version: found_ver,
                installed: true,
                source: Some("override".to_string()),
                archive_size: Some(dir_disk_size(&candidate)),
                path: Some(candidate),
                archive_filename,
                archive_url,
            };
        }
    }

    // 2. Adjacent to `current_exe()`.
    for candidate in adjacent_module_candidates(current_exe, module) {
        if candidate.is_dir()
            && let Ok(found_ver) = validate_module_dir(
                module,
                &candidate,
                Some(version),
                TemplateSource::InstalledAdjacent,
            )
        {
            return ModuleStatus {
                id: module.as_str().to_string(),
                display_name: module.display_name().to_string(),
                version: found_ver,
                installed: true,
                source: Some("adjacent".to_string()),
                archive_size: Some(dir_disk_size(&candidate)),
                path: Some(candidate),
                archive_filename,
                archive_url,
            };
        }
    }

    // 3. Global versioned cache.
    let cached = cache_module_dir(cache_root, version, module);
    if cached.join(".complete").is_file()
        && let Ok(found_ver) =
            validate_module_dir(module, &cached, Some(version), TemplateSource::GlobalCache)
    {
        return ModuleStatus {
            id: module.as_str().to_string(),
            display_name: module.display_name().to_string(),
            version: found_ver,
            installed: true,
            source: Some("cache".to_string()),
            archive_size: Some(dir_disk_size(&cached)),
            path: Some(cached),
            archive_filename,
            archive_url,
        };
    }

    ModuleStatus {
        id: module.as_str().to_string(),
        display_name: module.display_name().to_string(),
        version: version.to_string(),
        installed: false,
        source: None,
        path: None,
        archive_filename,
        archive_url,
        archive_size: None,
    }
}

/// Inspects all 5 PlaybackEngine modules and external build toolchains on the local machine.
pub fn inspect_modules_and_toolchains(version: &str) -> ModulesStatusReport {
    let cache_root = unbound_project::cache_root();
    let env_override = std::env::var_os(PLAYBACK_ENGINES_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let current_exe = std::env::current_exe()
        .ok()
        .map(|p| unbound_project::canonical(&p).unwrap_or(p));
    inspect_modules_and_toolchains_in(
        version,
        DEFAULT_RELEASE_BASE_URL,
        env_override.as_deref(),
        current_exe.as_deref(),
        &cache_root,
    )
}

pub fn inspect_modules_and_toolchains_in(
    version: &str,
    release_base_url: &str,
    env_override: Option<&Path>,
    current_exe: Option<&Path>,
    cache_root: &Path,
) -> ModulesStatusReport {
    let modules = BuildModule::ALL
        .iter()
        .map(|&m| {
            probe_module_status(
                m,
                version,
                release_base_url,
                env_override,
                current_exe,
                cache_root,
            )
        })
        .collect();

    let toolchains = probe_external_toolchains(cache_root);

    ModulesStatusReport {
        version: version.to_string(),
        modules,
        toolchains,
    }
}

fn probe_external_toolchains(cache_root: &Path) -> Vec<ToolchainStatus> {
    let managed_jdk_root = managed_jdk_dir(cache_root);
    let managed_sdk_root = managed_android_sdk_dir(cache_root);

    // 1. JDK
    let jdk_info = crate::build_android::discover_jdk_in(cache_root).ok();
    let jdk_resolved = jdk_info.and_then(|(home, _java, javac, _keytool)| {
        let path = home
            .or_else(|| resolve_jdk_home_from_javac(&javac))
            .or_else(probe_macos_java_home)?;
        Some((path, javac))
    });
    let jdk_status = match jdk_resolved {
        Some((path, javac)) => {
            let managed = path.starts_with(&managed_jdk_root);
            let ver = probe_command_first_line(&javac, &["-version"]);
            ToolchainStatus {
                id: "jdk".to_string(),
                display_name: "OpenJDK (17+)".to_string(),
                installed: true,
                managed,
                path: Some(path),
                version: ver,
                license_required: false,
                install_hint: "unbound modules install jdk".to_string(),
            }
        }
        None => ToolchainStatus {
            id: "jdk".to_string(),
            display_name: "OpenJDK (17+)".to_string(),
            installed: false,
            managed: false,
            path: None,
            version: None,
            license_required: false,
            install_hint: "unbound modules install jdk".to_string(),
        },
    };

    // 2. Android SDK & 3. Android NDK
    let android_sdk = crate::build_android::find_android_sdk_in(cache_root);
    let usable_android_sdk = android_sdk.as_deref().and_then(|sdk_root| {
        crate::build_android::probe_android_sdk_api(sdk_root, 24)
            .map(|api| (sdk_root.to_path_buf(), api))
    });
    let sdk_status = match &usable_android_sdk {
        Some((sdk_root, api)) => {
            let managed = sdk_root.starts_with(&managed_sdk_root);
            ToolchainStatus {
                id: "android-sdk".to_string(),
                display_name: "Android SDK".to_string(),
                installed: true,
                managed,
                path: Some(sdk_root.clone()),
                version: Some(format!("android-{api}")),
                license_required: true,
                install_hint: "unbound modules install android-tools --accept-android-license"
                    .to_string(),
            }
        }
        None => ToolchainStatus {
            id: "android-sdk".to_string(),
            display_name: "Android SDK".to_string(),
            installed: false,
            managed: false,
            path: None,
            version: None,
            license_required: true,
            install_hint: "unbound modules install android-tools --accept-android-license"
                .to_string(),
        },
    };

    let android_ndk = crate::build_android::find_android_ndk_in(android_sdk.as_deref(), cache_root);
    let ndk_status = match android_ndk {
        Some(ndk_root) => {
            let managed = ndk_root.starts_with(&managed_sdk_root);
            let ver = ndk_root
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_string);
            ToolchainStatus {
                id: "android-ndk".to_string(),
                display_name: "Android NDK (optional, for native C/C++ plugins)".to_string(),
                installed: true,
                managed,
                path: Some(ndk_root),
                version: ver,
                license_required: true,
                install_hint: "unbound modules install android-ndk --accept-android-license"
                    .to_string(),
            }
        }
        None => ToolchainStatus {
            id: "android-ndk".to_string(),
            display_name: "Android NDK (optional, for native C/C++ plugins)".to_string(),
            installed: false,
            managed: false,
            path: None,
            version: None,
            license_required: true,
            install_hint: "unbound modules install android-ndk --accept-android-license"
                .to_string(),
        },
    };

    // 4. Xcode (macOS only)
    let xcode_status = if cfg!(target_os = "macos") {
        match IosToolchain::discover(IosSdk::Device)
            .or_else(|_| IosToolchain::discover(IosSdk::Simulator))
        {
            Ok(tc) => ToolchainStatus {
                id: "xcode".to_string(),
                display_name: "Xcode (iOS SDK)".to_string(),
                installed: true,
                managed: false,
                path: Some(tc.sdk_path),
                version: Some(tc.xcode_version),
                license_required: false,
                install_hint:
                    "Install Xcode from the Mac App Store and run `xcode-select --install`"
                        .to_string(),
            },
            Err(_) => ToolchainStatus {
                id: "xcode".to_string(),
                display_name: "Xcode (iOS SDK)".to_string(),
                installed: false,
                managed: false,
                path: None,
                version: None,
                license_required: false,
                install_hint:
                    "Install Xcode from the Mac App Store and run `xcode-select --install`"
                        .to_string(),
            },
        }
    } else {
        ToolchainStatus {
            id: "xcode".to_string(),
            display_name: "Xcode (iOS SDK, macOS only)".to_string(),
            installed: false,
            managed: false,
            path: None,
            version: None,
            license_required: false,
            install_hint:
                "Requires macOS with Xcode; use `unbound build ios --export-xcode` on this OS"
                    .to_string(),
        }
    };

    // 5. CocoaPods (macOS only)
    let cocoapods_status = if cfg!(target_os = "macos") {
        match crate::build_ios_assets::find_pod_executable() {
            Some(pod_bin) => {
                let ver = probe_command_first_line(&pod_bin, &["--version"]);
                ToolchainStatus {
                    id: "cocoapods".to_string(),
                    display_name: "CocoaPods".to_string(),
                    installed: true,
                    managed: false,
                    path: Some(pod_bin),
                    version: ver,
                    license_required: false,
                    install_hint: "brew install cocoapods".to_string(),
                }
            }
            None => ToolchainStatus {
                id: "cocoapods".to_string(),
                display_name: "CocoaPods".to_string(),
                installed: false,
                managed: false,
                path: None,
                version: None,
                license_required: false,
                install_hint: "brew install cocoapods".to_string(),
            },
        }
    } else {
        ToolchainStatus {
            id: "cocoapods".to_string(),
            display_name: "CocoaPods (macOS only)".to_string(),
            installed: false,
            managed: false,
            path: None,
            version: None,
            license_required: false,
            install_hint: "Install on macOS via `brew install cocoapods`".to_string(),
        }
    };

    vec![
        jdk_status,
        sdk_status,
        ndk_status,
        xcode_status,
        cocoapods_status,
    ]
}

fn probe_command_first_line(bin: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new(bin).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let line = stdout
        .lines()
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(l) = line {
        return Some(l.to_string());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    stderr
        .lines()
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

// =============================================================================
// Progress Events (Hub-friendly CLI streaming contract)
// =============================================================================

/// Line-buffered progress event emitted during `unbound modules install` / `remove`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleProgressEvent {
    pub event: String,
    pub target: String,
    pub stage: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes_downloaded: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
}

impl ModuleProgressEvent {
    pub fn stage(event: &str, target: &str, stage: &str, message: impl Into<String>) -> Self {
        Self {
            event: event.to_string(),
            target: target.to_string(),
            stage: stage.to_string(),
            message: message.into(),
            path: None,
            bytes_downloaded: None,
            total_bytes: None,
        }
    }

    pub fn bytes(
        event: &str,
        target: &str,
        stage: &str,
        bytes_downloaded: u64,
        total_bytes: Option<u64>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            event: event.to_string(),
            target: target.to_string(),
            stage: stage.to_string(),
            message: message.into(),
            path: None,
            bytes_downloaded: Some(bytes_downloaded),
            total_bytes,
        }
    }

    pub fn done(target: &str, stage: &str, path: PathBuf, message: impl Into<String>) -> Self {
        Self {
            event: "done".to_string(),
            target: target.to_string(),
            stage: stage.to_string(),
            message: message.into(),
            path: Some(path),
            bytes_downloaded: None,
            total_bytes: None,
        }
    }
}

/// Emits line-buffered human or NDJSON progress updates to stdout.
pub fn emit_progress(event: &ModuleProgressEvent, json_progress: bool) {
    let mut stdout = io::stdout().lock();
    if json_progress {
        if let Ok(line) = serde_json::to_string(event) {
            let _ = writeln!(stdout, "{line}");
        }
    } else {
        let _ = writeln!(stdout, "[{}] {}", event.target, event.message);
    }
    let _ = stdout.flush();
}

// =============================================================================
// External Toolchain Installers: Adoptium JDK 17 LTS & Google Android SDK
// =============================================================================

/// Maps `(std::env::consts::OS, std::env::consts::ARCH)` to Adoptium API `(os, architecture)`.
pub fn adoptium_os_arch(os: &str, arch: &str) -> Result<(&'static str, &'static str)> {
    match (os, arch) {
        ("linux", "x86_64") => Ok(("linux", "x64")),
        ("linux", "aarch64") => Ok(("linux", "aarch64")),
        ("macos", "aarch64") => Ok(("mac", "aarch64")),
        ("macos", "x86_64") => Ok(("mac", "x64")),
        ("windows", "x86_64") => Ok(("windows", "x64")),
        ("windows", "aarch64") => Ok(("windows", "aarch64")),
        _ => bail!("unsupported host platform ({os}/{arch}) for automatic OpenJDK 17 download"),
    }
}

/// Parsed Adoptium JDK 17 release metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdoptiumJdkAsset {
    pub version: String,
    pub package_name: String,
    pub download_url: String,
    pub sha256: String,
    pub size: Option<u64>,
}

/// Builds the Adoptium v3 metadata URL for Eclipse Temurin 17 LTS on `(os, arch)`.
pub fn adoptium_metadata_url(base_url: &str, os: &str, arch: &str) -> Result<String> {
    let (ad_os, ad_arch) = adoptium_os_arch(os, arch)?;
    let base = base_url.trim_end_matches('/');
    Ok(format!(
        "{base}?architecture={ad_arch}&image_type=jdk&os={ad_os}&vendor=eclipse"
    ))
}

/// Parses the JSON array returned by Adoptium `/v3/assets/latest/17/hotspot?...`.
pub fn parse_adoptium_metadata(json_text: &str) -> Result<AdoptiumJdkAsset> {
    let value: serde_json::Value =
        serde_json::from_str(json_text).context("parsing Adoptium JDK metadata JSON")?;
    let arr = value
        .as_array()
        .ok_or_else(|| anyhow!("Adoptium JDK metadata response is not a JSON array"))?;
    let first = arr
        .first()
        .ok_or_else(|| anyhow!("Adoptium JDK metadata returned no matching JDK 17 releases"))?;
    let package = first
        .pointer("/binary/package")
        .ok_or_else(|| anyhow!("Adoptium metadata missing binary.package"))?;
    let download_url = package
        .get("link")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("Adoptium metadata missing binary.package.link"))?
        .to_string();
    let sha256 = package
        .get("checksum")
        .and_then(|v| v.as_str())
        .filter(|s| s.len() == 64)
        .ok_or_else(|| {
            anyhow!("Adoptium metadata missing 64-char SHA-256 binary.package.checksum")
        })?
        .to_ascii_lowercase();
    let package_name = package
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("OpenJDK17.tar.gz")
        .to_string();
    let size = package.get("size").and_then(|v| v.as_u64());
    let version = first
        .pointer("/version/semver")
        .or_else(|| first.pointer("/version/openjdk_version"))
        .and_then(|v| v.as_str())
        .unwrap_or("17")
        .to_string();
    Ok(AdoptiumJdkAsset {
        version,
        package_name,
        download_url,
        sha256,
        size,
    })
}

/// Parsed Google Android `cmdline-tools;latest` entry from `repository2-3.xml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AndroidCmdlineToolsAsset {
    pub archive_filename: String,
    pub download_url: String,
    pub checksum_type: String,
    pub checksum_hex: String,
    pub size: Option<u64>,
}

/// Maps `std::env::consts::OS` to Google `repository2-3.xml` `<host-os>` value.
pub fn google_repo_host_os(os: &str) -> Result<&'static str> {
    match os {
        "linux" => Ok("linux"),
        "macos" => Ok("macosx"),
        "windows" => Ok("windows"),
        other => bail!("unsupported host OS '{other}' for Android SDK command-line tools"),
    }
}

/// Parses Google's `repository2-3.xml` to locate the exact `cmdline-tools;latest` archive URL
/// and checksum for `host_os` (`"linux"`, `"macos"`, or `"windows"`).
pub fn parse_google_cmdline_tools_xml(
    xml: &str,
    host_os: &str,
    repo_base_url: &str,
) -> Result<AndroidCmdlineToolsAsset> {
    let target_os = google_repo_host_os(host_os)?;
    let clean = strip_xml_comments(xml);
    for pkg in extract_xml_elements(&clean, "remotePackage") {
        let header = opening_tag_slice(&pkg);
        let Some(path_attr) = extract_xml_attr(header, "path") else {
            continue;
        };
        if path_attr != "cmdline-tools;latest" {
            continue;
        }
        for archive in extract_xml_elements(&pkg, "archive") {
            let archive_os = extract_xml_elements(&archive, "host-os")
                .into_iter()
                .next()
                .map(|el| inner_xml_text(&el).trim().to_ascii_lowercase());
            if archive_os.as_deref() != Some(target_os) {
                continue;
            }
            let complete = extract_xml_elements(&archive, "complete")
                .into_iter()
                .next()
                .ok_or_else(|| anyhow!("cmdline-tools archive missing <complete> element"))?;
            let url_rel = extract_xml_elements(&complete, "url")
                .into_iter()
                .next()
                .map(|el| inner_xml_text(&el).trim().to_string())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("cmdline-tools archive missing <url> element"))?;
            let checksum_el = extract_xml_elements(&complete, "checksum")
                .into_iter()
                .next()
                .ok_or_else(|| anyhow!("cmdline-tools archive missing <checksum> element"))?;
            let checksum_header = opening_tag_slice(&checksum_el);
            let checksum_type = extract_xml_attr(checksum_header, "type")
                .unwrap_or_else(|| "sha-1".to_string())
                .to_ascii_lowercase();
            let checksum_hex = inner_xml_text(&checksum_el).trim().to_ascii_lowercase();
            let size = extract_xml_elements(&complete, "size")
                .into_iter()
                .next()
                .and_then(|el| inner_xml_text(&el).trim().parse::<u64>().ok());

            let download_url = if url_rel.starts_with("https://") || url_rel.starts_with("http://")
            {
                url_rel.clone()
            } else {
                format!("{}/{}", repo_base_url.trim_end_matches('/'), url_rel)
            };
            let archive_filename = url_rel.rsplit('/').next().unwrap_or(&url_rel).to_string();

            return Ok(AndroidCmdlineToolsAsset {
                archive_filename,
                download_url,
                checksum_type,
                checksum_hex,
                size,
            });
        }
    }
    bail!(
        "could not find cmdline-tools;latest archive for host-os '{target_os}' in Google Android repository XML"
    )
}

/// Computes lowercase hex SHA-1 (RFC 3174 / FIPS 180-4) without requiring extra crate dependencies.
pub fn sha1_hex(data: &[u8]) -> String {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9 + 63) & !63);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 80];
    for chunk in padded.chunks_exact(64) {
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    format!("{h0:08x}{h1:08x}{h2:08x}{h3:08x}{h4:08x}")
}

/// Verifies `bytes` against a checksum declared in Google's `repository2-3.xml` (`sha-256` or `sha-1`).
pub fn verify_repo_checksum(
    bytes: &[u8],
    checksum_type: &str,
    expected_hex: &str,
    label: &str,
) -> Result<()> {
    let expected = expected_hex.trim().to_ascii_lowercase();
    match checksum_type.trim().to_ascii_lowercase().as_str() {
        "sha-256" | "sha256" => {
            verify_sha256(bytes, &expected, label)?;
            Ok(())
        }
        "sha-1" | "sha1" => {
            if expected.len() != 40 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
                bail!("{label}: invalid expected SHA-1 '{expected_hex}'");
            }
            let actual = sha1_hex(bytes);
            if actual != expected {
                bail!("{label}: SHA-1 mismatch: got {actual}, expected {expected}");
            }
            Ok(())
        }
        other => bail!("{label}: unsupported checksum algorithm '{other}'"),
    }
}

/// Enforces explicit Google Android SDK EULA acceptance before downloading/installing Android SDK.
pub fn decide_android_license_consent(
    accepted_flag_or_env: bool,
    interactive: bool,
    ask: impl FnOnce(&str) -> io::Result<String>,
) -> Result<()> {
    if accepted_flag_or_env {
        return Ok(());
    }
    let how = format!(
        "pass `--accept-android-license` or set `{ACCEPT_ANDROID_LICENSE_ENV}=1` after reviewing {ANDROID_SDK_LICENSE_URL}"
    );
    if !interactive {
        bail!(
            "Installing the Android SDK requires accepting the Google Android SDK License \
             ({ANDROID_SDK_LICENSE_URL}), which cannot be prompted without an interactive terminal: {how}"
        );
    }
    let question = format!(
        "Installing the Android SDK downloads official Google Android command-line tools and SDK packages.\n\
         By continuing you accept the Google Android SDK Terms and Conditions ({ANDROID_SDK_LICENSE_URL}).\n\
         Accept the Android SDK License?"
    );
    let answer = ask(&question).context("reading Android SDK license confirmation")?;
    if matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        Ok(())
    } else {
        bail!("Android SDK license declined: {how}")
    }
}

/// Options for `unbound modules install`.
#[derive(Debug, Clone)]
pub struct ModuleInstallOptions {
    pub version: String,
    pub release_base_url: String,
    pub adoptium_base_url: String,
    pub google_repo_xml_url: String,
    pub google_repo_base_url: String,
    pub custom_dir: Option<PathBuf>,
    pub accept_android_license: bool,
    pub json_progress: bool,
}

impl Default for ModuleInstallOptions {
    fn default() -> Self {
        Self {
            version: env!("CARGO_PKG_VERSION").to_string(),
            release_base_url: DEFAULT_RELEASE_BASE_URL.to_string(),
            adoptium_base_url: ADOPTIUM_METADATA_BASE_URL.to_string(),
            google_repo_xml_url: GOOGLE_ANDROID_REPO_XML_URL.to_string(),
            google_repo_base_url: GOOGLE_ANDROID_REPO_BASE_URL.to_string(),
            custom_dir: None,
            accept_android_license: false,
            json_progress: false,
        }
    }
}

/// Installs OpenJDK 17 LTS (Eclipse Temurin) into `<cache_root>/toolchains/jdk/` using injectable
/// download hooks so unit tests can exercise metadata parsing, SHA-256 verification, and extraction offline.
pub fn install_jdk_with<F>(
    cache_root: &Path,
    adoptium_base_url: &str,
    host_os: &str,
    host_arch: &str,
    offline: bool,
    fetch_bytes: &mut dyn FnMut(&str, u64) -> Result<Vec<u8>>,
    mut on_progress: F,
) -> Result<PathBuf>
where
    F: FnMut(&ModuleProgressEvent),
{
    let jdk_dest = managed_jdk_dir(cache_root);
    let parent = jdk_dest
        .parent()
        .context("managed jdk path has no parent")?;
    fs::create_dir_all(parent)?;
    let lock_path = parent.join(".lock-jdk");
    let lock = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .with_context(|| format!("opening lock {}", lock_path.display()))?;
    lock.lock()
        .with_context(|| format!("locking {}", lock_path.display()))?;

    if let Some(existing) = resolve_managed_jdk_home(&jdk_dest) {
        on_progress(&ModuleProgressEvent::done(
            "jdk",
            "install",
            existing.clone(),
            format!("OpenJDK 17 already installed at {}", existing.display()),
        ));
        return Ok(existing);
    }

    if offline {
        bail!(
            "OpenJDK 17 is not installed and {OFFLINE_ENV} forbids downloading from Adoptium; \
             unset {OFFLINE_ENV} or set JAVA_HOME to an installed JDK 17+"
        );
    }

    let meta_url = adoptium_metadata_url(adoptium_base_url, host_os, host_arch)?;
    on_progress(&ModuleProgressEvent::stage(
        "start",
        "jdk",
        "resolve",
        format!("Resolving Eclipse Temurin 17 LTS metadata from {meta_url}"),
    ));
    let meta_bytes = fetch_bytes(&meta_url, MAX_METADATA_BYTES)
        .with_context(|| format!("fetching Adoptium JDK 17 metadata from {meta_url}"))?;
    let meta_text = String::from_utf8(meta_bytes)
        .with_context(|| format!("{meta_url} response is not valid UTF-8"))?;
    let asset = parse_adoptium_metadata(&meta_text)?;

    on_progress(&ModuleProgressEvent::stage(
        "progress",
        "jdk",
        "download",
        format!(
            "Downloading Eclipse Temurin {} ({})",
            asset.version, asset.package_name
        ),
    ));
    let archive_bytes = fetch_bytes(&asset.download_url, MAX_ARCHIVE_BYTES)
        .with_context(|| format!("downloading OpenJDK 17 from {}", asset.download_url))?;

    on_progress(&ModuleProgressEvent::bytes(
        "progress",
        "jdk",
        "verify",
        archive_bytes.len() as u64,
        asset.size.or(Some(archive_bytes.len() as u64)),
        format!("Verifying SHA-256 for {}", asset.package_name),
    ));
    verify_sha256(&archive_bytes, &asset.sha256, &asset.download_url)?;

    static JDK_SEQ: AtomicU64 = AtomicU64::new(0);
    let temp = parent.join(format!(
        ".unpacking-jdk-{}-{}",
        std::process::id(),
        JDK_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    if temp.exists() {
        fs::remove_dir_all(&temp)?;
    }

    on_progress(&ModuleProgressEvent::stage(
        "progress",
        "jdk",
        "extract",
        format!(
            "Extracting OpenJDK {} into {}",
            asset.version,
            jdk_dest.display()
        ),
    ));

    let extract_res = (|| -> Result<PathBuf> {
        let lower_name = asset.package_name.to_ascii_lowercase();
        if lower_name.ends_with(".zip") {
            extract_zip_with_prefixes(
                &archive_bytes,
                &temp,
                &[],
                MAX_EXTRACTED_BYTES,
                MAX_ARCHIVE_ENTRIES,
            )?;
        } else {
            extract_tar_gz_with_prefixes(
                &archive_bytes,
                &temp,
                &[],
                MAX_EXTRACTED_BYTES,
                MAX_ARCHIVE_ENTRIES,
                true,
            )?;
        }
        let home = resolve_managed_jdk_home(&temp).ok_or_else(|| {
            anyhow!(
                "extracted OpenJDK archive '{}' does not contain bin/java, bin/javac, and bin/keytool",
                asset.package_name
            )
        })?;
        fs::write(temp.join(".complete"), format!("{}\n", asset.version))?;
        Ok(home)
    })();

    if let Err(e) = extract_res {
        let _ = fs::remove_dir_all(&temp);
        return Err(e);
    }

    if jdk_dest.exists() {
        fs::remove_dir_all(&jdk_dest)?;
    }
    if let Err(e) = fs::rename(&temp, &jdk_dest) {
        let _ = fs::remove_dir_all(&temp);
        return Err(e).with_context(|| format!("publishing OpenJDK into {}", jdk_dest.display()));
    }

    let final_home = resolve_managed_jdk_home(&jdk_dest).ok_or_else(|| {
        anyhow!(
            "installed OpenJDK at {} is missing bin/javac",
            jdk_dest.display()
        )
    })?;
    on_progress(&ModuleProgressEvent::done(
        "jdk",
        "install",
        final_home.clone(),
        format!(
            "Installed OpenJDK {} at {}",
            asset.version,
            final_home.display()
        ),
    ));
    Ok(final_home)
}

/// Installs Android SDK command-line tools and minimal packages (`platform-tools`,
/// `build-tools;35.0.0`, `platforms;android-35`, plus optional NDK) into
/// `<cache_root>/toolchains/android-sdk/`.
#[allow(clippy::too_many_arguments)]
pub fn install_android_sdk_with<F, R>(
    cache_root: &Path,
    repo_xml_url: &str,
    repo_base_url: &str,
    host_os: &str,
    jdk_home: &Path,
    install_ndk: bool,
    offline: bool,
    accept_license: bool,
    interactive: bool,
    prompt: &mut dyn FnMut(&str) -> io::Result<String>,
    fetch_bytes: &mut dyn FnMut(&str, u64) -> Result<Vec<u8>>,
    mut run_sdkmanager: R,
    mut on_progress: F,
) -> Result<PathBuf>
where
    F: FnMut(&ModuleProgressEvent),
    R: FnMut(&Path, &Path, &Path, &[&str]) -> Result<()>,
{
    let target_label = if install_ndk {
        "android-ndk"
    } else {
        "android-sdk"
    };

    // Always enforce Google Android SDK EULA consent BEFORE any network call or sdkmanager run.
    decide_android_license_consent(accept_license, interactive, |q| prompt(q))?;

    let sdk_root = managed_android_sdk_dir(cache_root);
    let toolchains_parent = sdk_root
        .parent()
        .context("managed android-sdk path has no parent")?;
    fs::create_dir_all(toolchains_parent)?;
    let lock_path = toolchains_parent.join(".lock-android-sdk");
    let lock = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .with_context(|| format!("opening lock {}", lock_path.display()))?;
    lock.lock()
        .with_context(|| format!("locking {}", lock_path.display()))?;

    let sdkmanager_name = if host_os == "windows" {
        "sdkmanager.bat"
    } else {
        "sdkmanager"
    };
    let sdkmanager_bin = sdk_root
        .join("cmdline-tools/latest/bin")
        .join(sdkmanager_name);

    if !sdkmanager_bin.is_file() {
        if offline {
            bail!(
                "Android SDK command-line tools are not installed at {} and {OFFLINE_ENV} forbids downloading from Google",
                sdk_root.display()
            );
        }
        on_progress(&ModuleProgressEvent::stage(
            "start",
            target_label,
            "resolve",
            format!("Resolving Google Android SDK command-line tools from {repo_xml_url}"),
        ));
        let xml_bytes = fetch_bytes(repo_xml_url, MAX_METADATA_BYTES)
            .with_context(|| format!("fetching Google Android repository index {repo_xml_url}"))?;
        let xml_text = String::from_utf8(xml_bytes)
            .with_context(|| format!("{repo_xml_url} is not valid UTF-8"))?;
        let asset = parse_google_cmdline_tools_xml(&xml_text, host_os, repo_base_url)?;

        on_progress(&ModuleProgressEvent::stage(
            "progress",
            target_label,
            "download",
            format!(
                "Downloading {} from {}",
                asset.archive_filename, asset.download_url
            ),
        ));
        let zip_bytes = fetch_bytes(&asset.download_url, MAX_ARCHIVE_BYTES)
            .with_context(|| format!("downloading {}", asset.download_url))?;

        on_progress(&ModuleProgressEvent::bytes(
            "progress",
            target_label,
            "verify",
            zip_bytes.len() as u64,
            asset.size.or(Some(zip_bytes.len() as u64)),
            format!(
                "Verifying {} checksum for {}",
                asset.checksum_type, asset.archive_filename
            ),
        ));
        verify_repo_checksum(
            &zip_bytes,
            &asset.checksum_type,
            &asset.checksum_hex,
            &asset.download_url,
        )?;

        let cmdline_parent = sdk_root.join("cmdline-tools");
        fs::create_dir_all(&cmdline_parent)?;
        let latest_dir = cmdline_parent.join("latest");
        static SDK_SEQ: AtomicU64 = AtomicU64::new(0);
        let temp = cmdline_parent.join(format!(
            ".unpacking-cmdline-{}-{}",
            std::process::id(),
            SDK_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        if temp.exists() {
            fs::remove_dir_all(&temp)?;
        }

        on_progress(&ModuleProgressEvent::stage(
            "progress",
            target_label,
            "extract",
            format!(
                "Extracting command-line tools into {}",
                latest_dir.display()
            ),
        ));

        let extract_res = (|| -> Result<()> {
            extract_zip_with_prefixes(
                &zip_bytes,
                &temp,
                &["cmdline-tools"],
                MAX_EXTRACTED_BYTES,
                MAX_ARCHIVE_ENTRIES,
            )?;
            let bin = temp.join("bin").join(sdkmanager_name);
            if !bin.is_file() {
                bail!(
                    "extracted command-line tools archive '{}' is missing bin/{sdkmanager_name}",
                    asset.archive_filename
                );
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(entries) = fs::read_dir(temp.join("bin")) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if p.is_file() {
                            let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o755));
                        }
                    }
                }
            }
            Ok(())
        })();

        if let Err(e) = extract_res {
            let _ = fs::remove_dir_all(&temp);
            return Err(e);
        }

        if latest_dir.exists() {
            fs::remove_dir_all(&latest_dir)?;
        }
        if let Err(e) = fs::rename(&temp, &latest_dir) {
            let _ = fs::remove_dir_all(&temp);
            return Err(e)
                .with_context(|| format!("publishing cmdline-tools to {}", latest_dir.display()));
        }
    }

    if offline {
        bail!("Cannot install Android SDK packages via sdkmanager while {OFFLINE_ENV} is set");
    }

    let mut packages: Vec<&str> = vec![
        "platform-tools",
        DEFAULT_ANDROID_BUILD_TOOLS,
        DEFAULT_ANDROID_PLATFORM,
    ];
    if install_ndk {
        packages.push(DEFAULT_ANDROID_NDK_PACKAGE);
    }

    on_progress(&ModuleProgressEvent::stage(
        "progress",
        target_label,
        "sdkmanager",
        format!("Installing Android SDK packages: {}", packages.join(", ")),
    ));
    run_sdkmanager(&sdkmanager_bin, &sdk_root, jdk_home, &packages)?;

    on_progress(&ModuleProgressEvent::done(
        target_label,
        "install",
        sdk_root.clone(),
        format!("Installed Android SDK at {}", sdk_root.display()),
    ));
    Ok(sdk_root)
}

fn run_live_sdkmanager(
    sdkmanager_bin: &Path,
    sdk_root: &Path,
    jdk_home: &Path,
    packages: &[&str],
) -> Result<()> {
    let sdk_root_arg = format!("--sdk_root={}", sdk_root.display());
    // Feed explicit "y\n" confirmations since the user has already consented via
    // `--accept-android-license`, `UNBOUND_ACCEPT_ANDROID_LICENSE=1`, or interactive prompt.
    let yes_input = "y\n".repeat(64);

    let run_with_yes = |args: &[&str], label: &str| -> Result<()> {
        let mut child = Command::new(sdkmanager_bin)
            .env("JAVA_HOME", jdk_home)
            .arg(&sdk_root_arg)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("spawning {} ({label})", sdkmanager_bin.display()))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(yes_input.as_bytes());
        }
        let output = child
            .wait_with_output()
            .with_context(|| format!("waiting for {label}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            bail!(
                "{label} failed ({}):\n{}\n{}",
                output.status,
                stderr.trim(),
                stdout.trim()
            );
        }
        Ok(())
    };

    run_with_yes(&["--licenses"], "sdkmanager --licenses")?;
    run_with_yes(packages, "sdkmanager install")?;
    Ok(())
}

/// Checks whether any requested install target requires Google Android SDK EULA consent and,
/// if so, enforces consent up front before downloading PlaybackEngines or OpenJDK 17.
fn preflight_android_license_if_needed<F>(
    targets: &[InstallTarget],
    usable_android_sdk_present: bool,
    accept_android_license: bool,
    interactive: bool,
    prompt: F,
) -> Result<bool>
where
    F: FnMut(&str) -> io::Result<String>,
{
    let needs_android_sdk_install = targets.iter().any(|t| {
        matches!(t, InstallTarget::AndroidNdk)
            || (matches!(t, InstallTarget::AndroidSdk | InstallTarget::AndroidTools)
                && !usable_android_sdk_present)
    });
    if needs_android_sdk_install {
        decide_android_license_consent(accept_android_license, interactive, prompt)?;
        return Ok(true);
    }
    Ok(accept_android_license)
}

/// Executes `unbound modules install <targets>...`.
pub fn install_targets(
    raw_targets: &[String],
    with_tools: bool,
    options: &ModuleInstallOptions,
) -> Result<()> {
    if raw_targets.is_empty() {
        bail!("specify at least one target to install (e.g. `unbound modules install android`)");
    }

    let version = normalize_and_validate_version(&options.version)?;

    let mut targets: Vec<InstallTarget> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for raw in raw_targets {
        let t = InstallTarget::parse(raw)?;
        if seen.insert(t.as_str().to_string()) {
            targets.push(t);
        }
    }
    if with_tools
        && targets.contains(&InstallTarget::Playback(BuildModule::Android))
        && seen.insert("android-tools".to_string())
    {
        targets.push(InstallTarget::AndroidTools);
    }

    let cache_root = unbound_project::cache_root();
    let offline = std::env::var_os(OFFLINE_ENV).is_some();
    let accept_android_license =
        options.accept_android_license || env_flag_enabled(ACCEPT_ANDROID_LICENSE_ENV);
    let interactive = io::stdin().is_terminal() && io::stderr().is_terminal();

    let mut prompt = prompt_stderr_stdin;
    let mut fetch_bytes = live_fetch_bytes;
    let mut report = |ev: &ModuleProgressEvent| emit_progress(ev, options.json_progress);

    let usable_android_sdk_present = crate::build_android::find_android_sdk_in(&cache_root)
        .is_some_and(|sdk| crate::build_android::probe_android_sdk_api(&sdk, 24).is_some());
    // Fail fast on Google Android SDK EULA consent BEFORE downloading PlaybackEngines or JDK 17.
    let android_license_consented = preflight_android_license_if_needed(
        &targets,
        usable_android_sdk_present,
        accept_android_license,
        interactive,
        &mut prompt,
    )?;

    for target in targets {
        match target {
            InstallTarget::Playback(module) => {
                let dest = match &options.custom_dir {
                    Some(custom) => custom.join(module.as_str()),
                    None => cache_module_dir(&cache_root, &version, module),
                };
                if offline {
                    bail!(
                        "Cannot install {module} while {OFFLINE_ENV} is set; unset {OFFLINE_ENV} to download from GitHub Releases"
                    );
                }
                report(&ModuleProgressEvent::stage(
                    "start",
                    module.as_str(),
                    "install",
                    format!(
                        "Installing {} ({}) into {}",
                        module.display_name(),
                        version,
                        dest.display()
                    ),
                ));
                let installed_path = download_and_install_module_into(
                    module,
                    &version,
                    &options.release_base_url,
                    &dest,
                    true,
                    &mut fetch_bytes,
                    &mut report,
                )?;
                report(&ModuleProgressEvent::done(
                    module.as_str(),
                    "install",
                    installed_path.clone(),
                    format!(
                        "Installed {} at {}",
                        module.display_name(),
                        installed_path.display()
                    ),
                ));
            }
            InstallTarget::Jdk => {
                let existing_jdk = crate::build_android::discover_jdk_in(&cache_root)
                    .ok()
                    .and_then(|(home, _, javac, _)| {
                        home.or_else(|| resolve_jdk_home_from_javac(&javac))
                            .or_else(probe_macos_java_home)
                    });
                if let Some(existing) = existing_jdk {
                    report(&ModuleProgressEvent::done(
                        "jdk",
                        "install",
                        existing.clone(),
                        format!("Compatible JDK already available at {}", existing.display()),
                    ));
                } else {
                    install_jdk_with(
                        &cache_root,
                        &options.adoptium_base_url,
                        std::env::consts::OS,
                        std::env::consts::ARCH,
                        offline,
                        &mut fetch_bytes,
                        &mut report,
                    )?;
                }
            }
            InstallTarget::AndroidSdk | InstallTarget::AndroidTools | InstallTarget::AndroidNdk => {
                let install_ndk = matches!(target, InstallTarget::AndroidNdk);
                // Ensure JDK is available first (checking system/env JDK, else installing managed Temurin 17).
                let resolved_jdk = crate::build_android::discover_jdk_in(&cache_root)
                    .ok()
                    .and_then(|(home, _, javac, _)| {
                        home.or_else(|| resolve_jdk_home_from_javac(&javac))
                            .or_else(probe_macos_java_home)
                    });
                let jdk_home = match resolved_jdk {
                    Some(home) => home,
                    None => install_jdk_with(
                        &cache_root,
                        &options.adoptium_base_url,
                        std::env::consts::OS,
                        std::env::consts::ARCH,
                        offline,
                        &mut fetch_bytes,
                        &mut report,
                    )?,
                };
                if !install_ndk
                    && let Some(existing_sdk) =
                        crate::build_android::find_android_sdk_in(&cache_root).filter(|sdk| {
                            crate::build_android::probe_android_sdk_api(sdk, 24).is_some()
                        })
                {
                    report(&ModuleProgressEvent::done(
                        target.as_str(),
                        "install",
                        existing_sdk.clone(),
                        format!(
                            "Android SDK already available at {}",
                            existing_sdk.display()
                        ),
                    ));
                    continue;
                }
                install_android_sdk_with(
                    &cache_root,
                    &options.google_repo_xml_url,
                    &options.google_repo_base_url,
                    std::env::consts::OS,
                    &jdk_home,
                    install_ndk,
                    offline,
                    android_license_consented,
                    interactive,
                    &mut prompt,
                    &mut fetch_bytes,
                    run_live_sdkmanager,
                    &mut report,
                )?;
            }
        }
    }

    Ok(())
}

/// Executes `unbound modules remove <targets>...`.
pub fn remove_targets(
    raw_targets: &[String],
    version: &str,
    custom_dir: Option<&Path>,
    json_progress: bool,
) -> Result<()> {
    let cache_root = unbound_project::cache_root();
    remove_targets_in(raw_targets, version, custom_dir, &cache_root, |ev| {
        emit_progress(ev, json_progress)
    })
}

pub fn remove_targets_in<F>(
    raw_targets: &[String],
    version: &str,
    custom_dir: Option<&Path>,
    cache_root: &Path,
    mut on_progress: F,
) -> Result<()>
where
    F: FnMut(&ModuleProgressEvent),
{
    if raw_targets.is_empty() {
        bail!("specify at least one target to remove (e.g. `unbound modules remove android`)");
    }

    let version = normalize_and_validate_version(version)?;

    for raw in raw_targets {
        let target = InstallTarget::parse(raw)?;
        match target {
            InstallTarget::Playback(module) => {
                let dir = match custom_dir {
                    Some(custom) => custom.join(module.as_str()),
                    None => cache_module_dir(cache_root, &version, module),
                };
                if dir.exists() {
                    fs::remove_dir_all(&dir)
                        .with_context(|| format!("removing {}", dir.display()))?;
                    on_progress(&ModuleProgressEvent::done(
                        module.as_str(),
                        "remove",
                        dir.clone(),
                        format!("Removed {} from {}", module.display_name(), dir.display()),
                    ));
                } else {
                    on_progress(&ModuleProgressEvent::stage(
                        "done",
                        module.as_str(),
                        "remove",
                        format!(
                            "{} is not installed at {}",
                            module.display_name(),
                            dir.display()
                        ),
                    ));
                }
            }
            InstallTarget::Jdk => {
                let dir = managed_jdk_dir(cache_root);
                if dir.exists() {
                    fs::remove_dir_all(&dir)
                        .with_context(|| format!("removing {}", dir.display()))?;
                    on_progress(&ModuleProgressEvent::done(
                        "jdk",
                        "remove",
                        dir.clone(),
                        format!("Removed managed OpenJDK from {}", dir.display()),
                    ));
                } else {
                    on_progress(&ModuleProgressEvent::stage(
                        "done",
                        "jdk",
                        "remove",
                        format!("Managed OpenJDK is not installed at {}", dir.display()),
                    ));
                }
            }
            InstallTarget::AndroidSdk => {
                let dir = managed_android_sdk_dir(cache_root);
                if dir.exists() {
                    fs::remove_dir_all(&dir)
                        .with_context(|| format!("removing {}", dir.display()))?;
                    on_progress(&ModuleProgressEvent::done(
                        "android-sdk",
                        "remove",
                        dir.clone(),
                        format!("Removed managed Android SDK from {}", dir.display()),
                    ));
                } else {
                    on_progress(&ModuleProgressEvent::stage(
                        "done",
                        "android-sdk",
                        "remove",
                        format!("Managed Android SDK is not installed at {}", dir.display()),
                    ));
                }
            }
            InstallTarget::AndroidTools => {
                for (id, dir) in [
                    ("jdk", managed_jdk_dir(cache_root)),
                    ("android-sdk", managed_android_sdk_dir(cache_root)),
                ] {
                    if dir.exists() {
                        fs::remove_dir_all(&dir)
                            .with_context(|| format!("removing {}", dir.display()))?;
                        on_progress(&ModuleProgressEvent::done(
                            id,
                            "remove",
                            dir.clone(),
                            format!("Removed managed {id} from {}", dir.display()),
                        ));
                    } else {
                        on_progress(&ModuleProgressEvent::stage(
                            "done",
                            id,
                            "remove",
                            format!("Managed {id} is not installed at {}", dir.display()),
                        ));
                    }
                }
            }
            InstallTarget::AndroidNdk => {
                let dir = managed_android_sdk_dir(cache_root).join("ndk");
                if dir.exists() {
                    fs::remove_dir_all(&dir)
                        .with_context(|| format!("removing {}", dir.display()))?;
                    on_progress(&ModuleProgressEvent::done(
                        "android-ndk",
                        "remove",
                        dir.clone(),
                        format!("Removed managed Android NDK from {}", dir.display()),
                    ));
                } else {
                    on_progress(&ModuleProgressEvent::stage(
                        "done",
                        "android-ndk",
                        "remove",
                        format!("Managed Android NDK is not installed at {}", dir.display()),
                    ));
                }
            }
        }
    }

    Ok(())
}

/// Formats `ModulesStatusReport` as a clean human-readable table for `unbound modules list`.
pub fn format_modules_status_table(report: &ModulesStatusReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Unbound {} PlaybackEngine Modules:\n",
        report.version
    ));
    for m in &report.modules {
        let status = if m.installed {
            let src = m.source.as_deref().unwrap_or("installed");
            let path = m
                .path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            format!("installed ({src})  {path}")
        } else {
            format!("not installed  (run `unbound modules install {}`)", m.id)
        };
        out.push_str(&format!("  {:<16} {}\n", m.id, status));
    }

    out.push_str("\nExternal Build Toolchains:\n");
    for tc in &report.toolchains {
        let status = if tc.installed {
            let ver = tc
                .version
                .as_deref()
                .map(|v| format!(" ({v})"))
                .unwrap_or_default();
            let path = tc
                .path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            let origin = if tc.managed { " [managed]" } else { "" };
            format!("detected{ver}{origin}  {path}")
        } else {
            format!("missing  ({})", tc.install_hint)
        };
        out.push_str(&format!("  {:<16} {}\n", tc.id, status));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::collections::HashMap;
    use std::io::Cursor;
    use std::sync::atomic::AtomicUsize;

    fn test_temp_dir(label: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "unbound-bm01-mod-{label}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_valid_android_template(dir: &Path, version: &str, abis: &[&str]) {
        fs::create_dir_all(dir).unwrap();
        for abi in abis {
            let lib_dir = dir.join("lib").join(abi);
            let dotnet_dir = dir.join("dotnet").join(abi);
            fs::create_dir_all(&lib_dir).unwrap();
            fs::create_dir_all(&dotnet_dir).unwrap();
            fs::write(lib_dir.join("libunbound.so"), b"ELF_UNBOUND").unwrap();
            fs::write(lib_dir.join("libunbound_physx.so"), b"ELF_PHYSX").unwrap();
            fs::write(dotnet_dir.join("libcoreclr.so"), b"ELF_CORECLR").unwrap();
            fs::write(dotnet_dir.join("Unbound.AndroidHost.dll"), b"MZ_HOST").unwrap();
            fs::write(dotnet_dir.join("UnityEngine.CoreModule.dll"), b"MZ_CORE").unwrap();
            fs::write(dotnet_dir.join("System.Private.CoreLib.dll"), b"MZ_BCL").unwrap();
        }
        fs::write(dir.join("VERSION"), format!("{version}\n")).unwrap();
        let manifest = AndroidPlaybackManifest {
            platform: "android".to_string(),
            version: version.to_string(),
            format: ANDROID_PLAYBACK_FORMAT.to_string(),
            abis: abis.iter().map(|s| s.to_string()).collect(),
        };
        fs::write(
            dir.join("manifest.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
    }

    fn write_valid_ios_template(dir: &Path, version: &str, sdks: &[&str]) {
        fs::create_dir_all(dir.join("managed/Unbound.IosHost")).unwrap();
        for sdk in sdks {
            let sub = if *sdk == "iphonesimulator" {
                "simulator"
            } else {
                "device"
            };
            let sdk_dir = dir.join(sub);
            fs::create_dir_all(&sdk_dir).unwrap();
            fs::write(sdk_dir.join("libunbound_ios.a"), b"!<arch>\nIOS").unwrap();
            fs::write(sdk_dir.join("libunbound_physx.a"), b"!<arch>\nPHYSX").unwrap();
        }
        fs::write(
            dir.join("managed/Unbound.IosHost/Unbound.IosHost.csproj"),
            b"<Project />",
        )
        .unwrap();
        fs::write(dir.join("managed/UnityEngine.CoreModule.dll"), b"MZ_CORE").unwrap();
        fs::write(dir.join("managed/TrimRoots.xml"), b"<linker />").unwrap();
        fs::write(dir.join("managed/BinaryFormatterRd.xml"), b"<Directives />").unwrap();
        fs::write(dir.join("VERSION"), format!("{version}\n")).unwrap();
        let manifest = IosPlaybackManifest {
            platform: "ios".to_string(),
            version: version.to_string(),
            format: IOS_PLAYBACK_FORMAT.to_string(),
            sdks: sdks.iter().map(|s| s.to_string()).collect(),
        };
        fs::write(
            dir.join("manifest.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
    }

    fn build_tar_gz_from_entries(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        for &(path, data, mode) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(mode);
            header.set_cksum();
            builder.append_data(&mut header, path, data).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    }

    fn build_zip_from_entries(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for &(path, data) in entries {
                writer.start_file(path, opts).unwrap();
                writer.write_all(data).unwrap();
            }
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    fn build_android_tar_gz(version: &str) -> Vec<u8> {
        let manifest = serde_json::to_vec(&AndroidPlaybackManifest {
            platform: "android".to_string(),
            version: version.to_string(),
            format: ANDROID_PLAYBACK_FORMAT.to_string(),
            abis: vec!["arm64-v8a".to_string(), "x86_64".to_string()],
        })
        .unwrap();
        let ver_bytes = format!("{version}\n").into_bytes();
        build_tar_gz_from_entries(&[
            (
                "unbound-player-android/lib/arm64-v8a/libunbound.so",
                b"SO_ARM64",
                0o755,
            ),
            (
                "unbound-player-android/lib/arm64-v8a/libunbound_physx.so",
                b"PX_ARM64",
                0o755,
            ),
            (
                "unbound-player-android/dotnet/arm64-v8a/libcoreclr.so",
                b"CLR_ARM64",
                0o755,
            ),
            (
                "unbound-player-android/dotnet/arm64-v8a/Unbound.AndroidHost.dll",
                b"HOST",
                0o644,
            ),
            (
                "unbound-player-android/dotnet/arm64-v8a/UnityEngine.CoreModule.dll",
                b"CORE",
                0o644,
            ),
            (
                "unbound-player-android/lib/x86_64/libunbound.so",
                b"SO_X64",
                0o755,
            ),
            (
                "unbound-player-android/dotnet/x86_64/libcoreclr.so",
                b"CLR_X64",
                0o755,
            ),
            (
                "unbound-player-android/dotnet/x86_64/Unbound.AndroidHost.dll",
                b"HOST",
                0o644,
            ),
            (
                "unbound-player-android/dotnet/x86_64/UnityEngine.CoreModule.dll",
                b"CORE",
                0o644,
            ),
            ("unbound-player-android/VERSION", &ver_bytes, 0o644),
            ("unbound-player-android/manifest.json", &manifest, 0o644),
        ])
    }

    fn build_ios_tar_gz(version: &str) -> Vec<u8> {
        let manifest = serde_json::to_vec(&IosPlaybackManifest {
            platform: "ios".to_string(),
            version: version.to_string(),
            format: IOS_PLAYBACK_FORMAT.to_string(),
            sdks: vec!["iphoneos".to_string(), "iphonesimulator".to_string()],
        })
        .unwrap();
        let ver_bytes = format!("{version}\n").into_bytes();
        build_tar_gz_from_entries(&[
            (
                "unbound-player-ios/device/libunbound_ios.a",
                b"DEV_IOS",
                0o644,
            ),
            (
                "unbound-player-ios/device/libunbound_physx.a",
                b"DEV_PX",
                0o644,
            ),
            (
                "unbound-player-ios/simulator/libunbound_ios.a",
                b"SIM_IOS",
                0o644,
            ),
            (
                "unbound-player-ios/simulator/libunbound_physx.a",
                b"SIM_PX",
                0o644,
            ),
            (
                "unbound-player-ios/managed/Unbound.IosHost/Unbound.IosHost.csproj",
                b"<Project />",
                0o644,
            ),
            (
                "unbound-player-ios/managed/UnityEngine.CoreModule.dll",
                b"CORE",
                0o644,
            ),
            (
                "unbound-player-ios/managed/TrimRoots.xml",
                b"<linker />",
                0o644,
            ),
            (
                "unbound-player-ios/managed/BinaryFormatterRd.xml",
                b"<Directives />",
                0o644,
            ),
            ("unbound-player-ios/VERSION", &ver_bytes, 0o644),
            ("unbound-player-ios/manifest.json", &manifest, 0o644),
        ])
    }

    #[test]
    fn module_and_target_parsing() {
        assert_eq!(
            BuildModule::parse("linux").unwrap(),
            BuildModule::LinuxX86_64
        );
        assert_eq!(
            BuildModule::parse("windows").unwrap(),
            BuildModule::WindowsX86_64
        );
        assert_eq!(
            BuildModule::parse("macos").unwrap(),
            BuildModule::MacosArm64
        );
        assert_eq!(BuildModule::parse("android").unwrap(), BuildModule::Android);
        assert_eq!(BuildModule::parse("ios").unwrap(), BuildModule::Ios);
        assert_eq!(
            BuildModule::Android.archive_filename(),
            "unbound-player-android.tar.gz"
        );
        assert_eq!(
            BuildModule::Ios.archive_filename(),
            "unbound-player-ios.tar.gz"
        );
        assert_eq!(
            BuildModule::Android.expected_format(),
            ANDROID_PLAYBACK_FORMAT
        );
        assert_eq!(BuildModule::Ios.expected_format(), IOS_PLAYBACK_FORMAT);

        assert_eq!(
            InstallTarget::parse("android").unwrap(),
            InstallTarget::Playback(BuildModule::Android)
        );
        assert_eq!(
            InstallTarget::parse("android-tools").unwrap(),
            InstallTarget::AndroidTools
        );
        assert_eq!(
            InstallTarget::parse("android-sdk").unwrap(),
            InstallTarget::AndroidSdk
        );
        assert_eq!(
            InstallTarget::parse("android-ndk").unwrap(),
            InstallTarget::AndroidNdk
        );
        assert_eq!(InstallTarget::parse("jdk").unwrap(), InstallTarget::Jdk);
        assert!(InstallTarget::parse("playstation").is_err());
    }

    #[test]
    fn sha1_matches_fips_test_vectors() {
        assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            sha1_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
    }

    #[test]
    fn android_template_validation_and_resolution_order() {
        let root = test_temp_dir("android-order");
        let version = "6.0.7";
        let override_dir = root.join("override");
        write_valid_android_template(
            &override_dir.join("android"),
            version,
            &["arm64-v8a", "x86_64"],
        );

        let install_bin = root.join("install/bin/unbound");
        fs::create_dir_all(install_bin.parent().unwrap()).unwrap();
        fs::write(&install_bin, b"EXE").unwrap();
        write_valid_android_template(
            &root.join("install/playback-engines/android"),
            version,
            &["arm64-v8a"],
        );

        let cache_root = root.join("cache");
        let cached_dir = cache_module_dir(&cache_root, version, BuildModule::Android);
        write_valid_android_template(&cached_dir, version, &["arm64-v8a", "x86_64"]);
        fs::write(cached_dir.join(".complete"), b"").unwrap();

        let mut no_prompt = |_: &str| -> io::Result<String> { panic!("unexpected prompt") };
        let mut no_fetch = |_: &str, _: u64| -> Result<Vec<u8>> { panic!("unexpected network") };

        let mut opts = MobileResolveOptions {
            version: version.to_string(),
            override_dir: Some(override_dir.clone()),
            release_base_url: DEFAULT_RELEASE_BASE_URL.to_string(),
        };
        let mut env = ModuleResolveEnv {
            env_override_dir: None,
            current_exe: Some(install_bin),
            cache_root: cache_root.clone(),
            has_local_source_checkout: false,
            offline: true,
            accept_download: false,
            interactive: false,
            prompt: &mut no_prompt,
            fetch_bytes: &mut no_fetch,
        };

        // 1. Override wins.
        let tpl = resolve_android_playback_engine_with(&opts, &[AndroidAbi::Arm64V8a], &mut env)
            .unwrap()
            .unwrap();
        assert_eq!(tpl.source, TemplateSource::ExplicitOverride);
        assert!(tpl.abi_physx_so(AndroidAbi::Arm64V8a).is_some());

        // 2. Adjacent wins when override is cleared (for arm64-v8a).
        opts.override_dir = None;
        let tpl = resolve_android_playback_engine_with(&opts, &[AndroidAbi::Arm64V8a], &mut env)
            .unwrap()
            .unwrap();
        assert_eq!(tpl.source, TemplateSource::InstalledAdjacent);

        // 2b. Adjacent lacks x86_64, so it falls through to cache which has x86_64.
        let tpl = resolve_android_playback_engine_with(&opts, &[AndroidAbi::X86_64], &mut env)
            .unwrap()
            .unwrap();
        assert_eq!(tpl.source, TemplateSource::GlobalCache);

        // 3. Removing adjacent + cache inside a local source checkout yields Ok(None) dev fallback.
        fs::remove_dir_all(root.join("install/playback-engines")).unwrap();
        fs::remove_dir_all(&cached_dir).unwrap();
        env.has_local_source_checkout = true;
        assert!(
            resolve_android_playback_engine_with(&opts, &[AndroidAbi::Arm64V8a], &mut env)
                .unwrap()
                .is_none()
        );

        // 4. Outside a source checkout while offline -> clear error naming `unbound modules install android`.
        env.has_local_source_checkout = false;
        let err = resolve_android_playback_engine_with(&opts, &[AndroidAbi::Arm64V8a], &mut env)
            .unwrap_err();
        assert!(format!("{err:#}").contains("unbound modules install android"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn android_and_ios_download_verify_sha256_and_reject_traversal() {
        let root = test_temp_dir("mobile-download");
        let version = "6.0.7";
        let android_archive = build_android_tar_gz(version);
        let android_sha = format!("{:x}", Sha256::digest(&android_archive));
        let ios_archive = build_ios_tar_gz(version);
        let ios_sha = format!("{:x}", Sha256::digest(&ios_archive));

        let mut map: HashMap<String, Vec<u8>> = HashMap::new();
        map.insert(
            BuildModule::Android.release_archive_url(DEFAULT_RELEASE_BASE_URL, version),
            android_archive.clone(),
        );
        map.insert(
            BuildModule::Android.release_sha256_url(DEFAULT_RELEASE_BASE_URL, version),
            format!(
                "{android_sha}  {}\n",
                BuildModule::Android.archive_filename()
            )
            .into_bytes(),
        );
        map.insert(
            BuildModule::Ios.release_archive_url(DEFAULT_RELEASE_BASE_URL, version),
            ios_archive.clone(),
        );
        map.insert(
            BuildModule::Ios.release_sha256_url(DEFAULT_RELEASE_BASE_URL, version),
            format!("{ios_sha}  {}\n", BuildModule::Ios.archive_filename()).into_bytes(),
        );

        let cache_root = root.join("cache");
        let opts = MobileResolveOptions {
            version: version.to_string(),
            override_dir: None,
            release_base_url: DEFAULT_RELEASE_BASE_URL.to_string(),
        };

        // SHA-256 mismatch is rejected before unpacking.
        {
            let mut bad_map = map.clone();
            bad_map.insert(
                BuildModule::Android.release_sha256_url(DEFAULT_RELEASE_BASE_URL, version),
                format!(
                    "{}  {}\n",
                    "0".repeat(64),
                    BuildModule::Android.archive_filename()
                )
                .into_bytes(),
            );
            let mut prompt = |_: &str| -> io::Result<String> { Ok("y".into()) };
            let mut fetch = |url: &str, _: u64| -> Result<Vec<u8>> {
                bad_map
                    .get(url)
                    .cloned()
                    .ok_or_else(|| anyhow!("404 {url}"))
            };
            let mut env = ModuleResolveEnv {
                env_override_dir: None,
                current_exe: None,
                cache_root: cache_root.clone(),
                has_local_source_checkout: false,
                offline: false,
                accept_download: true,
                interactive: false,
                prompt: &mut prompt,
                fetch_bytes: &mut fetch,
            };
            let err =
                resolve_android_playback_engine_with(&opts, &[AndroidAbi::Arm64V8a], &mut env)
                    .unwrap_err();
            assert!(format!("{err:#}").contains("SHA-256 mismatch"));
            assert!(!cache_module_dir(&cache_root, version, BuildModule::Android).exists());
        }

        // Valid Android + iOS downloads unpack into global cache and validate cleanly.
        {
            let mut prompt = |_: &str| -> io::Result<String> { panic!("should not prompt") };
            let mut fetch = |url: &str, _: u64| -> Result<Vec<u8>> {
                map.get(url).cloned().ok_or_else(|| anyhow!("404 {url}"))
            };
            let mut env = ModuleResolveEnv {
                env_override_dir: None,
                current_exe: None,
                cache_root: cache_root.clone(),
                has_local_source_checkout: false,
                offline: false,
                accept_download: true,
                interactive: false,
                prompt: &mut prompt,
                fetch_bytes: &mut fetch,
            };
            let android_tpl =
                resolve_android_playback_engine_with(&opts, &[AndroidAbi::Arm64V8a], &mut env)
                    .unwrap()
                    .unwrap();
            assert_eq!(android_tpl.source, TemplateSource::Downloaded);
            assert!(
                android_tpl
                    .abi_libunbound_so(AndroidAbi::Arm64V8a)
                    .is_file()
            );
            assert!(android_tpl.abi_physx_so(AndroidAbi::Arm64V8a).is_some());

            let ios_tpl = resolve_ios_playback_engine_with(&opts, IosSdk::Simulator, &mut env)
                .unwrap()
                .unwrap();
            assert_eq!(ios_tpl.source, TemplateSource::Downloaded);
            assert!(ios_tpl.libunbound_ios_a(IosSdk::Simulator).is_file());
            assert!(ios_tpl.libunbound_physx_a(IosSdk::Simulator).is_some());
            assert!(ios_tpl.ios_host_csproj().is_file());
        }

        // Path traversal in mobile archive is rejected (raw tar header bypasses tar::Builder guard).
        let evil_tar = crate::desktop_templates::tests::craft_raw_tar_gz_entry(
            "unbound-player-android/../../escape.txt",
            b"BOOM",
            b'0',
            "",
        );
        let err = extract_module_archive_safe(&evil_tar, &root.join("evil"), BuildModule::Android)
            .unwrap_err();
        assert!(format!("{err:#}").contains("path traversal"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ios_template_validation_and_resolution_order() {
        let root = test_temp_dir("ios-order");
        let version = "6.0.7";
        let override_dir = root.join("override");
        write_valid_ios_template(
            &override_dir.join("ios"),
            version,
            &["iphoneos", "iphonesimulator"],
        );

        let install_bin = root.join("install/bin/unbound");
        fs::create_dir_all(install_bin.parent().unwrap()).unwrap();
        fs::write(&install_bin, b"EXE").unwrap();
        write_valid_ios_template(
            &root.join("install/playback-engines/ios"),
            version,
            &["iphoneos"],
        );

        let cache_root = root.join("cache");
        let cached_dir = cache_module_dir(&cache_root, version, BuildModule::Ios);
        write_valid_ios_template(&cached_dir, version, &["iphoneos", "iphonesimulator"]);
        fs::write(cached_dir.join(".complete"), b"").unwrap();

        let mut no_prompt = |_: &str| -> io::Result<String> { panic!("unexpected prompt") };
        let mut no_fetch = |_: &str, _: u64| -> Result<Vec<u8>> { panic!("unexpected network") };

        let mut opts = MobileResolveOptions {
            version: version.to_string(),
            override_dir: Some(override_dir),
            release_base_url: DEFAULT_RELEASE_BASE_URL.to_string(),
        };
        let mut env = ModuleResolveEnv {
            env_override_dir: None,
            current_exe: Some(install_bin),
            cache_root: cache_root.clone(),
            has_local_source_checkout: false,
            offline: true,
            accept_download: false,
            interactive: false,
            prompt: &mut no_prompt,
            fetch_bytes: &mut no_fetch,
        };

        let tpl = resolve_ios_playback_engine_with(&opts, IosSdk::Device, &mut env)
            .unwrap()
            .unwrap();
        assert_eq!(tpl.source, TemplateSource::ExplicitOverride);

        opts.override_dir = None;
        let tpl = resolve_ios_playback_engine_with(&opts, IosSdk::Device, &mut env)
            .unwrap()
            .unwrap();
        assert_eq!(tpl.source, TemplateSource::InstalledAdjacent);

        // Adjacent lacks iphonesimulator, so Simulator falls through to GlobalCache.
        let tpl = resolve_ios_playback_engine_with(&opts, IosSdk::Simulator, &mut env)
            .unwrap()
            .unwrap();
        assert_eq!(tpl.source, TemplateSource::GlobalCache);

        fs::remove_dir_all(root.join("install/playback-engines")).unwrap();
        fs::remove_dir_all(&cached_dir).unwrap();
        env.has_local_source_checkout = true;
        assert!(
            resolve_ios_playback_engine_with(&opts, IosSdk::Device, &mut env)
                .unwrap()
                .is_none()
        );

        env.has_local_source_checkout = false;
        let err = resolve_ios_playback_engine_with(&opts, IosSdk::Device, &mut env).unwrap_err();
        assert!(format!("{err:#}").contains("unbound modules install ios"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn adoptium_jdk_installer_parses_verifies_and_extracts_offline() {
        let root = test_temp_dir("adoptium");
        let cache_root = root.join("cache");
        let bin_java = exe_name("java");
        let bin_javac = exe_name("javac");
        let bin_keytool = exe_name("keytool");
        let p_java = format!("jdk-17.0.13+11/bin/{bin_java}");
        let p_javac = format!("jdk-17.0.13+11/bin/{bin_javac}");
        let p_keytool = format!("jdk-17.0.13+11/bin/{bin_keytool}");
        let jdk_tar = build_tar_gz_from_entries(&[
            (p_java.as_str(), b"JAVA", 0o755),
            (p_javac.as_str(), b"JAVAC", 0o755),
            (p_keytool.as_str(), b"KEYTOOL", 0o755),
        ]);
        let jdk_sha = format!("{:x}", Sha256::digest(&jdk_tar));
        let download_url = "https://example.invalid/OpenJDK17U-jdk_x64_linux.tar.gz";
        let meta_json = serde_json::json!([{
            "binary": {
                "package": {
                    "link": download_url,
                    "checksum": jdk_sha,
                    "name": "OpenJDK17U-jdk_x64_linux.tar.gz",
                    "size": jdk_tar.len(),
                }
            },
            "version": { "semver": "17.0.13+11" }
        }])
        .to_string();

        let meta_url =
            adoptium_metadata_url(ADOPTIUM_METADATA_BASE_URL, "linux", "x86_64").unwrap();
        let mut fetch = |url: &str, _: u64| -> Result<Vec<u8>> {
            if url == meta_url {
                Ok(meta_json.clone().into_bytes())
            } else if url == download_url {
                Ok(jdk_tar.clone())
            } else {
                bail!("unexpected url {url}")
            }
        };

        let mut events = Vec::new();
        let jdk_home = install_jdk_with(
            &cache_root,
            ADOPTIUM_METADATA_BASE_URL,
            "linux",
            "x86_64",
            false,
            &mut fetch,
            |ev| events.push(ev.clone()),
        )
        .unwrap();
        assert!(jdk_home.join("bin").join(&bin_javac).is_file());
        assert!(
            events
                .iter()
                .any(|e| e.event == "done" && e.target == "jdk")
        );

        // Removing managed JDK cleans up cleanly.
        let mut rem_events = Vec::new();
        remove_targets_in(&["jdk".into()], "6.0.7", None, &cache_root, |ev| {
            rem_events.push(ev.clone())
        })
        .unwrap();
        assert!(!managed_jdk_dir(&cache_root).exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn android_sdk_installer_enforces_eula_and_verifies_google_repo_xml() {
        let root = test_temp_dir("android-sdk-install");
        let cache_root = root.join("cache");
        let fake_jdk = root.join("jdk");
        fs::create_dir_all(&fake_jdk).unwrap();

        let cmdline_zip =
            build_zip_from_entries(&[("cmdline-tools/bin/sdkmanager", b"#!/bin/sh\nexit 0\n")]);
        let sha1 = sha1_hex(&cmdline_zip);
        let xml = format!(
            r#"<sdk:sdk-repository>
  <remotePackage path="cmdline-tools;latest">
    <archives>
      <archive>
        <complete>
          <size>{}</size>
          <checksum type="sha-1">{sha1}</checksum>
          <url>commandlinetools-linux-11076708_latest.zip</url>
        </complete>
        <host-os>linux</host-os>
      </archive>
    </archives>
  </remotePackage>
</sdk:sdk-repository>"#,
            cmdline_zip.len()
        );

        let zip_url =
            format!("{GOOGLE_ANDROID_REPO_BASE_URL}/commandlinetools-linux-11076708_latest.zip");
        let mut no_fetch =
            |_: &str, _: u64| -> Result<Vec<u8>> { panic!("must not fetch before EULA") };
        let mut no_prompt =
            |_: &str| -> io::Result<String> { panic!("must not prompt non-interactively") };

        // 1. Non-interactive without --accept-android-license MUST fail before touching network.
        let err = install_android_sdk_with(
            &cache_root,
            GOOGLE_ANDROID_REPO_XML_URL,
            GOOGLE_ANDROID_REPO_BASE_URL,
            "linux",
            &fake_jdk,
            false,
            false,
            false,
            false,
            &mut no_prompt,
            &mut no_fetch,
            |_, _, _, _| panic!("must not invoke sdkmanager"),
            |_| {},
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("--accept-android-license"));

        // 2. Interactive decline MUST also fail before touching network.
        let mut decline = |_: &str| -> io::Result<String> { Ok("n\n".into()) };
        let err = install_android_sdk_with(
            &cache_root,
            GOOGLE_ANDROID_REPO_XML_URL,
            GOOGLE_ANDROID_REPO_BASE_URL,
            "linux",
            &fake_jdk,
            false,
            false,
            false,
            true,
            &mut decline,
            &mut no_fetch,
            |_, _, _, _| panic!("must not invoke sdkmanager"),
            |_| {},
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("declined"));

        // 3. Accepted license downloads, verifies SHA-1, unpacks into cmdline-tools/latest, and runs sdkmanager.
        let mut fetch = |url: &str, _: u64| -> Result<Vec<u8>> {
            if url == GOOGLE_ANDROID_REPO_XML_URL {
                Ok(xml.clone().into_bytes())
            } else if url == zip_url {
                Ok(cmdline_zip.clone())
            } else {
                bail!("unexpected url {url}")
            }
        };
        let mut invoked_pkgs: Vec<String> = Vec::new();
        let sdk_root = install_android_sdk_with(
            &cache_root,
            GOOGLE_ANDROID_REPO_XML_URL,
            GOOGLE_ANDROID_REPO_BASE_URL,
            "linux",
            &fake_jdk,
            false,
            false,
            true,
            false,
            &mut no_prompt,
            &mut fetch,
            |bin, root_dir, jdk, pkgs| {
                assert!(bin.is_file());
                assert_eq!(root_dir, managed_android_sdk_dir(&cache_root));
                assert_eq!(jdk, fake_jdk);
                invoked_pkgs = pkgs.iter().map(|s| s.to_string()).collect();
                Ok(())
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(sdk_root, managed_android_sdk_dir(&cache_root));
        assert!(
            sdk_root
                .join("cmdline-tools/latest/bin/sdkmanager")
                .is_file()
        );
        assert_eq!(
            invoked_pkgs,
            vec![
                "platform-tools",
                DEFAULT_ANDROID_BUILD_TOOLS,
                DEFAULT_ANDROID_PLATFORM
            ]
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn status_report_serializes_clean_json_for_hub() {
        let root = test_temp_dir("status-json");
        let cache_root = root.join("cache");
        let version = "6.0.7";
        let android_cached = cache_module_dir(&cache_root, version, BuildModule::Android);
        write_valid_android_template(&android_cached, version, &["arm64-v8a"]);
        fs::write(android_cached.join(".complete"), b"").unwrap();

        let report = inspect_modules_and_toolchains_in(
            version,
            DEFAULT_RELEASE_BASE_URL,
            None,
            None,
            &cache_root,
        );
        assert_eq!(report.modules.len(), 5);
        assert_eq!(report.toolchains.len(), 5);
        let android = report.modules.iter().find(|m| m.id == "android").unwrap();
        assert!(android.installed);
        assert_eq!(android.source.as_deref(), Some("cache"));
        assert!(android.archive_size.unwrap() > 0);
        let sdk_tc = report
            .toolchains
            .iter()
            .find(|t| t.id == "android-sdk")
            .unwrap();
        assert!(sdk_tc.license_required);

        let json = serde_json::to_string_pretty(&report).unwrap();
        let parsed: ModulesStatusReport = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, report);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn version_validation_strips_v_prefix_and_rejects_traversal() {
        assert_eq!(normalize_and_validate_version("6.0.7").unwrap(), "6.0.7");
        assert_eq!(normalize_and_validate_version("v6.0.7").unwrap(), "6.0.7");
        assert_eq!(
            normalize_and_validate_version("V6.0.7-rc.1+abc").unwrap(),
            "6.0.7-rc.1+abc"
        );

        for bad in [
            "",
            "   ",
            ".",
            "..",
            ".hidden",
            "../../escape",
            "6.0.7/foo",
            "6.0.7\\foo",
            "6.0.7..1",
            "6.0.7 foo",
            "6.0.7\0",
        ] {
            assert!(
                normalize_and_validate_version(bad).is_err(),
                "expected version '{bad:?}' to be rejected"
            );
        }

        // Verify remove_targets_in refuses path traversal before touching the filesystem.
        let root = test_temp_dir("remove-traversal");
        let cache_root = root.join("cache");
        let victim = root.join("victim");
        fs::create_dir_all(&victim).unwrap();
        let err = remove_targets_in(
            &["android".to_string()],
            "../../../victim",
            None,
            &cache_root,
            |_| {},
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("invalid Unbound version"));
        assert!(victim.is_dir(), "victim directory must never be removed");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn download_and_install_module_reuses_complete_cache_when_not_forced() {
        let root = test_temp_dir("module-lock-reuse");
        let dest = root.join("android");
        let version = "6.0.7";
        write_valid_android_template(&dest, version, &["arm64-v8a"]);
        fs::write(dest.join(".complete"), b"").unwrap();
        fs::write(dest.join("sentinel.txt"), b"keep").unwrap();

        let mut no_fetch = |url: &str, _: u64| -> Result<Vec<u8>> {
            panic!("must not fetch {url} when .complete already exists and force_reinstall=false")
        };
        let returned = download_and_install_module_into(
            BuildModule::Android,
            version,
            DEFAULT_RELEASE_BASE_URL,
            &dest,
            false,
            &mut no_fetch,
            |_| {},
        )
        .unwrap();
        assert_eq!(returned, dest);
        assert_eq!(fs::read(dest.join("sentinel.txt")).unwrap(), b"keep");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_jdk_home_from_javac_canonicalizes_symlinks_and_rejects_usr_shim() {
        let root = test_temp_dir("jdk-symlink");
        let real_jdk = root.join("temurin-17");
        let bin_dir = real_jdk.join("bin");
        fs::create_dir_all(&bin_dir).unwrap();
        for tool in ["java", "javac", "keytool"] {
            fs::write(bin_dir.join(exe_name(tool)), b"BIN").unwrap();
        }

        assert_eq!(
            resolve_jdk_home_from_javac(&bin_dir.join(exe_name("javac"))),
            Some(fs::canonicalize(&real_jdk).unwrap())
        );

        #[cfg(unix)]
        {
            let link_dir = root.join("usr-bin-sim");
            fs::create_dir_all(&link_dir).unwrap();
            let symlink_javac = link_dir.join("javac");
            std::os::unix::fs::symlink(bin_dir.join("javac"), &symlink_javac).unwrap();
            assert_eq!(
                resolve_jdk_home_from_javac(&symlink_javac),
                Some(fs::canonicalize(&real_jdk).unwrap())
            );
            // System shim root `/usr` must be rejected even if `/usr/bin/javac` exists.
            assert!(is_system_shim_root(Path::new("/usr")));
            assert!(is_system_shim_root(Path::new("/usr/local")));
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_android_sdk_is_not_usable_and_preflight_eula_runs_upfront() {
        let root = test_temp_dir("empty-sdk-preflight");
        let empty_sdk = root.join("empty-sdk");
        fs::create_dir_all(empty_sdk.join("platforms")).unwrap();
        fs::create_dir_all(empty_sdk.join("build-tools")).unwrap();

        // Empty platforms/ and build-tools/ directories must NOT count as a usable Android SDK.
        assert_eq!(
            crate::build_android::probe_android_sdk_api(&empty_sdk, 24),
            None
        );

        // Preflight EULA must fail up front (before downloading PlaybackEngines or JDK) when SDK is missing.
        let mut no_prompt = |_: &str| -> io::Result<String> { panic!("must not prompt") };
        let err = preflight_android_license_if_needed(
            &[
                InstallTarget::Playback(BuildModule::Android),
                InstallTarget::AndroidTools,
            ],
            false,
            false,
            false,
            &mut no_prompt,
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("--accept-android-license"));

        // When a usable SDK is already installed, AndroidTools does not require EULA consent again...
        assert!(
            !preflight_android_license_if_needed(
                &[InstallTarget::AndroidTools],
                true,
                false,
                false,
                &mut no_prompt,
            )
            .unwrap()
        );
        // ...but AndroidNdk still requires EULA consent up front.
        assert!(
            preflight_android_license_if_needed(
                &[InstallTarget::AndroidNdk],
                true,
                false,
                false,
                &mut no_prompt,
            )
            .is_err()
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn android_sdk_installer_uses_sdkmanager_bat_for_windows_host_os() {
        let root = test_temp_dir("android-sdk-win");
        let cache_root = root.join("cache");
        let fake_jdk = root.join("jdk");
        fs::create_dir_all(&fake_jdk).unwrap();

        let cmdline_zip =
            build_zip_from_entries(&[("cmdline-tools/bin/sdkmanager.bat", b"@echo off\r\n")]);
        let sha1 = sha1_hex(&cmdline_zip);
        let xml = format!(
            r#"<sdk:sdk-repository>
  <remotePackage path="cmdline-tools;latest">
    <archives>
      <archive>
        <complete>
          <size>{}</size>
          <checksum type="sha-1">{sha1}</checksum>
          <url>commandlinetools-win-11076708_latest.zip</url>
        </complete>
        <host-os>windows</host-os>
      </archive>
    </archives>
  </remotePackage>
</sdk:sdk-repository>"#,
            cmdline_zip.len()
        );

        let zip_url =
            format!("{GOOGLE_ANDROID_REPO_BASE_URL}/commandlinetools-win-11076708_latest.zip");
        let mut no_prompt = |_: &str| -> io::Result<String> { panic!("must not prompt") };
        let mut fetch = |url: &str, _: u64| -> Result<Vec<u8>> {
            if url == GOOGLE_ANDROID_REPO_XML_URL {
                Ok(xml.clone().into_bytes())
            } else if url == zip_url {
                Ok(cmdline_zip.clone())
            } else {
                bail!("unexpected url {url}")
            }
        };

        let mut invoked_bin = PathBuf::new();
        install_android_sdk_with(
            &cache_root,
            GOOGLE_ANDROID_REPO_XML_URL,
            GOOGLE_ANDROID_REPO_BASE_URL,
            "windows",
            &fake_jdk,
            false,
            false,
            true,
            false,
            &mut no_prompt,
            &mut fetch,
            |bin, _, _, _| {
                invoked_bin = bin.to_path_buf();
                Ok(())
            },
            |_| {},
        )
        .unwrap();

        assert_eq!(
            invoked_bin.file_name().and_then(|n| n.to_str()),
            Some("sdkmanager.bat")
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn remove_targets_android_tools_emits_done_events_when_absent() {
        let root = test_temp_dir("remove-android-tools-absent");
        let cache_root = root.join("cache");
        let mut events = Vec::new();
        remove_targets_in(
            &["android-tools".to_string()],
            "6.0.7",
            None,
            &cache_root,
            |ev| events.push((ev.event.clone(), ev.target.clone(), ev.stage.clone())),
        )
        .unwrap();
        assert_eq!(
            events,
            vec![
                ("done".to_string(), "jdk".to_string(), "remove".to_string()),
                (
                    "done".to_string(),
                    "android-sdk".to_string(),
                    "remove".to_string()
                ),
            ]
        );
        let _ = fs::remove_dir_all(&root);
    }
}
