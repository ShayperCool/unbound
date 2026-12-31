//! `unbound build android`: standalone Android `.apk` / `.aab` build pipeline.
//!
//! Discovers Android SDK/NDK/JDK (environment variables, default SDK path, or Unity Hub's
//! `PlaybackEngines/AndroidPlayer/`), compiles the project's Android player scripts, packs
//! reachable scenes and assets (skipping `.meta` and `Editor/` files), merges
//! `Assets/Plugins/Android/` (`.so`, `.jar`, `.aar`, `.java`, `AndroidManifest.xml`, Gradle
//! templates), cross-compiles `crates/unbound-android` into `lib/<abi>/libunbound.so`, compiles
//! the `com.unity3d.player.{UnityPlayer,UnityPlayerActivity}` compatibility shim into
//! `classes.dex`, and packages, aligns, signs, and verifies the resulting `.apk`.
#[path = "android_incremental.rs"]
pub mod android_incremental;

use crate::build_android_gradle::{
    self, AndroidDisplayManifestConfig, GradleProjectConfig, GradleSigningConfig,
    ManifestMergeOptions,
};
use crate::pack::docs::{
    DocumentLoadOutcome, build_umesh_document_loader, compact_lighting_data_file_cached,
    extract_prefab_root_info, is_lighting_or_probes_doc, load_documents_with_fallback,
    looks_like_lighting_or_probes_asset, read_yaml_first_file_id,
};
use crate::pack::mesh_strip::MeshChannelStripPlan;
use crate::pack::models::{
    ModelPackOptions, collect_scoped_model_db_entries,
    encode_imported_model_umesh_with_options_and_refs,
};
use crate::pack::ref_scan::{GuidFileIdUsage, scan_files_guid_file_ids};
use crate::pack::shaders::{
    extract_compute_kernel_pragmas, extract_packed_shader_metadata,
    merge_precompiled_shader_headers,
};
use crate::pack::streaming::{
    DEFAULT_UI_THEME_PATH, collect_additional_streaming_assets_rel,
    collect_addressables_files_from_root, export_baked_standalone_resources,
    find_default_resources_file, find_editor_resources_for_ui_theme,
};
use crate::pack::textures::{
    ANDROID_TEXTURE_META_POLICY, encode_hdr_subresources_rgba16f, flatten_imported_subresources,
    hdr_encoding_tag, is_all_subresources_opaque, orient_subresource_for_block_compression,
    parse_texture_meta,
};
use crate::pack::{
    ESSENTIAL_PROJECT_SETTINGS_FILES, is_editor_path, is_excluded_player_assembly,
    is_scripted_importer_meta, packed_asset_kind, parse_meta_guid, replace_packed_paths,
    resolve_unity_source_path,
};
use android_incremental::{
    AAPT2_CACHE_FORMAT_VERSION, APK_PACK_CACHE_FORMAT_VERSION, DEX_CACHE_FORMAT_VERSION,
    IL_REWRITE_CACHE_FORMAT_VERSION, SCRIPTED_CACHE_FORMAT_VERSION, SurgicalSync,
    UDOC_CACHE_FORMAT_VERSION, UdocCacheEntryMeta,
};
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;
use unbound_assets::Importer;
use unbound_compat::CompileMode;
use unbound_project::Project;
use unbound_yaml::{Guid, Value};
use walkdir::WalkDir;
use zip::ZipArchive;

/// Arguments for `unbound build android`.
#[derive(Debug, Clone)]
pub struct AndroidBuildArgs {
    pub project: PathBuf,
    pub out: PathBuf,
    pub abis: Vec<String>,
    pub release: bool,
    pub min_sdk: Option<u32>,
    pub target_sdk: Option<u32>,
    pub package_name: Option<String>,
    pub skip_scripts: bool,
    pub export_gradle: Option<PathBuf>,
    pub gradle: bool,
    pub aab: bool,
    pub run_build_callbacks: bool,
    pub no_build_callbacks: bool,
    pub texture_compression: String,
    pub managed_trim: String,
    pub minify: String,
    pub keystore: Option<PathBuf>,
    pub keystore_pass: Option<String>,
    pub key_alias: Option<String>,
    pub key_pass: Option<String>,
    /// Optional explicit build scene paths (`Assets/.../*.unity`; defaults to enabled
    /// `EditorBuildSettings.scenes`).
    pub scenes: Vec<String>,
    /// Extra C# preprocessor defines forwarded from `BuildPlayerOptions.extraScriptingDefines`.
    pub extra_scripting_defines: Vec<String>,
    /// Skip invoking registered `BuildPlayerWindow` handlers (set automatically during re-entrant
    /// `BuildPipeline.BuildPlayer` execution).
    pub no_build_player_handler: bool,
    /// Optional explicit Android PlaybackEngine template directory (`<dir>` or `<dir>/android`).
    pub playback_engine_dir: Option<PathBuf>,
    /// Wipe incremental Android build caches and staging before building.
    pub clean: bool,
}

/// Supported Android ABIs and their corresponding Rust target triples and NDK Clang prefixes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AndroidAbi {
    Arm64V8a,
    X86_64,
    ArmeabiV7a,
}

impl AndroidAbi {
    pub fn parse(s: &str) -> Result<Self> {
        match s.trim() {
            "arm64-v8a" | "arm64" | "aarch64" => Ok(Self::Arm64V8a),
            "x86_64" | "x64" => Ok(Self::X86_64),
            "armeabi-v7a" | "armv7" | "arm" => Ok(Self::ArmeabiV7a),
            other => bail!(
                "unsupported Android ABI '{other}' (expected arm64-v8a, x86_64, or armeabi-v7a)"
            ),
        }
    }

    pub fn android_name(self) -> &'static str {
        match self {
            Self::Arm64V8a => "arm64-v8a",
            Self::X86_64 => "x86_64",
            Self::ArmeabiV7a => "armeabi-v7a",
        }
    }

    pub fn rust_triple(self) -> &'static str {
        match self {
            Self::Arm64V8a => "aarch64-linux-android",
            Self::X86_64 => "x86_64-linux-android",
            Self::ArmeabiV7a => "armv7-linux-androideabi",
        }
    }

    pub fn cargo_env_triple(self) -> &'static str {
        match self {
            Self::Arm64V8a => "AARCH64_LINUX_ANDROID",
            Self::X86_64 => "X86_64_LINUX_ANDROID",
            Self::ArmeabiV7a => "ARMV7_LINUX_ANDROIDEABI",
        }
    }

    pub fn cc_env_triple(self) -> &'static str {
        match self {
            Self::Arm64V8a => "aarch64_linux_android",
            Self::X86_64 => "x86_64_linux_android",
            Self::ArmeabiV7a => "armv7_linux_androideabi",
        }
    }

    pub fn clang_prefix(self) -> &'static str {
        match self {
            Self::Arm64V8a => "aarch64-linux-android",
            Self::X86_64 => "x86_64-linux-android",
            Self::ArmeabiV7a => "armv7a-linux-androideabi",
        }
    }

    pub fn dotnet_rid(self) -> &'static str {
        match self {
            Self::Arm64V8a => "android-arm64",
            Self::X86_64 => "android-x64",
            Self::ArmeabiV7a => "linux-bionic-arm",
        }
    }

    /// Whether this ABI uses .NET 10 CoreCLR (`android-arm64` / `android-x64`, RyuJIT + Tiered
    /// PGO + Crossgen2 ReadyToRun) instead of 32-bit MonoVM (`linux-bionic-arm`).
    pub fn uses_coreclr(self) -> bool {
        matches!(self, Self::Arm64V8a | Self::X86_64)
    }

    pub fn openssl_target(self) -> &'static str {
        match self {
            Self::Arm64V8a => "android-arm64",
            Self::X86_64 => "android-x86_64",
            Self::ArmeabiV7a => "android-arm",
        }
    }

    pub fn ndk_sysroot_triple(self) -> &'static str {
        match self {
            Self::Arm64V8a => "aarch64-linux-android",
            Self::X86_64 => "x86_64-linux-android",
            Self::ArmeabiV7a => "arm-linux-androideabi",
        }
    }
}

/// Discovered Android SDK, optional NDK, Build-Tools, Platform, and JDK paths.
#[derive(Debug, Clone)]
pub struct AndroidToolchain {
    pub sdk_root: PathBuf,
    pub ndk_root: Option<PathBuf>,
    pub ndk_llvm_bin: Option<PathBuf>,
    pub build_tools: PathBuf,
    pub aapt2: PathBuf,
    pub d8: PathBuf,
    pub zipalign: PathBuf,
    pub apksigner: PathBuf,
    pub android_jar: PathBuf,
    pub target_sdk: u32,
    pub javac: PathBuf,
    #[allow(dead_code)]
    pub java: PathBuf,
    pub keytool: PathBuf,
    pub java_home: Option<PathBuf>,
    #[allow(dead_code)]
    pub bundletool_jar: Option<PathBuf>,
    #[allow(dead_code)]
    pub gradle: Option<PathBuf>,
}

impl AndroidToolchain {
    pub fn discover(requested_target_sdk: Option<u32>, min_sdk: u32) -> Result<Self> {
        let cache_root = unbound_project::cache_root();
        Self::discover_in(&cache_root, requested_target_sdk, min_sdk)
    }

    pub fn discover_in(
        cache_root: &Path,
        requested_target_sdk: Option<u32>,
        min_sdk: u32,
    ) -> Result<Self> {
        let env_sdk = ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
            .into_iter()
            .find_map(|v| {
                std::env::var_os(v)
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from)
            });
        let env_ndk = ["ANDROID_NDK_HOME", "ANDROID_NDK_ROOT", "NDK_HOME"]
            .into_iter()
            .find_map(|v| {
                std::env::var_os(v)
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from)
            });
        let env_java_home = std::env::var_os("JAVA_HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        Self::discover_with_env(
            cache_root,
            env_sdk.as_deref(),
            env_ndk.as_deref(),
            env_java_home.as_deref(),
            true,
            requested_target_sdk,
            min_sdk,
        )
    }

    pub(crate) fn discover_with_env(
        cache_root: &Path,
        env_sdk: Option<&Path>,
        env_ndk: Option<&Path>,
        env_java_home: Option<&Path>,
        include_system_paths: bool,
        requested_target_sdk: Option<u32>,
        min_sdk: u32,
    ) -> Result<Self> {
        let sdk_root = find_android_sdk_with_env(cache_root, env_sdk, include_system_paths)
            .ok_or_else(|| {
                anyhow!(
                    "Android SDK not found. Run `unbound modules install android-tools --accept-android-license`, \
                     set ANDROID_HOME, or install Android SDK in ~/Library/Android/sdk (macOS), \
                     ~/Android/Sdk (Linux), or Unity Hub Android Build Support."
                )
            })?;
        // NDK is optional when building pure-C# Android games with a precompiled Android
        // PlaybackEngine template; local Rust/C++ builds call `require_ndk()` / `clang_for()`.
        let ndk_root =
            find_android_ndk_with_env(Some(&sdk_root), cache_root, env_ndk, include_system_paths);
        let ndk_llvm_bin = ndk_root.as_deref().and_then(find_ndk_llvm_bin);
        let build_tools = find_latest_build_tools(&sdk_root).ok_or_else(|| {
            anyhow!(
                "Android SDK build-tools (aapt2/d8/zipalign/apksigner) not found under {}/build-tools",
                sdk_root.display()
            )
        })?;
        let (target_sdk, android_jar) =
            find_android_platform(&sdk_root, requested_target_sdk, min_sdk)?;
        let (java_home, java, javac, keytool) =
            discover_jdk_with_env(cache_root, env_java_home, include_system_paths)?;
        let bundletool_jar = if include_system_paths {
            find_bundletool()
        } else {
            None
        };
        let gradle = if include_system_paths {
            find_gradle()
        } else {
            None
        };

        Ok(Self {
            aapt2: build_tools.join(exe("aapt2")),
            d8: build_tools.join(bat_or_plain("d8")),
            zipalign: build_tools.join(exe("zipalign")),
            apksigner: build_tools.join(bat_or_plain("apksigner")),
            sdk_root,
            ndk_root,
            ndk_llvm_bin,
            build_tools,
            android_jar,
            target_sdk,
            javac,
            java,
            keytool,
            java_home,
            bundletool_jar,
            gradle,
        })
    }

    pub fn require_ndk(&self) -> Result<(&Path, &Path)> {
        let ndk_root = self.ndk_root.as_deref().ok_or_else(|| {
            anyhow!(
                "Android NDK is required for local native compilation but was not found. \
                 Install a precompiled Android PlaybackEngine (`unbound modules install android`) \
                 or install the NDK (`unbound modules install android-ndk --accept-android-license` / set ANDROID_NDK_HOME)."
            )
        })?;
        let llvm_bin = self.ndk_llvm_bin.as_deref().ok_or_else(|| {
            anyhow!(
                "Android NDK LLVM prebuilt toolchain not found under {}",
                ndk_root.display()
            )
        })?;
        Ok((ndk_root, llvm_bin))
    }

    pub fn clang_for(&self, abi: AndroidAbi, min_sdk: u32) -> Result<PathBuf> {
        let (_, ndk_llvm_bin) = self.require_ndk()?;
        // NDK r27+/r28+ ships API wrappers from 21..35; pick requested min_sdk or nearest higher.
        for api in min_sdk..=36 {
            let candidate = ndk_llvm_bin.join(format!("{}{}-clang", abi.clang_prefix(), api));
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
        bail!(
            "NDK clang for {} (API >= {}) not found in {}",
            abi.android_name(),
            min_sdk,
            ndk_llvm_bin.display()
        )
    }

    pub fn clangxx_for(&self, abi: AndroidAbi, min_sdk: u32) -> Result<PathBuf> {
        let clang = self.clang_for(abi, min_sdk)?;
        Ok(PathBuf::from(format!("{}++", clang.display())))
    }

    pub fn ar(&self) -> Result<PathBuf> {
        let (_, ndk_llvm_bin) = self.require_ndk()?;
        Ok(ndk_llvm_bin.join(exe("llvm-ar")))
    }
}

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

fn bat_or_plain(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.bat")
    } else {
        name.to_string()
    }
}

pub(crate) fn unity_android_player_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let hub_dirs: Vec<PathBuf> = if cfg!(target_os = "macos") {
        vec![PathBuf::from("/Applications/Unity/Hub/Editor")]
    } else if let Some(home) = home_dir() {
        vec![home.join("Unity/Hub/Editor")]
    } else {
        Vec::new()
    };
    for hub in hub_dirs {
        let Ok(entries) = fs::read_dir(&hub) else {
            continue;
        };
        let mut versions: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        versions.reverse();
        for ver in versions {
            for rel in [
                "Editor/Data/PlaybackEngines/AndroidPlayer",
                "PlaybackEngines/AndroidPlayer",
            ] {
                let player = ver.join(rel);
                if player.is_dir() {
                    roots.push(player);
                }
            }
        }
    }
    roots
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

pub(crate) fn find_android_sdk_in(cache_root: &Path) -> Option<PathBuf> {
    let env_sdk = ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
        .into_iter()
        .find_map(|v| {
            std::env::var_os(v)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        });
    find_android_sdk_with_env(cache_root, env_sdk.as_deref(), true)
}

fn find_android_sdk_with_env(
    cache_root: &Path,
    env_sdk: Option<&Path>,
    include_system_paths: bool,
) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(p) = env_sdk {
        candidates.push(p.to_path_buf());
    }
    // Unbound's managed Android SDK cache (`<cache>/unbound/toolchains/android-sdk`).
    candidates.push(crate::modules::managed_android_sdk_dir(cache_root));
    if include_system_paths {
        if let Some(home) = home_dir() {
            candidates.push(home.join("Library/Android/sdk"));
            candidates.push(home.join("Android/Sdk"));
        }
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            candidates.push(PathBuf::from(local_app_data).join("Android/Sdk"));
        }
        for player in unity_android_player_roots() {
            candidates.push(player.join("SDK"));
        }
    }
    // Prefer a complete SDK (with build-tools and a platform >= API 24) so an empty
    // directory such as a stale ~/Android/Sdk does not shadow a usable managed SDK.
    if let Some(usable) = candidates
        .iter()
        .find(|p| probe_android_sdk_api(p, 24).is_some())
    {
        return Some(usable.clone());
    }
    candidates
        .into_iter()
        .find(|p| p.join("platforms").is_dir() && p.join("build-tools").is_dir())
}

pub(crate) fn probe_android_sdk_api(sdk_root: &Path, min_sdk: u32) -> Option<u32> {
    find_latest_build_tools(sdk_root)?;
    find_android_platform(sdk_root, None, min_sdk)
        .ok()
        .map(|(api, _)| api)
}

pub(crate) fn find_android_ndk_in(sdk_root: Option<&Path>, cache_root: &Path) -> Option<PathBuf> {
    let env_ndk = ["ANDROID_NDK_HOME", "ANDROID_NDK_ROOT", "NDK_HOME"]
        .into_iter()
        .find_map(|v| {
            std::env::var_os(v)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        });
    find_android_ndk_with_env(sdk_root, cache_root, env_ndk.as_deref(), true)
}

fn find_android_ndk_with_env(
    sdk_root: Option<&Path>,
    cache_root: &Path,
    env_ndk: Option<&Path>,
    include_system_paths: bool,
) -> Option<PathBuf> {
    if let Some(path) = env_ndk
        && path.join("toolchains/llvm/prebuilt").is_dir()
    {
        return Some(path.to_path_buf());
    }
    let find_in_sdk = |root: &Path| -> Option<PathBuf> {
        let ndk_dir = root.join("ndk");
        let entries = fs::read_dir(&ndk_dir).ok()?;
        let mut versions: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.join("toolchains/llvm/prebuilt").is_dir())
            .collect();
        versions.sort_by(|a, b| compare_version_dir_names(a, b));
        versions.pop()
    };
    if let Some(sdk_root) = sdk_root
        && let Some(latest) = find_in_sdk(sdk_root)
    {
        return Some(latest);
    }
    let managed_sdk = crate::modules::managed_android_sdk_dir(cache_root);
    if sdk_root != Some(managed_sdk.as_path())
        && let Some(latest) = find_in_sdk(&managed_sdk)
    {
        return Some(latest);
    }
    if include_system_paths {
        for player in unity_android_player_roots() {
            let ndk = player.join("NDK");
            if ndk.join("toolchains/llvm/prebuilt").is_dir() {
                return Some(ndk);
            }
        }
    }
    None
}

fn find_ndk_llvm_bin(ndk_root: &Path) -> Option<PathBuf> {
    let prebuilt = ndk_root.join("toolchains/llvm/prebuilt");
    let preferred: &[&str] = if cfg!(target_os = "macos") {
        &["darwin-arm64", "darwin-x86_64"]
    } else if cfg!(target_os = "linux") {
        &["linux-x86_64", "linux-aarch64"]
    } else {
        &["windows-x86_64"]
    };
    for host in preferred {
        let bin = prebuilt.join(host).join("bin");
        if bin.is_dir() {
            return Some(bin);
        }
    }
    fs::read_dir(&prebuilt).ok()?.find_map(|entry| {
        let bin = entry.ok()?.path().join("bin");
        bin.is_dir().then_some(bin)
    })
}

fn find_latest_build_tools(sdk_root: &Path) -> Option<PathBuf> {
    let dir = sdk_root.join("build-tools");
    let mut versions: Vec<PathBuf> = fs::read_dir(&dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.join(exe("aapt2")).is_file()
                && p.join(bat_or_plain("d8")).is_file()
                && p.join(exe("zipalign")).is_file()
                && p.join(bat_or_plain("apksigner")).is_file()
        })
        .collect();
    versions.sort_by(|a, b| compare_version_dir_names(a, b));
    versions.pop()
}

fn find_android_platform(
    sdk_root: &Path,
    requested: Option<u32>,
    min_sdk: u32,
) -> Result<(u32, PathBuf)> {
    let dir = sdk_root.join("platforms");
    let mut installed: Vec<(u32, PathBuf)> = fs::read_dir(&dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter_map(|p| {
            let name = p.file_name()?.to_str()?;
            let api: u32 = name.strip_prefix("android-")?.parse().ok()?;
            let jar = p.join("android.jar");
            jar.is_file().then_some((api, jar))
        })
        .collect();
    installed.sort_by_key(|(api, _)| *api);
    if let Some(req) = requested {
        if let Some(found) = installed.iter().find(|(api, _)| *api == req) {
            return Ok(found.clone());
        }
        bail!(
            "requested Android platform android-{req} not installed in {}",
            dir.display()
        );
    }
    installed
        .into_iter()
        .rev()
        .find(|(api, _)| *api >= min_sdk)
        .ok_or_else(|| {
            anyhow!(
                "no Android SDK platform >= API {min_sdk} found in {}",
                dir.display()
            )
        })
}

pub(crate) fn discover_jdk_in(
    cache_root: &Path,
) -> Result<(Option<PathBuf>, PathBuf, PathBuf, PathBuf)> {
    let env_java_home = std::env::var_os("JAVA_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    discover_jdk_with_env(cache_root, env_java_home.as_deref(), true)
}

fn discover_jdk_with_env(
    cache_root: &Path,
    env_java_home: Option<&Path>,
    include_system_paths: bool,
) -> Result<(Option<PathBuf>, PathBuf, PathBuf, PathBuf)> {
    let mut homes = Vec::new();
    if let Some(h) = env_java_home {
        homes.push(h.to_path_buf());
    }
    // Unbound's managed OpenJDK 17 LTS cache (`<cache>/unbound/toolchains/jdk`).
    if let Some(managed_home) =
        crate::modules::resolve_managed_jdk_home(&crate::modules::managed_jdk_dir(cache_root))
    {
        homes.push(managed_home);
    }
    if include_system_paths {
        for player in unity_android_player_roots() {
            homes.push(player.join("OpenJDK"));
        }
    }
    for home in homes {
        let java = home.join("bin").join(exe("java"));
        let javac = home.join("bin").join(exe("javac"));
        let keytool = home.join("bin").join(exe("keytool"));
        if java.is_file() && javac.is_file() && keytool.is_file() {
            return Ok((Some(home), java, javac, keytool));
        }
    }
    if include_system_paths {
        let java = which_in_path(&exe("java")).ok_or_else(|| {
            anyhow!(
                "JDK not found. Run `unbound modules install jdk` (or `android-tools`), \
                 set JAVA_HOME, or install OpenJDK 17+."
            )
        })?;
        let javac = which_in_path(&exe("javac"))
            .ok_or_else(|| anyhow!("javac not found (install a full JDK, not only a JRE)"))?;
        let keytool = which_in_path(&exe("keytool"))
            .ok_or_else(|| anyhow!("keytool not found (install a full JDK)"))?;
        return Ok((None, java, javac, keytool));
    }
    bail!(
        "JDK not found. Run `unbound modules install jdk` (or `android-tools`), \
         set JAVA_HOME, or install OpenJDK 17+."
    )
}

fn find_bundletool() -> Option<PathBuf> {
    for player in unity_android_player_roots() {
        let tools = player.join("Tools");
        if let Ok(entries) = fs::read_dir(&tools) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("bundletool-all") && n.ends_with(".jar"))
                {
                    return Some(p);
                }
            }
        }
    }
    None
}

fn find_gradle() -> Option<PathBuf> {
    build_android_gradle::find_gradle_executable()
}

fn which_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
}

fn compare_version_dir_names(a: &Path, b: &Path) -> std::cmp::Ordering {
    let parse = |p: &Path| -> Vec<u64> {
        p.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .split(|c: char| !c.is_ascii_digit())
            .filter_map(|s| s.parse::<u64>().ok())
            .collect()
    };
    parse(a).cmp(&parse(b))
}

/// Manifest serialized to `assets/unbound/manifest.json` (matches `unbound-android`).
#[derive(Debug, Serialize)]
struct PackManifest {
    format_version: u32,
    build_id: String,
    product_name: String,
    company_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    cloud_project_id: String,
    package_name: String,
    version_name: String,
    version_code: i32,
    unity_version: String,
    graphics_apis: Vec<String>,
    use_32_bit_display_buffer: bool,
    clear_color: [f32; 4],
    scenes: Vec<PackedScene>,
    managed_assemblies: Vec<String>,
    managed_facades: Vec<String>,
    game_assemblies: Vec<PackedAssembly>,
    native_plugins: Vec<String>,
    preloaded_plugins: Vec<String>,
    assets: Vec<String>,
    asset_index: Vec<PackedAssetEntry>,
    preloaded_assets: Vec<PackedPreloadedAsset>,
    tags: Vec<String>,
    layers: Vec<String>,
    sorting_layers: Vec<PackedSortingLayer>,
    fixed_delta_time: f32,
    maximum_delta_time: f32,
    time_scale: f32,
    color_space: i32,
    transparency_sort_mode: i32,
    transparency_sort_axis: [f32; 3],
    tier_use_hdr: [bool; 3],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    shader_defines: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    shader_headers: BTreeMap<String, String>,
    /// True when `runtime_initializers` was pre-baked at build time from ECMA-335 metadata so
    /// Android can skip full-domain reflection scanning on cold boot.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    has_runtime_initializer_manifest: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    runtime_initializers: Vec<PackedRuntimeInitializer>,
    #[serde(default)]
    active_input_handler: i32,
    #[serde(default)]
    resolution_scaling_mode: i32,
    target_pixel_density: f32,
    resolution_scaling_fixed_dpi_factor: f32,
}

#[derive(Debug, Serialize)]
struct PackedRuntimeInitializer {
    assembly_name: String,
    type_full_name: String,
    method_name: String,
}

#[derive(Debug, Serialize)]
struct PackedPluginScript {
    file_id: i64,
    type_full_name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    is_script_class: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    is_plugin_asset: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    is_nested: bool,
}

#[derive(Debug, Serialize)]
struct PackedSortingLayer {
    name: String,
    id: i32,
    locked: bool,
}

#[derive(Debug, Serialize)]
struct PackedPreloadedAsset {
    guid: String,
    file_id: i64,
}

fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}

pub use unbound_bundle::audio_meta::PackedAudioMeta;

#[derive(Debug, Serialize)]
pub struct PackedAssetEntry {
    pub guid: String,
    pub unity_path: String,
    pub pack_path: String,
    pub kind: String,
    #[serde(skip_serializing_if = "is_zero_i64")]
    pub main_file_id: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub main_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shader_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub texture: Option<PackedTextureMeta>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio: Option<PackedAudioMeta>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PackedSecondaryTexture {
    pub name: String,
    pub guid: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PackedTextureMeta {
    pub srgb: bool,
    pub filter_mode: i32,
    pub wrap_u: i32,
    pub wrap_v: i32,
    pub wrap_w: i32,
    pub aniso_level: i32,
    pub readable: bool,
    pub alpha_is_transparency: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_cubemap: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mipmaps: bool,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub usage_mode: i32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignore_mipmap_limit: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sprites: Vec<PackedSpriteMeta>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub secondary_textures: Vec<PackedSecondaryTexture>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PackedSpriteMeta {
    pub file_id: i64,
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sprite_id: String,
    pub rect: [f32; 4],
    pub pivot: [f32; 2],
    pub border: [f32; 4],
    pub pixels_per_unit: f32,
    pub mesh_type: i32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub polygon: bool,
}

#[derive(Debug, Serialize)]
pub struct PackedScene {
    pub build_index: usize,
    pub unity_path: String,
    pub pack_path: String,
}

#[derive(Debug, Serialize)]
struct PackedAssembly {
    name: String,
    pack_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    plugin_guid: Option<String>,
    scripts: Vec<PackedScript>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    identity_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    identity_version: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    is_reference_assembly: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    has_prebaked_plugin_scripts: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    plugin_scripts: Vec<PackedPluginScript>,
}

fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

#[derive(Debug, Serialize)]
struct PackedScript {
    file_name: String,
    class_name: Option<String>,
    guid: String,
    namespace: Option<String>,
    #[serde(skip_serializing_if = "is_zero_i32")]
    execution_order: i32,
}

/// Entry point for `unbound build android`.
pub fn build_android(args: &AndroidBuildArgs) -> Result<()> {
    build_android_with_runtime(
        args,
        crate::execute_method::RuntimeHandle::Owned(None),
        false,
    )
}

pub(crate) fn build_android_with_runtime(
    args: &AndroidBuildArgs,
    mut managed_runtime: crate::execute_method::RuntimeHandle<'_>,
    from_build_pipeline: bool,
) -> Result<()> {
    let started = Instant::now();
    let abis: Vec<AndroidAbi> = {
        let mut set = BTreeSet::new();
        for a in &args.abis {
            set.insert(AndroidAbi::parse(a)?);
        }
        if set.is_empty() {
            set.insert(AndroidAbi::Arm64V8a);
        }
        set.into_iter().collect()
    };

    let is_aab = args.aab
        || args
            .out
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("aab"));

    let mut project = Project::open_with_options(
        &args.project,
        &unbound_project::OpenOptions {
            allow_unreplaced_unity: true,
            ..Default::default()
        },
    )
    .with_context(|| format!("opening Unity project at {}", args.project.display()))?;
    crate::package_gate::enforce_strict_package_gate(&project)?;

    let mut _callback_native_api: Option<Box<unbound_runtime::native_api::NativeApi>> = None;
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
            bundle_id: args.package_name.clone(),
            skip_scripts: args.skip_scripts,
            no_build_callbacks: args.no_build_callbacks,
            run_build_callbacks: args.run_build_callbacks,
            abis: args.abis.clone(),
            min_sdk: args.min_sdk,
            target_sdk: args.target_sdk,
            export_gradle: args.export_gradle.clone(),
            gradle: args.gradle,
            aab: args.aab,
            texture_compression: Some(args.texture_compression.clone()),
            managed_trim: Some(args.managed_trim.clone()),
            minify: Some(args.minify.clone()),
            keystore: args.keystore.clone(),
            keystore_pass: args.keystore_pass.clone(),
            key_alias: args.key_alias.clone(),
            key_pass: args.key_pass.clone(),
            ..Default::default()
        };
        match crate::execute_method::try_run_build_player_handler(
            &project,
            "Android",
            crate::execute_method::BUILD_TARGET_ANDROID,
            crate::execute_method::BUILD_TARGET_GROUP_ANDROID,
            &args.out,
            &args.scenes,
            !args.release,
            &args.extra_scripting_defines,
            overrides,
            owned_slot,
        )? {
            crate::execute_method::BuildHandlerCheck::Handled(_) => return Ok(()),
            crate::execute_method::BuildHandlerCheck::DomainPreparedWithoutHandler {
                preprocess_count,
                post_generate_gradle_count,
                postprocess_count,
                native_api,
            } => {
                _callback_native_api = Some(native_api);
                preloaded_callbacks = Some(crate::build_callbacks::PreparedBuildCallbacks {
                    preprocess_count,
                    post_generate_gradle_count,
                    postprocess_count,
                    excluded_plugins: Vec::new(),
                    editor_domain_loaded: true,
                });
            }
            crate::execute_method::BuildHandlerCheck::NotPresent => {}
        }
    }

    let settings = &project.settings;
    let product_name = if settings.product_name.trim().is_empty() {
        project
            .root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("UnboundPlayer")
            .to_string()
    } else {
        settings.product_name.trim().to_string()
    };
    let company_name = if settings.company_name.trim().is_empty() {
        "DefaultCompany".to_string()
    } else {
        settings.company_name.trim().to_string()
    };
    let package_name = resolve_package_name(
        args.package_name.as_deref(),
        settings
            .application_identifiers
            .get("Android")
            .map(String::as_str),
        &company_name,
        &product_name,
    );
    let version_name = if settings.bundle_version.trim().is_empty() {
        "1.0".to_string()
    } else {
        settings.bundle_version.trim().to_string()
    };
    let version_code = settings.android_bundle_version_code.max(1);
    let min_sdk = args
        .min_sdk
        .unwrap_or_else(|| (settings.android_min_sdk_version.max(24)) as u32)
        .max(24);
    let requested_target = args.target_sdk.or_else(|| {
        (settings.android_target_sdk_version > 0)
            .then_some(settings.android_target_sdk_version as u32)
    });

    let toolchain = AndroidToolchain::discover(requested_target, min_sdk)?;
    println!(
        "Android toolchain:\n  SDK:         {}\n  NDK:         {}\n  Build-Tools: {}\n  Platform:    android-{}\n  JDK:         {}\n  Gradle:      {}",
        toolchain.sdk_root.display(),
        toolchain
            .ndk_root
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(
                || "not installed (optional with precompiled Android PlaybackEngine)".to_string()
            ),
        toolchain.build_tools.display(),
        toolchain.target_sdk,
        toolchain.javac.display(),
        toolchain
            .gradle
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "not found".to_string()),
    );

    // Shared CoreCLR host (started lazily at most once per process for callbacks + script compile).
    let callbacks_state = if let Some(preloaded) = preloaded_callbacks {
        preloaded
    } else {
        prepare_editor_build_callbacks(&project, args, &mut managed_runtime)?
    };
    let mut editor_domain_prepared = callbacks_state.editor_domain_loaded
        || matches!(
            managed_runtime,
            crate::execute_method::RuntimeHandle::Shared(_)
        );
    let mut additional_streaming_assets = Vec::new();
    if callbacks_state.has_preprocess() {
        let rt = managed_runtime.get_or_init()?;
        let pre = crate::build_callbacks::invoke_build_callbacks_detailed(
            rt,
            "preprocess",
            "Android",
            None,
            &args.out,
            None,
            args.release,
            is_aab,
            0,
            started.elapsed().as_secs_f64() * 1000.0,
            true,
        )?;
        if !pre.invoked.is_empty() {
            println!("Preprocess build callbacks: {}", pre.invoked.join(", "));
        }
        additional_streaming_assets = pre.additional_streaming_assets;
        let merged_preloaded = crate::build_callbacks::merge_post_preprocess_preloaded_assets(
            &mut project.settings.preloaded_assets,
            &project.root,
            pre.preloaded_assets
                .iter()
                .map(|entry| (entry.guid.as_str(), entry.file_id)),
        );
        if merged_preloaded > 0 {
            println!(
                "Merged {merged_preloaded} post-preprocess preloaded asset(s) into Android build"
            );
        }
    }
    let settings = &project.settings;

    // Stage all build intermediates under `<project-data>/android-build/` (never touching Assets/).
    // Preserve staging & incremental caches across builds unless `--clean` or format mismatch.
    let stage = project.unbound_dir().join("android-build");
    if args.clean {
        for cache_name in [
            "android-model-cache",
            "android-tex-cache",
            "android-audio-cache",
            "GeneratedShaders",
        ] {
            let p = project.unbound_dir().join(cache_name);
            if p.exists() {
                let _ = fs::remove_dir_all(&p);
            }
        }
    }
    let _stage_wiped = android_incremental::ensure_stage_format(&stage, args.clean)?;
    let cache_dir = stage.join("cache");
    fs::create_dir_all(&cache_dir)?;

    let assets_stage = stage.join("assets");
    let lib_stage = stage.join("lib");
    let res_stage = stage.join("res");
    let java_stage = stage.join("java");
    let mut stage_sync = SurgicalSync::open(&stage, ".unbound-stage-manifest.json")?;
    let stage_preserve_dirs: Vec<String> = vec![
        "stage-format.txt".to_string(),
        "cache".to_string(),
        "gradle-project".to_string(),
        "aar-extracted".to_string(),
        "direct-work".to_string(),
    ];

    // 1. Stage libunbound.so, .NET 10 Android runtime, and PhysX for each ABI — preferring a
    //    precompiled Android PlaybackEngine template (zero Rust / NDK / dotnet publish required)
    //    and falling back to local workspace builds only inside a source checkout.
    let enable_r2r = validate_android_abi_combination(&abis)?;
    let resolve_opts = crate::modules::MobileResolveOptions {
        override_dir: args.playback_engine_dir.clone(),
        ..Default::default()
    };
    let android_template = crate::modules::resolve_android_playback_engine(&resolve_opts, &abis)?;
    let mut native_sizes: BTreeMap<String, u64> = BTreeMap::new();
    let mut managed_runtime_source_dir: Option<PathBuf> = None;
    let mut managed_runtime_dll_sources: Vec<(String, PathBuf)> = Vec::new();
    let mut runtime_jars: Vec<PathBuf> = Vec::new();

    if let Some(ref template) = android_template {
        println!(
            "Using precompiled Android PlaybackEngine ({}, source={:?}, path={})",
            template.version,
            template.source,
            template.root.display()
        );
        for (idx, &abi) in abis.iter().enumerate() {
            let (raw_bytes, dll_sources, jars, had_physx, dotnet_dir) =
                stage_android_abi_from_template_into_sync(
                    template,
                    abi,
                    &mut stage_sync,
                    idx == 0,
                )?;
            native_sizes.insert(abi.android_name().to_string(), raw_bytes);
            if idx == 0 {
                managed_runtime_dll_sources = dll_sources;
                managed_runtime_source_dir = Some(dotnet_dir);
                runtime_jars = jars;
            }
            if !had_physx {
                if let Ok(workspace_root) = find_workspace_root() {
                    let physx_so =
                        ensure_android_physx_so(&workspace_root, &toolchain, abi, min_sdk)?;
                    stage_sync.add_file(
                        &format!("lib/{}/libunbound_physx.so", abi.android_name()),
                        &physx_so,
                    )?;
                } else {
                    eprintln!(
                        "warning: precompiled Android PlaybackEngine template for {} does not \
                         include libunbound_physx.so and no local Unbound source checkout is \
                         available; 3D physics will be unavailable in this build",
                        abi.android_name()
                    );
                }
            }
        }
    } else {
        let workspace_root = find_workspace_root()?;
        for (idx, &abi) in abis.iter().enumerate() {
            let so_path =
                build_unbound_android_so(&workspace_root, &toolchain, abi, min_sdk, args.release)?;
            let raw_bytes = fs::metadata(&so_path)?.len();
            native_sizes.insert(abi.android_name().to_string(), raw_bytes);
            stage_sync.add_file(
                &format!("lib/{}/libunbound.so", abi.android_name()),
                &so_path,
            )?;

            let publish_dir =
                ensure_android_managed_runtime_published(&workspace_root, abi, enable_r2r)?;
            let (dll_sources, jars) = stage_android_managed_runtime_from_dir_into_sync(
                &publish_dir,
                abi.dotnet_rid(),
                abi.android_name(),
                &mut stage_sync,
                idx == 0,
            )?;
            if idx == 0 {
                managed_runtime_dll_sources = dll_sources;
                managed_runtime_source_dir = Some(publish_dir);
                runtime_jars = jars;
            }
            if !abi.uses_coreclr() {
                let (crypto_so, ssl_so) = ensure_android_openssl_sos(&toolchain, abi, min_sdk)?;
                stage_sync.add_file(
                    &format!("lib/{}/libcrypto.so", abi.android_name()),
                    &crypto_so,
                )?;
                stage_sync.add_file(&format!("lib/{}/libssl.so", abi.android_name()), &ssl_so)?;
            }
            let physx_so = ensure_android_physx_so(&workspace_root, &toolchain, abi, min_sdk)?;
            stage_sync.add_file(
                &format!("lib/{}/libunbound_physx.so", abi.android_name()),
                &physx_so,
            )?;
        }
    }

    // Precompute BLAKE3 content hashes for staged .NET runtime DLLs once in parallel and reuse
    // them in both Cecil IL-rewrite caching and per-DLL ReadyToRun-strip caching.
    let managed_runtime_dll_hashes: std::collections::HashMap<String, String> = {
        use rayon::prelude::*;
        managed_runtime_dll_sources
            .par_iter()
            .filter_map(|(name, path)| {
                android_incremental::hash_file_blake3(path)
                    .ok()
                    .map(|h| (name.clone(), h))
            })
            .collect()
    };

    // 2. Compile managed game scripts for Android (Player mode, UNITY_ANDROID, !UNITY_EDITOR),
    //    collect UnityEngine module facades, and apply Cecil IL passes + PE normalization via
    //    content-hash cache.
    let (
        game_assemblies,
        facade_dll_sources,
        rewritten_game_dll_paths,
        has_runtime_initializer_manifest,
        runtime_initializers,
    ) = if args.skip_scripts {
        (Vec::new(), Vec::new(), Vec::new(), true, Vec::new())
    } else {
        let (mut assemblies, facade_cache_dir, facade_dll_sources, raw_game_dlls, plugin_dll_names) =
            compile_android_scripts_and_facades_incremental(
                &project,
                args.release,
                &args.extra_scripting_defines,
                &mut managed_runtime,
            )?;
        let single_abi_machine = if abis.iter().any(|a| a.uses_coreclr()) {
            match abis.as_slice() {
                [AndroidAbi::Arm64V8a] => Some(0xAA64),
                [AndroidAbi::X86_64] => Some(0x8664),
                _ => None,
            }
        } else {
            None
        };
        let normalize_for_coreclr = abis.iter().any(|a| a.uses_coreclr());
        let mut has_boot_meta = false;
        let mut packed_runtime_inits = Vec::new();
        let mut rewritten_game_paths = Vec::new();
        if !raw_game_dlls.is_empty() {
            let (report, rewritten_dll_dir) = rewrite_and_normalize_game_dlls_cached(
                &mut managed_runtime,
                &cache_dir,
                &project.version.to_string(),
                facade_cache_dir.as_deref(),
                managed_runtime_source_dir.as_deref(),
                &facade_dll_sources,
                &managed_runtime_dll_sources,
                &managed_runtime_dll_hashes,
                &raw_game_dlls,
                &plugin_dll_names,
                normalize_for_coreclr,
                single_abi_machine,
            )?;
            for name in report.output_dll_hashes.keys() {
                let p = rewritten_dll_dir.join(name);
                stage_sync.add_file(&format!("assets/unbound/game/{name}"), &p)?;
                rewritten_game_paths.push(p);
            }

            if let Some(engine_math_file) = report.engine_math_dll {
                let name = engine_math_file.trim_end_matches(".dll").to_string();
                if !assemblies.iter().any(|a| a.name == name) {
                    assemblies.push(PackedAssembly {
                        name,
                        pack_path: format!("game/{engine_math_file}"),
                        plugin_guid: None,
                        scripts: Vec::new(),
                        identity_name: None,
                        identity_version: None,
                        is_reference_assembly: false,
                        has_prebaked_plugin_scripts: false,
                        plugin_scripts: Vec::new(),
                    });
                }
            }
            if report.has_boot_metadata {
                has_boot_meta = true;
                let mut meta_by_lower: std::collections::HashMap<
                    String,
                    &CachedMobileAssemblyBootMetadata,
                > = std::collections::HashMap::with_capacity(report.assembly_metadata.len());
                for (fname, meta) in &report.assembly_metadata {
                    meta_by_lower.insert(fname.to_ascii_lowercase(), meta);
                }
                for asm in &mut assemblies {
                    let fname = Path::new(&asm.pack_path)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("");
                    if let Some(meta) = meta_by_lower.get(&fname.to_ascii_lowercase()) {
                        if !meta.identity_name.is_empty() {
                            asm.identity_name = Some(meta.identity_name.clone());
                        }
                        if !meta.identity_version.is_empty() {
                            asm.identity_version = Some(meta.identity_version.clone());
                        }
                        asm.is_reference_assembly = meta.is_reference_assembly;
                        if asm.plugin_guid.is_some() {
                            asm.has_prebaked_plugin_scripts = true;
                            asm.plugin_scripts = meta
                                .plugin_scripts
                                .iter()
                                .map(|ps| PackedPluginScript {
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
                        .unwrap_or_else(|| {
                            init.assembly_file_name.trim_end_matches(".dll").to_string()
                        });
                    packed_runtime_inits.push(PackedRuntimeInitializer {
                        assembly_name: asm_name,
                        type_full_name: init.type_full_name.clone(),
                        method_name: init.method_name.clone(),
                    });
                }
            }
        }
        (
            assemblies,
            facade_dll_sources,
            rewritten_game_paths,
            has_boot_meta,
            packed_runtime_inits,
        )
    };

    // 3. Collect Android SDK plugins (.so, .jar, .aar, .androidlib, .java, .kt, manifests,
    //    EDM4U *Dependencies.xml, google-services.json, Gradle templates).
    let aar_extract_root = stage.join("aar-extracted");
    let mut plugins =
        build_android_gradle::collect_android_sdk_plugins(&project, &abis, &aar_extract_root)?;
    {
        let mut sdk_sources: Vec<PathBuf> = Vec::new();
        for libs in plugins.native_libs.values() {
            sdk_sources.extend(libs.iter().cloned());
        }
        for libs in plugins.direct_native_libs.values() {
            sdk_sources.extend(libs.iter().cloned());
        }
        sdk_sources.extend(plugins.jars.iter().cloned());
        sdk_sources.extend(plugins.direct_jars.iter().cloned());
        sdk_sources.extend(plugins.aars.iter().cloned());
        sdk_sources.extend(plugins.java_sources.iter().cloned());
        sdk_sources.extend(plugins.direct_java_sources.iter().cloned());
        sdk_sources.extend(plugins.kotlin_sources.iter().cloned());
        sdk_sources.extend(plugins.res_dirs.iter().cloned());
        sdk_sources.extend(plugins.asset_dirs.iter().cloned());
        crate::package_gate::verify_player_outputs(&project, &sdk_sources)?;
    }
    for jar in &runtime_jars {
        plugins.jars.push(jar.clone());
        plugins.direct_jars.push(jar.clone());
    }

    // Stage direct `.so` libraries into `lib_stage` (Gradle merges `.aar`/`.androidlib` `.so`s itself).
    let mut plugin_so_names = BTreeSet::new();
    for libs in plugins.native_libs.values() {
        for lib in libs {
            if let Some(fname) = lib.file_name() {
                plugin_so_names.insert(fname.to_string_lossy().into_owned());
            }
        }
    }
    for (abi_name, libs) in &plugins.direct_native_libs {
        for lib in libs {
            if let Some(fname) = lib.file_name().and_then(|n| n.to_str()) {
                stage_sync.add_file(&format!("lib/{abi_name}/{fname}"), lib)?;
            }
        }
    }
    stage_ndk_cpp_shared_into_sync(
        &toolchain,
        android_template.as_ref(),
        &abis,
        &mut stage_sync,
        &plugins,
    )?;
    if args.release {
        let (stripped_count, before_bytes, after_bytes) =
            stage_sync.strip_planned_release_elfs(&cache_dir.join("android-so-strip"))?;
        if stripped_count > 0 {
            println!(
                "Stripped {stripped_count} staged Android .so library/libraries: {:.2} MiB -> {:.2} MiB",
                before_bytes as f64 / (1024.0 * 1024.0),
                after_bytes as f64 / (1024.0 * 1024.0),
            );
        }
    }

    // 4. Discover reachable build scenes + assets without copying raw files that will be baked.
    let asset_db = project.asset_db();
    let (
        mut packed_scenes,
        mut packed_assets,
        mut asset_index,
        clear_color,
        mut shader_headers,
        mut staged_asset_sources,
        reachable_files,
    ) = discover_android_scenes_and_assets_with_reachable(&project, &asset_db, &args.scenes)?;

    // 4a. Bake ScriptedImporter assets (content-hash cached; lazily prepares Editor domain only
    //     on cache miss so unchanged builds never spin up Editor assemblies for ScriptedImporters).
    if !args.skip_scripts
        && has_android_scripted_importer_assets(&asset_db, &project.root, &asset_index)
    {
        bake_scripted_importer_assets_cached(
            &project,
            &asset_db,
            &cache_dir,
            &mut asset_index,
            &mut staged_asset_sources,
            &mut managed_runtime,
            &mut editor_domain_prepared,
        )?;
    }

    // 4a2. Import reachable `.fbx`/`.obj`/`.dae` models on host into cached `.umesh` blobs.
    bake_android_models_incremental(
        &project,
        &asset_db,
        &mut packed_assets,
        &mut asset_index,
        &mut staged_asset_sources,
    )?;

    // 4a2b. Pre-flatten, run build-time Editor OnValidate() on cache-missed scenes/prefabs/assets,
    //       and binary-encode reachable YAML documents on the host into cached `UYB2` `.udoc`
    //       blobs with exact transitive dep tracking, collecting every serialized Unity class ID
    //       for conservative managed module trimming.
    let on_validate_fp = (!args.skip_scripts)
        .then(|| {
            crate::pack::validate::compute_on_validate_scripts_fingerprint(&project, "Android")
        })
        .flatten();
    let mut doc_validate_ctx = AndroidDocValidateCtx {
        project: &project,
        skip_scripts: args.skip_scripts,
        defer_initialize_on_load: args.no_build_callbacks,
        scripts_fingerprint: on_validate_fp.as_deref(),
        managed_runtime: &mut managed_runtime,
        editor_domain_prepared: &mut editor_domain_prepared,
    };
    let serialized_class_ids = bake_android_yaml_documents_incremental_inner(
        &asset_db,
        &cache_dir,
        &mut packed_scenes,
        &mut packed_assets,
        &mut asset_index,
        &mut staged_asset_sources,
        Some(&mut doc_validate_ctx),
    )?;

    // 4a3. Compress eligible packed textures on host into cached GPU-ready `.utex` containers.
    let tex_mode = AndroidTextureCompression::parse(&args.texture_compression)?;
    compress_android_textures_incremental(
        &project,
        &mut packed_assets,
        &mut asset_index,
        &mut staged_asset_sources,
        tex_mode,
    )?;

    // 4a3a. Compress eligible uncompressed audio clips (`.wav`/`.aif`/`.aiff`) on host into
    //       cached Ogg Vorbis `.ogg` assets honoring `AudioImporter` Android compression settings.
    compress_android_audio_incremental(
        &project,
        &mut packed_assets,
        &mut asset_index,
        &mut staged_asset_sources,
    )?;

    // 4a3b. Stage baked standalone built-in resources (`Resources/ui_default_theme.bin`):
    //       always includes `GameSkin` from `unity default resources`, plus the UI Toolkit
    //       default theme subset when the project uses UI Toolkit assets.
    let has_ui_toolkit_assets = asset_index
        .iter()
        .any(|a| crate::desktop_pack_helpers::is_ui_toolkit_asset_path(&a.unity_path));
    if let Some(cached_theme) =
        stage_android_ui_default_theme_cached(&project, &cache_dir, has_ui_toolkit_assets)?
    {
        stage_sync.add_file(
            &format!(
                "assets/unbound/{}",
                unbound_runtime::editor_resources::BAKED_UI_THEME_REL_PATH
            ),
            &cached_theme,
        )?;
    }

    // 4a3c. Optimize staged .NET BCL & UnityEngine facade assemblies AFTER scene/prefab/asset
    //       discovery so serialized Unity class IDs and packed asset kinds root every required
    //       optional UnityEngine module, deduplicate facades against `managed/`, and strip R2R
    //       per-DLL only for kept assemblies.
    let mut facade_dll_sources = crate::managed_trim::deduplicate_facade_dlls(
        &managed_runtime_dll_sources,
        facade_dll_sources,
    );
    let resolved_trim = crate::managed_trim::AndroidManagedTrimMode::parse(&args.managed_trim)?
        .resolve(args.release);
    if resolved_trim.prune_assemblies
        && !args.skip_scripts
        && !rewritten_game_dll_paths.is_empty()
        && !managed_runtime_dll_sources.is_empty()
    {
        let link_rules = crate::build_ios::scan_unity_link_xml(&project.root, &project.packages)
            .unwrap_or_default();
        let mut extra_assembly_roots = BTreeSet::new();
        if has_ui_toolkit_assets {
            extra_assembly_roots.insert("unityengine.uielementsmodule".to_string());
        }
        for entry in &asset_index {
            match entry.kind.as_str() {
                "audio" => {
                    extra_assembly_roots.insert("unityengine.audiomodule".to_string());
                }
                "video" => {
                    extra_assembly_roots.insert("unityengine.videomodule".to_string());
                }
                "font" => {
                    extra_assembly_roots.insert("unityengine.textrenderingmodule".to_string());
                    extra_assembly_roots.insert("unityengine.textcorefontenginemodule".to_string());
                    extra_assembly_roots.insert("unityengine.textcoretextenginemodule".to_string());
                }
                "model" => {
                    extra_assembly_roots.insert("unityengine.animationmodule".to_string());
                }
                _ => {}
            }
            let lower_path = entry.unity_path.to_ascii_lowercase();
            if lower_path.ends_with(".vfx") {
                extra_assembly_roots.insert("unityengine.vfxmodule".to_string());
            } else if lower_path.ends_with(".playable") || lower_path.ends_with(".signal") {
                extra_assembly_roots.insert("unityengine.directormodule".to_string());
            } else if lower_path.ends_with(".mp4")
                || lower_path.ends_with(".webm")
                || lower_path.ends_with(".mov")
                || lower_path.ends_with(".avi")
            {
                extra_assembly_roots.insert("unityengine.videomodule".to_string());
            }
        }
        let extra_roots = crate::managed_trim::ManagedTrimExtraRoots {
            serialized_class_ids,
            extra_assembly_roots,
        };
        let sel = crate::managed_trim::compute_reachable_managed_assemblies_with_roots(
            &rewritten_game_dll_paths,
            &managed_runtime_dll_sources,
            &facade_dll_sources,
            &link_rules,
            &extra_roots,
        );
        if let Some(reason) = sel.fallback_reason {
            tracing::warn!("Skipping Android managed assembly pruning: {reason}");
        } else {
            let pruned_bytes: u64 = sel
                .pruned_managed
                .iter()
                .chain(sel.pruned_facades.iter())
                .filter_map(|(_, p)| fs::metadata(p).ok().map(|m| m.len()))
                .sum();
            println!(
                "Pruned {} unreachable .NET BCL DLL(s) and {} optional Unity facade(s) ({:.1} MB raw saved; kept {} BCL + {} facades)",
                sel.pruned_managed.len(),
                sel.pruned_facades.len(),
                pruned_bytes as f64 / (1024.0 * 1024.0),
                sel.kept_managed.len(),
                sel.kept_facades.len(),
            );
            managed_runtime_dll_sources = sel.kept_managed;
            facade_dll_sources = sel.kept_facades;
        }
    }

    if resolved_trim.strip_r2r
        && !managed_runtime_dll_sources.is_empty()
        && let Some(ref src_dir) = managed_runtime_source_dir
    {
        let primary_rid = abis
            .first()
            .map(|a| a.dotnet_rid())
            .unwrap_or("android-arm64");
        if let Err(err) = ensure_cached_android_il_dotnet_dlls(
            src_dir,
            primary_rid,
            &mut managed_runtime_dll_sources,
            &managed_runtime_dll_hashes,
            &mut managed_runtime,
        ) {
            tracing::warn!(
                "skipping ReadyToRun strip for Android .NET runtime ({}): {err:#}",
                src_dir.display()
            );
        }
    }

    let mut managed_runtime_dlls = Vec::with_capacity(managed_runtime_dll_sources.len());
    managed_runtime_dll_sources.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, path) in &managed_runtime_dll_sources {
        stage_sync.add_file(&format!("assets/unbound/managed/{name}"), path)?;
        managed_runtime_dlls.push(format!("managed/{name}"));
    }

    let mut managed_facades = Vec::with_capacity(facade_dll_sources.len());
    facade_dll_sources.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, path) in &facade_dll_sources {
        stage_sync.add_file(&format!("assets/unbound/facades/{name}"), path)?;
        managed_facades.push(format!("facades/{name}"));
    }

    // 4a3d. Drop redundant raw shader / compile-time include payloads whose metadata and headers
    //       are already precompiled into `shaders.ushader` and `manifest.shader_headers` (after
    //       `bake_scripted_importer_assets_cached` has finished consuming `.shadergraph` /
    //       `.shadersubgraph` sources).
    prune_android_redundant_staged_assets(
        &mut packed_assets,
        &mut asset_index,
        &mut staged_asset_sources,
        &shader_headers,
    );

    // Schedule all finalized scenes & assets into `stage_sync` — zero raw-file-then-delete disk
    // churn. All baked `.udoc` scenes and YAML assets are packed into a single cached `Stored`
    // `UDP1` solid archive (`assets/unbound/docs.udocpack`) so cross-scene repeated prefabs and
    // thousands of small YAML assets share chunk dictionaries without per-file ZIP window resets.
    // `Assets/StreamingAssets/<rel>` files are staged directly at Unity's APK root `assets/<rel>`
    // (unless `<rel>` collides with the reserved `unbound` namespace) with zero duplication.
    let mut udoc_sources: Vec<(String, PathBuf)> = Vec::new();
    for (pack_rel, src_path) in &staged_asset_sources {
        if pack_rel.ends_with(".udoc") {
            udoc_sources.push((pack_rel.clone(), src_path.clone()));
        } else {
            let stage_rel = android_stage_rel_for_pack_path(pack_rel);
            stage_sync.add_file(&stage_rel, src_path)?;
        }
    }
    if !udoc_sources.is_empty() {
        let (pack_path, stats, from_cache) =
            pack_android_udoc_archive_cached(&cache_dir, &udoc_sources)?;
        stage_sync.add_file("assets/unbound/docs.udocpack", &pack_path)?;
        println!(
            "Packed {} .udoc document(s) into docs.udocpack: {:.2} MiB raw -> {:.2} MiB compressed ({} chunk(s)){}",
            stats.entry_count,
            stats.total_uncompressed_bytes as f64 / (1024.0 * 1024.0),
            stats.total_archive_bytes as f64 / (1024.0 * 1024.0),
            stats.chunk_count,
            if from_cache { " (cached)" } else { "" },
        );
    }

    // 4a4. Append `unbound-compat.json` GUID alias rows AFTER all host baking and texture
    //      compression passes so each physical asset is baked once and alias rows mirror the
    //      final baked `pack_path`, `kind`, and metadata.
    append_compat_asset_index_aliases(&asset_db, &mut asset_index);

    // 4b. Stage Addressables & BuildPlayerProcessor additional StreamingAssets at Unity's APK
    //     root `assets/<rel>` (or `assets/unbound/assets/Assets/StreamingAssets/<rel>` when
    //     `<rel>` collides with the reserved `unbound` namespace) with zero duplication.
    //     When fresh Addressables (`aa/settings.json`) are staged from build callbacks or from
    //     `Library/com.unity.addressables/aa`, purge any pre-existing stale
    //     `Assets/StreamingAssets/aa/` files first so obsolete bundle hashes never accumulate
    //     alongside the fresh catalog.
    let (mut addressables_count, staged_fresh_addressables) =
        stage_additional_android_streaming_assets_into_sync(
            &additional_streaming_assets,
            &mut stage_sync,
            &mut packed_assets,
            &mut asset_index,
        )?;
    if !staged_fresh_addressables {
        addressables_count += stage_addressables_into_sync(
            &project.root,
            &project.unbound_dir(),
            &mut stage_sync,
            &mut packed_assets,
            &mut asset_index,
        )?;
    }
    if addressables_count > 0 {
        println!(
            "Staged {addressables_count} Addressables/StreamingAssets file(s) into StreamingAssets/"
        );
    }

    // 4c. Stage essential `ProjectSettings/*.asset` YAML files and parse runtime settings.
    let project_runtime_settings =
        stage_project_settings_into_sync(&project.root, &mut stage_sync, &mut packed_assets)?;

    let cached_shader_bundle_path = cache_dir.join("last-shaders.ushader");
    let shader_summary = crate::shader_precompile::precompile_project_shaders(
        &project,
        &crate::shader_precompile::PrecompileTarget {
            target_name: "Android",
            device: unbound_graphics::GraphicsDevice::Vulkan,
            extra_shader_files: Vec::new(),
            reachable_files,
        },
        &cached_shader_bundle_path,
    )?;
    println!(
        "Precompiled Android shaders: shaders={}, variants={}, size={:.1} KiB{}",
        shader_summary.shader_count,
        shader_summary.variant_count,
        shader_summary.bundle_bytes as f64 / 1024.0,
        if shader_summary.from_cache {
            " (cached)"
        } else {
            ""
        }
    );
    merge_precompiled_shader_headers(&cached_shader_bundle_path, &mut shader_headers)?;
    stage_sync.add_file("assets/unbound/shaders.ushader", &cached_shader_bundle_path)?;

    // Resolve hashes of all staged `assets/` payloads (both `assets/unbound/` and Unity-layout
    // APK root `StreamingAssets` under `assets/<rel>`) in parallel so `manifest.build_id` is a
    // deterministic content hash (identical on no-op rebuilds so Gradle / zip stay up-to-date,
    // and guaranteed to change whenever any asset, StreamingAsset, script, shader, or setting
    // changes).
    stage_sync.resolve_hashes()?;
    let apk_assets_tree_hash =
        stage_sync.planned_tree_hash("assets/", Some("assets/unbound/manifest.json"));

    let graphics_apis = resolve_android_graphics_apis(settings);
    let mut manifest = PackManifest {
        format_version: 5,
        build_id: String::new(),
        product_name: product_name.clone(),
        company_name: company_name.clone(),
        cloud_project_id: settings.cloud_project_id.clone(),
        package_name: package_name.clone(),
        version_name: version_name.clone(),
        version_code,
        unity_version: project.version.to_string(),
        graphics_apis,
        use_32_bit_display_buffer: settings.use_32_bit_display_buffer,
        clear_color,
        scenes: packed_scenes,
        managed_assemblies: managed_runtime_dlls,
        managed_facades,
        game_assemblies,
        native_plugins: plugin_so_names.into_iter().collect(),
        preloaded_plugins: plugins.preloaded_native_libs.iter().cloned().collect(),
        assets: packed_assets,
        asset_index,
        preloaded_assets: settings
            .preloaded_assets
            .iter()
            .map(|(guid, file_id)| PackedPreloadedAsset {
                guid: guid.to_string(),
                file_id: *file_id,
            })
            .collect(),
        tags: settings.tags.clone(),
        layers: settings.layers.clone(),
        sorting_layers: project_runtime_settings.sorting_layers,
        fixed_delta_time: project_runtime_settings.fixed_delta_time,
        maximum_delta_time: project_runtime_settings.maximum_delta_time,
        time_scale: project_runtime_settings.time_scale,
        color_space: project_runtime_settings.color_space,
        transparency_sort_mode: project_runtime_settings.transparency_sort_mode,
        transparency_sort_axis: project_runtime_settings.transparency_sort_axis,
        tier_use_hdr: [
            settings
                .tier_settings(
                    i64::from(crate::execute_method::BUILD_TARGET_GROUP_ANDROID),
                    0,
                )
                .hdr,
            settings
                .tier_settings(
                    i64::from(crate::execute_method::BUILD_TARGET_GROUP_ANDROID),
                    1,
                )
                .hdr,
            settings
                .tier_settings(
                    i64::from(crate::execute_method::BUILD_TARGET_GROUP_ANDROID),
                    2,
                )
                .hdr,
        ],
        shader_defines: settings
            .shader_defines("Android", unbound_compat::GraphicsDevice::Vulkan)
            .into_iter()
            .map(String::from)
            .collect(),
        active_input_handler: match settings.input_handling {
            unbound_compat::InputHandling::InputManager => 0,
            unbound_compat::InputHandling::InputSystem => 1,
            unbound_compat::InputHandling::Both => 2,
        },
        resolution_scaling_mode: project_runtime_settings.resolution_scaling_mode,
        target_pixel_density: project_runtime_settings.target_pixel_density,
        resolution_scaling_fixed_dpi_factor: project_runtime_settings
            .resolution_scaling_fixed_dpi_factor,
        shader_headers,
        has_runtime_initializer_manifest,
        runtime_initializers,
    };
    let manifest_without_id = serde_json::to_vec(&manifest)?;
    let mut build_id_hasher = blake3::Hasher::new();
    build_id_hasher.update(&manifest_without_id);
    build_id_hasher.update(b"\0");
    build_id_hasher.update(apk_assets_tree_hash.as_bytes());
    manifest.build_id = build_id_hasher.finalize().to_hex().as_str()[..32].to_string();
    stage_sync.add_bytes(
        "assets/unbound/manifest.json",
        serde_json::to_vec(&manifest)?,
    )?;

    // 5. Stage base resources (`strings.xml`, cached mipmap icons) and Java compatibility layer.
    let screen_orientation =
        android_screen_orientation(settings.default_orientation, settings.autorotate);
    stage_sync.add_bytes(
        "res/values/strings.xml",
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<resources>\n    <string name=\"app_name\">{}</string>\n</resources>\n",
            xml_escape(&product_name)
        ),
    )?;
    let has_app_icon = match build_android_gradle::stage_android_app_icons_cached(
        &project,
        &cache_dir,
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

    let (keystore, ks_pass, key_alias, key_pass) = resolve_signing_config(&toolchain, args)?;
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

    let mut stage_manifest = if !run_gradle_mode && args.export_gradle.is_none() {
        schedule_direct_mode_plugin_overlays(&mut stage_sync, &plugins, &package_name)?;
        let (_stats, m) = stage_sync.commit(&stage_preserve_dirs)?;
        m
    } else {
        let (_stats, m) = stage_sync.commit(&stage_preserve_dirs)?;
        m
    };

    // Optional Gradle project export (`--export-gradle`).
    let mut post_generate_gradle_ran_on: Option<PathBuf> = None;
    let mut exported_gradle_sync: Option<build_android_gradle::GradleSyncSummary> = None;
    if let Some(gradle_out) = &args.export_gradle {
        let gradle_sync = build_android_gradle::generate_gradle_project_incremental(
            &GradleProjectConfig {
                out_dir: gradle_out,
                package_name: &package_name,
                product_name: &product_name,
                version_name: &version_name,
                version_code,
                unity_version: &manifest.unity_version,
                min_sdk,
                target_sdk: toolchain.target_sdk,
                screen_orientation,
                is_game: settings.android_is_game,
                display: display_manifest,
                has_app_icon,
                abis: &abis,
                toolchain: &toolchain,
                res_stage: &res_stage,
                java_stage: &java_stage,
                lib_stage: &lib_stage,
                assets_stage: &assets_stage,
                plugins: &plugins,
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
        exported_gradle_sync = Some(gradle_sync);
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
            post_generate_gradle_ran_on = Some(gradle_out.clone());
        }
        println!("Exported Gradle project to {}", gradle_out.display());
    }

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
                let gradle_sync = build_android_gradle::generate_gradle_project_incremental(
                    &GradleProjectConfig {
                        out_dir: &gradle_work_dir,
                        package_name: &package_name,
                        product_name: &product_name,
                        version_name: &version_name,
                        version_code,
                        unity_version: &manifest.unity_version,
                        min_sdk,
                        target_sdk: toolchain.target_sdk,
                        screen_orientation,
                        is_game: settings.android_is_game,
                        display: display_manifest,
                        has_app_icon,
                        abis: &abis,
                        toolchain: &toolchain,
                        res_stage: &res_stage,
                        java_stage: &java_stage,
                        lib_stage: &lib_stage,
                        assets_stage: &assets_stage,
                        plugins: &plugins,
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
                println!(
                    "Synced Gradle project: written={}, unchanged={}, removed={}",
                    gradle_sync.written, gradle_sync.unchanged, gradle_sync.removed
                );
                gradle_sync
            };
            if callbacks_state.has_post_generate_gradle()
                && post_generate_gradle_ran_on.as_deref() != Some(gradle_work_dir.as_path())
            {
                let rt = managed_runtime.get_or_init()?;
                let module_dir = gradle_work_dir.join("app");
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
            let can_cache_gradle = !callbacks_state.has_post_generate_gradle();
            let gradle_signing = GradleSigningConfig {
                keystore: &keystore,
                keystore_pass: &ks_pass,
                key_alias: &key_alias,
                key_pass: &key_pass,
            };
            build_android_gradle::invoke_gradle_build_incremental(
                &gradle_work_dir,
                &toolchain,
                args.release,
                is_aab,
                &args.out,
                &cache_dir,
                &gradle_sync.tree_hash,
                &gradle_sync.external_local_maven_repos,
                &keystore,
                Some(&gradle_signing),
                can_cache_gradle,
                args.clean,
            )?;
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
            print_size_report(&args.out, &native_sizes, started.elapsed(), is_aab)?;
            return Ok(());
        }
    }

    // 6. Direct offline APK pipeline (cached javac/d8 + cached aapt2 + incremental raw-copy zip +
    //    zipalign + apksigner, with verified no-op signed APK reuse).
    if args.export_gradle.is_some() {
        // Export ran against the clean Gradle staging tree; now layer direct-mode plugin overlays.
        let mut direct_sync = SurgicalSync::open(&stage, ".unbound-stage-manifest.json")?;
        for rel in stage_manifest.files.keys() {
            direct_sync.add_file(rel, &stage.join(rel))?;
        }
        schedule_direct_mode_plugin_overlays(&mut direct_sync, &plugins, &package_name)?;
        let (_stats, m) = direct_sync.commit(&stage_preserve_dirs)?;
        stage_manifest = m;
    }

    let direct_work = stage.join("direct-work");
    fs::create_dir_all(&direct_work)?;

    let merged_manifest =
        build_android_gradle::generate_merged_manifest_xml(&ManifestMergeOptions {
            package_name: &package_name,
            version_name: &version_name,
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
                &toolchain,
                &java_stage,
                &plugins.jars,
                min_sdk,
                &cache_dir,
                &stage_manifest,
            )
        },
        || {
            compile_and_link_resources_cached(
                &toolchain,
                &manifest_path,
                &merged_manifest,
                &res_stage,
                &plugins.res_dirs,
                &cache_dir,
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
            &toolchain,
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

    if callbacks_state.has_postprocess() {
        let rt = managed_runtime.get_or_init()?;
        let out_size = fs::metadata(&args.out).map(|m| m.len()).unwrap_or(0);
        let invoked = invoke_build_callbacks(
            rt,
            "postprocess",
            &args.out,
            None,
            args.release,
            false,
            out_size,
            started.elapsed().as_secs_f64() * 1000.0,
            true,
        )?;
        if !invoked.is_empty() {
            println!("Postprocess build callbacks: {}", invoked.join(", "));
        }
    }

    print_size_report(&args.out, &native_sizes, started.elapsed(), false)?;
    Ok(())
}

fn find_workspace_root() -> Result<PathBuf> {
    if let Ok(explicit) = std::env::var("UNBOUND_WORKSPACE_ROOT") {
        let p = PathBuf::from(explicit);
        if p.join("crates/unbound-android/Cargo.toml").is_file() {
            return Ok(p);
        }
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    if let Some(root) = manifest_dir.parent().and_then(Path::parent)
        && root.join("crates/unbound-android/Cargo.toml").is_file()
    {
        return Ok(root.to_path_buf());
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors() {
            if ancestor.join("crates/unbound-android/Cargo.toml").is_file() {
                return Ok(ancestor.to_path_buf());
            }
        }
    }
    bail!(
        "could not locate Unbound workspace containing crates/unbound-android; set UNBOUND_WORKSPACE_ROOT"
    )
}

fn default_android_target_dir(workspace_root: &Path, cache_base: Option<&Path>) -> PathBuf {
    let canonical =
        fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    let ws_hash = blake3::hash(canonical.to_string_lossy().as_bytes()).to_hex();
    let short_hash = &ws_hash.as_str()[..16];
    cache_base
        .map(|cache| {
            cache
                .join("unbound/builds/android-targets")
                .join(short_hash)
        })
        .unwrap_or_else(|| workspace_root.join("target"))
}

fn build_unbound_android_so(
    workspace_root: &Path,
    toolchain: &AndroidToolchain,
    abi: AndroidAbi,
    min_sdk: u32,
    release: bool,
) -> Result<PathBuf> {
    let clang = toolchain.clang_for(abi, min_sdk)?;
    let clangxx = toolchain.clangxx_for(abi, min_sdk)?;
    let ar = toolchain.ar()?;
    let profile = if release { "android-release" } else { "dev" };
    let profile_dir = if release { "android-release" } else { "debug" };

    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let cache = std::env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .or_else(|| home_dir().map(|h| h.join(".cache")));
            default_android_target_dir(workspace_root, cache.as_deref())
        });

    println!(
        "Building libunbound.so ({}, profile={})...",
        abi.android_name(),
        profile
    );
    let mut cmd = Command::new("cargo");
    cmd.current_dir(workspace_root)
        .args([
            "build",
            "-p",
            "unbound-android",
            "--target",
            abi.rust_triple(),
            "--profile",
            profile,
        ])
        .env("CARGO_TARGET_DIR", &target_dir)
        .env(
            format!("CARGO_TARGET_{}_LINKER", abi.cargo_env_triple()),
            &clang,
        )
        .env(format!("CC_{}", abi.cc_env_triple()), &clang)
        .env(format!("CXX_{}", abi.cc_env_triple()), &clangxx)
        .env(format!("AR_{}", abi.cc_env_triple()), &ar);

    // Ensure ~/.cargo/bin is on PATH if invoked from a minimal shell.
    if let Some(home) = home_dir() {
        let cargo_bin = home.join(".cargo/bin");
        let existing = std::env::var_os("PATH").unwrap_or_default();
        let mut paths = vec![cargo_bin];
        paths.extend(std::env::split_paths(&existing));
        if let Ok(joined) = std::env::join_paths(paths) {
            cmd.env("PATH", joined);
        }
    }

    run_checked(&mut cmd, "cargo build unbound-android")?;
    let so = target_dir
        .join(abi.rust_triple())
        .join(profile_dir)
        .join("libunbound.so");
    if !so.is_file() {
        bail!("expected built library at {}", so.display());
    }
    Ok(so)
}

fn prepare_editor_build_callbacks(
    project: &Project,
    args: &AndroidBuildArgs,
    runtime_slot: &mut crate::execute_method::RuntimeHandle<'_>,
) -> Result<crate::build_callbacks::PreparedBuildCallbacks> {
    if args.no_build_callbacks || (args.skip_scripts && !args.run_build_callbacks) {
        return Ok(crate::build_callbacks::PreparedBuildCallbacks::default());
    }
    match runtime_slot {
        crate::execute_method::RuntimeHandle::Shared(_) => {
            Ok(crate::build_callbacks::PreparedBuildCallbacks {
                preprocess_count: 1,
                post_generate_gradle_count: 1,
                postprocess_count: 1,
                excluded_plugins: Vec::new(),
                editor_domain_loaded: true,
            })
        }
        crate::execute_method::RuntimeHandle::Owned(owned_slot) => {
            crate::build_callbacks::prepare_editor_build_callbacks(
                project,
                "Android",
                None,
                &[
                    "IPostGenerateGradleAndroidProject",
                    "AndroidProjectFilesModifier",
                ],
                args.run_build_callbacks,
                args.no_build_callbacks,
                args.skip_scripts,
                owned_slot,
            )
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn invoke_build_callbacks(
    runtime: &unbound_host::ManagedRuntime,
    phase: &str,
    output_path: &Path,
    gradle_path: Option<&Path>,
    release: bool,
    aab: bool,
    total_size: u64,
    elapsed_ms: f64,
    succeeded: bool,
) -> Result<Vec<String>> {
    crate::build_callbacks::invoke_build_callbacks(
        runtime,
        phase,
        "Android",
        None,
        output_path,
        gradle_path,
        release,
        aab,
        total_size,
        elapsed_ms,
        succeeded,
    )
}

/// Schedules `libc++_shared.so` (from NDK or precompiled Android PlaybackEngine template) into
/// `stage_sync` at `lib/<abi>/libc++_shared.so` when any native plugin `.so` for that ABI
/// dynamically depends on `libc++_shared.so` and the project did not already supply it.
fn stage_ndk_cpp_shared_into_sync(
    toolchain: &AndroidToolchain,
    template: Option<&crate::modules::AndroidPlaybackTemplate>,
    abis: &[AndroidAbi],
    stage_sync: &mut SurgicalSync,
    plugins: &build_android_gradle::AndroidSdkPlugins,
) -> Result<()> {
    let sysroot_lib = toolchain
        .ndk_llvm_bin
        .as_deref()
        .and_then(Path::parent)
        .map(|prebuilt_dir| prebuilt_dir.join("sysroot/usr/lib"));
    for &abi in abis {
        let abi_name = abi.android_name();
        let rel = format!("lib/{abi_name}/libc++_shared.so");
        if stage_sync.has_planned(&rel) {
            continue;
        }
        let Some(libs) = plugins.native_libs.get(abi_name) else {
            continue;
        };
        let needs_cpp_shared = libs.iter().any(|p| {
            fs::read(p)
                .map(|bytes| {
                    bytes
                        .windows(b"libc++_shared.so\0".len())
                        .any(|w| w == b"libc++_shared.so\0")
                })
                .unwrap_or(false)
        });
        if !needs_cpp_shared {
            continue;
        }
        if let Some(ref sysroot) = sysroot_lib {
            let candidate = sysroot
                .join(abi.ndk_sysroot_triple())
                .join("libc++_shared.so");
            if candidate.is_file() {
                stage_sync.add_file(&rel, &candidate)?;
                continue;
            }
        }
        if let Some(tpl_cpp) = template.and_then(|t| t.abi_cpp_shared_so(abi)) {
            stage_sync.add_file(&rel, &tpl_cpp)?;
        }
    }
    Ok(())
}

/// Native libraries from the .NET 10 Android runtime pack that are NOT needed when
/// `libunbound.so` hosts `libcoreclr.so` directly via `coreclr_initialize` (omitting apphost and
/// debugger-only libraries saves ~5 MB raw in every APK).
const SKIPPED_DOTNET_NATIVE_LIBS: &[&str] = &[
    "libhostfxr.so",
    "libhostpolicy.so",
    "libmscordaccore.so",
    "libmscordbi.so",
];

/// Validates that the requested Android ABI set can share one `assets/unbound/managed/` payload
/// and returns whether Crossgen2 ReadyToRun should be enabled.
///
/// 64-bit ABIs (`arm64-v8a`, `x86_64`) run CoreCLR while 32-bit `armeabi-v7a` runs MonoVM.
/// `.NET 10` CoreCLR Android runtime packs ship architecture-specific pre-compiled ReadyToRun
/// BCL assemblies (including `System.Private.CoreLib.dll`), so any 64-bit CoreCLR ABI cannot
/// share `assets/unbound/managed/` with another ABI in a single package.
fn validate_android_abi_combination(abis: &[AndroidAbi]) -> Result<bool> {
    let any_coreclr = abis.iter().any(|a| a.uses_coreclr());
    let any_mono = abis.iter().any(|a| !a.uses_coreclr());
    if any_coreclr && any_mono {
        bail!(
            "cannot combine 64-bit CoreCLR ABIs (arm64-v8a/x86_64) with 32-bit MonoVM (armeabi-v7a) \
             in a single Android package because they require different System.Private.CoreLib.dll \
             runtimes; build separate APKs per ABI"
        );
    }
    if any_coreclr && abis.len() > 1 {
        bail!(
            "cannot combine multiple 64-bit CoreCLR ABIs (arm64-v8a + x86_64) in a single Android \
             package because .NET 10 Android CoreCLR runtime packs ship architecture-specific \
             pre-compiled ReadyToRun BCL assemblies (System.Private.CoreLib.dll) that cannot be \
             shared in one assets/unbound/managed/ directory; build separate APKs per ABI"
        );
    }
    Ok(abis.len() == 1 && any_coreclr)
}

/// Collects the native `.so`, managed `.dll`, and companion `.jar` files from a published .NET 10
/// Android runtime directory (validating that `libcoreclr.so` is present).
fn collect_android_managed_runtime_files(
    source_dir: &Path,
    rid: &str,
    include_managed_dlls: bool,
) -> Result<(
    Vec<(String, PathBuf)>,
    Vec<(String, PathBuf)>,
    Vec<(String, PathBuf)>,
)> {
    let mut so_files = Vec::new();
    let mut dll_files = Vec::new();
    let mut jar_files = Vec::new();
    let mut has_coreclr = false;

    for entry in fs::read_dir(source_dir).with_context(|| {
        format!(
            "reading Android managed runtime directory {}",
            source_dir.display()
        )
    })? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.ends_with(".so") {
            if SKIPPED_DOTNET_NATIVE_LIBS.contains(&name) {
                continue;
            }
            if name == "libcoreclr.so" {
                has_coreclr = true;
            }
            so_files.push((name.to_string(), path));
        } else if include_managed_dlls && crate::managed_trim::is_release_managed_dll_name(name) {
            dll_files.push((name.to_string(), path));
        } else if include_managed_dlls && name.ends_with(".jar") {
            jar_files.push((name.to_string(), path));
        }
    }

    if !has_coreclr {
        bail!(
            "Android runtime directory {} for {rid} did not contain libcoreclr.so",
            source_dir.display()
        );
    }
    so_files.sort_by(|a, b| a.0.cmp(&b.0));
    dll_files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut seen_dlls: BTreeSet<String> = BTreeSet::new();
    dll_files.retain(|(name, _)| seen_dlls.insert(name.to_ascii_lowercase()));
    jar_files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok((so_files, dll_files, jar_files))
}

/// Schedules `libunbound.so`, optional `libunbound_physx.so`, and the pre-published .NET 10
/// CoreCLR Android runtime for `abi` from a precompiled Android PlaybackEngine template into
/// `stage_sync`.
#[allow(clippy::type_complexity)]
fn stage_android_abi_from_template_into_sync(
    template: &crate::modules::AndroidPlaybackTemplate,
    abi: AndroidAbi,
    stage_sync: &mut SurgicalSync,
    copy_managed_dlls: bool,
) -> Result<(u64, Vec<(String, PathBuf)>, Vec<PathBuf>, bool, PathBuf)> {
    let so_src = template.abi_libunbound_so(abi);
    if !so_src.is_file() {
        bail!(
            "Android PlaybackEngine template {} is missing {}",
            template.root.display(),
            so_src.display()
        );
    }
    let abi_name = abi.android_name();
    stage_sync.add_file(&format!("lib/{abi_name}/libunbound.so"), &so_src)?;
    let raw_bytes = fs::metadata(&so_src)?.len();

    let mut had_physx = false;
    if let Some(physx_src) = template.abi_physx_so(abi) {
        stage_sync.add_file(&format!("lib/{abi_name}/libunbound_physx.so"), &physx_src)?;
        had_physx = true;
    }

    let dotnet_abi_dir = template.abi_dotnet_dir(abi);
    let (dll_sources, runtime_jars) = stage_android_managed_runtime_from_dir_into_sync(
        &dotnet_abi_dir,
        abi.dotnet_rid(),
        abi_name,
        stage_sync,
        copy_managed_dlls,
    )?;

    Ok((
        raw_bytes,
        dll_sources,
        runtime_jars,
        had_physx,
        dotnet_abi_dir,
    ))
}

#[allow(clippy::type_complexity)]
fn stage_android_managed_runtime_from_dir_into_sync(
    source_dir: &Path,
    rid: &str,
    abi_name: &str,
    stage_sync: &mut SurgicalSync,
    copy_managed_dlls: bool,
) -> Result<(Vec<(String, PathBuf)>, Vec<PathBuf>)> {
    let (so_files, dll_files, jar_files) =
        collect_android_managed_runtime_files(source_dir, rid, copy_managed_dlls)?;
    for (name, path) in so_files {
        stage_sync.add_file(&format!("lib/{abi_name}/{name}"), &path)?;
    }
    let runtime_jars: Vec<PathBuf> = jar_files.into_iter().map(|(_, p)| p).collect();
    Ok((dll_files, runtime_jars))
}

/// Cache format version for per-DLL R2R-stripped IL-only Android `.NET` BCL assemblies.
/// Bumped from 1 -> 2 when switching from a monolithic directory cache to per-DLL content-addressed
/// caching (`v2-{rid}-{host_fp}/{blake3}.dll` + `.keep`) that only strips kept R2R assemblies.
const ANDROID_DOTNET_IL_CACHE_VERSION: u32 = 2;

fn android_il_dotnet_per_dll_cache_dir(cache_root: &Path, rid: &str, host_fp: &str) -> PathBuf {
    let fp_short = &host_fp[..host_fp.len().min(16)];
    cache_root.join("android-dotnet-il-cache").join(format!(
        "v{ANDROID_DOTNET_IL_CACHE_VERSION}-{rid}-{fp_short}"
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AndroidStripReadyToRunReport {
    #[serde(default)]
    stripped: usize,
    #[serde(default)]
    failed: usize,
    #[serde(default)]
    bytes_before: u64,
    #[serde(default)]
    bytes_after: u64,
}

#[derive(Debug, Default)]
pub struct AndroidIlDotnetCachePlan {
    /// `(index_in_kept_dlls, cached_stripped_path)` for assemblies already cached on disk.
    pub hits: Vec<(usize, PathBuf)>,
    /// Assemblies that are already pure-IL (no R2R native header), excluded, or marked `.keep`.
    pub skipped_pure_or_excluded: usize,
    /// `(index_in_kept_dlls, file_name, blake3_hex, orig_len)` for R2R assemblies needing stripping.
    pub misses: Vec<(usize, String, String, u64)>,
}

pub fn plan_android_il_dotnet_cache_entries(
    per_dll_cache_dir: &Path,
    kept_dlls: &[(String, PathBuf)],
    precomputed_hashes: &std::collections::HashMap<String, String>,
    keep_r2r_corelib: bool,
) -> Result<AndroidIlDotnetCachePlan> {
    use rayon::prelude::*;

    enum EntryStatus {
        Hit(usize, PathBuf),
        Skip,
        Miss(usize, String, String, u64),
    }

    let statuses: Vec<Result<EntryStatus>> = kept_dlls
        .par_iter()
        .enumerate()
        .map(|(idx, (name, path))| {
            if keep_r2r_corelib && name.eq_ignore_ascii_case("System.Private.CoreLib.dll") {
                return Ok(EntryStatus::Skip);
            }
            let hash = match precomputed_hashes.get(name) {
                Some(h) => h.clone(),
                None => android_incremental::hash_file_blake3(path)?,
            };
            let cached_dll = per_dll_cache_dir.join(format!("{hash}.dll"));
            if let Ok(meta) = fs::metadata(&cached_dll)
                && meta.is_file()
                && meta.len() > 0
            {
                return Ok(EntryStatus::Hit(idx, cached_dll));
            }
            let keep_marker = per_dll_cache_dir.join(format!("{hash}.keep"));
            if keep_marker.is_file() {
                return Ok(EntryStatus::Skip);
            }
            if !crate::managed_trim::file_has_ready_to_run(path)
                .with_context(|| format!("checking ReadyToRun header of {}", path.display()))?
            {
                return Ok(EntryStatus::Skip);
            }
            let orig_len = fs::metadata(path)
                .with_context(|| format!("stat {} for ReadyToRun strip", path.display()))?
                .len();
            Ok(EntryStatus::Miss(idx, name.clone(), hash, orig_len))
        })
        .collect();

    let mut plan = AndroidIlDotnetCachePlan::default();
    for status in statuses {
        match status? {
            EntryStatus::Hit(idx, p) => plan.hits.push((idx, p)),
            EntryStatus::Skip => plan.skipped_pure_or_excluded += 1,
            EntryStatus::Miss(idx, name, hash, orig_len) => {
                plan.misses.push((idx, name, hash, orig_len))
            }
        }
    }
    Ok(plan)
}

fn install_stripped_android_il_dotnet_outputs(
    per_dll_cache_dir: &Path,
    tmp_dir: &Path,
    misses: Vec<(usize, String, String, u64)>,
    report_failed: usize,
    kept_dlls: &mut [(String, PathBuf)],
) -> Result<(usize, u64, u64)> {
    let mut installed_stripped = 0usize;
    let mut bytes_before = 0u64;
    let mut bytes_after = 0u64;
    for (idx, name, hash, orig_len) in misses {
        let out_file = tmp_dir.join(&name);
        let new_len = fs::metadata(&out_file).map(|m| m.len()).unwrap_or(0);
        if new_len > 0 && new_len < orig_len {
            let dst = per_dll_cache_dir.join(format!("{hash}.dll"));
            crate::incremental::publish_cache_file_atomic(&out_file, &dst)?;
            kept_dlls[idx].1 = dst;
            installed_stripped += 1;
            bytes_before = bytes_before.saturating_add(orig_len);
            bytes_after = bytes_after.saturating_add(new_len);
        } else if report_failed == 0 && new_len >= orig_len {
            // Only record `.keep` when the stripper succeeded cleanly (`failed == 0`) and
            // confirmed the assembly did not shrink — never poison the global cache on transient
            // failures or missing outputs.
            let keep_marker = per_dll_cache_dir.join(format!("{hash}.keep"));
            let _ = crate::incremental::write_cache_bytes_atomic(&keep_marker, b"keep");
        }
    }
    Ok((installed_stripped, bytes_before, bytes_after))
}

fn ensure_cached_android_il_dotnet_dlls(
    source_dir: &Path,
    rid: &str,
    kept_dlls: &mut [(String, PathBuf)],
    precomputed_hashes: &std::collections::HashMap<String, String>,
    managed_runtime: &mut crate::execute_method::RuntimeHandle<'_>,
) -> Result<()> {
    struct TmpDirGuard(PathBuf);
    impl Drop for TmpDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let keep_r2r_corelib = std::env::var("UNBOUND_ANDROID_KEEP_R2R_CORELIB")
        .ok()
        .is_some_and(|v| matches!(v.trim(), "1" | "true" | "yes"));

    let host_fp = host_managed_fingerprint();
    let per_dll_cache_dir =
        android_il_dotnet_per_dll_cache_dir(&unbound_project::cache_root(), rid, &host_fp);

    let plan = plan_android_il_dotnet_cache_entries(
        &per_dll_cache_dir,
        kept_dlls,
        precomputed_hashes,
        keep_r2r_corelib,
    )?;

    for (idx, cached_path) in plan.hits {
        kept_dlls[idx].1 = cached_path;
    }

    if plan.misses.is_empty() {
        return Ok(());
    }

    fs::create_dir_all(&per_dll_cache_dir)?;

    // Pass `excludeNames` containing every `.dll` in `source_dir` that is NOT in `plan.misses`
    // so Cecil only parses/strips the kept R2R cache misses while still having full `source_dir`
    // assembly resolution available.
    let miss_names_lower: BTreeSet<String> = plan
        .misses
        .iter()
        .map(|(_, name, _, _)| name.to_ascii_lowercase())
        .collect();
    let mut exclude_names: Vec<String> = fs::read_dir(source_dir)
        .with_context(|| format!("reading Android .NET directory {}", source_dir.display()))?
        .filter_map(|e| {
            let p = e.ok()?.path();
            if !p.is_file() {
                return None;
            }
            let name = p.file_name()?.to_str()?.to_string();
            if !name.to_ascii_lowercase().ends_with(".dll") {
                return None;
            }
            (!miss_names_lower.contains(&name.to_ascii_lowercase())).then_some(name)
        })
        .collect();
    exclude_names.sort();

    let tmp_dir = per_dll_cache_dir.join(format!(
        ".tmp-r2r-{}",
        crate::incremental::unique_tmp_suffix()
    ));
    fs::create_dir_all(&tmp_dir)?;
    let _tmp_guard = TmpDirGuard(tmp_dir.clone());

    let runtime = managed_runtime
        .get_or_init()
        .context("starting CoreCLR to strip ReadyToRun native code from Android .NET BCL")?;
    let report: AndroidStripReadyToRunReport = runtime
        .call(
            "strip-r2r-dotnet",
            &json!({
                "sourceDir": source_dir.to_string_lossy(),
                "outputDir": tmp_dir.to_string_lossy(),
                "excludeNames": exclude_names,
                "skipExcludedCopies": true,
            }),
        )
        .context("stripping ReadyToRun native images from Android .NET BCL assemblies")?;
    if report.failed > 0 {
        tracing::warn!(
            "R2R stripper fell back to verbatim copy for {} Android .NET BCL assembly(ies)",
            report.failed
        );
    }

    let (installed_stripped, bytes_before, bytes_after) =
        install_stripped_android_il_dotnet_outputs(
            &per_dll_cache_dir,
            &tmp_dir,
            plan.misses,
            report.failed,
            kept_dlls,
        )?;

    if installed_stripped > 0 {
        let saved_mb = bytes_before.saturating_sub(bytes_after) as f64 / (1024.0 * 1024.0);
        println!(
            "Slimmed {installed_stripped} Android .NET BCL assembly(ies) to IL-only ({:.1} MB -> {:.1} MB, saved {saved_mb:.1} MB raw)",
            bytes_before as f64 / (1024.0 * 1024.0),
            bytes_after as f64 / (1024.0 * 1024.0),
        );
    } else if report.stripped > 0 {
        let saved_mb =
            report.bytes_before.saturating_sub(report.bytes_after) as f64 / (1024.0 * 1024.0);
        println!(
            "Slimmed {} Android .NET BCL assembly(ies) to IL-only (saved {saved_mb:.1} MB raw)",
            report.stripped
        );
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn stage_android_abi_from_template(
    template: &crate::modules::AndroidPlaybackTemplate,
    abi: AndroidAbi,
    abi_lib_dir: &Path,
    managed_out_dir: &Path,
    runtime_jars_dir: &Path,
    copy_managed_dlls: bool,
) -> Result<(u64, Vec<String>, Vec<PathBuf>, bool)> {
    let so_src = template.abi_libunbound_so(abi);
    if !so_src.is_file() {
        bail!(
            "Android PlaybackEngine template {} is missing {}",
            template.root.display(),
            so_src.display()
        );
    }
    fs::create_dir_all(abi_lib_dir)?;
    let so_dest = abi_lib_dir.join("libunbound.so");
    fs::copy(&so_src, &so_dest)
        .with_context(|| format!("copying {} -> {}", so_src.display(), so_dest.display()))?;
    let raw_bytes = fs::metadata(&so_dest)?.len();

    let mut had_physx = false;
    if let Some(physx_src) = template.abi_physx_so(abi) {
        let physx_dest = abi_lib_dir.join("libunbound_physx.so");
        fs::copy(&physx_src, &physx_dest).with_context(|| {
            format!(
                "copying {} -> {}",
                physx_src.display(),
                physx_dest.display()
            )
        })?;
        had_physx = true;
    }

    let dotnet_abi_dir = template.abi_dotnet_dir(abi);
    let (so_files, dll_files, jar_files) = collect_android_managed_runtime_files(
        &dotnet_abi_dir,
        abi.dotnet_rid(),
        copy_managed_dlls,
    )?;
    for (name, path) in so_files {
        fs::copy(&path, abi_lib_dir.join(name))?;
    }
    let mut packed_dlls = Vec::with_capacity(dll_files.len());
    if copy_managed_dlls {
        fs::create_dir_all(managed_out_dir)?;
        for (name, path) in dll_files {
            fs::copy(&path, managed_out_dir.join(&name))?;
            packed_dlls.push(format!("managed/{name}"));
        }
    }
    let mut runtime_jars = Vec::with_capacity(jar_files.len());
    if copy_managed_dlls && !jar_files.is_empty() {
        fs::create_dir_all(runtime_jars_dir)?;
        for (name, path) in jar_files {
            let dest = runtime_jars_dir.join(&name);
            fs::copy(&path, &dest)?;
            runtime_jars.push(dest);
        }
    }
    Ok((raw_bytes, packed_dlls, runtime_jars, had_physx))
}

/// Ensures `managed/Unbound.AndroidHost` is published for `abi`'s .NET Android RID in a
/// content-hash-keyed cache under `~/.cache/unbound/android-runtime/<rid>-<r2r|il>/`, skipping
/// `dotnet publish` + Crossgen2 ReadyToRun whenever the managed engine sources and SDK version
/// are unchanged.
fn ensure_android_managed_runtime_published(
    workspace_root: &Path,
    abi: AndroidAbi,
    enable_r2r: bool,
) -> Result<PathBuf> {
    let csproj = workspace_root.join("managed/Unbound.AndroidHost/Unbound.AndroidHost.csproj");
    if !csproj.is_file() {
        bail!(
            "Unbound.AndroidHost project not found at {}",
            csproj.display()
        );
    }

    let rid = abi.dotnet_rid();
    let mode_tag = if abi.uses_coreclr() {
        if enable_r2r { "r2r" } else { "il" }
    } else {
        "mono"
    };
    let cache_root = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".cache")))
        .unwrap_or_else(|| workspace_root.join("target"));
    let runtime_root = cache_root.join("unbound/android-runtime");

    let dotnet = unbound_host::dotnet_sdk_root()
        .map(|root| root.join(exe("dotnet")))
        .unwrap_or_else(|_| PathBuf::from(exe("dotnet")));
    let dotnet_version = Command::new(&dotnet)
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| dotnet.to_string_lossy().into_owned());

    let fingerprint = android_incremental::compute_android_managed_runtime_fingerprint(
        workspace_root,
        rid,
        abi.uses_coreclr(),
        enable_r2r,
        &dotnet_version,
    )?;
    // Immutable content-addressed directory per fingerprint so concurrent builds and branch
    // switches never race on or overwrite a shared slot.
    let publish_dir = runtime_root.join(format!("{rid}-{mode_tag}-{}", &fingerprint[..16]));

    let runtime_kind = if abi.uses_coreclr() {
        if enable_r2r {
            "CoreCLR + ReadyToRun"
        } else {
            "CoreCLR (IL-only, multi-ABI)"
        }
    } else {
        "MonoVM"
    };

    let stamp_path = publish_dir.join(".unbound-fingerprint");
    if publish_dir.join("libcoreclr.so").is_file()
        && fs::read_to_string(&stamp_path)
            .ok()
            .is_some_and(|s| s.trim() == fingerprint)
    {
        println!("Using cached .NET 10 Android runtime ({rid}, {runtime_kind})");
        return Ok(publish_dir);
    }

    fs::create_dir_all(&runtime_root)?;
    let tmp_dir = runtime_root.join(format!(
        ".tmp-{rid}-{mode_tag}-{}-{}",
        &fingerprint[..8],
        std::process::id()
    ));
    if tmp_dir.exists() {
        let _ = fs::remove_dir_all(&tmp_dir);
    }
    fs::create_dir_all(&tmp_dir)?;

    println!("Publishing .NET 10 Android runtime ({rid}, {runtime_kind})...");
    let mut cmd = Command::new(&dotnet);
    cmd.current_dir(workspace_root)
        .env("DOTNET_HOST_PATH", &dotnet)
        .args([
            "publish",
            &csproj.to_string_lossy(),
            "-c",
            "Release",
            "-r",
            rid,
            "--self-contained",
            "true",
            "-o",
            &tmp_dir.to_string_lossy(),
            "--nologo",
            "-v",
            "minimal",
        ]);
    if abi.uses_coreclr() {
        cmd.arg("-p:UseMonoRuntime=false");
        cmd.arg(if enable_r2r {
            "-p:PublishReadyToRun=true"
        } else {
            "-p:PublishReadyToRun=false"
        });
    }
    if let Err(err) = run_checked(&mut cmd, "dotnet publish Unbound.AndroidHost") {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(err);
    }
    if !tmp_dir.join("libcoreclr.so").is_file() {
        let _ = fs::remove_dir_all(&tmp_dir);
        bail!("dotnet publish for {rid} did not produce libcoreclr.so");
    }
    android_incremental::atomic_write_bytes(
        &tmp_dir.join(".unbound-fingerprint"),
        format!("{fingerprint}\n").as_bytes(),
    )?;
    match fs::rename(&tmp_dir, &publish_dir) {
        Ok(()) => Ok(publish_dir),
        Err(err) => {
            let _ = fs::remove_dir_all(&tmp_dir);
            // If a concurrent build installed the exact same immutable fingerprint dir, reuse it.
            if publish_dir.join("libcoreclr.so").is_file()
                && fs::read_to_string(&stamp_path)
                    .ok()
                    .is_some_and(|s| s.trim() == fingerprint)
            {
                return Ok(publish_dir);
            }
            Err(err).with_context(|| {
                format!(
                    "installing cached Android runtime at {}",
                    publish_dir.display()
                )
            })
        }
    }
}

const ANDROID_OPENSSL_VERSION: &str = "3.4.1";
const ANDROID_OPENSSL_URL: &str =
    "https://github.com/openssl/openssl/releases/download/openssl-3.4.1/openssl-3.4.1.tar.gz";
const ANDROID_OPENSSL_SHA256: &str =
    "002a2d6b30b58bf4bea46c43bdd96365aaf8daa6c428782aa4feee06da197df3";

fn hash_len_prefixed(hasher: &mut blake3::Hasher, bytes: &[u8]) {
    hasher.update(&(bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

fn android_openssl_abi_cache_dir(openssl_root: &Path, abi: AndroidAbi, min_sdk: u32) -> PathBuf {
    let effective_api = min_sdk.max(24);
    openssl_root
        .join(ANDROID_OPENSSL_VERSION)
        .join(format!("api-{effective_api}"))
        .join(abi.android_name())
}

fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<()> {
    use sha2::{Digest, Sha256};
    let mut file =
        fs::File::open(path).with_context(|| format!("opening {} for SHA-256", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = std::io::Read::read(&mut file, &mut buf)
            .with_context(|| format!("reading {} for SHA-256", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let actual_hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    if !actual_hex.eq_ignore_ascii_case(expected_hex) {
        bail!(
            "SHA-256 mismatch for {}: expected {expected_hex}, got {actual_hex}",
            path.display()
        );
    }
    Ok(())
}

/// Ensures OpenSSL 3 (`libcrypto.so` + `libssl.so` with unversioned Android `SONAME`s and
/// `-Wl,-Bsymbolic`) is built/cached for `abi` and returns `(libcrypto.so, libssl.so)`.
fn ensure_android_openssl_sos(
    toolchain: &AndroidToolchain,
    abi: AndroidAbi,
    min_sdk: u32,
) -> Result<(PathBuf, PathBuf)> {
    // Allow explicit override for air-gapped CI or custom prebuilts.
    if let Some(override_dir) = std::env::var_os("UNBOUND_ANDROID_OPENSSL_DIR") {
        let base = PathBuf::from(override_dir);
        let dir = if base.join(abi.android_name()).is_dir() {
            base.join(abi.android_name())
        } else {
            base
        };
        let crypto = dir.join("libcrypto.so");
        let ssl = dir.join("libssl.so");
        if crypto.is_file() && ssl.is_file() {
            return Ok((crypto, ssl));
        }
        bail!(
            "UNBOUND_ANDROID_OPENSSL_DIR={} does not contain libcrypto.so and libssl.so for {}",
            dir.display(),
            abi.android_name()
        );
    }

    let cache_root = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let openssl_root = cache_root.join("unbound/android-openssl");
    let effective_api = min_sdk.max(24);
    let abi_cache = android_openssl_abi_cache_dir(&openssl_root, abi, effective_api);
    let cached_crypto = abi_cache.join("libcrypto.so");
    let cached_ssl = abi_cache.join("libssl.so");

    if !cached_crypto.is_file() || !cached_ssl.is_file() {
        let src_dir = openssl_root.join("src");
        fs::create_dir_all(&src_dir)?;
        let tarball = src_dir.join(format!("openssl-{ANDROID_OPENSSL_VERSION}.tar.gz"));
        let tarball_valid = if tarball.is_file() {
            match verify_file_sha256(&tarball, ANDROID_OPENSSL_SHA256) {
                Ok(()) => true,
                Err(err) => {
                    tracing::warn!(
                        "cached OpenSSL tarball failed verification ({err:#}); discarding"
                    );
                    let _ = fs::remove_file(&tarball);
                    false
                }
            }
        } else {
            false
        };
        if !tarball_valid {
            if std::env::var_os("UNBOUND_OFFLINE").is_some() {
                bail!(
                    "OpenSSL {ANDROID_OPENSSL_VERSION} for Android ({}) is not cached at {} and UNBOUND_OFFLINE is set",
                    abi.android_name(),
                    abi_cache.display()
                );
            }
            println!(
                "Downloading OpenSSL {ANDROID_OPENSSL_VERSION} source for Android TLS/crypto..."
            );
            let tmp_tarball = {
                static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                src_dir.join(format!(
                    "openssl-{ANDROID_OPENSSL_VERSION}.tar.gz.tmp.{}.{seq}",
                    std::process::id()
                ))
            };
            let _ = fs::remove_file(&tmp_tarball);
            let mut dl = Command::new("curl");
            dl.args(["-fsSL", ANDROID_OPENSSL_URL, "-o"])
                .arg(&tmp_tarball);
            if let Err(err) = run_checked(&mut dl, "curl openssl source tarball") {
                let _ = fs::remove_file(&tmp_tarball);
                return Err(err);
            }
            if let Err(err) = verify_file_sha256(&tmp_tarball, ANDROID_OPENSSL_SHA256) {
                let _ = fs::remove_file(&tmp_tarball);
                return Err(err);
            }
            if let Err(err) = fs::rename(&tmp_tarball, &tarball).with_context(|| {
                format!(
                    "moving verified OpenSSL tarball {} -> {}",
                    tmp_tarball.display(),
                    tarball.display()
                )
            }) {
                let _ = fs::remove_file(&tmp_tarball);
                return Err(err);
            }
        }

        let work = {
            static WORK_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let seq = WORK_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            openssl_root.join(format!(
                "build-api-{effective_api}-{}-{}.{seq}",
                abi.android_name(),
                std::process::id()
            ))
        };
        if work.exists() {
            fs::remove_dir_all(&work)?;
        }
        fs::create_dir_all(&work)?;
        let mut tar = Command::new("tar");
        tar.args(["-xzf"])
            .arg(&tarball)
            .arg("-C")
            .arg(&work)
            .arg("--strip-components=1");
        run_checked(&mut tar, "extract openssl tarball")?;

        println!(
            "Cross-compiling OpenSSL {ANDROID_OPENSSL_VERSION} for {} (cached once)...",
            abi.android_name()
        );
        let (ndk_root, ndk_llvm_bin) = toolchain.require_ndk()?;
        let old_path = std::env::var_os("PATH").unwrap_or_default();
        let mut paths = vec![ndk_llvm_bin.to_path_buf()];
        paths.extend(std::env::split_paths(&old_path));
        let joined_path = std::env::join_paths(paths)?;

        let api_flag = format!("-D__ANDROID_API__={}", min_sdk.max(24));
        let mut cfg = Command::new("perl");
        cfg.current_dir(&work)
            .env("ANDROID_NDK_ROOT", ndk_root)
            .env("PATH", &joined_path)
            .args([
                "Configure",
                abi.openssl_target(),
                &api_flag,
                "shared",
                "no-tests",
                "no-apps",
                "no-docs",
                "no-legacy",
                "no-engine",
                "no-comp",
                "no-srp",
                "no-psk",
                "no-gost",
                "no-camellia",
                "no-idea",
                "no-seed",
                "no-md2",
                "no-md4",
                "no-mdc2",
                "no-rc2",
                "no-rc4",
                "no-rc5",
                "no-bf",
                "no-cast",
                "no-aria",
                "no-sm2",
                "no-sm3",
                "no-sm4",
                "no-whirlpool",
                "no-rmd160",
                "no-ct",
                "no-ts",
                "no-cms",
                "no-srtp",
                "no-quic",
                "-Os",
                "-Wl,-Bsymbolic",
            ]);
        run_checked(&mut cfg, "openssl Configure for Android")?;

        // Patch Makefile for unversioned Android SONAME (`libcrypto.so` / `libssl.so`).
        let makefile = work.join("Makefile");
        let mf_text = fs::read_to_string(&makefile)?;
        let mut patched = String::with_capacity(mf_text.len());
        for line in mf_text.lines() {
            let l = if line.starts_with("SHLIB_EXT=.so.") {
                "SHLIB_EXT=.so".to_string()
            } else {
                line.replace("libcrypto.so.3", "libcrypto.so")
                    .replace("libssl.so.3", "libssl.so")
            };
            patched.push_str(&l);
            patched.push('\n');
        }
        fs::write(&makefile, patched)?;

        let jobs = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        let mut make = Command::new("make");
        make.current_dir(&work)
            .env("ANDROID_NDK_ROOT", ndk_root)
            .env("PATH", &joined_path)
            .args([format!("-j{jobs}"), "build_libs".to_string()]);
        run_checked(&mut make, "make build_libs (OpenSSL for Android)")?;

        let built_crypto = work.join("libcrypto.so");
        let built_ssl = work.join("libssl.so");
        let strip = ndk_llvm_bin.join(exe("llvm-strip"));
        if strip.is_file() {
            let _ = Command::new(&strip)
                .args(["--strip-unneeded"])
                .arg(&built_crypto)
                .arg(&built_ssl)
                .status();
        }
        android_incremental::atomic_copy_file(&built_crypto, &cached_crypto)?;
        android_incremental::atomic_copy_file(&built_ssl, &cached_ssl)?;
        let _ = fs::remove_dir_all(&work);
    }

    Ok((cached_crypto, cached_ssl))
}

const ANDROID_PHYSX_CACHE_VERSION: u32 = 3;

fn android_mbedtls_compile_flags(includes: &[PathBuf]) -> Vec<String> {
    let mut f = vec![
        "-O2".into(),
        "-fPIC".into(),
        "-std=c99".into(),
        "-fno-strict-aliasing".into(),
        "-fvisibility=hidden".into(),
        "-w".into(),
        "-DMBEDTLS_THREADING_C".into(),
        "-DMBEDTLS_THREADING_PTHREAD".into(),
    ];
    for inc in includes {
        f.push("-I".into());
        f.push(inc.to_string_lossy().into_owned());
    }
    f
}

fn collect_dirs_recursive(dir: &Path, into: &mut Vec<PathBuf>) -> Result<()> {
    into.push(dir.to_path_buf());
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    entries.sort();
    for entry in entries {
        collect_dirs_recursive(&entry, into)?;
    }
    Ok(())
}

fn collect_ext_recursive(dir: &Path, ext: &str, into: &mut Vec<PathBuf>) -> Result<()> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for entry in entries {
        if entry.is_dir() {
            collect_ext_recursive(&entry, ext, into)?;
        } else if entry.extension().is_some_and(|e| e == ext) {
            into.push(entry);
        }
    }
    Ok(())
}

fn prepare_mbedtls_source(native: &Path) -> Result<PathBuf> {
    let script = native.join("mbedtls/source.py");
    let py = std::env::var_os("PYTHON")
        .unwrap_or_else(|| if cfg!(windows) { "python" } else { "python3" }.into());
    let out = Command::new(&py)
        .arg(&script)
        .output()
        .with_context(|| format!("running {}", script.display()))?;
    if !out.status.success() {
        bail!(
            "preparing Mbed TLS sources failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
}

struct AndroidPhysxSources {
    physx_includes: Vec<PathBuf>,
    physx_sources: Vec<PathBuf>,
    nvcloth_includes: Vec<PathBuf>,
    nvcloth_sources: Vec<PathBuf>,
    mbedtls_root: PathBuf,
    mbedtls_includes: Vec<PathBuf>,
    mbedtls_sources: Vec<PathBuf>,
    tess_includes: Vec<PathBuf>,
    tess_sources: Vec<PathBuf>,
    headers: Vec<PathBuf>,
    physx_shim: PathBuf,
    cloth_shim: PathBuf,
    tls_shim: PathBuf,
}

fn gather_android_physx_sources(workspace_root: &Path) -> Result<AndroidPhysxSources> {
    let native = workspace_root.join("native");
    let physx = native.join("physx");
    let nvcloth = native.join("nvcloth");
    let tess = native.join("libtess2");
    let mbedtls = prepare_mbedtls_source(&native)?;

    let mut physx_includes = Vec::new();
    collect_dirs_recursive(&physx.join("source"), &mut physx_includes)?;
    physx_includes.push(physx.join("include"));
    physx_includes.push(physx.join("pxshared/include"));

    let mut physx_sources = Vec::new();
    collect_ext_recursive(&physx.join("source"), "cpp", &mut physx_sources)?;
    physx_sources.retain(|path| {
        let rel = path.strip_prefix(&physx).unwrap_or(path);
        !rel.components().any(|c| c.as_os_str() == "windows")
    });

    let nvcloth_includes = vec![
        nvcloth.join("include"),
        nvcloth.join("extensions/include"),
        nvcloth.join("src"),
        nvcloth.join("extensions/src"),
        physx.join("pxshared/include"),
    ];
    let mut nvcloth_sources = Vec::new();
    for dir in ["src", "extensions/src"] {
        for entry in fs::read_dir(nvcloth.join(dir))
            .with_context(|| format!("reading {}", nvcloth.join(dir).display()))?
        {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "cpp") {
                nvcloth_sources.push(path);
            }
        }
    }
    nvcloth_sources.push(nvcloth.join("include/NvCloth/ps/PsAllocator.cpp"));
    nvcloth_sources.push(nvcloth.join("src/ps/unix/PsUnixAtomic.cpp"));
    nvcloth_sources.sort();

    let mbedtls_includes = vec![mbedtls.join("include"), mbedtls.join("library")];
    let mut mbedtls_sources = Vec::new();
    collect_ext_recursive(&mbedtls.join("library"), "c", &mut mbedtls_sources)?;

    let tess_includes = vec![tess.join("Include"), tess.join("Source")];
    let mut tess_sources = Vec::new();
    collect_ext_recursive(&tess.join("Source"), "c", &mut tess_sources)?;
    tess_sources.sort();
    tess_sources.push(native.join("unbound_tess.c"));

    let mut headers = Vec::new();
    for dir in ["source", "include", "pxshared"] {
        collect_ext_recursive(&physx.join(dir), "h", &mut headers)?;
        collect_ext_recursive(&physx.join(dir), "inl", &mut headers)?;
    }
    collect_ext_recursive(&nvcloth, "h", &mut headers)?;
    collect_ext_recursive(&nvcloth, "inl", &mut headers)?;
    collect_ext_recursive(&mbedtls.join("include"), "h", &mut headers)?;
    collect_ext_recursive(&mbedtls.join("library"), "h", &mut headers)?;
    collect_ext_recursive(&tess.join("Include"), "h", &mut headers)?;
    collect_ext_recursive(&tess.join("Source"), "h", &mut headers)?;
    headers.sort();

    Ok(AndroidPhysxSources {
        physx_includes,
        physx_sources,
        nvcloth_includes,
        nvcloth_sources,
        mbedtls_root: mbedtls,
        mbedtls_includes,
        mbedtls_sources,
        tess_includes,
        tess_sources,
        headers,
        physx_shim: native.join("unbound_physx.cpp"),
        cloth_shim: native.join("unbound_cloth.cpp"),
        tls_shim: native.join("unbound_tls.c"),
    })
}

fn compute_android_physx_fingerprint(
    workspace_root: &Path,
    sources: &AndroidPhysxSources,
    abi: AndroidAbi,
    min_sdk: u32,
    clang_id: &str,
) -> Result<String> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unbound-android-physx-v");
    hasher.update(&ANDROID_PHYSX_CACHE_VERSION.to_le_bytes());
    hasher.update(abi.rust_triple().as_bytes());
    hasher.update(&min_sdk.to_le_bytes());
    hasher.update(clang_id.as_bytes());

    let mut entries: Vec<(String, &PathBuf)> = sources
        .physx_sources
        .iter()
        .chain(sources.nvcloth_sources.iter())
        .chain(sources.mbedtls_sources.iter())
        .chain(sources.tess_sources.iter())
        .chain(sources.headers.iter())
        .chain([&sources.physx_shim, &sources.cloth_shim, &sources.tls_shim])
        .map(|path| {
            let rel = crate::asset_discovery::relative_source_hash_key(
                workspace_root,
                &sources.mbedtls_root,
                path,
            );
            (rel, path)
        })
        .collect();
    // Sort by normalized relative key so checkouts whose absolute paths fall on opposite sides of
    // mbedtls_root lexicographically still hash headers in the exact same order.
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    {
        use rayon::prelude::*;
        for chunk in entries.chunks(64) {
            let chunk_bytes: Vec<Result<(&str, Vec<u8>)>> = chunk
                .par_iter()
                .map(|(rel, path)| {
                    let bytes =
                        fs::read(path).with_context(|| format!("reading {}", path.display()))?;
                    Ok((rel.as_str(), bytes))
                })
                .collect();
            for item in chunk_bytes {
                let (rel, bytes) = item?;
                hasher.update(&(rel.len() as u64).to_le_bytes());
                hasher.update(rel.as_bytes());
                hasher.update(&(bytes.len() as u64).to_le_bytes());
                hasher.update(&bytes);
            }
        }
    }
    Ok(hasher.finalize().to_hex().to_string())
}

/// Cross-compiles PhysX 4.1, NvCloth 1.1, Mbed TLS 3.6, libtess2, and Unbound's native shims into
/// `libunbound_physx.so` for Android (cached by content hash under `~/.cache/unbound/android-physx/`)
/// and copies it into `abi_lib_dir` so 3D Physics (`Rigidbody`, `Collider`, `CharacterController`,
/// `Physics.Raycast`), Cloth, UI Toolkit fills, and Unity TLS run natively on device.
pub fn stage_android_physx(
    workspace_root: &Path,
    toolchain: &AndroidToolchain,
    abi: AndroidAbi,
    min_sdk: u32,
    abi_lib_dir: &Path,
) -> Result<()> {
    let cached_so = ensure_android_physx_so(workspace_root, toolchain, abi, min_sdk)?;
    fs::create_dir_all(abi_lib_dir)?;
    fs::copy(&cached_so, abi_lib_dir.join("libunbound_physx.so"))?;
    Ok(())
}

fn ensure_android_physx_so(
    workspace_root: &Path,
    toolchain: &AndroidToolchain,
    abi: AndroidAbi,
    min_sdk: u32,
) -> Result<PathBuf> {
    use rayon::prelude::*;

    if let Some(override_dir) = std::env::var_os("UNBOUND_ANDROID_PHYSX_DIR") {
        let base = PathBuf::from(override_dir);
        let dir = if base.join(abi.android_name()).is_dir() {
            base.join(abi.android_name())
        } else {
            base
        };
        let so = dir.join("libunbound_physx.so");
        if so.is_file() {
            return Ok(so);
        }
        bail!(
            "UNBOUND_ANDROID_PHYSX_DIR={} does not contain libunbound_physx.so for {}",
            dir.display(),
            abi.android_name()
        );
    }

    let api_level = min_sdk.max(24);
    let (_, ndk_llvm_bin) = toolchain.require_ndk()?;
    let clang = toolchain.clang_for(abi, api_level)?;
    let clangxx = toolchain.clangxx_for(abi, api_level)?;
    let ar = toolchain.ar()?;

    let clang_ver = Command::new(&clangxx)
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_else(|_| clangxx.to_string_lossy().into_owned());

    let sources = gather_android_physx_sources(workspace_root)?;
    let fingerprint =
        compute_android_physx_fingerprint(workspace_root, &sources, abi, api_level, &clang_ver)?;

    let cache_root = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let cache_dir = cache_root
        .join("unbound/android-physx")
        .join(abi.android_name())
        .join(&fingerprint);
    let cached_so = cache_dir.join("libunbound_physx.so");

    if !cached_so.is_file() {
        let started = Instant::now();
        println!(
            "Cross-compiling libunbound_physx.so ({}, PhysX 4.1 + NvCloth + Mbed TLS + libtess2, cached once)...",
            abi.android_name()
        );
        let work = cache_root.join("unbound/android-physx").join(format!(
            "build-{}-{}",
            abi.android_name(),
            std::process::id()
        ));
        if work.exists() {
            let _ = fs::remove_dir_all(&work);
        }
        fs::create_dir_all(&work)?;

        let build_result: Result<()> = (|| {
            let physx_flags: Vec<String> = {
                let mut f = vec![
                    "-O2".into(),
                    "-fPIC".into(),
                    "-std=c++14".into(),
                    "-fno-rtti".into(),
                    "-fno-exceptions".into(),
                    "-fno-strict-aliasing".into(),
                    "-ffp-contract=off".into(),
                    "-fvisibility=hidden".into(),
                    "-w".into(),
                    "-DANDROID".into(),
                    "-DNDEBUG".into(),
                    "-DPX_SUPPORT_PVD=0".into(),
                    "-DPX_PHYSX_STATIC_LIB".into(),
                    "-DDISABLE_CUDA_PHYSX".into(),
                    "-DPX_NVTX=0".into(),
                    "-DPX_COOKING".into(),
                ];
                for inc in &sources.physx_includes {
                    f.push("-I".into());
                    f.push(inc.to_string_lossy().into_owned());
                }
                f
            };

            let nvcloth_flags: Vec<String> = {
                let mut f = vec![
                    "-O2".into(),
                    "-fPIC".into(),
                    "-std=c++14".into(),
                    "-fno-rtti".into(),
                    "-fno-exceptions".into(),
                    "-fno-strict-aliasing".into(),
                    "-ffp-contract=off".into(),
                    "-fvisibility=hidden".into(),
                    "-w".into(),
                    "-DANDROID".into(),
                    "-DNDEBUG".into(),
                    "-DNV_CLOTH_ENABLE_CUDA=0".into(),
                    "-DNV_CLOTH_ENABLE_DX11=0".into(),
                ];
                if matches!(abi, AndroidAbi::Arm64V8a | AndroidAbi::ArmeabiV7a) {
                    f.push("-U__ARM_NEON".into());
                    f.push("-U__ARM_NEON__".into());
                }
                for inc in &sources.nvcloth_includes {
                    f.push("-I".into());
                    f.push(inc.to_string_lossy().into_owned());
                }
                f
            };

            let mbedtls_flags = android_mbedtls_compile_flags(&sources.mbedtls_includes);

            let tess_flags: Vec<String> = {
                let mut f = vec![
                    "-O2".into(),
                    "-fPIC".into(),
                    "-ffp-contract=off".into(),
                    "-fvisibility=hidden".into(),
                    "-w".into(),
                    "-DNDEBUG".into(),
                ];
                for inc in &sources.tess_includes {
                    f.push("-I".into());
                    f.push(inc.to_string_lossy().into_owned());
                }
                f
            };

            let compile_group = |tag: &str,
                                 compiler: &Path,
                                 flags: &[String],
                                 files: &[PathBuf]|
             -> Result<Vec<PathBuf>> {
                let obj_dir = work.join(tag);
                fs::create_dir_all(&obj_dir)?;
                let objs: Vec<Result<PathBuf>> = files
                    .par_iter()
                    .enumerate()
                    .map(|(i, src)| {
                        let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("obj");
                        let obj = obj_dir.join(format!("{i:04}_{stem}.o"));
                        let out = Command::new(compiler)
                            .args(flags)
                            .arg("-c")
                            .arg(src)
                            .arg("-o")
                            .arg(&obj)
                            .output()
                            .with_context(|| format!("compiling {}", src.display()))?;
                        if !out.status.success() {
                            bail!(
                                "compiling {} failed:\n{}",
                                src.display(),
                                String::from_utf8_lossy(&out.stderr)
                            );
                        }
                        Ok(obj)
                    })
                    .collect();
                objs.into_iter().collect()
            };

            let archive_objs = |name: &str, objs: &[PathBuf]| -> Result<PathBuf> {
                let archive_path = work.join(format!("lib{name}.a"));
                let mut cmd = Command::new(&ar);
                cmd.arg("rcs").arg(&archive_path).args(objs);
                run_checked(&mut cmd, &format!("llvm-ar lib{name}.a"))?;
                Ok(archive_path)
            };

            let physx_objs =
                compile_group("physx", &clangxx, &physx_flags, &sources.physx_sources)?;
            let physx_a = archive_objs("unbound_physx_sdk", &physx_objs)?;

            let nvcloth_objs = compile_group(
                "nvcloth",
                &clangxx,
                &nvcloth_flags,
                &sources.nvcloth_sources,
            )?;
            let nvcloth_a = archive_objs("unbound_nvcloth_sdk", &nvcloth_objs)?;

            let mbedtls_objs =
                compile_group("mbedtls", &clang, &mbedtls_flags, &sources.mbedtls_sources)?;
            let mbedtls_a = archive_objs("unbound_mbedtls_sdk", &mbedtls_objs)?;

            let tess_objs = compile_group("tess", &clang, &tess_flags, &sources.tess_sources)?;
            let physx_shim_objs = compile_group(
                "shim_physx",
                &clangxx,
                &physx_flags,
                std::slice::from_ref(&sources.physx_shim),
            )?;
            let cloth_shim_objs = compile_group(
                "shim_cloth",
                &clangxx,
                &nvcloth_flags,
                std::slice::from_ref(&sources.cloth_shim),
            )?;
            let tls_shim_objs = compile_group(
                "shim_tls",
                &clang,
                &mbedtls_flags,
                std::slice::from_ref(&sources.tls_shim),
            )?;

            let built_so = work.join("libunbound_physx.so");
            let mut link = Command::new(&clangxx);
            link.args([
                "-shared",
                "-static-libstdc++",
                "-Wl,--exclude-libs,ALL",
                "-Wl,-soname,libunbound_physx.so",
                "-Wl,--gc-sections",
                "-o",
            ])
            .arg(&built_so)
            .args(&physx_shim_objs)
            .args(&cloth_shim_objs)
            .args(&tls_shim_objs)
            .args(&tess_objs)
            .arg(&physx_a)
            .arg(&nvcloth_a)
            .arg(&mbedtls_a)
            .args(["-llog", "-lm", "-ldl"]);
            run_checked(&mut link, "link libunbound_physx.so for Android")?;

            let strip = ndk_llvm_bin.join(exe("llvm-strip"));
            if strip.is_file() {
                let _ = Command::new(&strip)
                    .args(["--strip-unneeded"])
                    .arg(&built_so)
                    .status();
            }

            fs::create_dir_all(&cache_dir)?;
            let tmp_cache = cache_dir.join(format!("libunbound_physx.{}.tmp", std::process::id()));
            fs::copy(&built_so, &tmp_cache)?;
            fs::rename(&tmp_cache, &cached_so)?;
            println!(
                "Built libunbound_physx.so ({}, {:.2} MB) in {:.1}s",
                abi.android_name(),
                fs::metadata(&cached_so).map(|m| m.len()).unwrap_or(0) as f64 / (1024.0 * 1024.0),
                started.elapsed().as_secs_f64()
            );
            Ok(())
        })();

        let _ = fs::remove_dir_all(&work);
        build_result?;
    }

    Ok(cached_so)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CachedMobilePluginScriptMetadata {
    file_id: i64,
    type_full_name: String,
    is_script_class: bool,
    is_plugin_asset: bool,
    is_nested: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CachedMobileAssemblyBootMetadata {
    identity_name: String,
    identity_version: String,
    is_reference_assembly: bool,
    plugin_scripts: Vec<CachedMobilePluginScriptMetadata>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CachedMobileRuntimeInitMethodMetadata {
    assembly_file_name: String,
    type_full_name: String,
    method_name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CachedIlRewriteReport {
    format_version: u32,
    rewritten: usize,
    passes_executed: Vec<String>,
    engine_math_dll: Option<String>,
    has_boot_metadata: bool,
    assembly_metadata: BTreeMap<String, CachedMobileAssemblyBootMetadata>,
    runtime_init_methods: Vec<CachedMobileRuntimeInitMethodMetadata>,
    output_dll_hashes: BTreeMap<String, String>,
}

impl CachedIlRewriteReport {
    fn from_report(
        report: crate::il_passes::MobileIlRewriteReport,
        output_dll_hashes: BTreeMap<String, String>,
    ) -> Self {
        let assembly_metadata = report
            .assembly_metadata
            .into_iter()
            .map(|(k, v)| {
                (
                    k,
                    CachedMobileAssemblyBootMetadata {
                        identity_name: v.identity_name,
                        identity_version: v.identity_version,
                        is_reference_assembly: v.is_reference_assembly,
                        plugin_scripts: v
                            .plugin_scripts
                            .into_iter()
                            .map(|ps| CachedMobilePluginScriptMetadata {
                                file_id: ps.file_id,
                                type_full_name: ps.type_full_name,
                                is_script_class: ps.is_script_class,
                                is_plugin_asset: ps.is_plugin_asset,
                                is_nested: ps.is_nested,
                            })
                            .collect(),
                    },
                )
            })
            .collect();
        let runtime_init_methods = report
            .runtime_init_methods
            .into_iter()
            .map(|m| CachedMobileRuntimeInitMethodMetadata {
                assembly_file_name: m.assembly_file_name,
                type_full_name: m.type_full_name,
                method_name: m.method_name,
            })
            .collect();
        Self {
            format_version: IL_REWRITE_CACHE_FORMAT_VERSION,
            rewritten: report.rewritten,
            passes_executed: report.passes_executed,
            engine_math_dll: report.engine_math_dll,
            has_boot_metadata: report.has_boot_metadata,
            assembly_metadata,
            runtime_init_methods,
            output_dll_hashes,
        }
    }
}

/// Computes a BLAKE3 fingerprint of the host managed assemblies (`Unbound.Host.dll`, etc.) so any
/// engine update to Cecil IL passes or ScriptedImporter baking invalidates cached outputs.
/// Cached per process via [`std::sync::OnceLock`] since the running host binary's assemblies do
/// not change mid-build.
fn host_managed_fingerprint() -> String {
    use rayon::prelude::*;
    static CACHED: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    CACHED
        .get_or_init(|| {
            let mut hasher = blake3::Hasher::new();
            hasher.update(b"unbound-host-managed-v1");
            if let Ok(dir) = unbound_host::managed_dir()
                && let Ok(rd) = fs::read_dir(&dir)
            {
                let mut dlls: Vec<(String, PathBuf)> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.is_file()
                            && p.extension()
                                .and_then(|e| e.to_str())
                                .is_some_and(|e| e.eq_ignore_ascii_case("dll"))
                    })
                    .filter_map(|p| Some((p.file_name()?.to_str()?.to_string(), p)))
                    .collect();
                dlls.sort_by(|a, b| a.0.cmp(&b.0));
                let hashed: Vec<(String, Option<String>)> = dlls
                    .into_par_iter()
                    .map(|(name, path)| {
                        let h = android_incremental::hash_file_blake3(&path).ok();
                        (name, h)
                    })
                    .collect();
                for (name, h) in hashed {
                    if let Some(h) = h {
                        hasher.update(name.as_bytes());
                        hasher.update(b"\0");
                        hasher.update(h.as_bytes());
                        hasher.update(b"\n");
                    }
                }
            }
            hasher.finalize().to_hex().to_string()
        })
        .clone()
}

#[allow(clippy::type_complexity)]
fn compile_android_scripts_and_facades_incremental(
    project: &Project,
    is_release: bool,
    extra_scripting_defines: &[String],
    runtime_slot: &mut crate::execute_method::RuntimeHandle<'_>,
) -> Result<(
    Vec<PackedAssembly>,
    Option<PathBuf>,
    Vec<(String, PathBuf)>,
    Vec<(String, PathBuf, bool)>,
    Vec<String>,
)> {
    let plugins = unbound_runtime::prepare_plugins(project);
    let graph = project.script_graph_with_plugins(CompileMode::Player, "Android", &plugins)?;
    let mut graph_sources = crate::package_gate::collect_graph_source_paths(&graph);
    graph_sources.extend(
        plugins
            .iter()
            .filter(|p| p.compatible_with("Android"))
            .map(|p| p.file.clone()),
    );
    crate::package_gate::verify_player_outputs(project, &graph_sources)?;
    let runtime = runtime_slot.get_or_init()?;

    // Ensure UnityEngine module facades exist and collect all non-Editor UnityEngine*.dll facades.
    let mut facade_cache_dir = None;
    let mut facade_dll_sources = Vec::new();
    if let Ok(facades) = unbound_runtime::config::ensure_facades(project, runtime) {
        facade_cache_dir = Some(facades.output_dir.clone());
        for entry in fs::read_dir(&facades.output_dir)?.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if crate::managed_trim::is_release_managed_dll_name(name)
                && (name.starts_with("UnityEngine") || name == "netstandard.dll")
                && name != "UnityEngine.CoreModule.dll"
            {
                facade_dll_sources.push((name.to_string(), p));
            }
        }
        facade_dll_sources.sort_by(|a, b| a.0.cmp(&b.0));
    }

    let mut packed_assemblies = Vec::new();
    let mut raw_game_dlls_map: BTreeMap<String, (PathBuf, bool)> = BTreeMap::new();
    if !graph.assemblies.is_empty() {
        let mut request = project.compile_request(
            &graph,
            CompileMode::Player,
            !is_release,
            if is_release {
                unbound_project::CodeOptimization::Release
            } else {
                unbound_project::CodeOptimization::Debug
            },
        );
        for asm in &mut request.assemblies {
            if is_release {
                // Unity Release Android builds do not define `DEVELOPMENT_BUILD` or `DEBUG`.
                asm.defines
                    .retain(|d| d != "DEVELOPMENT_BUILD" && d != "DEBUG");
            }
            for define in extra_scripting_defines {
                let trimmed = define.trim();
                if !trimmed.is_empty() && !asm.defines.iter().any(|d| d == trimmed) {
                    asm.defines.push(trimmed.to_string());
                }
            }
        }
        if !request.assemblies.is_empty() {
            println!(
                "Compiling {} managed script assemblies for Android...",
                request.assemblies.len()
            );
            let response: unbound_project::compile::CompileResponse =
                runtime.call("compile", &request)?;
            if response.failed > 0 {
                for asm in &response.assemblies {
                    if asm.status == "failed" {
                        for err in &asm.errors {
                            eprintln!("  [{}] {err}", asm.name);
                        }
                    }
                }
                bail!(
                    "{} Android script assembly(s) failed to compile",
                    response.failed
                );
            }

            let editor_only_assemblies: BTreeSet<String> = graph
                .assemblies
                .iter()
                .filter(|a| a.editor_only)
                .map(|a| a.name.to_ascii_lowercase())
                .collect();
            let file_aliases = project.compat_guid_aliases_by_file();
            for asm in &response.assemblies {
                let simple = asm.name.trim_end_matches(".dll");
                if is_excluded_player_assembly(simple)
                    || editor_only_assemblies.contains(&simple.to_ascii_lowercase())
                {
                    continue;
                }
                if let Some(dll) = &asm.dll
                    && dll.is_file()
                {
                    let file_name = if asm.name.ends_with(".dll") {
                        asm.name.clone()
                    } else {
                        format!("{}.dll", asm.name)
                    };
                    raw_game_dlls_map.insert(file_name.clone(), (dll.clone(), false));
                    let mut scripts = Vec::new();
                    if let Some(graph_asm) = graph.assemblies.iter().find(|a| a.name == asm.name) {
                        use rayon::prelude::*;
                        let per_source: Vec<Vec<PackedScript>> = graph_asm
                            .sources
                            .par_iter()
                            .map(|src| {
                                let mut out = Vec::new();
                                let Some(stem) = src.file.file_stem().and_then(|s| s.to_str())
                                else {
                                    return out;
                                };
                                let meta_path =
                                    PathBuf::from(format!("{}.meta", src.file.display()));
                                let meta_text = fs::read_to_string(&meta_path).ok();
                                let Some(guid) = meta_text.as_deref().and_then(parse_meta_guid)
                                else {
                                    return out;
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
                                let class =
                                    unbound_project::script_class::read_source_text(&src.file)
                                        .and_then(|text| {
                                            unbound_project::script_class::script_class(&text, stem)
                                        });
                                let (namespace, class_name) = match class {
                                    Some((ns, name)) => (Some(ns), name),
                                    None => (None, stem.to_string()),
                                };
                                let primary_guid = guid.to_string();
                                if let Some(aliases) = file_aliases.get(&src.file).or_else(|| {
                                    file_aliases.get(&unbound_project::landing(&src.file))
                                }) {
                                    for alias in aliases {
                                        if alias != &primary_guid {
                                            out.push(PackedScript {
                                                file_name: stem.to_string(),
                                                class_name: Some(class_name.clone()),
                                                guid: alias.clone(),
                                                namespace: namespace.clone(),
                                                execution_order,
                                            });
                                        }
                                    }
                                }
                                out.push(PackedScript {
                                    file_name: stem.to_string(),
                                    class_name: Some(class_name),
                                    guid: primary_guid,
                                    namespace,
                                    execution_order,
                                });
                                out
                            })
                            .collect();
                        for batch in per_source {
                            scripts.extend(batch);
                        }
                    }
                    packed_assemblies.push(PackedAssembly {
                        name: asm.name.clone(),
                        pack_path: format!("game/{file_name}"),
                        plugin_guid: None,
                        scripts,
                        identity_name: None,
                        identity_version: None,
                        is_reference_assembly: false,
                        has_prebaked_plugin_scripts: false,
                        plugin_scripts: Vec::new(),
                    });
                }
            }
        }
    }

    // Also include Android-compatible precompiled managed plugin DLLs (skipping analyzers and
    // Editor/test DLLs), deduplicated with the same version + release-profile GUID rules as script
    // compilation so the APK ships the exact copy compiled against.
    let eligible_plugins: Vec<&unbound_project::plugins::Plugin> = plugins
        .iter()
        .filter(|plugin| {
            if plugin.analyzer
                || !plugin.compatible_with("Android")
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
    let selected_plugins = unbound_project::assemblies::select_staged_plugins(
        eligible_plugins,
        &graph,
        &project.profile,
    );
    let mut plugin_dll_names = Vec::new();
    for plugin in selected_plugins {
        let name_str = plugin.file_name().to_string();
        let asm_name = name_str.trim_end_matches(".dll").to_string();
        raw_game_dlls_map.insert(name_str.clone(), (plugin.file.clone(), true));
        plugin_dll_names.push(name_str.clone());
        let plugin_meta = PathBuf::from(format!("{}.meta", plugin.file.display()));
        let plugin_guid = fs::read_to_string(&plugin_meta)
            .ok()
            .and_then(|t| parse_meta_guid(&t))
            .map(|g| g.to_string());
        if !packed_assemblies.iter().any(|a| a.name == asm_name) {
            packed_assemblies.push(PackedAssembly {
                name: asm_name,
                pack_path: format!("game/{name_str}"),
                plugin_guid,
                scripts: Vec::new(),
                identity_name: None,
                identity_version: None,
                is_reference_assembly: false,
                has_prebaked_plugin_scripts: false,
                plugin_scripts: Vec::new(),
            });
        }
    }

    let raw_game_dlls: Vec<(String, PathBuf, bool)> = raw_game_dlls_map
        .into_iter()
        .map(|(name, (path, is_plugin))| (name, path, is_plugin))
        .collect();

    Ok((
        packed_assemblies,
        facade_cache_dir,
        facade_dll_sources,
        raw_game_dlls,
        plugin_dll_names,
    ))
}

#[allow(clippy::too_many_arguments)]
fn rewrite_and_normalize_game_dlls_cached(
    runtime_slot: &mut crate::execute_method::RuntimeHandle<'_>,
    cache_dir: &Path,
    unity_release: &str,
    facade_cache_dir: Option<&Path>,
    managed_runtime_dir: Option<&Path>,
    facade_dll_sources: &[(String, PathBuf)],
    managed_runtime_dll_sources: &[(String, PathBuf)],
    precomputed_runtime_hashes: &std::collections::HashMap<String, String>,
    raw_game_dlls: &[(String, PathBuf, bool)],
    plugin_dll_names: &[String],
    normalize_for_coreclr: bool,
    single_abi_machine: Option<u16>,
) -> Result<(CachedIlRewriteReport, PathBuf)> {
    use rayon::prelude::*;

    // Hash game/facade DLLs in parallel and reuse precomputed runtime DLL hashes when available.
    let game_hashes: Vec<Result<(String, String)>> = raw_game_dlls
        .par_iter()
        .map(|(name, path, _)| Ok((name.clone(), android_incremental::hash_file_blake3(path)?)))
        .collect();
    let facade_hashes: Vec<Result<(String, String)>> = facade_dll_sources
        .par_iter()
        .map(|(name, path)| Ok((name.clone(), android_incremental::hash_file_blake3(path)?)))
        .collect();
    let runtime_hashes: Vec<Result<(String, String)>> = managed_runtime_dll_sources
        .par_iter()
        .map(|(name, path)| {
            let h = match precomputed_runtime_hashes.get(name) {
                Some(h) => h.clone(),
                None => android_incremental::hash_file_blake3(path)?,
            };
            Ok((name.clone(), h))
        })
        .collect();

    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unbound-android-il-rewrite-v");
    hasher.update(&IL_REWRITE_CACHE_FORMAT_VERSION.to_le_bytes());
    hasher.update(unity_release.as_bytes());
    hasher.update(b"\0Android\0");
    for pass in crate::il_passes::ALL_MOBILE_IL_PASSES {
        hasher.update(pass.as_bytes());
        hasher.update(b",");
    }
    hasher.update(&[u8::from(normalize_for_coreclr)]);
    hasher.update(&single_abi_machine.unwrap_or(0).to_le_bytes());
    hasher.update(host_managed_fingerprint().as_bytes());
    hasher.update(b"\0game\0");
    for item in game_hashes {
        let (name, h) = item?;
        hasher.update(name.as_bytes());
        hasher.update(b"=");
        hasher.update(h.as_bytes());
        hasher.update(b"\n");
    }
    hasher.update(b"\0plugins\0");
    let mut sorted_plugins: Vec<&str> = plugin_dll_names.iter().map(String::as_str).collect();
    sorted_plugins.sort_unstable();
    for p in sorted_plugins {
        hasher.update(p.as_bytes());
        hasher.update(b"\n");
    }
    hasher.update(b"\0facades\0");
    for item in facade_hashes {
        let (name, h) = item?;
        hasher.update(name.as_bytes());
        hasher.update(b"=");
        hasher.update(h.as_bytes());
        hasher.update(b"\n");
    }
    // `LifetimeChecks.Load(facadeDir)` reads `checked-members.txt` from `facade_cache_dir`.
    if let Some(fdir) = facade_cache_dir {
        let checked_members = fdir.join("checked-members.txt");
        if checked_members.is_file() {
            hasher.update(b"\0checked-members\0");
            hasher.update(android_incremental::hash_file_blake3(&checked_members)?.as_bytes());
        }
    }
    hasher.update(b"\0runtime\0");
    for item in runtime_hashes {
        let (name, h) = item?;
        hasher.update(name.as_bytes());
        hasher.update(b"=");
        hasher.update(h.as_bytes());
        hasher.update(b"\n");
    }
    let key = hasher.finalize().to_hex().to_string();

    let il_cache_root = cache_dir.join("il-rewrite");
    let entry_dir = il_cache_root.join(&key);
    let entry_dlls_dir = entry_dir.join("dlls");
    let report_path = entry_dir.join("report.json");

    if let Ok(bytes) = fs::read(&report_path)
        && let Ok(cached) = serde_json::from_slice::<CachedIlRewriteReport>(&bytes)
        && cached.format_version == IL_REWRITE_CACHE_FORMAT_VERSION
        && !cached.output_dll_hashes.is_empty()
        && cached
            .output_dll_hashes
            .par_iter()
            .all(|(name, expected_hash)| {
                let p = entry_dlls_dir.join(name);
                p.is_file()
                    && android_incremental::hash_file_blake3(&p).ok().as_deref()
                        == Some(expected_hash.as_str())
            })
    {
        println!(
            "Using cached Cecil IL passes + PE normalization ({} game/plugin assembly(ies))",
            cached.output_dll_hashes.len()
        );
        return Ok((cached, entry_dlls_dir));
    }

    fs::create_dir_all(&il_cache_root)?;
    let tmp_dir = il_cache_root.join(format!(".tmp-{key}-{}", std::process::id()));
    if tmp_dir.exists() {
        let _ = fs::remove_dir_all(&tmp_dir);
    }
    let tmp_dlls = tmp_dir.join("dlls");
    let build_res = (|| -> Result<CachedIlRewriteReport> {
        fs::create_dir_all(&tmp_dlls)?;
        raw_game_dlls.par_iter().try_for_each(|(name, src, _)| {
            fs::copy(src, tmp_dlls.join(name))
                .with_context(|| format!("copying {} into IL rewrite workspace", src.display()))
                .map(|_| ())
        })?;

        let mut search_dirs = Vec::new();
        if let Some(dir) = managed_runtime_dir {
            search_dirs.push(dir.to_path_buf());
        }
        if let Some(dir) = facade_cache_dir {
            search_dirs.push(dir.to_path_buf());
        }
        let rt = runtime_slot.get_or_init()?;
        let report = crate::il_passes::rewrite_mobile_assemblies(
            rt,
            "Android",
            &tmp_dlls,
            facade_cache_dir,
            unity_release,
            &search_dirs,
            plugin_dll_names,
        )?;
        if normalize_for_coreclr {
            let normalized = normalize_staged_game_dlls(&tmp_dlls, single_abi_machine)?;
            if normalized > 0 {
                println!(
                    "Normalized {normalized} managed game/plugin assembly PE header(s) for 64-bit CoreCLR"
                );
            }
        }

        let out_dll_entries: Vec<(String, PathBuf)> = fs::read_dir(&tmp_dlls)?
            .flatten()
            .filter_map(|entry| {
                let p = entry.path();
                if p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("dll"))
                {
                    let name = p.file_name()?.to_str()?.to_string();
                    Some((name, p))
                } else {
                    None
                }
            })
            .collect();
        let hashed_out: Vec<Result<(String, String)>> = out_dll_entries
            .into_par_iter()
            .map(|(name, p)| Ok((name, android_incremental::hash_file_blake3(&p)?)))
            .collect();
        let mut output_dll_hashes = BTreeMap::new();
        for item in hashed_out {
            let (name, h) = item?;
            output_dll_hashes.insert(name, h);
        }
        let cached_report = CachedIlRewriteReport::from_report(report, output_dll_hashes);
        android_incremental::atomic_write_bytes(
            &tmp_dir.join("report.json"),
            &serde_json::to_vec(&cached_report)?,
        )?;
        Ok(cached_report)
    })();
    let cached_report = match build_res {
        Ok(r) => r,
        Err(err) => {
            let _ = fs::remove_dir_all(&tmp_dir);
            return Err(err);
        }
    };

    if entry_dir.exists() {
        let _ = fs::remove_dir_all(&entry_dir);
    }
    fs::rename(&tmp_dir, &entry_dir).with_context(|| {
        let _ = fs::remove_dir_all(&tmp_dir);
        format!("installing cached IL rewrite at {}", entry_dir.display())
    })?;
    let keep: BTreeSet<String> = [key].into_iter().collect();
    android_incremental::prune_other_entries_in_dir(&il_cache_root, &keep);
    Ok((cached_report, entry_dlls_dir))
}

/// Normalize IL-only managed PE images in `game_dir` so 64-bit CoreCLR can load them directly
/// from disk without rejecting 32-bit-flagged or other-architecture IL-only plugin DLLs.
pub(crate) fn normalize_staged_game_dlls(
    game_dir: &Path,
    target_machine: Option<u16>,
) -> Result<usize> {
    use rayon::prelude::*;

    if !game_dir.is_dir() {
        return Ok(0);
    }
    let dll_paths: Vec<PathBuf> = fs::read_dir(game_dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("dll"))
        })
        .collect();
    let results: Vec<Result<usize>> = dll_paths
        .into_par_iter()
        .map(|path| {
            let mut bytes = fs::read(&path)?;
            if normalize_il_only_pe_bytes(&mut bytes, target_machine) {
                fs::write(&path, &bytes)?;
                Ok(1)
            } else {
                Ok(0)
            }
        })
        .collect();
    let mut normalized = 0usize;
    for res in results {
        normalized += res?;
    }
    Ok(normalized)
}

/// Clear 32-bit CLR flags (and optionally rewrite non-R2R PE32+ machine) on an IL-only PE image.
/// Returns `true` if `image` was modified.
fn normalize_il_only_pe_bytes(image: &mut [u8], target_machine: Option<u16>) -> bool {
    const MACHINE_AMD64: u16 = 0x8664;
    const MACHINE_ARM64: u16 = 0xAA64;
    const COMIMAGE_FLAGS_ILONLY: u32 = 0x1;
    const COMIMAGE_FLAGS_32BITREQUIRED: u32 = 0x2;
    const COMIMAGE_FLAGS_32BITPREFERRED: u32 = 0x20000;

    let read_u16 = |buf: &[u8], off: usize| -> Option<u16> {
        let end = off.checked_add(2)?;
        Some(u16::from_le_bytes(buf.get(off..end)?.try_into().ok()?))
    };
    let read_u32 = |buf: &[u8], off: usize| -> Option<u32> {
        let end = off.checked_add(4)?;
        Some(u32::from_le_bytes(buf.get(off..end)?.try_into().ok()?))
    };

    if image.get(0..2) != Some(b"MZ") {
        return false;
    }
    let Some(pe) = read_u32(image, 0x3c).map(|v| v as usize) else {
        return false;
    };
    if pe.checked_add(4).and_then(|end| image.get(pe..end)) != Some(b"PE\0\0") {
        return false;
    }
    let Some(optional) = pe.checked_add(24) else {
        return false;
    };
    let Some(sections) = read_u16(image, pe + 6).map(|v| v as usize) else {
        return false;
    };
    let Some(optional_size) = read_u16(image, pe + 20).map(|v| v as usize) else {
        return false;
    };
    let Some(magic) = read_u16(image, optional) else {
        return false;
    };
    let data_dirs_rel = match magic {
        0x10b => 96usize,
        0x20b => 112usize,
        _ => return false,
    };
    // CLI header is data directory index 14 (requires at least 15 entries inside the optional header).
    if optional_size < data_dirs_rel + 15 * 8 {
        return false;
    }
    let Some(data_dirs) = optional.checked_add(data_dirs_rel) else {
        return false;
    };
    let Some(num_rva_and_sizes) = read_u32(image, data_dirs - 4) else {
        return false;
    };
    if num_rva_and_sizes <= 14 {
        return false;
    }
    let Some(cli_rva) = read_u32(image, data_dirs + 14 * 8) else {
        return false;
    };
    if cli_rva == 0 {
        return false;
    }
    let Some(table) = optional.checked_add(optional_size) else {
        return false;
    };
    let mut cli_offset = None;
    for i in 0..sections {
        let Some(s) = i.checked_mul(40).and_then(|off| table.checked_add(off)) else {
            return false;
        };
        let (Some(virt_size), Some(virt_addr), Some(raw_size), Some(raw_ptr)) = (
            read_u32(image, s + 8),
            read_u32(image, s + 12),
            read_u32(image, s + 16),
            read_u32(image, s + 20),
        ) else {
            return false;
        };
        let span = virt_size.max(raw_size);
        if cli_rva >= virt_addr && cli_rva.saturating_sub(virt_addr) < span {
            cli_offset = Some((cli_rva - virt_addr).saturating_add(raw_ptr) as usize);
            break;
        }
    }
    let Some(cli_off) = cli_offset else {
        return false;
    };
    // IMAGE_COR20_HEADER is 72 bytes (cb..ManagedNativeHeader).
    if cli_off.checked_add(72).is_none_or(|end| end > image.len()) {
        return false;
    }
    let Some(flags) = read_u32(image, cli_off + 16) else {
        return false;
    };
    if (flags & COMIMAGE_FLAGS_ILONLY) == 0 {
        return false;
    }
    let cleared = flags & !(COMIMAGE_FLAGS_32BITREQUIRED | COMIMAGE_FLAGS_32BITPREFERRED);
    let Some(machine) = read_u16(image, pe + 4) else {
        return false;
    };
    let Some(r2r_rva) = read_u32(image, cli_off + 64) else {
        return false;
    };
    let ready_to_run = r2r_rva != 0;
    let wanted_machine =
        if magic == 0x20b && !ready_to_run && matches!(machine, MACHINE_AMD64 | MACHINE_ARM64) {
            target_machine.unwrap_or(machine)
        } else {
            machine
        };
    if cleared == flags && wanted_machine == machine {
        return false;
    }
    image[cli_off + 16..cli_off + 20].copy_from_slice(&cleared.to_le_bytes());
    image[pe + 4..pe + 6].copy_from_slice(&wanted_machine.to_le_bytes());
    true
}

#[cfg(test)]
#[allow(clippy::type_complexity)]
fn discover_android_scenes_and_assets(
    project: &Project,
    asset_db: &unbound_project::AssetDb,
    override_scenes: &[String],
) -> Result<(
    Vec<PackedScene>,
    Vec<String>,
    Vec<PackedAssetEntry>,
    [f32; 4],
    BTreeMap<String, String>,
    BTreeMap<String, PathBuf>,
)> {
    let (scenes, assets, index, color, headers, sources, _reachable) =
        discover_android_scenes_and_assets_with_reachable(project, asset_db, override_scenes)?;
    Ok((scenes, assets, index, color, headers, sources))
}

#[allow(clippy::type_complexity)]
fn discover_android_scenes_and_assets_with_reachable(
    project: &Project,
    asset_db: &unbound_project::AssetDb,
    override_scenes: &[String],
) -> Result<(
    Vec<PackedScene>,
    Vec<String>,
    Vec<PackedAssetEntry>,
    [f32; 4],
    BTreeMap<String, String>,
    BTreeMap<String, PathBuf>,
    Option<BTreeSet<PathBuf>>,
)> {
    let resolved_override_scenes =
        crate::asset_discovery::resolve_override_scenes(project, override_scenes);
    let discovered = crate::asset_discovery::discover_mobile_assets_with_scenes(
        project,
        asset_db,
        crate::asset_discovery::AssetDiscoveryOptions {
            exclude_builtin_packages: false,
            exclude_samples: true,
            seed_shaders: true,
            seed_streaming_assets: true,
            seed_project_settings: true,
        },
        (!resolved_override_scenes.is_empty()).then_some(resolved_override_scenes.as_slice()),
    );
    let discovered_sources = crate::package_gate::collect_discovered_asset_paths(&discovered);
    crate::package_gate::verify_player_outputs(project, &discovered_sources)?;

    let mut packed_scenes = Vec::new();
    let mut staged_asset_sources: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut clear_color = [0.19215687f32, 0.3019608, 0.4745098, 1.0];
    let mut found_camera_color = false;
    let scene_file_set: BTreeSet<PathBuf> =
        discovered.scenes.iter().map(|(_, p)| p.clone()).collect();

    for (idx, (unity_path, src)) in discovered.scenes.iter().enumerate() {
        if !src.is_file() {
            continue;
        }
        if !found_camera_color {
            let text = fs::read_to_string(src)
                .with_context(|| format!("reading scene {}", src.display()))?;
            if let Some(color) = extract_camera_clear_color(&text) {
                clear_color = color;
                found_camera_color = true;
            }
        }
        let pack_rel = format!("scenes/{idx}.unity");
        staged_asset_sources.insert(pack_rel.clone(), src.clone());
        packed_scenes.push(PackedScene {
            build_index: idx,
            unity_path: unity_path.clone(),
            pack_path: pack_rel,
        });
    }

    let mut packed_assets = Vec::new();
    let mut asset_index = Vec::new();
    let mut shader_headers: BTreeMap<String, String> = BTreeMap::new();

    let android_lighting = project.settings.lighting_encodings("Android");
    struct AssetScanItem<'a> {
        asset_path: &'a PathBuf,
        unity_path: String,
        pack_rel: String,
        guid: Option<Guid>,
    }
    let mut scan_items: Vec<AssetScanItem<'_>> = Vec::new();
    for asset_path in &discovered.all_reachable_files {
        if scene_file_set.contains(asset_path) || !asset_path.is_file() {
            continue;
        }
        let unity_path = if let Some(u) = discovered.path_to_unity.get(asset_path) {
            u.clone()
        } else if let Ok(rel) = asset_path.strip_prefix(&project.root) {
            rel.to_string_lossy().replace('\\', "/")
        } else {
            continue;
        };
        // `seed_project_settings` seeds `ProjectSettings/*.asset` purely to walk transitive GUID
        // references (render pipelines, always-included shaders, icons). Runtime-essential
        // `ProjectSettings/*.asset` files are staged directly under `ProjectSettings/` by
        // `stage_project_settings_into_sync`, so do not duplicate all editor/project settings
        // files under `assets/ProjectSettings/`.
        if unity_path.starts_with("ProjectSettings/") {
            continue;
        }
        if crate::asset_discovery::has_native_bundle_segment(&unity_path) {
            continue;
        }
        let in_streaming_assets =
            crate::asset_discovery::is_streaming_assets_unity_path(&unity_path);
        if in_streaming_assets {
            if asset_path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("meta"))
                || crate::asset_discovery::is_os_junk_file(asset_path)
            {
                continue;
            }
        } else if crate::asset_discovery::is_excluded_runtime_asset(asset_path) {
            continue;
        }
        let pack_rel = format!("assets/{unity_path}");
        let guid = discovered.path_to_guid.get(asset_path).copied();
        scan_items.push(AssetScanItem {
            asset_path,
            unity_path,
            pack_rel,
            guid,
        });
    }

    // Extract per-asset metadata (`.meta` texture import settings, YAML first fileID, shader
    // headers, compute kernel pragmas) in parallel across CPU cores, then merge deterministically.
    let scanned: Vec<(
        String,
        PathBuf,
        Option<PackedAssetEntry>,
        BTreeMap<String, String>,
    )> = {
        use rayon::prelude::*;
        scan_items
            .into_par_iter()
            .map(|item| {
                let mut local_headers: BTreeMap<String, String> = BTreeMap::new();
                let entry = item.guid.map(|guid| {
                    let mut kind = packed_asset_kind(item.asset_path);
                    if kind == "unknown" && is_scripted_importer_meta(item.asset_path) {
                        kind = "text";
                    }
                    let texture = if kind == "texture" {
                        parse_packed_texture_meta(item.asset_path, android_lighting)
                    } else {
                        None
                    };
                    let main_file_id = if kind == "yaml" {
                        read_yaml_first_file_id(item.asset_path)
                    } else {
                        0
                    };
                    let shader_name = if kind == "shader" {
                        extract_packed_shader_metadata(item.asset_path, &mut local_headers)
                    } else {
                        if kind == "compute" {
                            let kernel_stub = extract_compute_kernel_pragmas(item.asset_path);
                            if !kernel_stub.is_empty() {
                                local_headers.insert(item.unity_path.clone(), kernel_stub);
                            }
                        }
                        None
                    };
                    PackedAssetEntry {
                        guid: guid.to_string(),
                        unity_path: item.unity_path,
                        pack_path: item.pack_rel.clone(),
                        kind: kind.to_string(),
                        main_file_id,
                        main_name: None,
                        shader_name,
                        texture,
                        audio: None,
                    }
                });
                (item.pack_rel, item.asset_path.clone(), entry, local_headers)
            })
            .collect()
    };

    for (pack_rel, asset_path, entry, local_headers) in scanned {
        staged_asset_sources.insert(pack_rel.clone(), asset_path);
        for (k, v) in local_headers {
            shader_headers.entry(k).or_insert(v);
        }
        if let Some(e) = entry {
            asset_index.push(e);
        }
        packed_assets.push(pack_rel);
    }

    packed_assets.sort();
    asset_index.sort_by(|a, b| a.unity_path.cmp(&b.unity_path));
    Ok((
        packed_scenes,
        packed_assets,
        asset_index,
        clear_color,
        shader_headers,
        staged_asset_sources,
        discovered.reachable_files,
    ))
}

const ANDROID_UI_THEME_CACHE_VERSION: u32 = 2;

/// Caches and returns baked standalone built-in resources (`Resources/ui_default_theme.bin`:
/// `GameSkin` from `unity default resources`, plus the UI Toolkit default theme subset when
/// `include_ui_theme` is true) for Android player builds.
fn stage_android_ui_default_theme_cached(
    project: &Project,
    cache_dir: &Path,
    include_ui_theme: bool,
) -> Result<Option<PathBuf>> {
    let editor_res = if include_ui_theme {
        find_editor_resources_for_ui_theme(project, "Android")
    } else {
        None
    };
    let default_res = find_default_resources_file(project);
    let bake_ui_theme = editor_res.is_some();
    if !bake_ui_theme && default_res.is_none() {
        return Ok(None);
    }

    let mut h = blake3::Hasher::new();
    h.update(&ANDROID_UI_THEME_CACHE_VERSION.to_le_bytes());
    hash_len_prefixed(&mut h, b"android_builtin_and_ui_theme");
    hash_len_prefixed(&mut h, project.version.to_string().as_bytes());
    h.update(&[u8::from(bake_ui_theme)]);
    if let Some(ref editor_path) = editor_res {
        let src_hash = android_incremental::hash_file_blake3(editor_path)?;
        hash_len_prefixed(&mut h, DEFAULT_UI_THEME_PATH.as_bytes());
        hash_len_prefixed(&mut h, src_hash.as_bytes());
    }
    if let Some(ref default_path) = default_res {
        let default_hash = android_incremental::hash_file_blake3(default_path)?;
        hash_len_prefixed(&mut h, b"unity default resources");
        hash_len_prefixed(&mut h, default_hash.as_bytes());
    }
    let key = h.finalize().to_hex().to_string();

    let cache_file = cache_dir.join(format!("uitheme-{key}.bin"));
    if cache_file.is_file() {
        return Ok(Some(cache_file));
    }

    let bytes = export_baked_standalone_resources(project, bake_ui_theme)
        .context("exporting baked standalone built-in resources for Android")?;
    android_incremental::atomic_write_bytes(&cache_file, &bytes)?;
    println!(
        "Baked Android built-in resources ({:.1} KB)",
        bytes.len() as f64 / 1024.0
    );
    Ok(Some(cache_file))
}

/// Computes a scoped fingerprint of `AssetDb` entries that affect `unbound_runtime::models::documents`
/// (textures, `.mat` materials, and `.mask` `AvatarMask` file contents), using length-framed fields
/// so unrelated `.cs` / `.unity` changes never invalidate `.umesh` caches while `.mask` content edits do.
fn compute_android_model_db_fingerprint(db: &unbound_project::AssetDb) -> [u8; 32] {
    let entries =
        collect_scoped_model_db_entries(db, |file, _| packed_asset_kind(file) == "texture");
    let mut h = blake3::Hasher::new();
    h.update(b"android-model-db-v3");
    h.update(&(entries.len() as u64).to_le_bytes());
    for entry in entries {
        hash_len_prefixed(&mut h, entry.unity_path.as_bytes());
        hash_len_prefixed(&mut h, entry.guid.as_bytes());
        if let Some(mp) = entry.mask_file {
            match android_incremental::hash_file_blake3(mp) {
                Ok(mask_hash) => {
                    h.update(&[1u8]);
                    hash_len_prefixed(&mut h, mask_hash.as_bytes());
                }
                Err(_) => {
                    h.update(&[2u8]);
                }
            }
        } else {
            h.update(&[0u8]);
        }
    }
    *h.finalize().as_bytes()
}

/// Computes the Android `.udoc` cache key, folding the `unbound-scene`/`unbound-yaml` producer
/// identity, build-time `OnValidate` scripts fingerprint, and optional pinned external `fileID`s
/// (for standalone non-scene local `fileID` compaction) with length-framing.
fn android_udoc_cache_key(
    kind: &str,
    unity_path: &str,
    source_hash: &str,
    validate_fp: Option<&str>,
    pinned_file_ids: Option<&BTreeSet<i64>>,
) -> String {
    let mut h = blake3::Hasher::new();
    hash_len_prefixed(
        &mut h,
        unbound_runtime::shader_declarations::YAML_SCENE_IDENTITY.as_bytes(),
    );
    hash_len_prefixed(&mut h, source_hash.as_bytes());
    hash_len_prefixed(&mut h, validate_fp.unwrap_or("").as_bytes());
    match pinned_file_ids {
        None => {
            h.update(&[0u8]);
        }
        Some(pinned) => {
            h.update(&[1u8]);
            h.update(&(pinned.len() as u64).to_le_bytes());
            for &fid in pinned {
                h.update(&fid.to_le_bytes());
            }
        }
    }
    let composite_source = h.finalize().to_hex().to_string();
    android_incremental::udoc_cache_key(kind, unity_path, &composite_source)
}

/// Computes the Android `.utex` / `.skip` cache key using length-framed fields, producer source
/// identity, `TextureImporter::VERSION`, and project color-space (`gamma`) / lighting flags.
#[allow(clippy::too_many_arguments)]
fn android_tex_cache_key(
    cache_version: u32,
    utex_format_version: u32,
    importer_version: u32,
    source_identity: &str,
    mode_tag: &str,
    ext_lower: &str,
    flags: &[u8],
    max_size: u32,
    source_hash: &str,
    meta_bytes: &[u8],
) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&cache_version.to_le_bytes());
    hasher.update(&utex_format_version.to_le_bytes());
    hasher.update(&importer_version.to_le_bytes());
    hash_len_prefixed(&mut hasher, source_identity.as_bytes());
    hash_len_prefixed(&mut hasher, mode_tag.as_bytes());
    hash_len_prefixed(&mut hasher, ext_lower.as_bytes());
    hash_len_prefixed(&mut hasher, flags);
    hasher.update(&max_size.to_le_bytes());
    hash_len_prefixed(&mut hasher, source_hash.as_bytes());
    hash_len_prefixed(&mut hasher, meta_bytes);
    hasher.finalize().to_hex().to_string()
}

/// Collects model GUIDs that must be pinned as `GuidFileIdUsage::Unbounded` because they are
/// registered in Unity Addressables authoring groups (`Assets/AddressableAssetsData/**/*.asset`,
/// including folder-GUID entries) or prebuilt Addressables catalogs
/// (`StreamingAssets/aa/catalog*.json` / `Library/com.unity.addressables/aa/**/catalog*.json`).
/// On any read/parse failure of an Addressables group or catalog file, conservatively pins all
/// `model_guids`.
fn collect_addressables_pinned_model_guids(
    project: &Project,
    db: &unbound_project::AssetDb,
    model_guids: &std::collections::HashSet<Guid>,
) -> std::collections::HashSet<Guid> {
    let mut pinned = std::collections::HashSet::new();
    if model_guids.is_empty() {
        return pinned;
    }

    let mut path_to_model: std::collections::HashMap<String, Guid> =
        std::collections::HashMap::new();
    for asset in db.iter() {
        if !asset.is_folder && model_guids.contains(&asset.guid) {
            path_to_model.insert(asset.path.to_ascii_lowercase(), asset.guid);
        }
    }
    let pin_folder_prefix =
        |folder_unity_path: &str,
         path_to_model: &std::collections::HashMap<String, Guid>,
         pinned: &mut std::collections::HashSet<Guid>| {
            let prefix = format!(
                "{}/",
                folder_unity_path.trim_end_matches('/').to_ascii_lowercase()
            );
            for (model_path_lower, &mguid) in path_to_model {
                if model_path_lower.starts_with(&prefix) {
                    pinned.insert(mguid);
                }
            }
        };

    let pin_guid = |guid: Guid, pinned: &mut std::collections::HashSet<Guid>| {
        if model_guids.contains(&guid) {
            pinned.insert(guid);
        }
        if let Some(asset) = db.by_guid(guid) {
            if model_guids.contains(&asset.guid) {
                pinned.insert(asset.guid);
            }
            if asset.is_folder {
                pin_folder_prefix(&asset.path, &path_to_model, pinned);
            }
        }
    };

    // 1. Authoring Addressables groups/settings under `Assets/AddressableAssetsData/`.
    let aa_data_dir = project.assets.join("AddressableAssetsData");
    if aa_data_dir.is_dir() {
        let mut guid_buf = Vec::new();
        for entry in walkdir::WalkDir::new(&aa_data_dir)
            .into_iter()
            .filter_entry(|e| !unbound_project::is_unbound_dir(e.path()))
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            if !path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("asset"))
            {
                continue;
            }
            let Ok(bytes) = fs::read(path) else {
                return model_guids.clone();
            };
            let text = String::from_utf8_lossy(&bytes);
            for line in text.lines() {
                let trimmed = line.trim();
                let candidate = trimmed
                    .strip_prefix("- m_GUID:")
                    .or_else(|| trimmed.strip_prefix("m_GUID:"))
                    .or_else(|| trimmed.strip_prefix("m_AssetGUID:"));
                if let Some(raw) = candidate {
                    let g = raw.trim().trim_matches('"').trim_matches('\'');
                    if let Some(guid) = Guid::parse(g) {
                        pin_guid(guid, &mut pinned);
                    }
                }
            }
            guid_buf.clear();
            crate::asset_discovery::scan_guid_references(&bytes, &mut guid_buf);
            for &g in &guid_buf {
                pin_guid(g, &mut pinned);
            }
        }
    }

    // 2. Prebuilt Addressables catalogs (`catalog*.json` `m_InternalIds`).
    let prebuilt_aa_roots = [
        project
            .unbound_dir()
            .join("Library/com.unity.addressables/aa"),
        project.root.join("Library/com.unity.addressables/aa"),
        project.assets.join("StreamingAssets/aa"),
    ];
    for aa_root in prebuilt_aa_roots {
        if !aa_root.is_dir() {
            continue;
        }
        for entry in walkdir::WalkDir::new(&aa_root)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let fname = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if !(fname.starts_with("catalog") && fname.ends_with(".json")) {
                continue;
            }
            let Ok(text) = fs::read_to_string(path) else {
                return model_guids.clone();
            };
            let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else {
                return model_guids.clone();
            };
            if let Some(ids) = val.get("m_InternalIds").and_then(|v| v.as_array()) {
                for id_val in ids {
                    let Some(id_str) = id_val.as_str() else {
                        continue;
                    };
                    let norm = id_str.replace('\\', "/");
                    let norm_lower = norm.to_ascii_lowercase();
                    if let Some(&mguid) = path_to_model.get(&norm_lower) {
                        pinned.insert(mguid);
                    } else if norm.starts_with("Assets/") || norm.starts_with("Packages/") {
                        pin_folder_prefix(&norm, &path_to_model, &mut pinned);
                    }
                }
            }
        }
    }

    pinned
}

/// Imports reachable `.fbx`/`.obj`/`.dae` models on the host into compact `.umesh` binary blobs
/// (binary-encoded Unity documents + `UMB3`/`UMB4` mesh geometry with `CHUNK_CODEC_RAW` framing for
/// single-pass APK ZIP DEFLATE) cached by content hash under
/// `<project-data>/android-model-cache/`. Updates `staged_asset_sources` directly to point at
/// cached `.umesh` files so no raw model file is copied and deleted during staging.
pub fn bake_android_models_incremental(
    project: &Project,
    db: &unbound_project::AssetDb,
    packed_assets: &mut Vec<String>,
    asset_index: &mut [PackedAssetEntry],
    staged_asset_sources: &mut BTreeMap<String, PathBuf>,
) -> Result<()> {
    use rayon::prelude::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use unbound_assets::Importer as _;

    const ANDROID_UMESH_CACHE_VERSION: u32 = 10;

    struct ModelJob {
        index: usize,
        guid: Guid,
        unity_path: String,
        old_pack_path: String,
        source_path: PathBuf,
    }

    let mut jobs = Vec::new();
    let mut model_guids = std::collections::HashSet::new();
    for (idx, entry) in asset_index.iter().enumerate() {
        if entry.kind != "model" || entry.unity_path.starts_with("Assets/StreamingAssets/") {
            continue;
        }
        let ext = Path::new(&entry.unity_path)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if !matches!(ext.as_str(), "fbx" | "obj" | "dae") {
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
    let mut yaml_files: Vec<PathBuf> = staged_asset_sources
        .iter()
        .filter(|(k, _)| k.starts_with("scenes/"))
        .map(|(_, p)| p.clone())
        .collect();
    for scene in &project.settings.build_scenes {
        if scene.enabled && !scene.path.is_empty() {
            yaml_files.push(resolve_unity_source_path(project, &scene.path));
        }
    }
    for entry in asset_index.iter() {
        if matches!(entry.kind.as_str(), "prefab" | "scene" | "yaml") {
            yaml_files.push(resolve_unity_source_path(project, &entry.unity_path));
        }
    }

    let strip_plan = if project.settings.strip_unused_mesh_components {
        MeshChannelStripPlan::analyze(project, db, &yaml_files, &model_guids)
    } else {
        MeshChannelStripPlan::disabled()
    };

    // Unconditionally collect external `(guid, fileID)` references to models across all scenes,
    // prefabs, YAML assets, `ProjectSettings/*.asset`, and packed `.meta` files so animation- or
    // avatar-only models (referenced exclusively by `AnimationClip` 74 / `Avatar` 90 `fileID`s)
    // can omit unreferenced `Mesh` binary payloads — matching Unity player builds.
    let model_ref_usage = {
        let mut scan_files: Vec<(PathBuf, Option<Guid>)> =
            Vec::with_capacity(yaml_files.len() + 32);
        let mut seen_scan_paths: std::collections::HashSet<PathBuf> =
            std::collections::HashSet::with_capacity(yaml_files.len() + 32);
        for p in &yaml_files {
            if seen_scan_paths.insert(p.clone()) && p.is_file() {
                scan_files.push((p.clone(), None));
            }
        }
        let ps_dir = project.root.join("ProjectSettings");
        if let Ok(entries) = fs::read_dir(&ps_dir) {
            for ent in entries.flatten() {
                let p = ent.path();
                if p.is_file() && seen_scan_paths.insert(p.clone()) {
                    scan_files.push((p, None));
                }
            }
        }
        for entry in asset_index.iter() {
            let sg = Guid::parse(&entry.guid);
            if let Some(staged) = staged_asset_sources.get(&entry.pack_path)
                && (matches!(entry.kind.as_str(), "prefab" | "scene" | "yaml")
                    || entry.pack_path.ends_with(".udoc"))
                && !entry.pack_path.ends_with(".umesh")
                && staged.is_file()
                && seen_scan_paths.insert(staged.clone())
            {
                scan_files.push((staged.clone(), sg));
            }
            let src = resolve_unity_source_path(project, &entry.unity_path);
            let meta = PathBuf::from(format!("{}.meta", src.display()));
            if meta.is_file() && seen_scan_paths.insert(meta.clone()) {
                scan_files.push((meta, sg));
            }
        }
        let mut model_scan_targets = model_guids.clone();
        for (alias_guid, target_asset) in db.guid_aliases() {
            if model_guids.contains(&target_asset.guid) {
                model_scan_targets.insert(alias_guid);
            }
        }
        let mut usage = scan_files_guid_file_ids(&scan_files, &model_scan_targets, false);
        for &(guid, fid) in &project.settings.preloaded_assets {
            if model_scan_targets.contains(&guid) {
                let entry = usage
                    .entry(guid)
                    .or_insert_with(|| GuidFileIdUsage::Tracked(BTreeSet::new()));
                entry.merge_id(fid);
            }
        }
        for (alias_guid, target_asset) in db.guid_aliases() {
            if let Some(alias_usage) = usage.get(&alias_guid).cloned()
                && model_guids.contains(&target_asset.guid)
            {
                usage
                    .entry(target_asset.guid)
                    .and_modify(|e| e.merge_from(alias_usage.clone()))
                    .or_insert(alias_usage);
            }
        }
        for pinned_guid in collect_addressables_pinned_model_guids(project, db, &model_guids) {
            usage.insert(pinned_guid, GuidFileIdUsage::Unbounded);
        }
        usage
    };

    let cache_dir = project.unbound_dir().join("android-model-cache");
    fs::create_dir_all(&cache_dir)?;
    let project_version = project.version.to_string();
    // `unbound_runtime::models::documents` queries `AssetDb` only for textures (`.png`, `.jpg`,
    // ...), `.mat` materials, and `.mask` `AvatarMask` YAML files (whose contents are read).
    // Scoping the fingerprint to those assets prevents false invalidation on unrelated `.cs` or
    // `.unity` edits while properly invalidating whenever a `.mask` file's contents change.
    let db_fingerprint = compute_android_model_db_fingerprint(db);
    let importer = unbound_assets::ModelImporter::for_release(&project.version);
    let cached_hits = AtomicUsize::new(0);

    let results: Vec<Result<(usize, String, String, PathBuf, i64)>> = jobs
        .into_par_iter()
        .map(|job| {
            let src_hash = android_incremental::hash_file_blake3(&job.source_path)
                .with_context(|| format!("hashing model {}", job.source_path.display()))?;
            let meta_path = PathBuf::from(format!("{}.meta", job.source_path.display()));
            let meta_bytes = fs::read(&meta_path).unwrap_or_default();
            let strip_decision = strip_plan.decision_for(job.guid, &job.unity_path);
            let model_ref_fids: Option<&BTreeSet<i64>> =
                if crate::pack::mesh_strip::is_dynamic_load_path(&job.unity_path) {
                    None
                } else {
                    match model_ref_usage.get(&job.guid) {
                        Some(GuidFileIdUsage::Tracked(set)) if !set.is_empty() => Some(set),
                        _ => None,
                    }
                };

            let mut hasher = blake3::Hasher::new();
            hasher.update(&ANDROID_UMESH_CACHE_VERSION.to_le_bytes());
            hasher.update(&unbound_assets::ModelImporter::VERSION.to_le_bytes());
            hasher.update(&unbound_bundle::umesh::UMESH_FORMAT_VERSION.to_le_bytes());
            hasher.update(&unbound_scene::BINARY_FORMAT_VERSION.to_le_bytes());
            hasher.update(&vertex_channel_compression_mask.to_le_bytes());
            hasher.update(&strip_decision.cache_key_bytes());
            match model_ref_fids {
                None => {
                    hasher.update(&[0u8]);
                }
                Some(set) => {
                    hasher.update(&[1u8]);
                    hasher.update(&(set.len() as u64).to_le_bytes());
                    for &fid in set {
                        hasher.update(&fid.to_le_bytes());
                    }
                }
            }
            hash_len_prefixed(
                &mut hasher,
                unbound_runtime::shader_declarations::ASSET_IMPORTERS_IDENTITY.as_bytes(),
            );
            hash_len_prefixed(&mut hasher, project_version.as_bytes());
            hasher.update(&db_fingerprint);
            hash_len_prefixed(&mut hasher, job.unity_path.as_bytes());
            hash_len_prefixed(&mut hasher, job.guid.to_string().as_bytes());
            hash_len_prefixed(&mut hasher, src_hash.as_bytes());
            hash_len_prefixed(&mut hasher, &meta_bytes);
            let cache_file = cache_dir.join(format!("{}.umesh", hasher.finalize().to_hex()));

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
                    let encoded = encode_imported_model_umesh_with_options_and_refs(
                        job.guid,
                        &job.unity_path,
                        &imported,
                        db,
                        false,
                        true,
                        pack_options,
                        model_ref_fids,
                    )?
                    .expect("skip_if_empty_docs=false always returns Some");
                    android_incremental::atomic_write_bytes(&cache_file, &encoded.bytes)?;
                    encoded.main_file_id
                };
            let new_pack_path = format!("{}.umesh", job.old_pack_path);
            Ok((
                job.index,
                job.old_pack_path,
                new_pack_path,
                cache_file,
                main_file_id,
            ))
        })
        .collect();

    let mut replaced: BTreeMap<String, String> = BTreeMap::new();
    let mut baked = 0usize;
    for res in results {
        match res {
            Ok((idx, old_pack, new_pack, cache_file, main_file_id)) => {
                staged_asset_sources.remove(&old_pack);
                staged_asset_sources.insert(new_pack.clone(), cache_file);
                asset_index[idx].pack_path = new_pack.clone();
                asset_index[idx].main_file_id = main_file_id;
                replaced.insert(old_pack, new_pack);
                baked += 1;
            }
            Err(err) => {
                tracing::warn!("Android model bake skipped: {err:#}");
            }
        }
    }
    replace_packed_paths(packed_assets, &replaced);
    if baked > 0 {
        println!(
            "Baked {baked} model(s) into Android .umesh blobs ({} cached)",
            cached_hits.load(Ordering::Relaxed)
        );
    }
    Ok(())
}

/// Pre-flattens and encodes packed Unity YAML scenes (`.unity`), prefabs (`.prefab`), and YAML
/// assets (`.mat`, `.asset`, `.anim`, `.controller`, etc.) into binary `UYB2` `.udoc` files on the
/// host, eliminating on-device YAML parsing and `PrefabInstance` flattening during cold launch.
///
/// Assets that may also be parsed as raw YAML on device (`LightingDataAsset`, `LightProbes`) or
/// that live under `StreamingAssets/` are left as raw YAML.
fn append_compat_asset_index_aliases(
    asset_db: &unbound_project::AssetDb,
    asset_index: &mut Vec<PackedAssetEntry>,
) {
    let by_primary_guid: std::collections::HashMap<String, usize> = asset_index
        .iter()
        .enumerate()
        .map(|(idx, entry)| (entry.guid.to_ascii_lowercase(), idx))
        .collect();
    let mut existing_guids: BTreeSet<String> = by_primary_guid.keys().cloned().collect();
    let mut additions: Vec<PackedAssetEntry> = Vec::new();
    for (alias_guid, target_asset) in asset_db.guid_aliases() {
        let alias_key = alias_guid.to_string().to_ascii_lowercase();
        let primary_key = target_asset.guid.to_string().to_ascii_lowercase();
        if existing_guids.contains(&alias_key) {
            continue;
        }
        if let Some(&idx) = by_primary_guid.get(&primary_key) {
            let src = &asset_index[idx];
            additions.push(PackedAssetEntry {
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
    asset_index.extend(additions);
}

/// Pre-flattens and encodes packed Unity YAML scenes (`.unity`), prefabs (`.prefab`), and YAML
/// assets (`.mat`, `.asset`, `.anim`, `.controller`, etc.) into cached binary `UYB2` `.udoc`
/// files with exact transitive `PrefabInstance` GUID dependency tracking.
///
/// Returns the deduplicated set of serialized Unity `class_id`s across all reachable scenes,
/// prefabs, and YAML assets (both cached `.udoc` hits and raw/unbaked YAML files) so managed
/// module trimming always preserves every module required by serialized objects.
struct AndroidDocValidateCtx<'a, 'rt> {
    project: &'a Project,
    skip_scripts: bool,
    defer_initialize_on_load: bool,
    scripts_fingerprint: Option<&'a str>,
    managed_runtime: &'a mut crate::execute_method::RuntimeHandle<'rt>,
    editor_domain_prepared: &'a mut bool,
}

pub fn bake_android_yaml_documents_incremental(
    asset_db: &unbound_project::AssetDb,
    cache_dir: &Path,
    packed_scenes: &mut [PackedScene],
    packed_assets: &mut Vec<String>,
    asset_index: &mut [PackedAssetEntry],
    staged_asset_sources: &mut BTreeMap<String, PathBuf>,
) -> Result<BTreeSet<i32>> {
    bake_android_yaml_documents_incremental_inner(
        asset_db,
        cache_dir,
        packed_scenes,
        packed_assets,
        asset_index,
        staged_asset_sources,
        None,
    )
}

fn bake_android_yaml_documents_incremental_inner(
    asset_db: &unbound_project::AssetDb,
    cache_dir: &Path,
    packed_scenes: &mut [PackedScene],
    packed_assets: &mut Vec<String>,
    asset_index: &mut [PackedAssetEntry],
    staged_asset_sources: &mut BTreeMap<String, PathBuf>,
    mut validate_ctx: Option<&mut AndroidDocValidateCtx<'_, '_>>,
) -> Result<BTreeSet<i32>> {
    use rayon::prelude::*;
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn collect_doc_class_ids(docs: &[unbound_yaml::Document]) -> Vec<i32> {
        let mut set = BTreeSet::new();
        for d in docs {
            set.insert(d.class_id);
        }
        set.into_iter().collect()
    }

    fn scan_raw_yaml_file_class_ids(path: &Path) -> Vec<i32> {
        let mut set = BTreeSet::new();
        if let Ok(bytes) = fs::read(path) {
            crate::managed_trim::scan_yaml_class_ids(&bytes, &mut set);
        }
        set.into_iter().collect()
    }

    let validate_fp: Option<String> = validate_ctx
        .as_deref()
        .and_then(|ctx| ctx.scripts_fingerprint.map(str::to_owned));
    let validate_fp_ref = validate_fp.as_deref();

    let udoc_cache_dir = cache_dir.join("udoc");
    fs::create_dir_all(&udoc_cache_dir)?;

    let mut by_guid: HashMap<Guid, PathBuf> = HashMap::with_capacity(asset_index.len());
    for entry in asset_index.iter() {
        if let Some(guid) = Guid::parse(&entry.guid)
            && let Some(path) = staged_asset_sources.get(&entry.pack_path)
        {
            by_guid.insert(guid, path.clone());
        }
    }
    // Seed `unbound-compat.json` alias GUIDs into `by_guid` so PrefabInstance flattening resolves
    // references to replaced packages via original Unity GUIDs without duplicating `asset_index`.
    for (alias_guid, target_asset) in asset_db.guid_aliases() {
        if let Some(path) = by_guid.get(&target_asset.guid).cloned() {
            by_guid.entry(alias_guid).or_insert(path);
        }
    }

    // Hash unique GUID-referenced files in parallel so cache hits verify exact transitive
    // dependencies (including nested prefabs and `.umesh` models) in O(deps).
    let unique_paths: Vec<PathBuf> = {
        let mut s: BTreeSet<PathBuf> = BTreeSet::new();
        for p in by_guid.values() {
            s.insert(p.clone());
        }
        s.into_iter().collect()
    };
    let path_hashes: HashMap<PathBuf, String> = unique_paths
        .into_par_iter()
        .filter_map(|p| {
            android_incremental::hash_file_blake3(&p)
                .ok()
                .map(|h| (p, h))
        })
        .collect();
    // Fold the file stem into each GUID's dependency fingerprint because `DocumentLoader::expand`
    // derives a prefab root GameObject's `m_Name` from `file.file_stem()` (so renaming a prefab
    // with identical bytes & GUID must invalidate scenes and outer prefabs that instantiate it).
    let current_guid_hashes: HashMap<Guid, String> = by_guid
        .iter()
        .filter_map(|(&g, p)| {
            let content_hash = path_hashes.get(p)?;
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            let mut h = blake3::Hasher::new();
            h.update(content_hash.as_bytes());
            h.update(b"\0");
            h.update(stem.as_bytes());
            Some((g, h.finalize().to_hex().to_string()))
        })
        .collect();

    let loader = build_umesh_document_loader(Arc::new(by_guid));

    let cached_hits = AtomicUsize::new(0);

    // 1. Pre-flatten scenes (cache-checked by source hash + transitive GUID deps + OnValidate fp).
    let scene_jobs: Vec<(usize, String, String, String, PathBuf)> = packed_scenes
        .iter()
        .enumerate()
        .filter_map(|(idx, scene)| {
            let src = staged_asset_sources.get(&scene.pack_path)?.clone();
            let guid = asset_db
                .by_path(&scene.unity_path)
                .map(|a| a.guid.to_string().to_ascii_lowercase())
                .unwrap_or_default();
            Some((
                idx,
                guid,
                scene.unity_path.clone(),
                scene.pack_path.clone(),
                src,
            ))
        })
        .collect();

    struct BakedSceneResult {
        baked: Option<(usize, String, String, PathBuf)>,
        class_ids: Vec<i32>,
    }

    struct PendingSceneBake {
        idx: usize,
        guid: String,
        unity_path: String,
        old_pack: String,
        key: String,
        udoc_path: PathBuf,
        docs: Vec<unbound_yaml::Document>,
        deps: Vec<(String, Option<String>)>,
        cacheable: bool,
    }

    enum ScenePhase1 {
        Done(BakedSceneResult),
        Pending(PendingSceneBake),
    }

    let mut scene_phase1: Vec<ScenePhase1> = scene_jobs
        .into_par_iter()
        .map(|(idx, guid, unity_path, old_pack, src)| {
            let Ok(source_hash) = android_incremental::hash_file_blake3(&src) else {
                return ScenePhase1::Done(BakedSceneResult {
                    baked: None,
                    class_ids: scan_raw_yaml_file_class_ids(&src),
                });
            };
            let key =
                android_udoc_cache_key("scene", &unity_path, &source_hash, validate_fp_ref, None);
            let udoc_path = udoc_cache_dir.join(format!("{key}.udoc"));
            if let Some(hit) = android_incremental::load_udoc_cache_hit(
                &udoc_cache_dir,
                &key,
                &current_guid_hashes,
            ) {
                cached_hits.fetch_add(1, Ordering::Relaxed);
                let baked = hit
                    .meta
                    .produced_udoc
                    .then(|| (idx, old_pack.clone(), format!("{old_pack}.udoc"), udoc_path));
                return ScenePhase1::Done(BakedSceneResult {
                    baked,
                    class_ids: hit.meta.class_ids,
                });
            }
            let DocumentLoadOutcome::Loaded {
                docs,
                dep_guids,
                deps_tracked: cacheable,
            } = load_documents_with_fallback(&loader, &src)
            else {
                return ScenePhase1::Done(BakedSceneResult {
                    baked: None,
                    class_ids: scan_raw_yaml_file_class_ids(&src),
                });
            };
            let mut deps: Vec<(String, Option<String>)> = dep_guids
                .into_iter()
                .map(|g| (g.to_string(), current_guid_hashes.get(&g).cloned()))
                .collect();
            deps.sort_by(|a, b| a.0.cmp(&b.0));
            deps.dedup_by(|a, b| a.0 == b.0);
            ScenePhase1::Pending(PendingSceneBake {
                idx,
                guid,
                unity_path,
                old_pack,
                key,
                udoc_path,
                docs,
                deps,
                cacheable,
            })
        })
        .collect();

    // 2. Pre-flatten YAML assets and prefabs in parallel, also scanning any raw
    //    StreamingAssets YAML files for serialized class IDs without baking them.
    let mut asset_jobs: Vec<(usize, String, String, String, String, PathBuf, i64)> = Vec::new();
    let mut unbaked_yaml_paths: Vec<PathBuf> = Vec::new();
    let mut compactable_asset_guids: std::collections::HashSet<Guid> =
        std::collections::HashSet::new();
    for (idx, entry) in asset_index.iter().enumerate() {
        if !matches!(entry.kind.as_str(), "yaml" | "prefab") {
            continue;
        }
        let Some(src) = staged_asset_sources.get(&entry.pack_path).cloned() else {
            continue;
        };
        if !src.is_file() {
            continue;
        }
        if entry.unity_path.starts_with("Assets/StreamingAssets/")
            || entry.pack_path.ends_with(".udoc")
            || entry.pack_path.ends_with(".umesh")
        {
            if !entry.pack_path.ends_with(".udoc") && !entry.pack_path.ends_with(".umesh") {
                unbaked_yaml_paths.push(src);
            }
            continue;
        }
        if let Some(g) = Guid::parse(&entry.guid) {
            compactable_asset_guids.insert(g);
        }
        asset_jobs.push((
            idx,
            entry.kind.clone(),
            entry.guid.to_ascii_lowercase(),
            entry.unity_path.clone(),
            entry.pack_path.clone(),
            src,
            entry.main_file_id,
        ));
    }

    // Collect externally referenced `(guid, fileID)` pairs targeting bakeable non-scene YAML/prefab
    // assets across all scenes, prefabs, YAML assets, `ProjectSettings/*.asset`, and packed `.meta`
    // files so local `fileID` compaction preserves every external reference while shrinking random
    // 64-bit internal prefab `fileID`s to sequential `1, 2, 3, ...`.
    let external_pin_usage = {
        let mut scan_files: Vec<(PathBuf, Option<Guid>)> = Vec::new();
        let mut seen_scan_paths: std::collections::HashSet<PathBuf> =
            std::collections::HashSet::new();
        for scene in packed_scenes.iter() {
            if let Some(src) = staged_asset_sources.get(&scene.pack_path)
                && src.is_file()
                && seen_scan_paths.insert(src.clone())
            {
                let sg = asset_db.by_path(&scene.unity_path).map(|a| a.guid);
                scan_files.push((src.clone(), sg));
            }
        }
        for entry in asset_index.iter() {
            let sg = Guid::parse(&entry.guid);
            if let Some(src) = staged_asset_sources.get(&entry.pack_path)
                && (matches!(entry.kind.as_str(), "yaml" | "prefab" | "scene")
                    || entry.pack_path.ends_with(".udoc"))
                && !entry.pack_path.ends_with(".umesh")
                && src.is_file()
                && seen_scan_paths.insert(src.clone())
            {
                scan_files.push((src.clone(), sg));
            }
            let real_src = asset_db
                .by_path(&entry.unity_path)
                .or_else(|| sg.and_then(|g| asset_db.by_guid(g)))
                .map(|a| a.file.as_path())
                .or_else(|| {
                    staged_asset_sources
                        .get(&entry.pack_path)
                        .map(PathBuf::as_path)
                });
            if let Some(real_src) = real_src {
                let meta = PathBuf::from(format!("{}.meta", real_src.display()));
                if meta.is_file() && seen_scan_paths.insert(meta.clone()) {
                    scan_files.push((meta, sg));
                }
            }
        }
        let ps_dir = validate_ctx
            .as_deref()
            .map(|ctx| ctx.project.root.join("ProjectSettings"))
            .or_else(|| {
                asset_db.iter().find_map(|a| {
                    if a.path.starts_with("Assets/") {
                        let rel_depth = a.path.matches('/').count();
                        let mut p = a.file.as_path();
                        for _ in 0..=rel_depth {
                            p = p.parent()?;
                        }
                        let candidate = p.join("ProjectSettings");
                        candidate.is_dir().then_some(candidate)
                    } else {
                        None
                    }
                })
            });
        if let Some(ps_dir) = ps_dir
            && let Ok(entries) = fs::read_dir(&ps_dir)
        {
            for ent in entries.flatten() {
                let p = ent.path();
                if p.is_file() && seen_scan_paths.insert(p.clone()) {
                    scan_files.push((p, None));
                }
            }
        }
        let mut scan_target_guids = compactable_asset_guids.clone();
        for (alias_guid, target_asset) in asset_db.guid_aliases() {
            if compactable_asset_guids.contains(&target_asset.guid) {
                scan_target_guids.insert(alias_guid);
            }
        }
        let mut usage = scan_files_guid_file_ids(&scan_files, &scan_target_guids, true);
        if let Some(ctx) = validate_ctx.as_deref() {
            for &(guid, fid) in &ctx.project.settings.preloaded_assets {
                if scan_target_guids.contains(&guid) {
                    let entry = usage
                        .entry(guid)
                        .or_insert_with(|| GuidFileIdUsage::Tracked(BTreeSet::new()));
                    entry.merge_id(fid);
                }
            }
        }
        // Map any compat alias GUIDs onto their target primary GUID's pinned set.
        for (alias_guid, target_asset) in asset_db.guid_aliases() {
            if let Some(alias_usage) = usage.get(&alias_guid).cloned()
                && compactable_asset_guids.contains(&target_asset.guid)
            {
                usage
                    .entry(target_asset.guid)
                    .and_modify(|e| e.merge_from(alias_usage.clone()))
                    .or_insert(alias_usage);
            }
        }
        usage
    };

    struct BakedAssetResult {
        idx: usize,
        old_pack: String,
        new_pack: String,
        cache_path: PathBuf,
        prefab_root_id: i64,
        prefab_root_name: Option<String>,
    }

    struct AssetBakeOutcome {
        baked: Option<BakedAssetResult>,
        compacted: Option<(String, PathBuf, u64, u64)>,
        class_ids: Vec<i32>,
    }

    struct PendingAssetBake {
        idx: usize,
        kind: String,
        guid: String,
        unity_path: String,
        old_pack: String,
        key: String,
        udoc_path: PathBuf,
        docs: Vec<unbound_yaml::Document>,
        deps: Vec<(String, Option<String>)>,
        cacheable: bool,
        main_file_id: i64,
        pinned_file_ids: Option<BTreeSet<i64>>,
    }

    enum AssetPhase1 {
        Done(AssetBakeOutcome),
        Pending(PendingAssetBake),
    }

    let mut asset_phase1: Vec<AssetPhase1> = asset_jobs
        .into_par_iter()
        .map(
            |(idx, kind, guid, unity_path, old_pack, src, main_file_id)| {
                let Some(source_hash) = path_hashes
                    .get(&src)
                    .cloned()
                    .or_else(|| android_incremental::hash_file_blake3(&src).ok())
                else {
                    return AssetPhase1::Done(AssetBakeOutcome {
                        baked: None,
                        compacted: None,
                        class_ids: scan_raw_yaml_file_class_ids(&src),
                    });
                };
                let is_asset_ext = Path::new(&unity_path)
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("asset"));
                let pinned_file_ids: Option<BTreeSet<i64>> =
                    Guid::parse(&guid).and_then(|g| match external_pin_usage.get(&g) {
                        Some(GuidFileIdUsage::Unbounded) => None,
                        Some(GuidFileIdUsage::Tracked(set)) => {
                            let mut pins = set.clone();
                            if main_file_id != 0 {
                                pins.insert(main_file_id);
                            }
                            pins.insert(100_100_000);
                            Some(pins)
                        }
                        None => {
                            let mut pins = BTreeSet::new();
                            if main_file_id != 0 {
                                pins.insert(main_file_id);
                            }
                            pins.insert(100_100_000);
                            Some(pins)
                        }
                    });
                let key = android_udoc_cache_key(
                    &kind,
                    &unity_path,
                    &source_hash,
                    validate_fp_ref,
                    pinned_file_ids.as_ref(),
                );
                let udoc_path = udoc_cache_dir.join(format!("{key}.udoc"));
                if let Some(hit) = android_incremental::load_udoc_cache_hit(
                    &udoc_cache_dir,
                    &key,
                    &current_guid_hashes,
                ) {
                    cached_hits.fetch_add(1, Ordering::Relaxed);
                    let compacted = (!hit.meta.produced_udoc
                        && is_asset_ext
                        && hit.meta.class_ids.iter().any(|&c| {
                            c == unbound_bundle::lighting::LIGHTING_DATA_ASSET_CLASS_ID
                                || c == unbound_bundle::lighting::LIGHT_PROBES_CLASS_ID
                        }))
                    .then(|| {
                        compact_lighting_data_file_cached(&src, &udoc_cache_dir, Some(&source_hash))
                    })
                    .flatten()
                    .map(|c| (old_pack.clone(), c.path, c.source_bytes, c.compacted_bytes));
                    let baked = hit.meta.produced_udoc.then(|| BakedAssetResult {
                        idx,
                        old_pack: old_pack.clone(),
                        new_pack: format!("{old_pack}.udoc"),
                        cache_path: udoc_path,
                        prefab_root_id: hit.meta.prefab_root_id,
                        prefab_root_name: hit.meta.prefab_root_name,
                    });
                    return AssetPhase1::Done(AssetBakeOutcome {
                        baked,
                        compacted,
                        class_ids: hit.meta.class_ids,
                    });
                }

                // Fast-path binary SerializedFile or YAML `.asset` lighting assets (e.g.
                // `LightingData.asset`) directly into compact `ULGD` without expanding multi-MB
                // Enlighten blobs into YAML documents.
                if is_asset_ext
                    && looks_like_lighting_or_probes_asset(&src)
                    && let Some(c) =
                        compact_lighting_data_file_cached(&src, &udoc_cache_dir, Some(&source_hash))
                {
                    let meta = UdocCacheEntryMeta {
                        format_version: UDOC_CACHE_FORMAT_VERSION,
                        udoc_format_version: unbound_bundle::udoc::UDOC_FORMAT_VERSION,
                        binary_format_version: unbound_scene::BINARY_FORMAT_VERSION,
                        deps: Vec::new(),
                        produced_udoc: false,
                        udoc_hash: None,
                        prefab_root_id: 0,
                        prefab_root_name: None,
                        class_ids: c.class_ids.clone(),
                    };
                    let _ = android_incremental::store_udoc_cache_entry(
                        &udoc_cache_dir,
                        &key,
                        &meta,
                        None,
                    );
                    return AssetPhase1::Done(AssetBakeOutcome {
                        baked: None,
                        compacted: Some((old_pack, c.path, c.source_bytes, c.compacted_bytes)),
                        class_ids: c.class_ids,
                    });
                }

                let DocumentLoadOutcome::Loaded {
                    docs,
                    dep_guids,
                    deps_tracked: cacheable,
                } = load_documents_with_fallback(&loader, &src)
                else {
                    return AssetPhase1::Done(AssetBakeOutcome {
                        baked: None,
                        compacted: None,
                        class_ids: scan_raw_yaml_file_class_ids(&src),
                    });
                };
                let mut deps: Vec<(String, Option<String>)> = dep_guids
                    .into_iter()
                    .map(|g| (g.to_string(), current_guid_hashes.get(&g).cloned()))
                    .collect();
                deps.sort_by(|a, b| a.0.cmp(&b.0));
                deps.dedup_by(|a, b| a.0 == b.0);

                // Keep LightingDataAsset (1120) and LightProbes (258) at their original pack_path
                // (compacting to lossless `ULGD` when smaller) so the `lighting-data` native RPC can
                // decode them directly.
                if is_lighting_or_probes_doc(&docs) {
                    let class_ids = collect_doc_class_ids(&docs);
                    let compacted = is_asset_ext
                        .then(|| {
                            compact_lighting_data_file_cached(
                                &src,
                                &udoc_cache_dir,
                                Some(&source_hash),
                            )
                        })
                        .flatten()
                        .map(|c| (old_pack, c.path, c.source_bytes, c.compacted_bytes));
                    if cacheable {
                        let meta = UdocCacheEntryMeta {
                            format_version: UDOC_CACHE_FORMAT_VERSION,
                            udoc_format_version: unbound_bundle::udoc::UDOC_FORMAT_VERSION,
                            binary_format_version: unbound_scene::BINARY_FORMAT_VERSION,
                            deps,
                            produced_udoc: false,
                            udoc_hash: None,
                            prefab_root_id: 0,
                            prefab_root_name: None,
                            class_ids: class_ids.clone(),
                        };
                        let _ = android_incremental::store_udoc_cache_entry(
                            &udoc_cache_dir,
                            &key,
                            &meta,
                            None,
                        );
                    }
                    return AssetPhase1::Done(AssetBakeOutcome {
                        baked: None,
                        compacted,
                        class_ids,
                    });
                }

                AssetPhase1::Pending(PendingAssetBake {
                    idx,
                    kind,
                    guid,
                    unity_path,
                    old_pack,
                    key,
                    udoc_path,
                    docs,
                    deps,
                    cacheable,
                    main_file_id,
                    pinned_file_ids,
                })
            },
        )
        .collect();

    // 2b. Run batched Editor-domain OnValidate() across all cache-missed scenes, prefabs, and
    //     ScriptableObject assets before binary `.udoc` encoding.
    if let Some(ctx) = validate_ctx.as_deref_mut() {
        let mut candidates: Vec<crate::pack::validate::ValidationCandidate<'_>> = Vec::new();
        for item in &mut scene_phase1 {
            if let ScenePhase1::Pending(p) = item {
                candidates.push(crate::pack::validate::ValidationCandidate {
                    kind: "scene",
                    guid: p.guid.clone(),
                    unity_path: p.unity_path.clone(),
                    docs: &mut p.docs,
                });
            }
        }
        for item in &mut asset_phase1 {
            if let AssetPhase1::Pending(p) = item {
                let kind = if p.kind == "prefab" { "prefab" } else { "yaml" };
                candidates.push(crate::pack::validate::ValidationCandidate {
                    kind,
                    guid: p.guid.clone(),
                    unity_path: p.unity_path.clone(),
                    docs: &mut p.docs,
                });
            }
        }
        let _ = crate::pack::validate::validate_documents_batch(
            ctx.project,
            "Android",
            None,
            ctx.skip_scripts,
            ctx.defer_initialize_on_load,
            ctx.scripts_fingerprint,
            &udoc_cache_dir,
            ctx.managed_runtime,
            ctx.editor_domain_prepared,
            &mut candidates,
        )?;
    }

    // 3. Encode and cache all newly baked scenes and YAML assets in parallel.
    let scene_results: Vec<BakedSceneResult> = scene_phase1
        .into_par_iter()
        .map(|phase| match phase {
            ScenePhase1::Done(done) => done,
            ScenePhase1::Pending(mut p) => {
                unbound_scene::strip_standalone_editor_fields(&mut p.docs);
                let class_ids = collect_doc_class_ids(&p.docs);
                let Ok(encoded) = unbound_bundle::udoc::encode_for_zip_archive_owned(
                    unbound_scene::encode_documents(&p.docs),
                ) else {
                    return BakedSceneResult {
                        baked: None,
                        class_ids,
                    };
                };
                if p.cacheable {
                    let meta = UdocCacheEntryMeta {
                        format_version: UDOC_CACHE_FORMAT_VERSION,
                        udoc_format_version: unbound_bundle::udoc::UDOC_FORMAT_VERSION,
                        binary_format_version: unbound_scene::BINARY_FORMAT_VERSION,
                        deps: p.deps,
                        produced_udoc: true,
                        udoc_hash: None,
                        prefab_root_id: 0,
                        prefab_root_name: None,
                        class_ids: class_ids.clone(),
                    };
                    if android_incremental::store_udoc_cache_entry(
                        &udoc_cache_dir,
                        &p.key,
                        &meta,
                        Some(&encoded),
                    )
                    .is_err()
                    {
                        return BakedSceneResult {
                            baked: None,
                            class_ids,
                        };
                    }
                    BakedSceneResult {
                        baked: Some((
                            p.idx,
                            p.old_pack.clone(),
                            format!("{}.udoc", p.old_pack),
                            p.udoc_path,
                        )),
                        class_ids,
                    }
                } else {
                    let uncached_path = udoc_cache_dir.join(format!("uncached-{}.udoc", p.key));
                    if android_incremental::atomic_write_bytes(&uncached_path, &encoded).is_err() {
                        return BakedSceneResult {
                            baked: None,
                            class_ids,
                        };
                    }
                    BakedSceneResult {
                        baked: Some((
                            p.idx,
                            p.old_pack.clone(),
                            format!("{}.udoc", p.old_pack),
                            uncached_path,
                        )),
                        class_ids,
                    }
                }
            }
        })
        .collect();

    let asset_results: Vec<AssetBakeOutcome> = asset_phase1
        .into_par_iter()
        .map(|phase| match phase {
            AssetPhase1::Done(done) => done,
            AssetPhase1::Pending(mut p) => {
                let (prefab_root_id, prefab_root_name) = if p.kind == "prefab" {
                    extract_prefab_root_info(&p.unity_path, &p.docs)
                } else {
                    (0, None)
                };
                unbound_scene::strip_standalone_asset_editor_fields(&mut p.docs, Some(&p.guid));
                if let Some(mut pinned) = p.pinned_file_ids {
                    if prefab_root_id != 0 {
                        pinned.insert(prefab_root_id);
                    }
                    if p.main_file_id != 0 {
                        pinned.insert(p.main_file_id);
                    }
                    if let Some(first) = p.docs.first()
                        && first.file_id != 0
                    {
                        pinned.insert(first.file_id);
                    }
                    unbound_scene::compact_standalone_local_file_ids(
                        &mut p.docs,
                        Some(&p.guid),
                        &pinned,
                    );
                }
                let class_ids = collect_doc_class_ids(&p.docs);
                let Ok(encoded) = unbound_bundle::udoc::encode_for_zip_archive_owned(
                    unbound_scene::encode_documents(&p.docs),
                ) else {
                    return AssetBakeOutcome {
                        baked: None,
                        compacted: None,
                        class_ids,
                    };
                };
                let out_cache_path = if p.cacheable {
                    let meta = UdocCacheEntryMeta {
                        format_version: UDOC_CACHE_FORMAT_VERSION,
                        udoc_format_version: unbound_bundle::udoc::UDOC_FORMAT_VERSION,
                        binary_format_version: unbound_scene::BINARY_FORMAT_VERSION,
                        deps: p.deps,
                        produced_udoc: true,
                        udoc_hash: None,
                        prefab_root_id,
                        prefab_root_name: prefab_root_name.clone(),
                        class_ids: class_ids.clone(),
                    };
                    if android_incremental::store_udoc_cache_entry(
                        &udoc_cache_dir,
                        &p.key,
                        &meta,
                        Some(&encoded),
                    )
                    .is_err()
                    {
                        return AssetBakeOutcome {
                            baked: None,
                            compacted: None,
                            class_ids,
                        };
                    }
                    p.udoc_path
                } else {
                    let uncached_path = udoc_cache_dir.join(format!("uncached-{}.udoc", p.key));
                    if android_incremental::atomic_write_bytes(&uncached_path, &encoded).is_err() {
                        return AssetBakeOutcome {
                            baked: None,
                            compacted: None,
                            class_ids,
                        };
                    }
                    uncached_path
                };
                AssetBakeOutcome {
                    baked: Some(BakedAssetResult {
                        idx: p.idx,
                        old_pack: p.old_pack.clone(),
                        new_pack: format!("{}.udoc", p.old_pack),
                        cache_path: out_cache_path,
                        prefab_root_id,
                        prefab_root_name,
                    }),
                    compacted: None,
                    class_ids,
                }
            }
        })
        .collect();

    let unbaked_class_ids: Vec<Vec<i32>> = unbaked_yaml_paths
        .into_par_iter()
        .map(|p| scan_raw_yaml_file_class_ids(&p))
        .collect();

    let mut all_class_ids = BTreeSet::new();
    let mut baked_scenes = 0usize;
    for outcome in scene_results {
        all_class_ids.extend(outcome.class_ids);
        if let Some((idx, old_pack, new_pack, cache_path)) = outcome.baked {
            staged_asset_sources.remove(&old_pack);
            staged_asset_sources.insert(new_pack.clone(), cache_path);
            packed_scenes[idx].pack_path = new_pack;
            baked_scenes += 1;
        }
    }

    let mut replaced: BTreeMap<String, String> = BTreeMap::new();
    let mut baked_assets = 0usize;
    let mut compacted_lighting_count = 0usize;
    let mut compacted_lighting_src_bytes = 0u64;
    let mut compacted_lighting_out_bytes = 0u64;
    for outcome in asset_results {
        all_class_ids.extend(outcome.class_ids);
        if let Some(item) = outcome.baked {
            staged_asset_sources.remove(&item.old_pack);
            staged_asset_sources.insert(item.new_pack.clone(), item.cache_path);
            asset_index[item.idx].pack_path = item.new_pack.clone();
            if item.prefab_root_id != 0 {
                asset_index[item.idx].main_file_id = item.prefab_root_id;
                asset_index[item.idx].main_name = item.prefab_root_name;
            }
            replaced.insert(item.old_pack, item.new_pack);
            baked_assets += 1;
        } else if let Some((pack_path, cache_path, src_bytes, out_bytes)) = outcome.compacted {
            staged_asset_sources.insert(pack_path, cache_path);
            compacted_lighting_count += 1;
            compacted_lighting_src_bytes += src_bytes;
            compacted_lighting_out_bytes += out_bytes;
        }
    }
    for ids in unbaked_class_ids {
        all_class_ids.extend(ids);
    }
    replace_packed_paths(packed_assets, &replaced);
    if baked_scenes > 0 || baked_assets > 0 {
        println!(
            "Baked {baked_scenes} scene(s) and {baked_assets} YAML asset(s) into Android .udoc binaries ({} cached)",
            cached_hits.load(Ordering::Relaxed)
        );
    }
    if compacted_lighting_count > 0 {
        let src_mb = compacted_lighting_src_bytes as f64 / (1024.0 * 1024.0);
        let out_mb = compacted_lighting_out_bytes as f64 / (1024.0 * 1024.0);
        println!(
            "Compacted {compacted_lighting_count} Android lighting data asset(s) to ULGD ({src_mb:.2} MB -> {out_mb:.2} MB)"
        );
    }
    Ok(all_class_ids)
}

#[cfg(test)]
fn bake_android_yaml_documents(
    project: &Project,
    asset_db: &unbound_project::AssetDb,
    unbound_assets: &Path,
    packed_scenes: &mut [PackedScene],
    packed_assets: &mut Vec<String>,
    asset_index: &mut [PackedAssetEntry],
) -> Result<()> {
    let mut staged_asset_sources: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut orig_packs: Vec<String> = Vec::new();
    for s in packed_scenes.iter() {
        let p = unbound_assets.join(&s.pack_path);
        if p.is_file() {
            staged_asset_sources.insert(s.pack_path.clone(), p);
            orig_packs.push(s.pack_path.clone());
        }
    }
    for e in asset_index.iter() {
        let p = unbound_assets.join(&e.pack_path);
        if p.is_file() {
            staged_asset_sources.insert(e.pack_path.clone(), p);
            orig_packs.push(e.pack_path.clone());
        }
    }
    let cache_dir = project.unbound_dir().join("android-build/cache");
    let _ = bake_android_yaml_documents_incremental(
        asset_db,
        &cache_dir,
        packed_scenes,
        packed_assets,
        asset_index,
        &mut staged_asset_sources,
    )?;
    for (pack_rel, src_path) in &staged_asset_sources {
        let dst = unbound_assets.join(pack_rel);
        if src_path != &dst {
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(src_path, &dst)?;
        }
    }
    for old_pack in orig_packs {
        if !staged_asset_sources.contains_key(&old_pack) {
            let _ = fs::remove_file(unbound_assets.join(&old_pack));
        }
    }
    Ok(())
}

/// Removes redundant raw shader sources and compile-time shader includes from Android APK staging
/// after host baking (`bake_scripted_importer_assets_cached`) has finished.
///
/// - `.shader` / `.shadergraph` entries with a resolved `shader_name` keep their `asset_index`
///   record (used by `Shader.Find`, `Resources.Load<Shader>`, and `PackedShaderRegistry`) while
///   omitting the raw source file, since variants are precompiled in `shaders.ushader` and
///   ShaderLab headers live in `manifest.shader_headers`.
/// - `.compute` entries whose `#pragma kernel` header is already recorded in `shader_headers`
///   likewise omit their raw HLSL file while keeping their `asset_index` record (with `pack_path`
///   cleared so runtime extraction skips the omitted payload).
/// - Raw `.shader`/`.shadergraph` payloads are only pruned when every `kind == "shader"` entry has
///   a populated `shader_name`; otherwise the runtime falls back to scanning raw shader text on
///   disk for `Shader.Find`.
/// - Compile-time includes (`.cginc`, `.hlsl`, `.glslinc`, `.hlslinc`, `.shadersubgraph`) outside
///   `StreamingAssets/` (when not baked into a `scripted` or `yaml` artifact) are dropped completely.
fn prune_android_redundant_staged_assets(
    packed_assets: &mut Vec<String>,
    asset_index: &mut Vec<PackedAssetEntry>,
    staged_asset_sources: &mut BTreeMap<String, PathBuf>,
    shader_headers: &BTreeMap<String, String>,
) {
    let all_shaders_have_names = asset_index.iter().all(|entry| {
        if entry.kind != "shader" {
            return true;
        }
        let ext = Path::new(&entry.unity_path)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if !matches!(ext.as_str(), "shader" | "shadergraph") {
            return true;
        }
        entry.shader_name.as_deref().is_some_and(|n| !n.is_empty())
    });

    let mut dropped_packs: BTreeSet<String> = BTreeSet::new();
    let mut retained_index_packs: BTreeSet<String> = BTreeSet::new();
    let mut keep_index = Vec::with_capacity(asset_index.len());

    for entry in asset_index.iter_mut() {
        let in_sa = crate::asset_discovery::is_streaming_assets_unity_path(&entry.unity_path);
        if in_sa {
            if !entry.pack_path.is_empty() {
                retained_index_packs.insert(entry.pack_path.clone());
            }
            keep_index.push(true);
            continue;
        }
        let ext = Path::new(&entry.unity_path)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();

        if all_shaders_have_names
            && entry.kind == "shader"
            && matches!(ext.as_str(), "shader" | "shadergraph")
            && entry.shader_name.as_deref().is_some_and(|n| !n.is_empty())
        {
            if !entry.pack_path.is_empty() {
                dropped_packs.insert(entry.pack_path.clone());
                entry.pack_path.clear();
            }
            keep_index.push(true);
            continue;
        }

        if entry.kind == "compute"
            && ext == "compute"
            && shader_headers
                .get(&entry.unity_path)
                .is_some_and(|h| !h.is_empty())
        {
            if !entry.pack_path.is_empty() {
                dropped_packs.insert(entry.pack_path.clone());
                entry.pack_path.clear();
            }
            keep_index.push(true);
            continue;
        }

        if !matches!(entry.kind.as_str(), "scripted" | "yaml")
            && matches!(
                ext.as_str(),
                "cginc" | "hlsl" | "glslinc" | "hlslinc" | "shadersubgraph"
            )
        {
            if !entry.pack_path.is_empty() {
                dropped_packs.insert(entry.pack_path.clone());
            }
            keep_index.push(false);
            continue;
        }

        if !entry.pack_path.is_empty() {
            retained_index_packs.insert(entry.pack_path.clone());
        }
        keep_index.push(true);
    }

    // Also drop any unindexed compile-time shader include files outside `StreamingAssets/`.
    for pack_rel in staged_asset_sources.keys() {
        if retained_index_packs.contains(pack_rel) {
            continue;
        }
        let unity_rel = pack_rel.strip_prefix("assets/").unwrap_or(pack_rel);
        if crate::asset_discovery::is_streaming_assets_unity_path(unity_rel) {
            continue;
        }
        let ext = Path::new(unity_rel)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if matches!(
            ext.as_str(),
            "cginc" | "hlsl" | "glslinc" | "hlslinc" | "shadersubgraph"
        ) {
            dropped_packs.insert(pack_rel.clone());
        }
    }

    if dropped_packs.is_empty() {
        return;
    }

    let mut idx = 0usize;
    asset_index.retain(|_| {
        let keep = keep_index[idx];
        idx += 1;
        keep
    });
    for pack_rel in &dropped_packs {
        staged_asset_sources.remove(pack_rel);
    }
    packed_assets.retain(|p| !dropped_packs.contains(p));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AndroidTextureCompression {
    /// Follows `ProjectSettings/ProjectSettings.asset`
    /// `m_BuildTargetDefaultTextureCompressionFormat` for `"Android"` (ASTC when configured
    /// to `3` (`ASTC`) or `0` (`Unknown`), ETC2 when configured to `1` / `2` or unset —
    /// matching Unity 6000.0.71f1).
    Auto,
    Etc2,
    Astc4x4,
    Astc5x5,
    Astc6x6,
    Astc8x8,
    Astc10x10,
    Astc12x12,
    AstcAuto,
    None,
}

impl AndroidTextureCompression {
    pub fn parse(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" | "project" => Ok(Self::Auto),
            "etc2" | "etc" => Ok(Self::Etc2),
            "astc" | "astc_auto" | "astc-auto" => Ok(Self::AstcAuto),
            "astc4x4" | "astc_4x4" | "astc-4x4" => Ok(Self::Astc4x4),
            "astc5x5" | "astc_5x5" | "astc-5x5" => Ok(Self::Astc5x5),
            "astc6x6" | "astc_6x6" | "astc-6x6" => Ok(Self::Astc6x6),
            "astc8x8" | "astc_8x8" | "astc-8x8" => Ok(Self::Astc8x8),
            "astc10x10" | "astc_10x10" | "astc-10x10" => Ok(Self::Astc10x10),
            "astc12x12" | "astc_12x12" | "astc-12x12" => Ok(Self::Astc12x12),
            "none" | "off" | "rgba" => Ok(Self::None),
            other => bail!(
                "unsupported Android texture compression '{other}' (expected auto, etc2, astc, astc4x4, astc5x5, astc6x6, astc8x8, astc10x10, astc12x12, or none)"
            ),
        }
    }

    /// Resolves [`Self::Auto`] against `ProjectSettings/ProjectSettings.asset`
    /// `m_BuildTargetDefaultTextureCompressionFormat` for `"Android"` (Unity 6000.0.71f1):
    /// `3` (`ASTC`) or `0` (`Unknown`) -> [`Self::AstcAuto`]; `1` (`ETC`), `2` (`ETC2`), or
    /// unset -> [`Self::Etc2`].
    pub fn resolve_for_project(
        self,
        project_compression: &unbound_assets::texture::ProjectCompression,
    ) -> Self {
        match self {
            Self::Auto => {
                if project_compression.is_android_astc_default("Android") {
                    Self::AstcAuto
                } else {
                    Self::Etc2
                }
            }
            other => other,
        }
    }

    fn cache_tag(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Etc2 => "etc2",
            Self::Astc4x4 => "astc4x4",
            Self::Astc5x5 => "astc5x5",
            Self::Astc6x6 => "astc6x6",
            Self::Astc8x8 => "astc8x8",
            Self::Astc10x10 => "astc10x10",
            Self::Astc12x12 => "astc12x12",
            Self::AstcAuto => "astc",
            Self::None => "none",
        }
    }
}

/// Parsed Android `TextureImporter` metadata controlling downscaling, NPOT scaling, opacity,
/// block format selection, and host import routing.
#[derive(Debug, Clone)]
struct AndroidTextureMeta {
    settings: unbound_assets::texture::TextureSettings,
    has_meta: bool,
    dilate: bool,
    requires_host_import: bool,
}

impl AndroidTextureMeta {
    fn from_meta_bytes(meta_bytes: &[u8], oldest_measured: bool) -> Self {
        let parsed = if meta_bytes.is_empty() {
            None
        } else {
            std::str::from_utf8(meta_bytes)
                .ok()
                .and_then(|text| unbound_yaml::parse_meta_value(text).ok())
        };
        let has_meta = parsed.is_some();
        let val = parsed.unwrap_or(unbound_yaml::Value::Null);
        let settings = unbound_assets::texture::TextureSettings::read_measured(
            &val,
            "Android",
            oldest_measured,
        );
        let dilate = settings.alpha_is_transparency && settings.format_alpha != Some(false);
        let requires_host_import = settings.shape
            != unbound_assets::texture::TextureShape::Texture2D
            || matches!(
                settings.texture_type,
                unbound_assets::texture::TextureType::Lightmap
                    | unbound_assets::texture::TextureType::Shadowmask
                    | unbound_assets::texture::TextureType::DirectionalLightmap
                    | unbound_assets::texture::TextureType::Cookie
                    | unbound_assets::texture::TextureType::SingleChannel
            )
            || (settings.texture_type == unbound_assets::texture::TextureType::NormalMap
                && (settings.normal_from_height.is_some() || settings.flip_green))
            || settings.alpha_source == unbound_assets::texture::AlphaSource::FromGrayScale
            || settings.remove_matte;
        Self {
            settings,
            has_meta,
            dilate,
            requires_host_import,
        }
    }

    #[cfg(test)]
    fn read(source_path: &Path) -> Self {
        Self::read_measured(source_path, false)
    }

    #[cfg(test)]
    fn read_measured(source_path: &Path, oldest_measured: bool) -> Self {
        let meta_path = PathBuf::from(format!("{}.meta", source_path.display()));
        let meta_bytes = fs::read(&meta_path).unwrap_or_default();
        Self::from_meta_bytes(&meta_bytes, oldest_measured)
    }

    /// True when Unity's Android import contract discards alpha (normal maps encoded XYZ via
    /// `NORMALMAP_PLAIN`, `AlphaSource::None` on non-lighting textures, or explicit alpha-less
    /// target formats like `ETC2_RGB`/`RGB24`).
    ///
    /// Preserves alpha for `Lightmap` (RGBM multiplier), `Shadowmask` (4th occlusion channel),
    /// `DirectionalLightmap`, and explicit alpha-bearing formats (including legacy `ASTC_RGBA_*`).
    fn force_opaque(&self) -> bool {
        use unbound_assets::texture::{AlphaSource, TextureType};
        match self.settings.texture_type {
            TextureType::NormalMap => return true,
            TextureType::Lightmap | TextureType::Shadowmask | TextureType::DirectionalLightmap => {
                return false;
            }
            _ => {}
        }
        self.settings.format_alpha == Some(false)
            || (self.settings.alpha_source == AlphaSource::None
                && self.settings.format_alpha != Some(true))
    }

    /// True for non-color / baked textures (normal maps, lightmaps, shadowmasks, cookies, single
    /// channel) that should always be packed as `.utex` rather than leaking raw `.png` payloads.
    fn is_baked_or_data_texture(&self) -> bool {
        matches!(
            self.settings.texture_type,
            unbound_assets::texture::TextureType::NormalMap
                | unbound_assets::texture::TextureType::Lightmap
                | unbound_assets::texture::TextureType::Shadowmask
                | unbound_assets::texture::TextureType::DirectionalLightmap
                | unbound_assets::texture::TextureType::Cookie
                | unbound_assets::texture::TextureType::SingleChannel
        )
    }

    fn effective_max_size(&self) -> Option<u32> {
        (self.has_meta && self.settings.max_size >= 16).then_some(self.settings.max_size)
    }
}

/// Reads `(uncompressed, dilate_alpha, max_size)` from `<asset>.meta` using the shared
/// `TextureImporter` `.meta` parser in `unbound_assets::texture::TextureSettings`.
#[cfg(test)]
fn texture_meta_compression_flags(source_path: &Path) -> (bool, bool, Option<u32>) {
    let meta = AndroidTextureMeta::read(source_path);
    if !meta.has_meta {
        return (false, false, None);
    }
    (
        meta.settings.uncompressed,
        meta.dilate,
        meta.effective_max_size(),
    )
}

/// Minimum texel area required before applying mobile block compression so tiny icons/strips
/// (e.g., 1×37 gradients or 8×8 icons) stay compact PNGs instead of paying `.utex` header overhead.
const MIN_ANDROID_BLOCK_COMPRESS_PIXELS: u64 = 256;

/// Maps an explicit mobile Unity `TextureImporterFormat` code (from Android `.meta` overrides)
/// to its exact `.utex` v3 LDR block-compressed format without altering the authored ASTC block
/// footprint.
///
/// Preserves Unity's normal-map contract by rejecting alpha-bearing ETC2 overrides on normal maps
/// (which encode XYZ into opaque channels).
fn explicit_android_block_format(
    explicit_format: Option<i64>,
    texture_type: unbound_assets::texture::TextureType,
) -> Option<unbound_bundle::utex::UtexFormat> {
    use unbound_bundle::utex::UtexFormat;
    match explicit_format? {
        // ETC_RGB4 (34), ETC2_RGB (45), ETC_RGB4Crunched (64)
        34 | 45 | 64 => Some(UtexFormat::Etc2Rgb8),
        // ETC2_RGBA1 (46), ETC2_RGBA8 (47), ETC2_RGBA8Crunched (65)
        46 | 47 | 65 if texture_type != unbound_assets::texture::TextureType::NormalMap => {
            Some(UtexFormat::Etc2Rgba8)
        }
        // ASTC LDR square footprints (48..=53) and legacy ASTC_RGBA_* (54..=59).
        48 | 54 => Some(UtexFormat::Astc4x4),
        49 | 55 => Some(UtexFormat::Astc5x5),
        50 | 56 => Some(UtexFormat::Astc6x6),
        51 | 57 => Some(UtexFormat::Astc8x8),
        52 | 58 => Some(UtexFormat::Astc10x10),
        53 | 59 => Some(UtexFormat::Astc12x12),
        _ => None,
    }
}

/// Maps an explicit Unity `TextureImporterFormat` HDR ASTC override (`ASTC_HDR_4x4..12x12`,
/// codes `66..=71`) to its exact `.utex` v3 HDR block format.
fn explicit_android_hdr_block_format(
    explicit_format: Option<i64>,
) -> Option<unbound_bundle::utex::UtexFormat> {
    use unbound_bundle::utex::UtexFormat;
    match explicit_format? {
        66 => Some(UtexFormat::AstcHdr4x4),
        67 => Some(UtexFormat::AstcHdr5x5),
        68 => Some(UtexFormat::AstcHdr6x6),
        69 => Some(UtexFormat::AstcHdr8x8),
        70 => Some(UtexFormat::AstcHdr10x10),
        71 => Some(UtexFormat::AstcHdr12x12),
        _ => None,
    }
}

/// Matches Unity 6000.0.71f1's Android mipmapped-NPOT eligibility rule: non-power-of-two textures
/// with mipmaps enabled (`enableMipMap: 1`, `nPOTScale: 0`) remain uncompressed (both LDR and
/// HDR), while mipless NPOT textures (`enableMipMap: 0`, e.g. Sprites) may block-compress.
fn android_npot_mipmap_blocks_compression(width: u32, height: u32, mipmaps: bool) -> bool {
    mipmaps && (!width.is_power_of_two() || !height.is_power_of_two())
}

/// Maps `TextureSettings` to the ASTC channel swizzle mode expected by `astc::Encoder`:
/// `1` = SingleChannel Red (`RRR1`), `2` = SingleChannel Alpha (`000A`), `0` = RGBA.
fn android_astc_channel(settings: &unbound_assets::texture::TextureSettings) -> u8 {
    if settings.texture_type == unbound_assets::texture::TextureType::SingleChannel {
        if settings.single_channel_component == 1 {
            1
        } else {
            2
        }
    } else {
        0
    }
}

/// Resolves Unity 6000.0.71f1's exact target LDR block format for an Android texture from the
/// effective build compression mode, explicit Android `.meta` override, `textureCompression`
/// tier (`0` Uncompressed, `1` Normal, `2` High, `3` Low), opacity, and `textureType`.
///
/// Matches the Unity 6000.0.71f1 Editor (`tests/projects/texturecompression`):
/// - Explicit `.meta` Android overrides (`ASTC_4x4..12x12`, legacy `ASTC_RGBA_*`, `ETC`/`ETC2`)
///   are preserved verbatim without upgrading or downgrading the block footprint; unsupported
///   explicit formats (e.g. `EAC_R`, `EAC_RG`, or alpha-bearing ETC2 on a `NormalMap`) stay
///   lossless uncompressed (`None`) rather than falling through to automatic lossy compression.
/// - Automatic under ASTC (`AstcAuto`): `Compressed` (`1`, including NormalMaps, Sprites, Default,
///   SingleChannel) -> `Astc6x6`, `CompressedHQ` (`2`) -> `Astc4x4`, `CompressedLQ` (`3`) ->
///   `Astc8x8`, `Uncompressed` (`0`) or `Cookie` -> `None`.
/// - Automatic under ETC/ETC2 (`Etc2`): `SingleChannel` and `Cookie` stay lossless uncompressed
///   (`None`); opaque / NormalMap -> `Etc2Rgb8`; alpha -> `Etc2Rgba8`.
/// - Fixed CLI ASTC overrides (`Astc4x4..Astc12x12`) honor `textureCompression: 0` and `Cookie`
///   when no explicit `.meta` override is authored.
fn resolve_android_target_block_format(
    mode: AndroidTextureCompression,
    opaque: bool,
    explicit_format: Option<i64>,
    compression_tier: i32,
    texture_type: unbound_assets::texture::TextureType,
) -> Option<unbound_bundle::utex::UtexFormat> {
    use unbound_assets::texture::TextureType;
    use unbound_bundle::utex::UtexFormat;

    match mode {
        AndroidTextureCompression::None => None,
        AndroidTextureCompression::Auto | AndroidTextureCompression::Etc2 => {
            if explicit_format.is_some() {
                return explicit_android_block_format(explicit_format, texture_type);
            }
            if compression_tier == 0
                || matches!(
                    texture_type,
                    TextureType::SingleChannel | TextureType::Cookie
                )
            {
                return None;
            }
            if opaque {
                Some(UtexFormat::Etc2Rgb8)
            } else {
                Some(UtexFormat::Etc2Rgba8)
            }
        }
        AndroidTextureCompression::AstcAuto => {
            if explicit_format.is_some() {
                return explicit_android_block_format(explicit_format, texture_type);
            }
            if texture_type == TextureType::Cookie {
                return None;
            }
            match compression_tier {
                0 => None,
                // High Quality: 4x4 (8 bpp).
                2 => Some(UtexFormat::Astc4x4),
                // Low Quality: 8x8 (2 bpp).
                3 => Some(UtexFormat::Astc8x8),
                // Normal Quality (default, including NormalMap/Sprite/Default/SingleChannel):
                // 6x6 (3.56 bpp), matching Unity 6000.0.71f1 AndroidASTC.
                _ => Some(UtexFormat::Astc6x6),
            }
        }
        AndroidTextureCompression::Astc4x4
        | AndroidTextureCompression::Astc5x5
        | AndroidTextureCompression::Astc6x6
        | AndroidTextureCompression::Astc8x8
        | AndroidTextureCompression::Astc10x10
        | AndroidTextureCompression::Astc12x12 => {
            if (compression_tier == 0 || texture_type == TextureType::Cookie)
                && explicit_format.is_none()
            {
                return None;
            }
            Some(match mode {
                AndroidTextureCompression::Astc4x4 => UtexFormat::Astc4x4,
                AndroidTextureCompression::Astc5x5 => UtexFormat::Astc5x5,
                AndroidTextureCompression::Astc6x6 => UtexFormat::Astc6x6,
                AndroidTextureCompression::Astc8x8 => UtexFormat::Astc8x8,
                AndroidTextureCompression::Astc10x10 => UtexFormat::Astc10x10,
                AndroidTextureCompression::Astc12x12 => UtexFormat::Astc12x12,
                _ => unreachable!(),
            })
        }
    }
}

/// Selects the Android block-compressed `.utex` format for 4-aligned / block-aligned 2D textures
/// (including all power-of-two textures `16..4096`), matching Unity 6000.0.71f1's exact format
/// selection without ever downgrading ASTC 6×6 to 8×8 or upgrading ASTC 6×6 to 4×4 on POT sizes.
///
/// Non-4-aligned and non-block-aligned NPOT textures (e.g., `301×151` sprites) return `None` here
/// so [`select_android_npot_block_format`] handles them with the NPOT PNG-vs-UTEX size check.
fn select_android_block_format(
    mode: AndroidTextureCompression,
    width: u32,
    height: u32,
    opaque: bool,
    explicit_format: Option<i64>,
    compression_tier: i32,
    texture_type: unbound_assets::texture::TextureType,
) -> Option<unbound_bundle::utex::UtexFormat> {
    use unbound_bundle::utex::UtexFormat;

    let area = u64::from(width) * u64::from(height);
    if area < MIN_ANDROID_BLOCK_COMPRESS_PIXELS || width < 4 || height < 4 {
        return None;
    }
    let fmt = resolve_android_target_block_format(
        mode,
        opaque,
        explicit_format,
        compression_tier,
        texture_type,
    )?;
    let aligned_4 = width % 4 == 0 && height % 4 == 0;
    let bd = fmt.block_dim();
    let aligned_block = width >= bd && height >= bd && width % bd == 0 && height % bd == 0;
    match fmt {
        UtexFormat::Etc2Rgb8 | UtexFormat::Etc2Rgba8 => aligned_4.then_some(fmt),
        // ASTC natively encodes partial edge blocks (including POT dimensions like 512/1024/2048
        // for ASTC 5x5 / 6x6 / 10x10 / 12x12); `unbound-render`'s `resolve_block_packet` uploads
        // ASTC natively for any positive `(width, height)` when `TEXTURE_COMPRESSION_ASTC` is
        // supported, and safely software-decodes to exact logical `(width, height)` RGBA8 when
        // ASTC hardware support is absent.
        _ => (aligned_4 || aligned_block).then_some(fmt),
    }
}

/// Selects a mobile block-compressed `.utex` format for non-4-aligned / non-block-aligned (NPOT)
/// 2D textures (such as `Sprite`, `Gui`, and `nPOTScale: 0` textures with `textureCompression != 0`).
///
/// `unbound-render`'s `resolve_block_packet` checks `can_upload_blocks`: ASTC uploads natively for
/// any positive `(width, height)` whenever `TEXTURE_COMPRESSION_ASTC` is supported (software-decoding
/// via `decode_blocks_mobile` only when ASTC is absent), whereas ETC2 still requires 4×4-aligned
/// dimensions (`width % 4 == 0 && height % 4 == 0` and `TEXTURE_COMPRESSION_ETC2`) and transparently
/// software-decodes unaligned packets to exact logical `(width, height)` RGBA8 before calling
/// `wgpu::Device::create_texture`, preserving exact Sprite rects, PPU, and 9-slice borders.
fn select_android_npot_block_format(
    mode: AndroidTextureCompression,
    width: u32,
    height: u32,
    opaque: bool,
    explicit_format: Option<i64>,
    compression_tier: i32,
    texture_type: unbound_assets::texture::TextureType,
) -> Option<unbound_bundle::utex::UtexFormat> {
    if width < 4
        || height < 4
        || u64::from(width) * u64::from(height) < MIN_ANDROID_BLOCK_COMPRESS_PIXELS
    {
        return None;
    }
    resolve_android_target_block_format(
        mode,
        opaque,
        explicit_format,
        compression_tier,
        texture_type,
    )
}

/// Encodes one RGBA8 2D subresource into the selected mobile `.utex` block format using the
/// requested ASTC channel swizzle (`0` = RGBA, `1` = SingleChannel Red `RRR1`,
/// `2` = SingleChannel Alpha `000A`).
/// Returns `None` if input dimensions do not match or block encoding fails, so callers never
/// write raw RGBA bytes under a compressed `.utex` format tag.
fn compress_android_block_slice_channel(
    fmt: unbound_bundle::utex::UtexFormat,
    rgba: &[u8],
    width: u32,
    height: u32,
    compression_quality: i32,
    astc_channel: u8,
) -> Option<Vec<u8>> {
    use unbound_bundle::utex::UtexFormat;
    if width == 0 || height == 0 {
        return None;
    }
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if rgba.len() < expected {
        return None;
    }
    match fmt {
        UtexFormat::Etc2Rgb8 => Some(unbound_assets::texture::compress_etc2_rgb8(
            rgba, width, height,
        )),
        UtexFormat::Etc2Rgba8 => Some(unbound_assets::texture::compress_etc2_rgba8(
            rgba, width, height,
        )),
        UtexFormat::Astc4x4 => {
            if astc_channel == 0 {
                Some(
                    unbound_assets::texture::compress_astc_rgba(
                        rgba,
                        width,
                        height,
                        4,
                        compression_quality,
                    )
                    .unwrap_or_else(|| {
                        unbound_assets::texture::compress_astc_4x4(rgba, width, height)
                    }),
                )
            } else {
                unbound_assets::texture::compress_astc_rgba_channel(
                    rgba,
                    width,
                    height,
                    4,
                    compression_quality,
                    astc_channel,
                )
            }
        }
        UtexFormat::Astc5x5 => unbound_assets::texture::compress_astc_rgba_channel(
            rgba,
            width,
            height,
            5,
            compression_quality,
            astc_channel,
        ),
        UtexFormat::Astc6x6 => unbound_assets::texture::compress_astc_rgba_channel(
            rgba,
            width,
            height,
            6,
            compression_quality,
            astc_channel,
        ),
        UtexFormat::Astc8x8 => unbound_assets::texture::compress_astc_rgba_channel(
            rgba,
            width,
            height,
            8,
            compression_quality,
            astc_channel,
        ),
        UtexFormat::Astc10x10 => unbound_assets::texture::compress_astc_rgba_channel(
            rgba,
            width,
            height,
            10,
            compression_quality,
            astc_channel,
        ),
        UtexFormat::Astc12x12 => unbound_assets::texture::compress_astc_rgba_channel(
            rgba,
            width,
            height,
            12,
            compression_quality,
            astc_channel,
        ),
        _ => None,
    }
}

/// Encodes one RGBA8 2D subresource into the selected mobile `.utex` block format (RGBA channel
/// swizzle `0`).
#[cfg(test)]
fn compress_android_block_slice(
    fmt: unbound_bundle::utex::UtexFormat,
    rgba: &[u8],
    width: u32,
    height: u32,
    compression_quality: i32,
) -> Option<Vec<u8>> {
    compress_android_block_slice_channel(fmt, rgba, width, height, compression_quality, 0)
}

/// Builds the Unity-compatible 2D RGBA8 mip chain for Android `.utex` packing using the exact
/// `TextureImporter` mipmap settings (`enableMipMap`, `sRGBTexture`, `mipmapFilter`,
/// `borderMipmap`, `mipMapsPreserveCoverage`, `mipmapFadeDistanceStart/End`), preserving plain
/// XYZ normal maps (`UNITY_NO_DXT5nm`).
fn build_android_2d_mip_chain(
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    settings: &unbound_assets::texture::TextureSettings,
    srgb: bool,
) -> Vec<unbound_assets::texture::MipLevel> {
    let mut mip_settings = settings.clone();
    mip_settings.srgb = srgb;
    mip_settings.normal_maps_xyz = true;
    unbound_assets::texture::generate_2d_mip_chain_rgba8(width, height, rgba, &mip_settings)
}

/// Block-compresses every subresource slice (full mip chain / cube faces / array layers) into the
/// selected Android `.utex` block format, orienting cubemap faces top-down before block encoding.
/// Returns `None` if any subresource fails compression.
fn encode_android_block_subresources<'a>(
    fmt: unbound_bundle::utex::UtexFormat,
    dim: unbound_bundle::utex::UtexDimension,
    subs: impl ExactSizeIterator<Item = (u32, u32, &'a [u8])>,
    compression_quality: i32,
    astc_channel: u8,
) -> Option<Vec<(u32, u32, Vec<u8>)>> {
    let mut out = Vec::with_capacity(subs.len());
    for (mw, mh, slice_data) in subs {
        let oriented = orient_subresource_for_block_compression(dim, mh, slice_data);
        let blocks = compress_android_block_slice_channel(
            fmt,
            oriented.as_ref(),
            mw,
            mh,
            compression_quality,
            astc_channel,
        )?;
        out.push((mw, mh, blocks));
    }
    Some(out)
}

fn resized_image_pack_path(old_pack_path: &str, target_ext: &str) -> String {
    let cur_ext = Path::new(old_pack_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    let matches = match (cur_ext.as_deref(), target_ext) {
        (Some("png"), "png") => true,
        (Some("jpg" | "jpeg"), "jpg") => true,
        _ => false,
    };
    if matches {
        old_pack_path.to_string()
    } else {
        format!("{old_pack_path}.{target_ext}")
    }
}

/// Encodes bottom-row-first RGBA8 pixels (from `unbound_assets::image_io::decode_for_path` /
/// `resize_pixels`) into a standard top-row-first PNG image.
fn encode_resized_png_rgba8(rgba: &[u8], w: u32, h: u32, opaque: bool) -> Option<Vec<u8>> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::{ColorType, ImageEncoder};

    let row_bytes = (w as usize).checked_mul(4)?;
    let expected = row_bytes.checked_mul(h as usize)?;
    if rgba.len() != expected || row_bytes == 0 {
        return None;
    }

    let mut out = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut out, CompressionType::Best, FilterType::Adaptive);
    if opaque {
        let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
        for row in rgba.chunks_exact(row_bytes).rev() {
            for px in row.chunks_exact(4) {
                rgb.extend_from_slice(&px[..3]);
            }
        }
        encoder
            .write_image(&rgb, w, h, ColorType::Rgb8.into())
            .ok()?;
    } else {
        let mut top_down = Vec::with_capacity(expected);
        for row in rgba.chunks_exact(row_bytes).rev() {
            top_down.extend_from_slice(row);
        }
        encoder
            .write_image(&top_down, w, h, ColorType::Rgba8.into())
            .ok()?;
    }
    Some(out)
}

/// Encodes bottom-row-first opaque RGBA8 pixels into a standard top-row-first JPEG image.
fn encode_resized_jpeg_opaque(rgba: &[u8], w: u32, h: u32) -> Option<Vec<u8>> {
    use image::codecs::jpeg::JpegEncoder;
    use image::{ColorType, ImageEncoder};

    let row_bytes = (w as usize).checked_mul(4)?;
    let expected = row_bytes.checked_mul(h as usize)?;
    if rgba.len() != expected || row_bytes == 0 {
        return None;
    }

    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for row in rgba.chunks_exact(row_bytes).rev() {
        for px in row.chunks_exact(4) {
            rgb.extend_from_slice(&px[..3]);
        }
    }
    let mut out = Vec::new();
    let encoder = JpegEncoder::new_with_quality(&mut out, 90);
    encoder
        .write_image(&rgb, w, h, ColorType::Rgb8.into())
        .ok()?;
    Some(out)
}

/// Computes the compressed size of `raw` under standard ZIP DEFLATE (level 6),
/// matching how `apk_pack` stores `.utex` entries inside Android APKs.
fn deflate_size_for_apk(raw: &[u8]) -> usize {
    use flate2::{Compression, write::DeflateEncoder};
    use std::io::Write;
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
    if enc.write_all(raw).is_ok()
        && let Ok(out) = enc.finish()
    {
        return out.len();
    }
    raw.len()
}

/// Host-compresses and downscales eligible packed Android textures:
/// - Applies Android `nPOTScale` (for non-UI textures) and `maxTextureSize` downscaling for all 2D
///   textures, matching `ANDROID_TEXTURE_META_POLICY.scale_sprites_to_imported_dims = true` so
///   9-slice sprites stay pixel-aligned while NPOT normal maps and diffuse textures become
///   power-of-two block-compressible textures.
/// - Encodes eligible non-readable, non-uncompressed textures into GPU-aligned ETC2 (`Etc2Rgb8`
///   4 bpp for opaque/normal maps/`AlphaSource::None`, `Etc2Rgba8` 8 bpp for alpha) or ASTC
///   (`Astc4x4`/`Astc6x6`/`Astc8x8`) raw `.utex` containers (stored DEFLATE-compressed inside the
///   APK zip without redundant LZ4 `UTZ1` pre-wrapping, which shrinks APK size and removes
///   runtime LZ4 decode overhead).
/// - Packs baked/data textures (normal maps, lightmaps, shadowmasks, cookies, single-channel) and
///   large non-JPEG uncompressed/non-4×4 textures (>= 256 KiB or >= 512 px) into
///   lossless raw `Rgba8` `.utex` so oversized raw `.png` files never leak into the APK
///   or stall on-device PNG decoding.
/// - Small downscaled non-block-aligned / uncompressed sprites stay compact `.resized.png`/`.resized.jpg`.
///
/// Results (including negative `.skip` markers) are cached by content hash under
/// `<project-data>/android-tex-cache/`.
/// Collects Unity asset paths and folder prefixes (`"Assets/Dir/"`) whose sprites are packed into
/// at least one build-included `SpriteAtlas` (V1 `.spriteatlas` or V2 `.spriteatlasv2`) whose
/// resolved Android texture settings are uncompressed (`textureCompression: 0` or an explicit
/// uncompressed Android format).
///
/// Unity applies the atlas's compression settings to the packed sprites in builds instead of the
/// loose source texture `.meta`'s `textureCompression`. Keeping those sprites uncompressed during
/// Android texture packing avoids introducing ETC2/ASTC block artefacts on UI atlases explicitly
/// configured as uncompressed.
fn collect_uncompressed_android_sprite_atlas_scope(
    project: &Project,
    oldest_measured: bool,
) -> (BTreeSet<String>, Vec<String>) {
    let mut exact_paths = BTreeSet::new();
    let mut folder_prefixes = Vec::new();
    if project
        .settings
        .build_mode_atlases(["_.spriteatlas", "_.spriteatlasv2"])
        .is_none()
    {
        return (exact_paths, folder_prefixes);
    }

    let db = project.asset_db();
    let Some(mode_atlases) = project
        .settings
        .build_mode_atlases(db.iter().filter(|a| !a.is_folder).map(|a| a.path.as_str()))
    else {
        return (exact_paths, folder_prefixes);
    };

    let mut defs_by_guid: BTreeMap<
        unbound_yaml::Guid,
        unbound_assets::sprite_atlas::definition::AtlasDefinition,
    > = BTreeMap::new();
    let mut ordered_guids = Vec::new();

    for atlas_path in &mode_atlases.paths {
        let Some(asset) = db.by_path(atlas_path) else {
            continue;
        };
        let Ok(text) = fs::read_to_string(&asset.file) else {
            continue;
        };
        let is_v2 = atlas_path.len() > ".spriteatlasv2".len()
            && atlas_path.is_char_boundary(atlas_path.len() - ".spriteatlasv2".len())
            && atlas_path[atlas_path.len() - ".spriteatlasv2".len()..]
                .eq_ignore_ascii_case(".spriteatlasv2");
        let parsed = if is_v2 {
            let meta_path = PathBuf::from(format!("{}.meta", asset.file.display()));
            let Ok(meta_text) = fs::read_to_string(&meta_path) else {
                tracing::warn!(
                    path = %meta_path.display(),
                    "skipping V2 SpriteAtlas with unreadable .meta during Android texture packing"
                );
                continue;
            };
            let Ok(meta_val) = unbound_yaml::parse_meta_value(&meta_text) else {
                tracing::warn!(
                    path = %meta_path.display(),
                    "skipping V2 SpriteAtlas with malformed .meta YAML during Android texture packing"
                );
                continue;
            };
            let file_name = asset
                .file
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            unbound_assets::sprite_atlas::definition::read_v2(&text, &meta_val, file_name)
        } else {
            unbound_assets::sprite_atlas::definition::read_v1(&text)
        };
        match parsed {
            Ok(def) => {
                ordered_guids.push(asset.guid);
                defs_by_guid.insert(asset.guid, def);
            }
            Err(err) => {
                tracing::warn!(
                    path = %asset.file.display(),
                    error = %err,
                    "skipping malformed SpriteAtlas during Android texture packing"
                );
            }
        }
    }

    for guid in &ordered_guids {
        let Some(def) = defs_by_guid.get(guid) else {
            continue;
        };
        if !def.include_in_build || def.variant_without_master {
            continue;
        }
        let tex_settings = unbound_assets::texture::TextureSettings::read_measured(
            &def.texture_meta,
            "Android",
            oldest_measured,
        );
        if !tex_settings.uncompressed {
            continue;
        }
        let packables: &[(unbound_yaml::Guid, i64)] = match def.variant {
            Some((master_guid, _)) => defs_by_guid
                .get(&master_guid)
                .map(|m| m.packables.as_slice())
                .unwrap_or(&[]),
            None => def.packables.as_slice(),
        };
        for &(p_guid, _) in packables {
            let Some(packable) = db.by_guid(p_guid) else {
                continue;
            };
            if packable.is_folder {
                let mut prefix = packable.path.trim_end_matches('/').to_string();
                prefix.push('/');
                folder_prefixes.push(prefix);
            } else {
                exact_paths.insert(packable.path.clone());
            }
        }
    }
    folder_prefixes.sort();
    folder_prefixes.dedup();
    (exact_paths, folder_prefixes)
}

pub fn compress_android_textures_incremental(
    project: &Project,
    packed_assets: &mut Vec<String>,
    asset_index: &mut [PackedAssetEntry],
    staged_asset_sources: &mut BTreeMap<String, PathBuf>,
    mode: AndroidTextureCompression,
) -> Result<()> {
    use rayon::prelude::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use unbound_bundle::utex::{UTEX_FORMAT_VERSION, UtexDimension, UtexFormat};

    const ANDROID_UTEX_CACHE_VERSION: u32 = 29;
    const SKIP_MARKER: &[u8] = b"v29-skip";
    const LARGE_RAW_TEXTURE_BYTES: usize = 256 * 1024;
    const LARGE_RAW_TEXTURE_DIM: u32 = 512;
    const OVERSIZED_PNG_BUDGET_BYTES: usize = 512 * 1024;
    let project_compression = unbound_assets::texture::ProjectCompression::read(&project.root);
    let mode = mode.resolve_for_project(&project_compression);
    let lighting = project.settings.lighting_encodings("Android");
    let gamma = !crate::shader_precompile::project_uses_linear_color_space(project);
    let measured_import_encoders =
        unbound_compat::TextureCompressionRules::for_version(project.version)
            .measured_import_encoders;
    let oldest_measured = unbound_compat::MeasuredFamily::of(project.version).is_some();
    let (atlas_uncompressed_paths, atlas_uncompressed_prefixes) =
        collect_uncompressed_android_sprite_atlas_scope(project, oldest_measured);

    fn has_psd_magic(path: &Path) -> bool {
        let Ok(mut f) = fs::File::open(path) else {
            return false;
        };
        let mut magic = [0u8; 4];
        std::io::Read::read_exact(&mut f, &mut magic).is_ok() && &magic == b"8BPS"
    }

    struct TexCandidate {
        index: usize,
        old_pack_path: String,
        source_path: PathBuf,
        ext_lower: String,
        srgb: Option<bool>,
        is_cubemap: bool,
        ext_requires_host_decode: bool,
        force_uncompressed: bool,
    }

    let mut candidates = Vec::new();
    for (idx, entry) in asset_index.iter().enumerate() {
        if entry.kind != "texture"
            || crate::asset_discovery::is_streaming_assets_unity_path(&entry.unity_path)
        {
            continue;
        }
        let ext_lower = Path::new(&entry.unity_path)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        let ext_requires_host_decode = matches!(ext_lower.as_str(), "psd" | "exr" | "hdr");
        if !ext_requires_host_decode
            && !matches!(
                ext_lower.as_str(),
                "png" | "jpg" | "jpeg" | "tga" | "bmp" | "gif" | "tif" | "tiff"
            )
        {
            continue;
        }
        let source_path = resolve_unity_source_path(project, &entry.unity_path);
        if !source_path.is_file() {
            continue;
        }
        let srgb = entry.texture.as_ref().map(|t| t.srgb);
        let is_cubemap = entry.texture.as_ref().is_some_and(|t| t.is_cubemap);
        let force_uncompressed = atlas_uncompressed_paths.contains(&entry.unity_path)
            || atlas_uncompressed_prefixes
                .iter()
                .any(|prefix| entry.unity_path.starts_with(prefix));
        candidates.push(TexCandidate {
            index: idx,
            old_pack_path: entry.pack_path.clone(),
            source_path,
            ext_lower,
            srgb,
            is_cubemap,
            ext_requires_host_decode,
            force_uncompressed,
        });
    }
    let mut checked_pack_paths: BTreeSet<String> =
        candidates.iter().map(|c| c.old_pack_path.clone()).collect();

    let cache_dir = project.unbound_dir().join("android-tex-cache");
    if !candidates.is_empty() {
        fs::create_dir_all(&cache_dir)?;
    }
    let cached_hits = AtomicUsize::new(0);
    let total_rgba_bytes = AtomicUsize::new(0);
    let total_compressed_bytes = AtomicUsize::new(0);
    let downscaled_non_block_count = AtomicUsize::new(0);
    let downscaled_src_bytes = AtomicUsize::new(0);
    let downscaled_out_bytes = AtomicUsize::new(0);
    let stripped_png_count = AtomicUsize::new(0);
    let stripped_src_bytes = AtomicUsize::new(0);
    let stripped_out_bytes = AtomicUsize::new(0);

    enum EncodedTex {
        Utex(Vec<u8>),
        ResizedPng(Vec<u8>),
        ResizedJpg(Vec<u8>),
        StrippedPng(Vec<u8>),
    }

    struct TexJob {
        index: usize,
        old_pack_path: String,
        source_path: PathBuf,
        srgb: bool,
        meta: AndroidTextureMeta,
    }

    let encode_via_importer = |job: &TexJob,
                               source_bytes: &[u8],
                               meta_bytes: &[u8],
                               encoded_stats: &mut Option<(u64, u64)>|
     -> Option<EncodedTex> {
        let meta_val = std::str::from_utf8(meta_bytes)
            .ok()
            .and_then(|t| unbound_yaml::parse_meta_value(t).ok())
            .unwrap_or(unbound_yaml::Value::Null);
        let mut settings = unbound_assets::texture::TextureSettings::read_measured(
            &meta_val,
            "Android",
            oldest_measured,
        );
        settings.uncompressed = true;
        settings.normal_maps_xyz = true;
        settings.gamma_hdr = settings.resolve_gamma_hdr(gamma, measured_import_encoders);
        settings.hdr_encoding = settings.resolve_hdr_encoding(lighting);
        if settings.texture_type == unbound_assets::texture::TextureType::Sprite {
            settings.npot_scale = unbound_assets::texture::NpotScale::None;
        }
        let mut imported = match unbound_assets::texture::import_texture(
            &job.source_path,
            source_bytes,
            &meta_val,
            settings,
        ) {
            Ok(img) => img,
            Err(err) => {
                tracing::warn!(
                    "Android .utex import failed for {}: {err:#}",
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
                        "Android .utex subresource layout failed for {}: {err:#}",
                        job.source_path.display()
                    );
                    return None;
                }
            };
        let wrap_u = imported.wrap_u as u32;
        let wrap_v = imported.wrap_v as u32;
        let wrap_w = imported.wrap_w as u32;
        let filter_mode = imported.filter as u32;

        if imported.format == unbound_assets::texture::TextureFormat::Rgba32F {
            // Honor explicit Android `.meta` `ASTC_HDR_4x4..12x12` overrides (codes 66..=71) when
            // compression is enabled and the texture is not uncompressed/3D/mipmapped-NPOT;
            // otherwise preserve unclamped HDR radiance (> 1.0) in compact RGBA16F (.utex).
            let explicit_hdr_astc = if mode != AndroidTextureCompression::None
                && dim != UtexDimension::Tex3D
                && !job.meta.settings.uncompressed
                && !android_npot_mipmap_blocks_compression(tw, th, job.meta.settings.mipmaps)
            {
                explicit_android_hdr_block_format(job.meta.settings.explicit_format)
            } else {
                None
            };
            if let Some(hdr_fmt) = explicit_hdr_astc
                && let Some(out_subs) = flat_subs
                    .iter()
                    .map(|&(mw, mh, _level_idx, slice_data)| {
                        let oriented =
                            orient_subresource_for_block_compression(dim, mh, slice_data);
                        unbound_assets::texture::compress_astc_hdr_rgba_f32(
                            oriented.as_ref(),
                            mw,
                            mh,
                            hdr_fmt.block_dim(),
                            job.meta.settings.compression_quality,
                        )
                        .map(|blocks| (mw, mh, blocks))
                    })
                    .collect::<Option<Vec<_>>>()
            {
                match unbound_bundle::utex::encode_layered(
                    hdr_fmt,
                    false,
                    dim,
                    tw,
                    th,
                    layer_count,
                    mip_count,
                    wrap_u,
                    wrap_v,
                    wrap_w,
                    filter_mode,
                    &out_subs,
                ) {
                    Ok(b) => {
                        // Emit raw `UTEX` for Android APKs so APK ZIP DEFLATE compresses once
                        // without `DEFLATE(UTZ1(UTEX))` double-compression or a runtime LZ4 pass.
                        let rgba_len = (tw as usize) * (th as usize) * 8 * (layer_count as usize);
                        let packed_len = b.len();
                        *encoded_stats = Some((rgba_len as u64, packed_len as u64));
                        total_rgba_bytes.fetch_add(rgba_len, Ordering::Relaxed);
                        total_compressed_bytes.fetch_add(packed_len, Ordering::Relaxed);
                        return Some(EncodedTex::Utex(b));
                    }
                    Err(err) => {
                        tracing::warn!(
                            "Android HDR ASTC .utex encode failed for {}: {err:#}",
                            job.source_path.display()
                        );
                    }
                }
            }
            match encode_hdr_subresources_rgba16f(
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
            ) {
                Ok((b, _)) => {
                    let rgba_len = (tw as usize) * (th as usize) * 8 * (layer_count as usize);
                    let packed_len = b.len();
                    *encoded_stats = Some((rgba_len as u64, packed_len as u64));
                    total_rgba_bytes.fetch_add(rgba_len, Ordering::Relaxed);
                    total_compressed_bytes.fetch_add(packed_len, Ordering::Relaxed);
                    Some(EncodedTex::Utex(b))
                }
                Err(err) => {
                    tracing::warn!(
                        "Android HDR .utex encode failed for {}: {err:#}",
                        job.source_path.display()
                    );
                    None
                }
            }
        } else {
            // `import_texture` + `encode_lighting` already enforce Unity's alpha contract on
            // `flat_subs` (stripping alpha on `AlphaSource::None` color textures while preserving
            // RGBM Lightmap alpha and Shadowmask's 4th channel).
            let opaque = job.meta.settings.texture_type
                == unbound_assets::texture::TextureType::NormalMap
                || is_all_subresources_opaque(&flat_subs);
            let target_fmt = if dim != UtexDimension::Tex3D
                && !job.meta.settings.uncompressed
                && !android_npot_mipmap_blocks_compression(tw, th, job.meta.settings.mipmaps)
            {
                select_android_block_format(
                    mode,
                    tw,
                    th,
                    opaque,
                    job.meta.settings.explicit_format,
                    job.meta.settings.compression,
                    job.meta.settings.texture_type,
                )
                .or_else(|| {
                    select_android_npot_block_format(
                        mode,
                        tw,
                        th,
                        opaque,
                        job.meta.settings.explicit_format,
                        job.meta.settings.compression,
                        job.meta.settings.texture_type,
                    )
                })
            } else {
                None
            };
            let astc_channel = android_astc_channel(&job.meta.settings);
            let encoded_blocks = target_fmt.and_then(|fmt| {
                encode_android_block_subresources(
                    fmt,
                    dim,
                    flat_subs.iter().map(|&(mw, mh, _, data)| (mw, mh, data)),
                    job.meta.settings.compression_quality,
                    astc_channel,
                )
                .map(|out_subs| (fmt, out_subs))
            });
            let (fmt, subs): (UtexFormat, Vec<(u32, u32, Vec<u8>)>) =
                if let Some((fmt, out_subs)) = encoded_blocks {
                    (fmt, out_subs)
                } else {
                    // Uncompressed `.utex` `Rgba8` uploads as 4-channel `Rgba8Unorm` without a
                    // per-view swizzle. Apply Unity 6000.0's `SingleChannel` channel semantics
                    // (`Alpha8` -> `[0, 0, 0, A]`, `R8` / `EAC_R` -> `[R, 0, 0, 255]`) in-place
                    // unless an explicit multi-channel format overrides it.
                    let single_channel_red = if job.meta.settings.texture_type
                        == unbound_assets::texture::TextureType::SingleChannel
                    {
                        match job.meta.settings.explicit_format {
                            Some(1) => Some(false),
                            Some(41 | 63) => Some(true),
                            None => Some(job.meta.settings.single_channel_component == 1),
                            Some(_) => None,
                        }
                    } else {
                        None
                    };
                    let out_subs = flat_subs
                        .iter()
                        .map(|&(mw, mh, _, d)| {
                            let mut bytes = d.to_vec();
                            if let Some(is_red) = single_channel_red {
                                for px in bytes.chunks_exact_mut(4) {
                                    if is_red {
                                        px[1] = 0;
                                        px[2] = 0;
                                        px[3] = 255;
                                    } else {
                                        px[0] = 0;
                                        px[1] = 0;
                                        px[2] = 0;
                                    }
                                }
                            }
                            (mw, mh, bytes)
                        })
                        .collect();
                    (UtexFormat::Rgba8, out_subs)
                };
            match unbound_bundle::utex::encode_layered(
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
            ) {
                Ok(b) => {
                    let packed_len = b.len();
                    let rgba_len = (tw as usize) * (th as usize) * 4 * (layer_count as usize);
                    *encoded_stats = Some((rgba_len as u64, packed_len as u64));
                    total_rgba_bytes.fetch_add(rgba_len, Ordering::Relaxed);
                    total_compressed_bytes.fetch_add(packed_len, Ordering::Relaxed);
                    Some(EncodedTex::Utex(b))
                }
                Err(err) => {
                    tracing::warn!(
                        "Android layered .utex encode failed for {}: {err:#}",
                        job.source_path.display()
                    );
                    None
                }
            }
        }
    };

    let results: Vec<Option<(usize, String, String, PathBuf, bool)>> = candidates
        .into_par_iter()
        .map(|cand| {
            // Read `.meta` once and parse once inside the parallel worker (instead of sequential
            // reads/parses + duplicate `has_psd_magic` opens).
            let meta_bytes = fs::read(PathBuf::from(format!(
                "{}.meta",
                cand.source_path.display()
            )))
            .unwrap_or_default();
            let mut meta = AndroidTextureMeta::from_meta_bytes(&meta_bytes, oldest_measured);
            // Unity SpriteAtlas only packs `TextureType::Sprite` (textureType: 8) assets;
            // non-Sprite textures inside a folder-packed atlas directory keep their own settings.
            if cand.force_uncompressed
                && meta.settings.texture_type == unbound_assets::texture::TextureType::Sprite
            {
                meta.settings.uncompressed = true;
            }
            let use_importer = cand.ext_requires_host_decode
                || cand.is_cubemap
                || meta.requires_host_import
                || has_psd_magic(&cand.source_path);
            let srgb = cand.srgb.unwrap_or(meta.settings.srgb);
            let job = TexJob {
                index: cand.index,
                old_pack_path: cand.old_pack_path,
                source_path: cand.source_path,
                srgb,
                meta,
            };
            let source_hash = android_incremental::hash_file_blake3(&job.source_path).ok()?;
            let explicit_fmt_tag = job
                .meta
                .settings
                .explicit_format
                .unwrap_or(-1)
                .clamp(-1, 254) as i16;
            let explicit_fmt_bytes = explicit_fmt_tag.to_le_bytes();
            let png_strip_ver_bytes = crate::png_strip::PNG_STRIP_CACHE_VERSION.to_le_bytes();
            let hash_hex = android_tex_cache_key(
                ANDROID_UTEX_CACHE_VERSION,
                u32::from(UTEX_FORMAT_VERSION),
                unbound_assets::TextureImporter::VERSION,
                unbound_runtime::shader_declarations::ASSET_IMPORTERS_IDENTITY,
                mode.cache_tag(),
                &cand.ext_lower,
                &[
                    u8::from(job.srgb),
                    u8::from(job.meta.dilate),
                    u8::from(job.meta.settings.uncompressed),
                    u8::from(job.meta.settings.is_readable),
                    u8::from(use_importer),
                    u8::from(gamma),
                    u8::from(measured_import_encoders),
                    u8::from(oldest_measured),
                    u8::from(job.meta.settings.mipmaps),
                    hdr_encoding_tag(lighting.lightmap),
                    hdr_encoding_tag(lighting.cubemap),
                    job.meta.settings.npot_scale as u8,
                    job.meta.settings.texture_type as u8,
                    job.meta.settings.alpha_source as u8,
                    u8::from(job.meta.force_opaque()),
                    job.meta.settings.compression.clamp(0, 255) as u8,
                    job.meta.settings.compression_quality.clamp(0, 100) as u8,
                    explicit_fmt_bytes[0],
                    explicit_fmt_bytes[1],
                    png_strip_ver_bytes[0],
                    png_strip_ver_bytes[1],
                    png_strip_ver_bytes[2],
                    png_strip_ver_bytes[3],
                ],
                job.meta.effective_max_size().unwrap_or(0),
                &source_hash,
                &meta_bytes,
            );
            let cache_file = cache_dir.join(format!("{hash_hex}.utex"));
            let resized_png_file = cache_dir.join(format!("{hash_hex}.resized.png"));
            let resized_jpg_file = cache_dir.join(format!("{hash_hex}.resized.jpg"));
            let stripped_png_file = cache_dir.join(format!("{hash_hex}.stripped.png"));
            let stats_file = cache_dir.join(format!("{hash_hex}.stats"));
            let skip_file = cache_dir.join(format!("{hash_hex}.skip"));

            if fs::read(&skip_file)
                .ok()
                .is_some_and(|b| b.as_slice() == SKIP_MARKER)
            {
                cached_hits.fetch_add(1, Ordering::Relaxed);
                return None;
            }

            if let Ok(mut f) = fs::File::open(&cache_file) {
                let mut header = [0u8; 8];
                if std::io::Read::read_exact(&mut f, &mut header).is_ok()
                    && unbound_bundle::utex::is_utex(&header)
                {
                    cached_hits.fetch_add(1, Ordering::Relaxed);
                    if let Ok(sb) = fs::read(&stats_file)
                        && sb.len() == 16
                    {
                        let rgba = u64::from_le_bytes(sb[0..8].try_into().unwrap()) as usize;
                        let comp = u64::from_le_bytes(sb[8..16].try_into().unwrap()) as usize;
                        total_rgba_bytes.fetch_add(rgba, Ordering::Relaxed);
                        total_compressed_bytes.fetch_add(comp, Ordering::Relaxed);
                    } else if let Ok(meta) = f.metadata() {
                        total_compressed_bytes.fetch_add(meta.len() as usize, Ordering::Relaxed);
                    }
                    let new_pack_path = format!("{}.utex", job.old_pack_path);
                    return Some((
                        job.index,
                        job.old_pack_path,
                        new_pack_path,
                        cache_file,
                        true,
                    ));
                }
            }

            if let Ok(meta) = fs::metadata(&resized_png_file)
                && meta.len() > 0
            {
                cached_hits.fetch_add(1, Ordering::Relaxed);
                downscaled_non_block_count.fetch_add(1, Ordering::Relaxed);
                if let Ok(src_meta) = fs::metadata(&job.source_path) {
                    downscaled_src_bytes.fetch_add(src_meta.len() as usize, Ordering::Relaxed);
                }
                downscaled_out_bytes.fetch_add(meta.len() as usize, Ordering::Relaxed);
                let new_pack_path = resized_image_pack_path(&job.old_pack_path, "png");
                return Some((
                    job.index,
                    job.old_pack_path,
                    new_pack_path,
                    resized_png_file,
                    false,
                ));
            }

            if let Ok(meta) = fs::metadata(&resized_jpg_file)
                && meta.len() > 0
            {
                cached_hits.fetch_add(1, Ordering::Relaxed);
                downscaled_non_block_count.fetch_add(1, Ordering::Relaxed);
                if let Ok(src_meta) = fs::metadata(&job.source_path) {
                    downscaled_src_bytes.fetch_add(src_meta.len() as usize, Ordering::Relaxed);
                }
                downscaled_out_bytes.fetch_add(meta.len() as usize, Ordering::Relaxed);
                let new_pack_path = resized_image_pack_path(&job.old_pack_path, "jpg");
                return Some((
                    job.index,
                    job.old_pack_path,
                    new_pack_path,
                    resized_jpg_file,
                    false,
                ));
            }

            if let Some(stripped_len) =
                crate::png_strip::is_valid_png_cache_file(&stripped_png_file)
            {
                cached_hits.fetch_add(1, Ordering::Relaxed);
                stripped_png_count.fetch_add(1, Ordering::Relaxed);
                if let Ok(src_meta) = fs::metadata(&job.source_path) {
                    stripped_src_bytes.fetch_add(src_meta.len() as usize, Ordering::Relaxed);
                }
                stripped_out_bytes.fetch_add(stripped_len as usize, Ordering::Relaxed);
                return Some((
                    job.index,
                    job.old_pack_path.clone(),
                    job.old_pack_path,
                    stripped_png_file,
                    false,
                ));
            }

            let source_bytes = fs::read(&job.source_path).ok()?;
            let mut encoded_stats: Option<(u64, u64)> = None;
            let maybe_encoded: Option<EncodedTex> = (|| {
                if use_importer {
                    return encode_via_importer(
                        &job,
                        &source_bytes,
                        &meta_bytes,
                        &mut encoded_stats,
                    )
                    .or_else(|| {
                        (cand.ext_lower == "png")
                            .then(|| crate::png_strip::strip_png_metadata(&source_bytes))
                            .flatten()
                            .map(EncodedTex::StrippedPng)
                    });
                }

                let Ok(mut decoded) =
                    unbound_assets::image_io::decode_for_path(&job.source_path, &source_bytes)
                else {
                    // Fallback to full `TextureImporter` decode for exotic PNG/TIFF/TGA encodings
                    // (e.g. 24-bit TGA with attribute bits) so valid textures never silently leak.
                    return encode_via_importer(
                        &job,
                        &source_bytes,
                        &meta_bytes,
                        &mut encoded_stats,
                    )
                    .or_else(|| {
                        (cand.ext_lower == "png")
                            .then(|| crate::png_strip::strip_png_metadata(&source_bytes))
                            .flatten()
                            .map(EncodedTex::StrippedPng)
                    });
                };
                let (mut w, mut h) = (decoded.width, decoded.height);
                // Apply Unity's `imported_2d_dimensions` (`nPOTScale` + `maxTextureSize`) for all
                // >= 16×16 or oversized 2D textures. Tiny (< 16×16) textures within `maxTextureSize`
                // are left untouched so small icons skip cleanly.
                let (final_w, final_h) = if w < 16 || h < 16 {
                    if let Some(max_size) = job.meta.effective_max_size()
                        && w.max(h) > max_size
                    {
                        unbound_assets::texture::fit_max_size(w, h, max_size)
                    } else {
                        (w, h)
                    }
                } else {
                    unbound_assets::texture::imported_2d_dimensions(w, h, &job.meta.settings)
                };
                let resize_target = ((final_w, final_h) != (w, h)).then_some((final_w, final_h));
                let force_opaque = job.meta.force_opaque();
                let mut opaque = force_opaque
                    || decoded.jpeg
                    || decoded.rgba.chunks_exact(4).all(|p| p[3] == 255);
                if force_opaque {
                    for px in decoded.rgba.chunks_exact_mut(4) {
                        px[3] = 255;
                    }
                }
                let block_eligible = !job.meta.settings.uncompressed
                    && !android_npot_mipmap_blocks_compression(
                        final_w,
                        final_h,
                        job.meta.settings.mipmaps,
                    );
                let target_block_fmt = if block_eligible {
                    select_android_block_format(
                        mode,
                        final_w,
                        final_h,
                        opaque,
                        job.meta.settings.explicit_format,
                        job.meta.settings.compression,
                        job.meta.settings.texture_type,
                    )
                } else {
                    None
                };
                let target_npot_block_fmt =
                    if target_block_fmt.is_none() && !decoded.jpeg && block_eligible {
                        select_android_npot_block_format(
                            mode,
                            final_w,
                            final_h,
                            opaque,
                            job.meta.settings.explicit_format,
                            job.meta.settings.compression,
                            job.meta.settings.texture_type,
                        )
                    } else {
                        None
                    };
                let stripped_png = if target_block_fmt.is_none() && cand.ext_lower == "png" {
                    crate::png_strip::strip_png_metadata(&source_bytes)
                } else {
                    None
                };
                let effective_source_len =
                    stripped_png.as_ref().map_or(source_bytes.len(), Vec::len);
                let is_oversized_raw = effective_source_len >= LARGE_RAW_TEXTURE_BYTES
                    || final_w.max(final_h) >= LARGE_RAW_TEXTURE_DIM;
                let consider_uncompressed_utex = target_block_fmt.is_none()
                    && target_npot_block_fmt.is_none()
                    && !decoded.jpeg
                    && final_w >= 4
                    && final_h >= 4
                    && u64::from(final_w) * u64::from(final_h) >= MIN_ANDROID_BLOCK_COMPRESS_PIXELS
                    && (job.meta.is_baked_or_data_texture() || is_oversized_raw);
                if target_block_fmt.is_none()
                    && target_npot_block_fmt.is_none()
                    && !consider_uncompressed_utex
                    && resize_target.is_none()
                {
                    return stripped_png.map(EncodedTex::StrippedPng);
                }
                if !opaque && job.meta.dilate {
                    // Dilate transparent texel RGB into alpha == 0 pixels before downscaling and
                    // block compression (matching Unity's alphaIsTransparency importer order) so
                    // resampling, bilinear filtering, and 4×4 ETC2/ASTC blocks do not bleed dark
                    // halos around transparent edges.
                    unbound_assets::texture::dilate_rgba8(
                        &mut decoded.rgba,
                        w as usize,
                        h as usize,
                        false,
                    );
                }
                if let Some((rw, rh)) = resize_target {
                    decoded.rgba =
                        unbound_assets::texture::resize_pixels(w, h, &decoded.rgba, rw, rh);
                    w = rw;
                    h = rh;
                    if force_opaque {
                        for px in decoded.rgba.chunks_exact_mut(4) {
                            px[3] = 255;
                        }
                    }
                }
                opaque = opaque || decoded.rgba.chunks_exact(4).all(|p| p[3] == 255);
                let block_eligible = !job.meta.settings.uncompressed
                    && !android_npot_mipmap_blocks_compression(w, h, job.meta.settings.mipmaps);
                let target_block_fmt = if block_eligible {
                    select_android_block_format(
                        mode,
                        w,
                        h,
                        opaque,
                        job.meta.settings.explicit_format,
                        job.meta.settings.compression,
                        job.meta.settings.texture_type,
                    )
                } else {
                    None
                };
                let target_npot_block_fmt =
                    if target_block_fmt.is_none() && !decoded.jpeg && block_eligible {
                        select_android_npot_block_format(
                            mode,
                            w,
                            h,
                            opaque,
                            job.meta.settings.explicit_format,
                            job.meta.settings.compression,
                            job.meta.settings.texture_type,
                        )
                    } else {
                        None
                    };
                let mut rgba_opt = Some(decoded.rgba);
                let mut mip_chain_opt: Option<Vec<unbound_assets::texture::MipLevel>> = None;
                let wrap_u = job.meta.settings.wrap_u as u32;
                let wrap_v = job.meta.settings.wrap_v as u32;
                let wrap_w = job.meta.settings.wrap_w as u32;
                let filter_mode = job.meta.settings.filter as u32;
                let astc_channel = android_astc_channel(&job.meta.settings);

                if let Some((fmt, blocks)) = target_block_fmt.and_then(|fmt| {
                    let mips = mip_chain_opt.get_or_insert_with(|| {
                        let base = rgba_opt.take().expect("decoded RGBA8 pixels");
                        build_android_2d_mip_chain(w, h, base, &job.meta.settings, job.srgb)
                    });
                    encode_android_block_subresources(
                        fmt,
                        UtexDimension::Tex2D,
                        mips.iter()
                            .map(|m| (m.width.max(1), m.height.max(1), m.data.as_slice())),
                        job.meta.settings.compression_quality,
                        astc_channel,
                    )
                    .map(|blocks| (fmt, blocks))
                }) {
                    let mips = mip_chain_opt.as_ref().expect("mip chain built");
                    let mip_count = blocks.len().max(1) as u16;
                    let rgba_len: usize = mips.iter().map(|m| m.data.len()).sum();
                    match unbound_bundle::utex::encode_layered(
                        fmt,
                        job.srgb,
                        UtexDimension::Tex2D,
                        w,
                        h,
                        1,
                        mip_count,
                        wrap_u,
                        wrap_v,
                        wrap_w,
                        filter_mode,
                        &blocks,
                    ) {
                        Ok(b) => {
                            let comp_len = b.len();
                            encoded_stats = Some((rgba_len as u64, comp_len as u64));
                            total_rgba_bytes.fetch_add(rgba_len, Ordering::Relaxed);
                            total_compressed_bytes.fetch_add(comp_len, Ordering::Relaxed);
                            Some(EncodedTex::Utex(b))
                        }
                        Err(err) => {
                            tracing::warn!(
                                "Android 2D .utex encode failed for {}: {err:#}",
                                job.source_path.display()
                            );
                            None
                        }
                    }
                } else if let Some((fmt, blocks)) = target_npot_block_fmt.and_then(|fmt| {
                    let mips = mip_chain_opt.get_or_insert_with(|| {
                        let base = rgba_opt.take().expect("decoded RGBA8 pixels");
                        build_android_2d_mip_chain(w, h, base, &job.meta.settings, job.srgb)
                    });
                    encode_android_block_subresources(
                        fmt,
                        UtexDimension::Tex2D,
                        mips.iter()
                            .map(|m| (m.width.max(1), m.height.max(1), m.data.as_slice())),
                        job.meta.settings.compression_quality,
                        astc_channel,
                    )
                    .map(|blocks| (fmt, blocks))
                }) {
                    // Non-block-aligned (NPOT) compressible textures decode to exact (w, h) RGBA8
                    // via `resolve_block_packet` -> `decode_blocks_mobile` on GPU upload. Emit the
                    // compressed `.utex` whenever it strictly shrinks the payload (or is required
                    // for baked/data textures or >= 512 KiB oversized PNGs), while keeping small
                    // flat PNGs when PNG already beats block compression.
                    let mips = mip_chain_opt.as_ref().expect("mip chain built");
                    let base_rgba = mips[0].data.as_slice();
                    let force_baked = job.meta.is_baked_or_data_texture();
                    let fallback_png = if !force_baked && resize_target.is_some() {
                        encode_resized_png_rgba8(base_rgba, w, h, opaque)
                    } else {
                        None
                    };
                    let stripped_fallback =
                        if fallback_png.is_none() && !force_baked && resize_target.is_none() {
                            stripped_png
                        } else {
                            None
                        };
                    let reference_len = fallback_png
                        .as_ref()
                        .or(stripped_fallback.as_ref())
                        .map_or(source_bytes.len(), Vec::len);
                    let mip_count = blocks.len().max(1) as u16;
                    let rgba_len: usize = mips.iter().map(|m| m.data.len()).sum();
                    match unbound_bundle::utex::encode_layered(
                        fmt,
                        job.srgb,
                        UtexDimension::Tex2D,
                        w,
                        h,
                        1,
                        mip_count,
                        wrap_u,
                        wrap_v,
                        wrap_w,
                        filter_mode,
                        &blocks,
                    ) {
                        Ok(b) => {
                            // Compare against APK-compressed (DEFLATE) size because `.utex` is
                            // DEFLATEd inside the APK while `.png` is stored uncompressed in
                            // `noCompress`.
                            let apk_len = deflate_size_for_apk(&b);
                            if force_baked
                                || reference_len >= OVERSIZED_PNG_BUDGET_BYTES
                                || apk_len < reference_len
                            {
                                let comp_len = b.len();
                                encoded_stats = Some((rgba_len as u64, comp_len as u64));
                                total_rgba_bytes.fetch_add(rgba_len, Ordering::Relaxed);
                                total_compressed_bytes.fetch_add(comp_len, Ordering::Relaxed);
                                Some(EncodedTex::Utex(b))
                            } else {
                                fallback_png
                                    .map(EncodedTex::ResizedPng)
                                    .or_else(|| stripped_fallback.map(EncodedTex::StrippedPng))
                            }
                        }
                        Err(err) => {
                            tracing::warn!(
                                "Android NPOT 2D .utex encode failed for {}: {err:#}",
                                job.source_path.display()
                            );
                            fallback_png
                                .map(EncodedTex::ResizedPng)
                                .or_else(|| stripped_fallback.map(EncodedTex::StrippedPng))
                        }
                    }
                } else if consider_uncompressed_utex
                    || target_block_fmt.is_some()
                    || target_npot_block_fmt.is_some()
                {
                    let base_rgba = mip_chain_opt
                        .as_ref()
                        .map(|m| m[0].data.as_slice())
                        .or(rgba_opt.as_deref())
                        .expect("decoded RGBA8 pixels");
                    let force_baked = job.meta.is_baked_or_data_texture();
                    let fallback_png = if !force_baked && resize_target.is_some() {
                        encode_resized_png_rgba8(base_rgba, w, h, opaque)
                    } else {
                        None
                    };
                    let stripped_fallback =
                        if fallback_png.is_none() && !force_baked && resize_target.is_none() {
                            stripped_png.or_else(|| {
                                (cand.ext_lower == "png")
                                    .then(|| crate::png_strip::strip_png_metadata(&source_bytes))
                                    .flatten()
                            })
                        } else {
                            None
                        };
                    let reference_len = fallback_png
                        .as_ref()
                        .or(stripped_fallback.as_ref())
                        .map_or(source_bytes.len(), Vec::len);
                    // For oversized (>= 512 KiB) uncompressed/readable PNGs without ICC/HDR/APNG
                    // chunks, try optimal lossless PNG re-encoding first so opaque or poorly
                    // compressed PNGs can drop cleanly below 512 KiB instead of expanding into a
                    // larger lossless `UTZ1(Rgba8)` `.utex`.
                    if !force_baked
                        && resize_target.is_none()
                        && cand.ext_lower == "png"
                        && reference_len >= OVERSIZED_PNG_BUDGET_BYTES
                        && !crate::png_strip::has_color_profile_or_apng_chunk(&source_bytes)
                        && let Some(reencoded) = encode_resized_png_rgba8(base_rgba, w, h, opaque)
                        && reencoded.len() < OVERSIZED_PNG_BUDGET_BYTES
                        && reencoded.len() < reference_len
                    {
                        return Some(EncodedTex::StrippedPng(reencoded));
                    }
                    let mips = mip_chain_opt.take().unwrap_or_else(|| {
                        let base = rgba_opt.take().expect("decoded RGBA8 pixels");
                        build_android_2d_mip_chain(w, h, base, &job.meta.settings, job.srgb)
                    });
                    let mip_count = mips.len().max(1) as u16;
                    let rgba_len: usize = mips.iter().map(|m| m.data.len()).sum();
                    let mip_subs: Vec<(u32, u32, Vec<u8>)> = mips
                        .into_iter()
                        .map(|m| (m.width.max(1), m.height.max(1), m.data))
                        .collect();
                    match unbound_bundle::utex::encode_layered(
                        UtexFormat::Rgba8,
                        job.srgb,
                        UtexDimension::Tex2D,
                        w,
                        h,
                        1,
                        mip_count,
                        wrap_u,
                        wrap_v,
                        wrap_w,
                        filter_mode,
                        &mip_subs,
                    ) {
                        Ok(b) => {
                            // Always pack baked/data textures (normal maps, etc.) and textures
                            // meeting the 512 KiB oversized-PNG budget or shrinking under APK
                            // DEFLATE; keep smaller compact PNGs for detailed < 512 KiB
                            // isReadable/uncompressed textures so APK size never regresses.
                            let apk_len = deflate_size_for_apk(&b);
                            if force_baked
                                || reference_len >= OVERSIZED_PNG_BUDGET_BYTES
                                || apk_len < reference_len
                            {
                                let comp_len = b.len();
                                encoded_stats = Some((rgba_len as u64, comp_len as u64));
                                total_rgba_bytes.fetch_add(rgba_len, Ordering::Relaxed);
                                total_compressed_bytes.fetch_add(comp_len, Ordering::Relaxed);
                                Some(EncodedTex::Utex(b))
                            } else {
                                fallback_png
                                    .map(EncodedTex::ResizedPng)
                                    .or_else(|| stripped_fallback.map(EncodedTex::StrippedPng))
                            }
                        }
                        Err(err) => {
                            tracing::warn!(
                                "Android lossless .utex encode failed for {}: {err:#}",
                                job.source_path.display()
                            );
                            fallback_png
                                .map(EncodedTex::ResizedPng)
                                .or_else(|| stripped_fallback.map(EncodedTex::StrippedPng))
                        }
                    }
                } else if decoded.jpeg && opaque {
                    let base_rgba = rgba_opt.as_deref().expect("decoded RGBA8 pixels");
                    let encoded = encode_resized_jpeg_opaque(base_rgba, w, h)
                        .map(EncodedTex::ResizedJpg)
                        .or_else(|| {
                            encode_resized_png_rgba8(base_rgba, w, h, true)
                                .map(EncodedTex::ResizedPng)
                        })?;
                    Some(encoded)
                } else if resize_target.is_some() {
                    let base_rgba = rgba_opt.as_deref().expect("decoded RGBA8 pixels");
                    let bytes = encode_resized_png_rgba8(base_rgba, w, h, opaque)?;
                    Some(EncodedTex::ResizedPng(bytes))
                } else {
                    stripped_png.map(EncodedTex::StrippedPng)
                }
            })();

            match maybe_encoded {
                Some(EncodedTex::Utex(encoded)) => {
                    android_incremental::atomic_write_bytes(&cache_file, &encoded).ok()?;
                    if let Some((rgba, comp)) = encoded_stats {
                        let mut sb = [0u8; 16];
                        sb[0..8].copy_from_slice(&rgba.to_le_bytes());
                        sb[8..16].copy_from_slice(&comp.to_le_bytes());
                        let _ = android_incremental::atomic_write_bytes(&stats_file, &sb);
                    }
                    let new_pack_path = format!("{}.utex", job.old_pack_path);
                    Some((
                        job.index,
                        job.old_pack_path,
                        new_pack_path,
                        cache_file,
                        true,
                    ))
                }
                Some(EncodedTex::ResizedPng(encoded)) => {
                    downscaled_non_block_count.fetch_add(1, Ordering::Relaxed);
                    downscaled_src_bytes.fetch_add(source_bytes.len(), Ordering::Relaxed);
                    downscaled_out_bytes.fetch_add(encoded.len(), Ordering::Relaxed);
                    android_incremental::atomic_write_bytes(&resized_png_file, &encoded).ok()?;
                    let new_pack_path = resized_image_pack_path(&job.old_pack_path, "png");
                    Some((
                        job.index,
                        job.old_pack_path,
                        new_pack_path,
                        resized_png_file,
                        false,
                    ))
                }
                Some(EncodedTex::ResizedJpg(encoded)) => {
                    downscaled_non_block_count.fetch_add(1, Ordering::Relaxed);
                    downscaled_src_bytes.fetch_add(source_bytes.len(), Ordering::Relaxed);
                    downscaled_out_bytes.fetch_add(encoded.len(), Ordering::Relaxed);
                    android_incremental::atomic_write_bytes(&resized_jpg_file, &encoded).ok()?;
                    let new_pack_path = resized_image_pack_path(&job.old_pack_path, "jpg");
                    Some((
                        job.index,
                        job.old_pack_path,
                        new_pack_path,
                        resized_jpg_file,
                        false,
                    ))
                }
                Some(EncodedTex::StrippedPng(encoded)) => {
                    stripped_png_count.fetch_add(1, Ordering::Relaxed);
                    stripped_src_bytes.fetch_add(source_bytes.len(), Ordering::Relaxed);
                    stripped_out_bytes.fetch_add(encoded.len(), Ordering::Relaxed);
                    android_incremental::atomic_write_bytes(&stripped_png_file, &encoded).ok()?;
                    Some((
                        job.index,
                        job.old_pack_path.clone(),
                        job.old_pack_path,
                        stripped_png_file,
                        false,
                    ))
                }
                None => {
                    let _ = android_incremental::atomic_write_bytes(&skip_file, SKIP_MARKER);
                    None
                }
            }
        })
        .collect();

    let mut replaced: BTreeMap<String, String> = BTreeMap::new();
    let mut compressed_count = 0usize;
    for res in results.into_iter().flatten() {
        let (idx, old_pack, new_pack, cache_file, is_utex) = res;
        checked_pack_paths.insert(new_pack.clone());
        staged_asset_sources.remove(&old_pack);
        staged_asset_sources.insert(new_pack.clone(), cache_file);
        asset_index[idx].pack_path = new_pack.clone();
        if old_pack != new_pack {
            replaced.insert(old_pack, new_pack);
        }
        if is_utex {
            compressed_count += 1;
        }
    }
    if !replaced.is_empty() {
        replace_packed_paths(packed_assets, &replaced);
    }

    // Also strip non-rendering metadata from any remaining non-StreamingAssets `.png` files
    // staged outside `asset_index` (e.g., meta-less or non-texture PNG assets).
    let extra_png_jobs: Vec<(String, PathBuf)> = staged_asset_sources
        .iter()
        .filter(|(pack_rel, src_path)| {
            if checked_pack_paths.contains(pack_rel.as_str()) {
                return false;
            }
            let unity_rel = pack_rel
                .strip_prefix("assets/")
                .unwrap_or(pack_rel.as_str());
            if crate::asset_discovery::is_streaming_assets_unity_path(unity_rel) {
                return false;
            }
            Path::new(unity_rel)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("png"))
                && src_path.is_file()
        })
        .map(|(pack_rel, src_path)| (pack_rel.clone(), src_path.clone()))
        .collect();
    if !extra_png_jobs.is_empty() {
        fs::create_dir_all(&cache_dir)?;
        let stripped_extras: Vec<(String, crate::png_strip::StrippedPngFile)> = extra_png_jobs
            .into_par_iter()
            .filter_map(|(pack_rel, src_path)| {
                crate::png_strip::strip_png_file_cached(&src_path, &cache_dir)
                    .map(|res| (pack_rel, res))
            })
            .collect();
        for (pack_rel, res) in stripped_extras {
            stripped_png_count.fetch_add(1, Ordering::Relaxed);
            stripped_src_bytes.fetch_add(res.source_bytes as usize, Ordering::Relaxed);
            stripped_out_bytes.fetch_add(res.stripped_bytes as usize, Ordering::Relaxed);
            staged_asset_sources.insert(pack_rel, res.path);
        }
    }

    if compressed_count > 0 {
        let rgba_mb = total_rgba_bytes.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
        let gpu_mb = total_compressed_bytes.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
        println!(
            "Compressed {compressed_count} Android texture(s) to {} ({:.1} MB GPU vs {:.1} MB RGBA8, {} cached)",
            mode.cache_tag(),
            gpu_mb,
            rgba_mb,
            cached_hits.load(Ordering::Relaxed),
        );
    }
    let resized_count = downscaled_non_block_count.load(Ordering::Relaxed);
    if resized_count > 0 {
        let src_mb = downscaled_src_bytes.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
        let out_mb = downscaled_out_bytes.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
        println!(
            "Downscaled {resized_count} non-block Android texture(s) to maxTextureSize ({src_mb:.1} MB -> {out_mb:.1} MB)",
        );
    }
    let stripped_count = stripped_png_count.load(Ordering::Relaxed);
    if stripped_count > 0 {
        let src_mb = stripped_src_bytes.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
        let out_mb = stripped_out_bytes.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
        println!(
            "Stripped metadata from {stripped_count} PNG(s) ({src_mb:.2} MB -> {out_mb:.2} MB)",
        );
    }
    Ok(())
}

/// Compresses and packs eligible audio clips (`.wav`, `.aif`, `.aiff`, `.mp3`, `.flac`, `.ogg`)
/// on the host according to their Unity `AudioImporter` settings for `"Android"`:
/// - Vorbis (`compressionFormat == 1`, Unity's default): encodes to Ogg Vorbis `.ogg` when it
///   shrinks the clip (with a 15% savings / channel-or-rate-transform guard for already-Vorbis
///   `.ogg` sources), falling back to lossless `FSB5` PCM16 `.fsb` for tiny/uncompressible raw
///   `.wav`/`.aif`/`.aiff` clips so raw PCM containers never ship outside `StreamingAssets/`.
/// - PCM (`compressionFormat == 0`): encodes raw `.wav`/`.aif`/`.aiff` clips into lossless `FSB5`
///   PCM16 `.fsb` (honoring `forceToMono`, `normalize`, and `sampleRateOverride` while remaining
///   DEFLATE-compressible in the APK), while preserving already-compressed `.ogg`/`.mp3`/`.flac`
///   verbatim so they are never inflated ~5x on disk.
/// - ADPCM (`compressionFormat == 2`): encodes into 4:1 `FSB5` IMA-ADPCM `.fsb` (always for raw
///   `.wav`/`.aif`/`.aiff`, or when smaller for already-compressed sources).
///
/// Results (and negative `.skip` markers) are cached by content hash under
/// `<project-data>/android-audio-cache/`. Tracker modules and `StreamingAssets/` are preserved
/// unchanged.
pub fn compress_android_audio_incremental(
    project: &Project,
    packed_assets: &mut Vec<String>,
    asset_index: &mut [PackedAssetEntry],
    staged_asset_sources: &mut BTreeMap<String, PathBuf>,
) -> Result<()> {
    use rayon::prelude::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use unbound_assets::Importer as _;
    use unbound_assets::audio::LoadType;

    const ANDROID_AUDIO_CACHE_VERSION: u32 = 4;
    const SKIP_MARKER: &[u8] = b"v4-skip";

    struct AudioJob {
        index: usize,
        ext: String,
        old_pack_path: String,
        source_path: PathBuf,
    }

    struct AudioJobResult {
        index: usize,
        old_pack_path: String,
        new_pack_path: Option<String>,
        cache_file: Option<PathBuf>,
        meta: PackedAudioMeta,
    }

    let mut jobs = Vec::new();
    for (idx, entry) in asset_index.iter().enumerate() {
        if entry.kind != "audio"
            || crate::asset_discovery::is_streaming_assets_unity_path(&entry.unity_path)
        {
            continue;
        }
        let ext = Path::new(&entry.unity_path)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if !matches!(
            ext.as_str(),
            "wav" | "aif" | "aiff" | "mp3" | "flac" | "ogg" | "mod" | "xm" | "s3m" | "it"
        ) {
            continue;
        }
        let source_path = resolve_unity_source_path(project, &entry.unity_path);
        if !source_path.is_file() {
            continue;
        }
        jobs.push(AudioJob {
            index: idx,
            ext,
            old_pack_path: entry.pack_path.clone(),
            source_path,
        });
    }
    if jobs.is_empty() {
        return Ok(());
    }

    let cache_dir = project.unbound_dir().join("android-audio-cache");
    fs::create_dir_all(&cache_dir)?;

    let guid_only_section = unbound_compat::MeasuredFamily::of(project.version).is_some();
    let importer = unbound_assets::audio::AudioImporter {
        build_target: "Android".to_string(),
        guid_only_section,
        output_sample_rate: 48_000,
    };
    let cached_hits = AtomicUsize::new(0);
    let src_bytes_total = AtomicUsize::new(0);
    let out_bytes_total = AtomicUsize::new(0);

    let results: Vec<Option<AudioJobResult>> = jobs
        .into_par_iter()
        .map(|job| {
            let ogg_pack_path = if job.ext == "ogg" {
                job.old_pack_path.clone()
            } else {
                format!("{}.ogg", job.old_pack_path)
            };
            let fsb_pack_path = format!("{}.fsb", job.old_pack_path);
            let src_hash = android_incremental::hash_file_blake3(&job.source_path).ok()?;
            let meta_path = PathBuf::from(format!("{}.meta", job.source_path.display()));
            let meta_bytes = fs::read(&meta_path).unwrap_or_default();

            let mut hasher = blake3::Hasher::new();
            hasher.update(&ANDROID_AUDIO_CACHE_VERSION.to_le_bytes());
            hasher.update(&unbound_assets::audio::AudioImporter::VERSION.to_le_bytes());
            hasher.update(&[u8::from(guid_only_section)]);
            hash_len_prefixed(&mut hasher, src_hash.as_bytes());
            hash_len_prefixed(&mut hasher, &meta_bytes);
            let key = hasher.finalize().to_hex().to_string();

            let ogg_file = cache_dir.join(format!("{key}.ogg"));
            let fsb_file = cache_dir.join(format!("{key}.fsb"));
            let skip_file = cache_dir.join(format!("{key}.skip"));
            let cached_meta_file = cache_dir.join(format!("{key}.meta.json"));
            let cached_meta = fs::read(&cached_meta_file)
                .ok()
                .and_then(|b| serde_json::from_slice::<PackedAudioMeta>(&b).ok());

            if let Some(meta) = cached_meta {
                if fs::read(&skip_file)
                    .map(|b| b.as_slice() == SKIP_MARKER)
                    .unwrap_or(false)
                {
                    return Some(AudioJobResult {
                        index: job.index,
                        old_pack_path: job.old_pack_path,
                        new_pack_path: None,
                        cache_file: None,
                        meta,
                    });
                }
                for (cache_file, pack_path) in
                    [(&ogg_file, &ogg_pack_path), (&fsb_file, &fsb_pack_path)]
                {
                    if let Ok(md) = fs::metadata(cache_file)
                        && md.is_file()
                        && md.len() > 0
                    {
                        cached_hits.fetch_add(1, Ordering::Relaxed);
                        if let Ok(src_md) = fs::metadata(&job.source_path) {
                            src_bytes_total.fetch_add(src_md.len() as usize, Ordering::Relaxed);
                        }
                        out_bytes_total.fetch_add(md.len() as usize, Ordering::Relaxed);
                        return Some(AudioJobResult {
                            index: job.index,
                            old_pack_path: job.old_pack_path,
                            new_pack_path: Some(pack_path.clone()),
                            cache_file: Some(cache_file.clone()),
                            meta,
                        });
                    }
                }
            }

            let meta_val = std::str::from_utf8(&meta_bytes)
                .ok()
                .and_then(|t| unbound_yaml::parse_meta_value(t).ok())
                .unwrap_or(unbound_yaml::Value::Null);
            let settings = unbound_assets::audio::AudioSettings::read(&meta_val, "Android");
            let source_bytes = fs::read(&job.source_path).ok()?;
            let imported = match importer.import(&job.source_path, &source_bytes, &meta_val) {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(
                        "Android audio import failed for {}: {err:#}",
                        job.source_path.display()
                    );
                    let _ = android_incremental::atomic_write_bytes(&skip_file, SKIP_MARKER);
                    return None;
                }
            };

            let packed_meta = PackedAudioMeta {
                frames: imported.frames().min(i32::MAX as usize) as i32,
                channels: i32::from(imported.channels.max(1)),
                frequency: imported.sample_rate.min(i32::MAX as u32) as i32,
                load_type: match imported.settings.sample.load_type {
                    LoadType::DecompressOnLoad => 0,
                    LoadType::CompressedInMemory => 1,
                    LoadType::Streaming => 2,
                },
                preload: i32::from(imported.settings.sample.preload_audio_data),
                load_in_background: i32::from(imported.settings.load_in_background),
                ambisonic: i32::from(imported.settings.ambisonic),
                compression_format: imported.settings.sample.compression_format,
                force_to_mono: imported.settings.force_to_mono,
                normalize: imported.settings.normalize,
                sample_rate_setting: imported.settings.sample.sample_rate_setting,
                sample_rate_override: imported.settings.sample.sample_rate_override,
                is_tracker: i32::from(imported.is_tracker),
            };

            let is_tracker_ext = matches!(job.ext.as_str(), "mod" | "xm" | "s3m" | "it");
            let is_raw_pcm_ext = matches!(job.ext.as_str(), "wav" | "aif" | "aiff");
            let can_bake = !imported.is_tracker
                && !is_tracker_ext
                && imported.frames() > 0
                && imported.sample_rate > 0;

            let commit_baked = |cache_file: PathBuf,
                                new_pack_path: String,
                                encoded: &[u8],
                                mut meta: PackedAudioMeta|
             -> Option<AudioJobResult> {
                // Baked Ogg / FSB5 already has mono downmix, normalization, and target
                // sample rate applied in its bitstream, so runtime decodes it directly.
                meta.force_to_mono = false;
                meta.normalize = false;
                meta.sample_rate_setting = 0;
                meta.sample_rate_override = 0;
                android_incremental::atomic_write_bytes(&cache_file, encoded).ok()?;
                if let Ok(meta_json) = serde_json::to_vec(&meta) {
                    let _ = android_incremental::atomic_write_bytes(&cached_meta_file, &meta_json);
                }
                src_bytes_total.fetch_add(source_bytes.len(), Ordering::Relaxed);
                out_bytes_total.fetch_add(encoded.len(), Ordering::Relaxed);
                Some(AudioJobResult {
                    index: job.index,
                    old_pack_path: job.old_pack_path.clone(),
                    new_pack_path: Some(new_pack_path),
                    cache_file: Some(cache_file),
                    meta,
                })
            };

            if can_bake {
                let channels = usize::from(imported.channels.max(1));
                let sample_rate = imported.sample_rate;
                let fmt = settings.sample.compression_format;

                if fmt == 0 {
                    // PCM: bake raw WAV/AIFF into lossless FSB5 PCM16 (DEFLATE-compressed in APK)
                    // while keeping already-compressed OGG/MP3/FLAC verbatim so they don't bloat.
                    if is_raw_pcm_ext {
                        let encoded = unbound_bundle::fsb5::encode_pcm16(
                            channels,
                            sample_rate,
                            &imported.samples,
                        );
                        if !encoded.is_empty() {
                            return commit_baked(fsb_file, fsb_pack_path, &encoded, packed_meta);
                        }
                    }
                } else if fmt == 2 {
                    // ADPCM: 4:1 FMOD-compatible IMA ADPCM inside FSB5. Always encode raw
                    // WAV/AIFF; keep already-compressed sources unless ADPCM is smaller.
                    let encoded = unbound_bundle::fsb5::encode_ima_adpcm(
                        channels,
                        sample_rate,
                        &imported.samples,
                    );
                    if !encoded.is_empty() && (is_raw_pcm_ext || encoded.len() < source_bytes.len())
                    {
                        return commit_baked(fsb_file, fsb_pack_path, &encoded, packed_meta);
                    }
                } else if fmt == 1 {
                    let quality = unbound_bundle::vorbis::unity_quality_to_libvorbis(
                        imported.settings.sample.quality,
                    );
                    let requires_transform =
                        settings.force_to_mono || settings.sample.sample_rate_setting == 2;
                    let accept_encoded = |ogg: &[u8]| -> bool {
                        if ogg.is_empty() || ogg.len() >= source_bytes.len() {
                            return false;
                        }
                        if job.ext == "ogg" {
                            requires_transform
                                || ogg.len().saturating_mul(100)
                                    < source_bytes.len().saturating_mul(85)
                        } else {
                            true
                        }
                    };
                    match unbound_bundle::vorbis::encode_ogg(
                        channels,
                        sample_rate,
                        quality,
                        &imported.samples,
                    ) {
                        Ok(encoded) if accept_encoded(&encoded) => {
                            return commit_baked(ogg_file, ogg_pack_path, &encoded, packed_meta);
                        }
                        Ok(_) => {}
                        Err(err) => {
                            tracing::warn!(
                                "Android audio Vorbis encode failed for {}: {err:#}",
                                job.source_path.display()
                            );
                        }
                    }
                    // Fallback for tiny or Vorbis-incompatible raw WAV/AIFF clips so raw PCM
                    // containers never leak outside StreamingAssets/.
                    if is_raw_pcm_ext {
                        let encoded = unbound_bundle::fsb5::encode_pcm16(
                            channels,
                            sample_rate,
                            &imported.samples,
                        );
                        if !encoded.is_empty() {
                            return commit_baked(fsb_file, fsb_pack_path, &encoded, packed_meta);
                        }
                    }
                } else if is_raw_pcm_ext {
                    // Any other/unknown importer format on raw WAV/AIFF still packs into FSB5 PCM16.
                    let encoded = unbound_bundle::fsb5::encode_pcm16(
                        channels,
                        sample_rate,
                        &imported.samples,
                    );
                    if !encoded.is_empty() {
                        return commit_baked(fsb_file, fsb_pack_path, &encoded, packed_meta);
                    }
                }
            } else if !imported.is_tracker
                && !is_tracker_ext
                && is_raw_pcm_ext
                && imported.frames() == 0
            {
                // Degenerate 0-frame raw WAV/AIFF placeholder clip outside StreamingAssets: pack
                // into a valid 0-frame FSB5 PCM16 container so no raw WAV/AIFF ever leaks into APK.
                let channels = usize::from(imported.channels.max(1));
                let rate = imported.sample_rate.max(8_000);
                let encoded = unbound_bundle::fsb5::encode_pcm16(channels, rate, &[]);
                if !encoded.is_empty() {
                    return commit_baked(fsb_file, fsb_pack_path, &encoded, packed_meta);
                }
            }

            let _ = android_incremental::atomic_write_bytes(&skip_file, SKIP_MARKER);
            if let Ok(meta_json) = serde_json::to_vec(&packed_meta) {
                let _ = android_incremental::atomic_write_bytes(&cached_meta_file, &meta_json);
            }
            Some(AudioJobResult {
                index: job.index,
                old_pack_path: job.old_pack_path,
                new_pack_path: None,
                cache_file: None,
                meta: packed_meta,
            })
        })
        .collect();

    let mut replaced: BTreeMap<String, String> = BTreeMap::new();
    let mut encoded_count = 0usize;
    for res in results.into_iter().flatten() {
        asset_index[res.index].audio = Some(res.meta);
        if let (Some(new_pack), Some(cache_file)) = (res.new_pack_path, res.cache_file) {
            staged_asset_sources.remove(&res.old_pack_path);
            staged_asset_sources.insert(new_pack.clone(), cache_file);
            asset_index[res.index].pack_path = new_pack.clone();
            if res.old_pack_path != new_pack {
                replaced.insert(res.old_pack_path, new_pack);
            }
            encoded_count += 1;
        }
    }
    if !replaced.is_empty() {
        replace_packed_paths(packed_assets, &replaced);
    }
    if encoded_count > 0 {
        let src_mb = src_bytes_total.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
        let out_mb = out_bytes_total.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
        println!(
            "Baked {encoded_count} Android audio clip(s) (Ogg Vorbis / FSB5: {src_mb:.2} MB -> {out_mb:.2} MB, {} cached)",
            cached_hits.load(Ordering::Relaxed),
        );
    }
    Ok(())
}

#[cfg(test)]
fn compress_android_textures(
    project: &Project,
    unbound_assets: &Path,
    packed_assets: &mut Vec<String>,
    asset_index: &mut [PackedAssetEntry],
    mode: AndroidTextureCompression,
) -> Result<()> {
    let mut staged_asset_sources: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut orig_packs: Vec<String> = Vec::new();
    for e in asset_index.iter() {
        let p = unbound_assets.join(&e.pack_path);
        if p.is_file() {
            staged_asset_sources.insert(e.pack_path.clone(), p);
            orig_packs.push(e.pack_path.clone());
        }
    }
    compress_android_textures_incremental(
        project,
        packed_assets,
        asset_index,
        &mut staged_asset_sources,
        mode,
    )?;
    for (pack_rel, src_path) in &staged_asset_sources {
        let dst = unbound_assets.join(pack_rel);
        if src_path != &dst {
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(src_path, &dst)?;
        }
    }
    for old_pack in orig_packs {
        if !staged_asset_sources.contains_key(&old_pack) {
            let _ = fs::remove_file(unbound_assets.join(&old_pack));
        }
    }
    Ok(())
}

/// Maps a manifest `pack_rel` to its staging relative path under `<stage>/`:
/// - Non-colliding `Assets/StreamingAssets/<rel>` -> `assets/<rel>` (Unity Android APK root)
/// - Everything else (including `Assets/StreamingAssets/unbound/...` collision-guarded entries)
///   -> `assets/unbound/<pack_rel>`
pub(crate) fn android_stage_rel_for_pack_path(pack_rel: &str) -> String {
    if let Some(sa_rel) = unbound_bundle::streaming_assets::streaming_assets_apk_root_rel(pack_rel)
    {
        format!("assets/{sa_rel}")
    } else {
        format!("assets/unbound/{pack_rel}")
    }
}

fn purge_staged_addressables_aa(
    stage_sync: &mut SurgicalSync,
    packed_assets: &mut Vec<String>,
    asset_index: &mut Vec<PackedAssetEntry>,
) -> usize {
    let removed = stage_sync.remove_prefix("assets/aa");
    packed_assets.retain(|p| !p.starts_with("assets/Assets/StreamingAssets/aa/"));
    asset_index.retain(|e| !e.pack_path.starts_with("assets/Assets/StreamingAssets/aa/"));
    removed
}

fn stage_additional_android_streaming_assets_into_sync(
    entries: &[crate::build_callbacks::AdditionalStreamingAsset],
    stage_sync: &mut SurgicalSync,
    packed_assets: &mut Vec<String>,
    asset_index: &mut Vec<PackedAssetEntry>,
) -> Result<(usize, bool)> {
    if entries.is_empty() {
        return Ok((0, false));
    }
    let collected = collect_additional_streaming_assets_rel(entries);
    let replaces_addressables = collected
        .iter()
        .any(|(rel, _)| rel.eq_ignore_ascii_case("aa/settings.json"));
    if replaces_addressables {
        let purged = purge_staged_addressables_aa(stage_sync, packed_assets, asset_index);
        if purged > 0 {
            println!(
                "Replaced {purged} pre-existing StreamingAssets/aa/ file(s) with fresh Addressables build output"
            );
        }
    }
    let mut existing: BTreeSet<String> = packed_assets.iter().cloned().collect();
    let mut staged = 0usize;
    for (rel_under_sa, src_path) in collected {
        let pack_rel = format!("assets/Assets/StreamingAssets/{rel_under_sa}");
        let stage_rel = android_stage_rel_for_pack_path(&pack_rel);
        stage_sync.add_file(&stage_rel, &src_path)?;
        if existing.insert(pack_rel.clone()) {
            packed_assets.push(pack_rel);
        }
        staged += 1;
    }
    if staged > 0 {
        packed_assets.sort();
    }
    Ok((staged, replaces_addressables))
}

fn collect_addressables_files(
    project_root: &Path,
    unbound_dir: &Path,
) -> Result<(Vec<(String, PathBuf)>, bool)> {
    let unbound_android_aa = unbound_dir.join("Library/com.unity.addressables/aa/Android");
    let unbound_lib_aa = unbound_dir.join("Library/com.unity.addressables/aa");
    let android_aa = project_root.join("Library/com.unity.addressables/aa/Android");
    let lib_aa = project_root.join("Library/com.unity.addressables/aa");
    let streaming_aa = project_root.join("Assets/StreamingAssets/aa");
    let (src_root, from_library) = if unbound_android_aa.join("settings.json").is_file() {
        (unbound_android_aa, true)
    } else if unbound_lib_aa.join("settings.json").is_file() {
        (unbound_lib_aa, true)
    } else if android_aa.join("settings.json").is_file() {
        (android_aa, true)
    } else if lib_aa.join("settings.json").is_file() {
        (lib_aa, true)
    } else if streaming_aa.is_dir() {
        (streaming_aa, false)
    } else {
        return Ok((Vec::new(), false));
    };
    Ok((
        collect_addressables_files_from_root(&src_root)?,
        from_library,
    ))
}

/// Schedules prebuilt Addressables data into `stage_sync` at Unity's APK root `assets/aa/...`
/// while preserving `assets/Assets/StreamingAssets/aa/...` entries in `packed_assets`.
/// When staging from `Library/com.unity.addressables/aa`, replaces any stale pre-staged
/// `Assets/StreamingAssets/aa/` entries so obsolete bundle hashes are never left behind.
fn stage_addressables_into_sync(
    project_root: &Path,
    unbound_dir: &Path,
    stage_sync: &mut SurgicalSync,
    packed_assets: &mut Vec<String>,
    asset_index: &mut Vec<PackedAssetEntry>,
) -> Result<usize> {
    let (files, from_library) = collect_addressables_files(project_root, unbound_dir)?;
    if files.is_empty() {
        return Ok(0);
    }
    if from_library {
        let purged = purge_staged_addressables_aa(stage_sync, packed_assets, asset_index);
        if purged > 0 {
            println!(
                "Replaced {purged} pre-existing StreamingAssets/aa/ file(s) with Library Addressables output"
            );
        }
    }
    let mut existing: BTreeSet<String> = packed_assets.iter().cloned().collect();
    let count = files.len();
    for (rel_str, src_path) in files {
        let pack_rel = format!("assets/Assets/StreamingAssets/aa/{rel_str}");
        let stage_rel = android_stage_rel_for_pack_path(&pack_rel);
        stage_sync.add_file(&stage_rel, &src_path)?;
        if existing.insert(pack_rel.clone()) {
            packed_assets.push(pack_rel);
        }
    }
    packed_assets.sort();
    Ok(count)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BakeScriptedAssetsResponse {
    #[serde(default)]
    baked_guids: Vec<String>,
}

fn is_android_scripted_importer_entry(
    asset_db: &unbound_project::AssetDb,
    project_root: &Path,
    entry: &PackedAssetEntry,
) -> bool {
    let lower_path = entry.unity_path.to_ascii_lowercase();
    let is_known_scripted_ext = matches!(
        Path::new(&lower_path).extension().and_then(|e| e.to_str()),
        Some(
            "shadergraph"
                | "shadersubgraph"
                | "psb"
                | "psd"
                | "aseprite"
                | "ase"
                | "svg"
                | "inputactions"
                | "vfx"
        )
    );
    if is_known_scripted_ext {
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
    if entry.kind != "text" && entry.kind != "unknown" {
        return false;
    }
    let src_path = project_root.join(&entry.unity_path);
    is_scripted_importer_meta(&src_path)
        || (!src_path.is_file()
            && entry.unity_path.starts_with("Packages/")
            && !matches!(
                Path::new(&entry.unity_path)
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .as_deref(),
                Some("txt" | "json" | "xml" | "bytes" | "yaml" | "yml" | "csv" | "md")
            ))
}

fn has_android_scripted_importer_assets(
    asset_db: &unbound_project::AssetDb,
    project_root: &Path,
    asset_index: &[PackedAssetEntry],
) -> bool {
    asset_index
        .iter()
        .any(|entry| is_android_scripted_importer_entry(asset_db, project_root, entry))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ScriptedCacheMeta {
    format_version: u32,
    baked: bool,
    main_file_id: i64,
    /// Snapshot of `<project-data>/GeneratedShaders/` filenames + BLAKE3 hashes produced by
    /// shadergraph/VFX baking so hits verify and restore them if `GeneratedShaders/` was cleared.
    #[serde(default)]
    generated_shaders: Vec<(String, String)>,
}

/// Content-hash-cached Editor `ScriptedImporter` baker. Only prepares the Editor CoreCLR domain
/// and invokes `bake-scripted-assets` for cache misses; updates `staged_asset_sources` directly
/// to cached payload files.
fn bake_scripted_importer_assets_cached(
    project: &Project,
    asset_db: &unbound_project::AssetDb,
    cache_dir: &Path,
    asset_index: &mut [PackedAssetEntry],
    staged_asset_sources: &mut BTreeMap<String, PathBuf>,
    managed_runtime: &mut crate::execute_method::RuntimeHandle<'_>,
    editor_domain_prepared: &mut bool,
) -> Result<()> {
    use rayon::prelude::*;

    struct ScriptedCandidate {
        idx: usize,
        guid: String,
        unity_path: String,
        pack_path: String,
        source_path: PathBuf,
        is_shadergraph: bool,
        generates_shaders: bool,
    }

    let mut candidates = Vec::new();
    for (idx, entry) in asset_index.iter().enumerate() {
        if !is_android_scripted_importer_entry(asset_db, &project.root, entry) {
            continue;
        }
        let Some(source_path) = staged_asset_sources.get(&entry.pack_path).cloned() else {
            continue;
        };
        let lower_path = entry.unity_path.to_ascii_lowercase();
        let is_shadergraph =
            lower_path.ends_with(".shadergraph") || lower_path.ends_with(".shadersubgraph");
        let generates_shaders = is_shadergraph || lower_path.ends_with(".vfx");
        candidates.push(ScriptedCandidate {
            idx,
            guid: entry.guid.clone(),
            unity_path: entry.unity_path.clone(),
            pack_path: entry.pack_path.clone(),
            source_path,
            is_shadergraph,
            generates_shaders,
        });
    }
    if candidates.is_empty() {
        return Ok(());
    }

    // Hash the Editor scripting environment (host managed assemblies + Editor C# & plugin DLLs)
    // so any custom ScriptedImporter code change invalidates cached scripted asset outputs.
    let editor_env_hash = {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"unbound-android-scripted-v");
        hasher.update(&SCRIPTED_CACHE_FORMAT_VERSION.to_le_bytes());
        hasher.update(project.version.to_string().as_bytes());
        hasher.update(b"\0");
        hasher.update(host_managed_fingerprint().as_bytes());
        hasher.update(b"\0");
        let plugins = unbound_runtime::prepare_plugins(project);
        let editor_graph = project
            .script_graph_with_plugins(CompileMode::EditorPlayMode, "Android", &plugins)
            .context("building Editor script graph for ScriptedImporter cache key")?;
        let mut env_files: BTreeSet<PathBuf> = BTreeSet::new();
        for asm in &editor_graph.assemblies {
            for src in &asm.sources {
                env_files.insert(src.file.clone());
            }
            for dll in &asm.plugins {
                env_files.insert(dll.clone());
            }
        }
        let env_vec: Vec<PathBuf> = env_files.into_iter().collect();
        let hashed: Vec<Result<(String, String)>> = env_vec
            .into_par_iter()
            .map(|p| {
                let h = android_incremental::hash_file_blake3(&p)?;
                Ok((p.to_string_lossy().into_owned(), h))
            })
            .collect();
        for item in hashed {
            let (path_s, h) = item?;
            hasher.update(path_s.as_bytes());
            hasher.update(b"=");
            hasher.update(h.as_bytes());
            hasher.update(b"\n");
        }
        hasher.finalize().to_hex().to_string()
    };

    // For `.shadergraph` / `.shadersubgraph` / `.vfx` assets, fold all shader include/subgraph
    // files across the project so edits to a `.shadersubgraph` or Custom Function `.hlsl`/`.cginc`
    // immediately invalidate every dependent graph.
    let shader_deps_hash = if candidates.iter().any(|c| c.generates_shaders) {
        let mut dep_files: Vec<(String, PathBuf)> = asset_db
            .iter()
            .filter_map(|entry| {
                let ext = entry
                    .file
                    .extension()
                    .and_then(|e| e.to_str())?
                    .to_ascii_lowercase();
                if matches!(
                    ext.as_str(),
                    "shadersubgraph" | "hlsl" | "cginc" | "glslinc"
                ) && entry.file.is_file()
                {
                    Some((entry.path.clone(), entry.file.clone()))
                } else {
                    None
                }
            })
            .collect();
        dep_files.sort_by(|a, b| a.0.cmp(&b.0));
        let hashed: Vec<Result<(String, String)>> = dep_files
            .into_par_iter()
            .map(|(up, p)| Ok((up, android_incremental::hash_file_blake3(&p)?)))
            .collect();
        let mut h = blake3::Hasher::new();
        for item in hashed {
            let (up, fh) = item?;
            h.update(up.as_bytes());
            h.update(b"=");
            h.update(fh.as_bytes());
            h.update(b"\n");
        }
        h.finalize().to_hex().to_string()
    } else {
        String::new()
    };

    let scripted_cache_dir = cache_dir.join("scripted");
    let gen_shaders_cache_dir = scripted_cache_dir.join("gen-shaders");
    let live_gen_shaders_dir = project.unbound_dir().join("GeneratedShaders");
    fs::create_dir_all(&scripted_cache_dir)?;

    enum ScriptedCheckOutcome {
        HitBaked {
            idx: usize,
            pack_path: String,
            payload_cache: PathBuf,
            is_shadergraph: bool,
            main_file_id: i64,
        },
        HitUnbaked,
        Miss(ScriptedCandidate, String, PathBuf, PathBuf),
    }

    let checked: Vec<Result<ScriptedCheckOutcome>> = candidates
        .into_par_iter()
        .map(|cand| {
            let src_hash = android_incremental::hash_file_blake3(&cand.source_path)?;
            let meta_path = PathBuf::from(format!("{}.meta", cand.source_path.display()));
            let meta_hash = if meta_path.is_file() {
                android_incremental::hash_file_blake3(&meta_path)?
            } else {
                String::new()
            };
            let mut h = blake3::Hasher::new();
            h.update(editor_env_hash.as_bytes());
            h.update(b"\0");
            h.update(cand.unity_path.as_bytes());
            h.update(b"\0");
            h.update(cand.guid.to_ascii_lowercase().as_bytes());
            h.update(b"\0");
            h.update(src_hash.as_bytes());
            h.update(b"\0");
            h.update(meta_hash.as_bytes());
            if cand.generates_shaders {
                h.update(b"\0shader_deps\0");
                h.update(shader_deps_hash.as_bytes());
            }
            let key = h.finalize().to_hex().to_string();
            let meta_cache = scripted_cache_dir.join(format!("{key}.meta.json"));
            let payload_cache = scripted_cache_dir.join(format!("{key}.payload"));

            if let Ok(meta_bytes) = fs::read(&meta_cache)
                && let Ok(meta) = serde_json::from_slice::<ScriptedCacheMeta>(&meta_bytes)
                && meta.format_version == SCRIPTED_CACHE_FORMAT_VERSION
            {
                let mut gen_ok = true;
                if cand.generates_shaders {
                    for (fname, expected_hash) in &meta.generated_shaders {
                        let live_path = live_gen_shaders_dir.join(fname);
                        let live_valid = live_path.is_file()
                            && android_incremental::hash_file_blake3(&live_path)
                                .ok()
                                .as_deref()
                                == Some(expected_hash.as_str());
                        if !live_valid {
                            let cached_gs = gen_shaders_cache_dir.join(fname);
                            if cached_gs.is_file()
                                && android_incremental::hash_file_blake3(&cached_gs)
                                    .ok()
                                    .as_deref()
                                    == Some(expected_hash.as_str())
                            {
                                if android_incremental::atomic_copy_file(&cached_gs, &live_path)
                                    .is_err()
                                {
                                    gen_ok = false;
                                    break;
                                }
                            } else {
                                gen_ok = false;
                                break;
                            }
                        }
                    }
                }
                if gen_ok {
                    if meta.baked && payload_cache.is_file() {
                        return Ok(ScriptedCheckOutcome::HitBaked {
                            idx: cand.idx,
                            pack_path: cand.pack_path,
                            payload_cache,
                            is_shadergraph: cand.is_shadergraph,
                            main_file_id: meta.main_file_id,
                        });
                    } else if !meta.baked {
                        return Ok(ScriptedCheckOutcome::HitUnbaked);
                    }
                }
            }
            Ok(ScriptedCheckOutcome::Miss(
                cand,
                key,
                meta_cache,
                payload_cache,
            ))
        })
        .collect();

    let mut misses: Vec<(ScriptedCandidate, String, PathBuf, PathBuf)> = Vec::new();
    let mut cached_baked = 0usize;
    let mut cached_unbaked = 0usize;
    for outcome in checked {
        match outcome? {
            ScriptedCheckOutcome::HitBaked {
                idx,
                pack_path,
                payload_cache,
                is_shadergraph,
                main_file_id,
            } => {
                staged_asset_sources.insert(pack_path, payload_cache);
                if !is_shadergraph {
                    asset_index[idx].kind = "yaml".to_string();
                    asset_index[idx].main_file_id = main_file_id;
                }
                cached_baked += 1;
            }
            ScriptedCheckOutcome::HitUnbaked => {
                cached_unbaked += 1;
            }
            ScriptedCheckOutcome::Miss(cand, key, meta_cache, payload_cache) => {
                misses.push((cand, key, meta_cache, payload_cache));
            }
        }
    }

    if misses.is_empty() {
        if cached_baked > 0 || cached_unbaked > 0 {
            println!(
                "ScriptedImporter cache hit: {cached_baked} baked, {cached_unbaked} passthrough"
            );
        }
        return Ok(());
    }

    if !*editor_domain_prepared
        && let crate::execute_method::RuntimeHandle::Owned(owned_slot) = managed_runtime
    {
        let prep = crate::build_callbacks::prepare_editor_build_callbacks(
            project,
            "Android",
            None,
            &[],
            true,
            false,
            false,
            owned_slot,
        )?;
        *editor_domain_prepared = prep.editor_domain_loaded;
    }
    let Some(rt) = managed_runtime.as_ref() else {
        return Ok(());
    };
    if !*editor_domain_prepared {
        return Ok(());
    }

    let tmp_bake_dir = scripted_cache_dir.join(format!(".bake-{}", std::process::id()));
    if tmp_bake_dir.exists() {
        let _ = fs::remove_dir_all(&tmp_bake_dir);
    }
    fs::create_dir_all(&tmp_bake_dir)?;

    let mut items = Vec::with_capacity(misses.len());
    let mut tmp_outputs: Vec<PathBuf> = Vec::with_capacity(misses.len());
    for (i, (cand, _, _, _)) in misses.iter().enumerate() {
        let out_file = tmp_bake_dir.join(format!("{i}.out"));
        items.push(json!({
            "guid": cand.guid,
            "outputPath": out_file.to_string_lossy(),
        }));
        tmp_outputs.push(out_file);
    }

    let resp: BakeScriptedAssetsResponse =
        match rt.call("bake-scripted-assets", &json!({ "assets": items })) {
            Ok(r) => r,
            Err(err) => {
                let _ = fs::remove_dir_all(&tmp_bake_dir);
                tracing::warn!(
                    "bake-scripted-assets RPC failed (skipping negative cache write): {err:#}"
                );
                return Ok(());
            }
        };
    let baked: BTreeSet<String> = resp
        .baked_guids
        .into_iter()
        .map(|g| g.to_ascii_lowercase())
        .collect();

    // Snapshot `<project-data>/GeneratedShaders/` after baking if any shadergraph/VFX candidate
    // was baked so future cache hits can verify and restore generated shader files.
    let any_shader_miss = misses.iter().any(|(c, _, _, _)| c.generates_shaders);
    let mut generated_shader_snapshot: Vec<(String, String)> = Vec::new();
    if any_shader_miss && live_gen_shaders_dir.is_dir() {
        fs::create_dir_all(&gen_shaders_cache_dir)?;
        let mut entries: Vec<(String, PathBuf)> = fs::read_dir(&live_gen_shaders_dir)?
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if p.is_file() {
                    let name = p.file_name()?.to_str()?.to_string();
                    Some((name, p))
                } else {
                    None
                }
            })
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (fname, path) in entries {
            let fh = android_incremental::hash_file_blake3(&path)?;
            let cached_gs = gen_shaders_cache_dir.join(&fname);
            let already_cached = cached_gs.is_file()
                && android_incremental::hash_file_blake3(&cached_gs)
                    .ok()
                    .as_deref()
                    == Some(fh.as_str());
            if !already_cached {
                android_incremental::atomic_copy_file(&path, &cached_gs)?;
            }
            generated_shader_snapshot.push((fname, fh));
        }
    }

    let mut newly_baked = 0usize;
    for ((cand, _key, meta_cache, payload_cache), tmp_out) in misses.into_iter().zip(tmp_outputs) {
        let lower = cand.guid.to_ascii_lowercase();
        let gen_shaders = if cand.generates_shaders {
            generated_shader_snapshot.clone()
        } else {
            Vec::new()
        };
        if baked.contains(&lower) && tmp_out.is_file() {
            android_incremental::atomic_copy_file(&tmp_out, &payload_cache)?;
            let main_file_id = if !cand.is_shadergraph {
                read_yaml_first_file_id(&payload_cache)
            } else {
                0
            };
            let meta = ScriptedCacheMeta {
                format_version: SCRIPTED_CACHE_FORMAT_VERSION,
                baked: true,
                main_file_id,
                generated_shaders: gen_shaders,
            };
            android_incremental::atomic_write_bytes(&meta_cache, &serde_json::to_vec(&meta)?)?;
            staged_asset_sources.insert(cand.pack_path.clone(), payload_cache);
            if !cand.is_shadergraph {
                asset_index[cand.idx].kind = "yaml".to_string();
                asset_index[cand.idx].main_file_id = main_file_id;
            }
            newly_baked += 1;
        } else {
            let meta = ScriptedCacheMeta {
                format_version: SCRIPTED_CACHE_FORMAT_VERSION,
                baked: false,
                main_file_id: 0,
                generated_shaders: gen_shaders,
            };
            let _ =
                android_incremental::atomic_write_bytes(&meta_cache, &serde_json::to_vec(&meta)?);
        }
    }
    let _ = fs::remove_dir_all(&tmp_bake_dir);
    if newly_baked > 0 || cached_baked > 0 {
        println!(
            "Baked {} ScriptedImporter asset(s) into Android YAML payloads ({cached_baked} cached)",
            newly_baked + cached_baked
        );
    }
    Ok(())
}

/// Reads compact `TextureImporter` settings and sprite slices from `<asset>.meta` so Android can
/// import textures and sprites without unpacking `.meta` files on device.
pub fn parse_packed_texture_meta(
    asset_path: &Path,
    lighting: unbound_compat::LightingEncodings,
) -> Option<PackedTextureMeta> {
    let parsed = parse_texture_meta(asset_path, lighting, ANDROID_TEXTURE_META_POLICY)?;
    Some(PackedTextureMeta {
        srgb: parsed.srgb,
        filter_mode: parsed.filter_mode,
        wrap_u: parsed.wrap_u,
        wrap_v: parsed.wrap_v,
        wrap_w: parsed.wrap_w,
        aniso_level: parsed.aniso_level,
        readable: parsed.readable,
        alpha_is_transparency: parsed.alpha_is_transparency,
        is_cubemap: parsed.is_cubemap,
        mipmaps: parsed.mipmaps,
        usage_mode: parsed.usage_mode,
        ignore_mipmap_limit: parsed.ignore_mipmap_limit,
        sprites: parsed
            .sprites
            .into_iter()
            .map(|s| PackedSpriteMeta {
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
            .map(|t| PackedSecondaryTexture {
                name: t.name,
                guid: t.guid,
            })
            .collect(),
    })
}

struct ProjectRuntimeSettings {
    sorting_layers: Vec<PackedSortingLayer>,
    fixed_delta_time: f32,
    maximum_delta_time: f32,
    time_scale: f32,
    color_space: i32,
    transparency_sort_mode: i32,
    transparency_sort_axis: [f32; 3],
    resolution_scaling_mode: i32,
    target_pixel_density: f32,
    resolution_scaling_fixed_dpi_factor: f32,
}

/// Schedules essential `ProjectSettings/*.asset` YAML files into `stage_sync` at
/// `assets/unbound/ProjectSettings/` and parses sorting layers, time, color space,
/// transparency sort, and Android FixedDPI resolution-scaling settings for `manifest.json`.
fn stage_project_settings_into_sync(
    project_root: &Path,
    stage_sync: &mut SurgicalSync,
    packed_assets: &mut Vec<String>,
) -> Result<ProjectRuntimeSettings> {
    let src_dir = project_root.join("ProjectSettings");
    if src_dir.is_dir() {
        for name in ESSENTIAL_PROJECT_SETTINGS_FILES {
            let src = src_dir.join(name);
            if src.is_file() {
                let rel = format!("ProjectSettings/{name}");
                stage_sync.add_file(&format!("assets/unbound/{rel}"), &src)?;
                if !packed_assets.contains(&rel) {
                    packed_assets.push(rel);
                }
            }
        }
    }

    let mut out = ProjectRuntimeSettings {
        sorting_layers: Vec::new(),
        fixed_delta_time: 0.02,
        maximum_delta_time: 0.33333334,
        time_scale: 1.0,
        color_space: 0,
        transparency_sort_mode: 0,
        transparency_sort_axis: [0.0, 0.0, 1.0],
        resolution_scaling_mode: 0,
        target_pixel_density: 30.0,
        resolution_scaling_fixed_dpi_factor: 1.0,
    };

    if let Ok(docs) = unbound_yaml::reads::read_documents(&src_dir.join("TagManager.asset"))
        && let Some(body) = docs.first().map(|d| &d.body)
        && let Some(seq) = body.get("m_SortingLayers").and_then(Value::as_seq)
    {
        for entry in seq {
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let id = entry
                .get("uniqueID")
                .and_then(Value::as_i64)
                .map(|v| v as u32 as i32)
                .unwrap_or(0);
            let locked = entry.get("locked").and_then(Value::as_i64).unwrap_or(0) != 0;
            out.sorting_layers
                .push(PackedSortingLayer { name, id, locked });
        }
    }

    if let Ok(docs) = unbound_yaml::reads::read_documents(&src_dir.join("TimeManager.asset"))
        && let Some(body) = docs.first().map(|d| &d.body)
    {
        if let Some(v) = body.get("Fixed Timestep").and_then(Value::as_f64)
            && v > 0.0
        {
            out.fixed_delta_time = v as f32;
        }
        if let Some(v) = body.get("Maximum Allowed Timestep").and_then(Value::as_f64)
            && v > 0.0
        {
            out.maximum_delta_time = v as f32;
        }
        if let Some(v) = body.get("m_TimeScale").and_then(Value::as_f64)
            && v >= 0.0
        {
            out.time_scale = v as f32;
        }
    }

    if let Ok(docs) = unbound_yaml::reads::read_documents(&src_dir.join("ProjectSettings.asset"))
        && let Some(body) = docs.first().map(|d| &d.body)
    {
        if let Some(v) = body.get("m_ActiveColorSpace").and_then(Value::as_i64) {
            out.color_space = v as i32;
        }
        if let Some(v) = body.get("resolutionScalingMode").and_then(Value::as_i64) {
            out.resolution_scaling_mode = v as i32;
        }
        if let Some(v) = body.get("targetPixelDensity").and_then(Value::as_f64)
            && v > 0.0
            && v.is_finite()
        {
            out.target_pixel_density = v as f32;
        }
    }

    if let Ok(docs) = unbound_yaml::reads::read_documents(&src_dir.join("QualitySettings.asset"))
        && let Some(body) = docs.first().map(|d| &d.body)
        && let Some(levels) = body.get("m_QualitySettings").and_then(Value::as_seq)
        && let Some(android_idx) =
            crate::shader_precompile::resolve_platform_default_quality_index(body, "Android")
    {
        if let Some(v) = levels[android_idx]
            .get("resolutionScalingFixedDPIFactor")
            .and_then(Value::as_f64)
            && v > 0.0
            && v.is_finite()
        {
            out.resolution_scaling_fixed_dpi_factor = v as f32;
        }
    }

    if let Ok(docs) = unbound_yaml::reads::read_documents(&src_dir.join("GraphicsSettings.asset"))
        && let Some(body) = docs.first().map(|d| &d.body)
    {
        if let Some(v) = body.get("m_TransparencySortMode").and_then(Value::as_i64) {
            out.transparency_sort_mode = v as i32;
        }
        if let Some(axis) = body.get("m_TransparencySortAxis") {
            let x = axis.get("x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let y = axis.get("y").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let z = axis.get("z").and_then(Value::as_f64).unwrap_or(1.0) as f32;
            out.transparency_sort_axis = [x, y, z];
        }
    }

    Ok(out)
}

fn extract_camera_clear_color(scene_yaml: &str) -> Option<[f32; 4]> {
    let docs = unbound_yaml::parse_documents(scene_yaml).ok()?;
    for doc in docs {
        // ClassID 20 = Unity Camera.
        if doc.class_id == 20
            && let Some(bg) = doc.body.get("m_BackGroundColor").and_then(Value::as_map)
        {
            let r = bg.get("r").and_then(Value::as_f64).unwrap_or(0.192) as f32;
            let g = bg.get("g").and_then(Value::as_f64).unwrap_or(0.302) as f32;
            let b = bg.get("b").and_then(Value::as_f64).unwrap_or(0.475) as f32;
            let a = bg.get("a").and_then(Value::as_f64).unwrap_or(1.0) as f32;
            return Some([r, g, b, a]);
        }
    }
    None
}

fn resolve_android_graphics_apis(settings: &unbound_project::Settings) -> Vec<String> {
    if let Some(apis) = settings.graphics_apis.get("AndroidPlayer") {
        let mapped: Vec<String> = apis
            .iter()
            .filter_map(|&id| match id {
                21 => Some("Vulkan".to_string()),
                11 => Some("OpenGLES3".to_string()),
                _ => None,
            })
            .collect();
        if !mapped.is_empty() {
            return mapped;
        }
    }
    vec!["Vulkan".to_string(), "OpenGLES3".to_string()]
}

fn resolve_package_name(
    cli: Option<&str>,
    settings_id: Option<&str>,
    company: &str,
    product: &str,
) -> String {
    if let Some(id) = cli.filter(|s| !s.trim().is_empty()) {
        return sanitize_package_name_preserving_case(id);
    }
    if let Some(id) = settings_id.filter(|s| !s.trim().is_empty()) {
        return sanitize_package_name_preserving_case(id);
    }
    sanitize_package_name(&format!("com.{company}.{product}"))
}

fn sanitize_package_name(raw: &str) -> String {
    sanitize_package_name_impl(raw, true)
}

fn sanitize_package_name_preserving_case(raw: &str) -> String {
    sanitize_package_name_impl(raw, false)
}

fn sanitize_package_name_impl(raw: &str, lowercase: bool) -> String {
    let mut segments: Vec<String> = raw
        .trim()
        .split('.')
        .map(|seg| {
            let clean: String = seg
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                .map(|c| if lowercase { c.to_ascii_lowercase() } else { c })
                .collect();
            if clean.is_empty() {
                "app".to_string()
            } else if clean.as_bytes()[0].is_ascii_digit() {
                format!("p{clean}")
            } else {
                clean
            }
        })
        .collect();
    if segments.len() < 2 {
        segments.insert(0, "com".to_string());
    }
    segments.join(".")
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

fn run_checked(cmd: &mut Command, label: &str) -> Result<()> {
    let output = cmd
        .output()
        .with_context(|| format!("failed to invoke {label}"))?;
    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "{label} failed (exit {:?}):\n{stdout}{stderr}",
            output.status.code()
        );
    }
    Ok(())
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

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct CachedUdocPackMeta {
    key: String,
    entry_count: usize,
    chunk_count: usize,
    total_uncompressed_bytes: u64,
    total_archive_bytes: u64,
}

/// Packs all staged Android `.udoc` documents into a content-addressed cached `UDP1` solid
/// archive (`<cache_dir>/docs.udocpack`). Warm rebuilds reuse the cached archive without
/// re-compressing when all `.udoc` paths, hashes, and container format versions match.
pub fn pack_android_udoc_archive_cached(
    cache_dir: &Path,
    udoc_sources: &[(String, PathBuf)],
) -> Result<(PathBuf, unbound_bundle::udocpack::UdocPackStats, bool)> {
    use rayon::prelude::*;
    fs::create_dir_all(cache_dir)?;
    let mut hashed: Vec<(&str, &Path, String)> = udoc_sources
        .par_iter()
        .map(|(pack_rel, src_path)| {
            let h = android_incremental::hash_file_blake3(src_path).with_context(|| {
                format!(
                    "hashing baked .udoc {} for docs.udocpack",
                    src_path.display()
                )
            })?;
            Ok((pack_rel.as_str(), src_path.as_path(), h))
        })
        .collect::<Result<Vec<_>>>()?;
    hashed.sort_by(|a, b| a.0.cmp(b.0));

    let pack_config = unbound_bundle::udocpack::UdocPackConfig::mobile();
    let mut key_hasher = blake3::Hasher::new();
    key_hasher.update(b"android-udocpack-v3\0");
    key_hasher.update(&unbound_bundle::udocpack::UDOCPACK_FORMAT_VERSION.to_le_bytes());
    key_hasher.update(&UDOC_CACHE_FORMAT_VERSION.to_le_bytes());
    key_hasher.update(&unbound_bundle::udoc::UDOC_FORMAT_VERSION.to_le_bytes());
    key_hasher.update(&unbound_scene::BINARY_FORMAT_VERSION.to_le_bytes());
    key_hasher.update(&(pack_config.asset_chunk_target_bytes as u64).to_le_bytes());
    key_hasher.update(&(pack_config.scene_chunk_target_bytes as u64).to_le_bytes());
    key_hasher.update(&[
        pack_config.asset_codec as u8,
        pack_config.scene_codec as u8,
        u8::from(pack_config.lz4_hc),
    ]);
    key_hasher.update(&pack_config.lzma_dict_bytes.to_le_bytes());
    key_hasher.update(&pack_config.lzma_preset.to_le_bytes());
    key_hasher.update(&pack_config.deflate_level.to_le_bytes());
    key_hasher.update(&pack_config.zstd_level.to_le_bytes());
    for (pack_rel, _, h) in &hashed {
        key_hasher.update(pack_rel.as_bytes());
        key_hasher.update(b"\0");
        key_hasher.update(h.as_bytes());
        key_hasher.update(b"\0");
    }
    let key = key_hasher.finalize().to_hex().to_string();

    let pack_path = cache_dir.join("docs.udocpack");
    let meta_path = cache_dir.join("docs.udocpack.meta.json");
    if pack_path.is_file()
        && let Ok(meta_bytes) = fs::read(&meta_path)
        && let Ok(meta) = serde_json::from_slice::<CachedUdocPackMeta>(&meta_bytes)
        && meta.key == key
        && fs::metadata(&pack_path)
            .map(|m| m.len() == meta.total_archive_bytes)
            .unwrap_or(false)
    {
        return Ok((
            pack_path,
            unbound_bundle::udocpack::UdocPackStats {
                entry_count: meta.entry_count,
                chunk_count: meta.chunk_count,
                total_uncompressed_bytes: meta.total_uncompressed_bytes,
                total_archive_bytes: meta.total_archive_bytes,
            },
            true,
        ));
    }

    let loaded: Vec<(String, Vec<u8>)> = hashed
        .par_iter()
        .map(|(pack_rel, src_path, _)| {
            let bytes = fs::read(src_path).with_context(|| {
                format!(
                    "reading baked .udoc {} for docs.udocpack",
                    src_path.display()
                )
            })?;
            Ok(((*pack_rel).to_string(), bytes))
        })
        .collect::<Result<Vec<_>>>()?;

    let mut builder = unbound_bundle::udocpack::UdocPackBuilder::new(pack_config);
    for (pack_rel, bytes) in loaded {
        builder.add_entry(pack_rel, bytes)?;
    }
    let stats = builder.write_to_file(&pack_path)?;
    let meta = CachedUdocPackMeta {
        key,
        entry_count: stats.entry_count,
        chunk_count: stats.chunk_count,
        total_uncompressed_bytes: stats.total_uncompressed_bytes,
        total_archive_bytes: stats.total_archive_bytes,
    };
    let meta_bytes = serde_json::to_vec(&meta)?;
    let _ = android_incremental::atomic_write_bytes(&meta_path, &meta_bytes);
    Ok((pack_path, stats, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_name_preserves_explicit_case_and_sanitizes_invalid_segments() {
        // Fallback generated from company + product lowercases and sanitizes invalid segments.
        assert_eq!(
            resolve_package_name(None, None, "My Company!", "123 Game"),
            "com.mycompany.p123game"
        );
        // Explicit CLI override preserves mixed-case identifiers verbatim (Unity Android parity).
        assert_eq!(
            resolve_package_name(Some("com.Studio.MyApp"), None, "X", "Y"),
            "com.Studio.MyApp"
        );
        // PlayerSettings.applicationIdentifier preserves mixed-case identifiers verbatim.
        assert_eq!(
            resolve_package_name(None, Some("com.Example.Game3D"), "X", "Y"),
            "com.Example.Game3D"
        );
        // Invalid characters and leading-digit segments are still sanitized while keeping valid case.
        assert_eq!(
            resolve_package_name(None, Some(" com.My-Studio.2DApp "), "X", "Y"),
            "com.MyStudio.p2DApp"
        );
        // Single-segment explicit ID still gets a `com.` prefix while preserving case.
        assert_eq!(
            resolve_package_name(Some("SoloApp"), None, "X", "Y"),
            "com.SoloApp"
        );
    }

    #[test]
    fn abi_parsing_maps_expected_triples() {
        let arm64 = AndroidAbi::parse("arm64-v8a").unwrap();
        assert_eq!(arm64.rust_triple(), "aarch64-linux-android");
        assert_eq!(arm64.clang_prefix(), "aarch64-linux-android");
        let x64 = AndroidAbi::parse("x86_64").unwrap();
        assert_eq!(x64.rust_triple(), "x86_64-linux-android");
    }

    #[test]
    fn camera_clear_color_extracted_from_scene_yaml() {
        let yaml = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!20 &10\nCamera:\n  m_BackGroundColor: {r: 0.25, g: 0.5, b: 0.75, a: 1}\n";
        let color = extract_camera_clear_color(yaml).unwrap();
        assert_eq!(color, [0.25, 0.5, 0.75, 1.0]);
    }

    #[test]
    fn packed_asset_kind_classifies_prefabs_textures_and_unknown_assets() {
        assert_eq!(
            packed_asset_kind(Path::new("Assets/Resources/Panel.prefab")),
            "prefab"
        );
        assert_eq!(
            packed_asset_kind(Path::new("Assets/Scenes/Main.unity")),
            "scene"
        );
        assert_eq!(
            packed_asset_kind(Path::new("Assets/Art/Icon.png")),
            "texture"
        );
        assert_eq!(
            packed_asset_kind(Path::new("Assets/Data/Config.asset")),
            "yaml"
        );
        assert_eq!(
            packed_asset_kind(Path::new("Assets/Data/Notes.txt")),
            "text"
        );
        assert_eq!(
            packed_asset_kind(Path::new("Assets/Shaders/UI.shader")),
            "shader"
        );
        assert_eq!(
            packed_asset_kind(Path::new("Assets/Certs/ca.crt")),
            "unknown"
        );
    }

    #[test]
    fn excluded_player_assemblies_filter_editor_and_test_runner() {
        assert!(is_excluded_player_assembly("nunit.framework.dll"));
        assert!(is_excluded_player_assembly("UnityEngine.TestRunner"));
        assert!(is_excluded_player_assembly("UnityEditor.TestRunner.dll"));
        assert!(is_excluded_player_assembly("MyPlugin.Editor.dll"));
        assert!(!is_excluded_player_assembly("Assembly-CSharp"));
        assert!(!is_excluded_player_assembly("Unity.TextMeshPro.dll"));
    }

    #[test]
    fn stage_addressables_stages_at_apk_root_with_zero_duplication_and_skips_meta() {
        let dir =
            std::env::temp_dir().join(format!("unbound_android_aa_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let aa_android = dir.join("Library/com.unity.addressables/aa/Android");
        fs::create_dir_all(&aa_android).unwrap();
        fs::write(aa_android.join("group_all.bundle"), b"bundle-bytes").unwrap();
        fs::write(aa_android.join("group_all.bundle.meta"), b"meta").unwrap();
        fs::write(
            dir.join("Library/com.unity.addressables/aa/settings.json"),
            b"{}",
        )
        .unwrap();

        let stage_dir = dir.join("stage");
        let assets_stage = stage_dir.join("assets");
        let unbound_assets = assets_stage.join("unbound");
        let mut packed_assets = Vec::new();
        let mut asset_index = Vec::new();
        let mut sync = SurgicalSync::open(&stage_dir, ".unbound-stage-manifest.json").unwrap();
        let count = stage_addressables_into_sync(
            &dir,
            &dir.join("Library/Unbound"),
            &mut sync,
            &mut packed_assets,
            &mut asset_index,
        )
        .unwrap();
        sync.commit(&[]).unwrap();

        assert_eq!(count, 2);
        assert!(assets_stage.join("aa/Android/group_all.bundle").is_file());
        assert!(
            !assets_stage
                .join("aa/Android/group_all.bundle.meta")
                .exists()
        );
        assert!(assets_stage.join("aa/settings.json").is_file());
        // Zero duplication under `assets/unbound/assets/Assets/StreamingAssets/`.
        assert!(
            !unbound_assets
                .join("assets/Assets/StreamingAssets/aa/Android/group_all.bundle")
                .exists()
        );
        assert!(
            !unbound_assets
                .join("assets/Assets/StreamingAssets/aa/settings.json")
                .exists()
        );
        // Manifest pack_path remains `assets/Assets/StreamingAssets/...` for runtime compatibility.
        assert!(packed_assets.contains(&"assets/Assets/StreamingAssets/aa/settings.json".into()));
        assert!(
            packed_assets
                .contains(&"assets/Assets/StreamingAssets/aa/Android/group_all.bundle".into())
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage_additional_android_streaming_assets_stages_at_apk_root_with_unbound_collision_guard() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_android_extra_sa_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let aa_src = dir.join("aa_src");
        fs::create_dir_all(&aa_src).unwrap();
        fs::write(aa_src.join("catalog.json"), b"{}").unwrap();
        fs::write(aa_src.join("bundle.bundle"), b"bundle-bytes").unwrap();
        let collision_src = dir.join("collision_src");
        fs::create_dir_all(&collision_src).unwrap();
        fs::write(collision_src.join("foo.bin"), b"collision-bytes").unwrap();
        fs::write(collision_src.join("manifest.json"), b"{\"user\":true}").unwrap();
        let dot_target_src = dir.join("dot_target_src");
        fs::create_dir_all(dot_target_src.join("unbound")).unwrap();
        fs::create_dir_all(dot_target_src.join("Audio")).unwrap();
        fs::write(
            dot_target_src.join("unbound/docs.udocpack"),
            b"user-udocpack",
        )
        .unwrap();
        fs::write(dot_target_src.join("Audio/Init.bnk"), b"BKHD-dot").unwrap();

        let stage_dir = dir.join("stage");
        let assets_stage = stage_dir.join("assets");
        let unbound_assets = assets_stage.join("unbound");
        let mut packed_assets = Vec::new();
        let mut asset_index = Vec::new();
        let entries = vec![
            crate::build_callbacks::AdditionalStreamingAsset {
                source_path: aa_src,
                target_relative_path: "aa".into(),
            },
            crate::build_callbacks::AdditionalStreamingAsset {
                source_path: collision_src,
                target_relative_path: "unbound".into(),
            },
            crate::build_callbacks::AdditionalStreamingAsset {
                source_path: dot_target_src,
                target_relative_path: ".".into(),
            },
        ];
        let mut sync = SurgicalSync::open(&stage_dir, ".unbound-stage-manifest.json").unwrap();
        let (count, replaced_aa) = stage_additional_android_streaming_assets_into_sync(
            &entries,
            &mut sync,
            &mut packed_assets,
            &mut asset_index,
        )
        .unwrap();
        assert!(!replaced_aa);
        // Engine files written at reserved `assets/unbound/` must never be clobbered.
        sync.add_bytes(
            "assets/unbound/manifest.json",
            b"{\"engine\":true}".to_vec(),
        )
        .unwrap();
        sync.add_bytes("assets/unbound/docs.udocpack", b"engine-udocpack".to_vec())
            .unwrap();
        sync.commit(&[]).unwrap();

        assert_eq!(count, 6);
        // Non-colliding StreamingAssets live at APK root `assets/<rel>` with zero duplication.
        assert!(assets_stage.join("aa/catalog.json").is_file());
        assert!(assets_stage.join("aa/bundle.bundle").is_file());
        assert_eq!(
            fs::read(assets_stage.join("Audio/Init.bnk")).unwrap(),
            b"BKHD-dot"
        );
        assert!(
            !unbound_assets
                .join("assets/Assets/StreamingAssets/aa/catalog.json")
                .exists()
        );
        assert!(
            !unbound_assets
                .join("assets/Assets/StreamingAssets/aa/bundle.bundle")
                .exists()
        );
        assert!(
            !unbound_assets
                .join("assets/Assets/StreamingAssets/Audio/Init.bnk")
                .exists()
        );
        // `unbound/`-colliding StreamingAssets (including via `target_relative_path: "."`) stay
        // under `assets/unbound/assets/Assets/StreamingAssets/` and never overwrite engine files.
        assert!(!assets_stage.join("unbound/foo.bin").exists());
        assert_eq!(
            fs::read(unbound_assets.join("assets/Assets/StreamingAssets/unbound/foo.bin")).unwrap(),
            b"collision-bytes"
        );
        assert_eq!(
            fs::read(unbound_assets.join("assets/Assets/StreamingAssets/unbound/manifest.json"))
                .unwrap(),
            b"{\"user\":true}"
        );
        assert_eq!(
            fs::read(unbound_assets.join("assets/Assets/StreamingAssets/unbound/docs.udocpack"))
                .unwrap(),
            b"user-udocpack"
        );
        assert_eq!(
            fs::read(unbound_assets.join("manifest.json")).unwrap(),
            b"{\"engine\":true}"
        );
        assert_eq!(
            fs::read(unbound_assets.join("docs.udocpack")).unwrap(),
            b"engine-udocpack"
        );
        // Manifest pack_paths never retain `.` segments.
        assert!(packed_assets.contains(&"assets/Assets/StreamingAssets/aa/catalog.json".into()));
        assert!(packed_assets.contains(&"assets/Assets/StreamingAssets/aa/bundle.bundle".into()));
        assert!(packed_assets.contains(&"assets/Assets/StreamingAssets/Audio/Init.bnk".into()));
        assert!(packed_assets.contains(&"assets/Assets/StreamingAssets/unbound/foo.bin".into()));
        assert!(
            packed_assets.contains(&"assets/Assets/StreamingAssets/unbound/docs.udocpack".into())
        );
        for p in &packed_assets {
            assert!(
                !p.split('/').any(|s| s == "." || s == ".." || s.is_empty()),
                "non-normal segment in manifest pack_path: {p}"
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn fresh_addressables_purges_stale_streaming_assets_aa_while_preserving_other_streaming_assets()
    {
        let dir = std::env::temp_dir().join(format!(
            "unbound_android_aa_purge_test_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&dir);

        // Pre-existing stale StreamingAssets/aa/ plus an unrelated StreamingAssets/Audio/Init.bnk.
        let stale_aa = dir.join("Assets/StreamingAssets/aa/Android");
        fs::create_dir_all(&stale_aa).unwrap();
        fs::write(dir.join("Assets/StreamingAssets/aa/settings.json"), b"old").unwrap();
        fs::write(stale_aa.join("stale_oldhash.bundle"), b"stale-bytes").unwrap();
        fs::create_dir_all(dir.join("Assets/StreamingAssets/Audio")).unwrap();
        let audio_bnk = dir.join("Assets/StreamingAssets/Audio/Init.bnk");
        fs::write(&audio_bnk, b"BKHD-keep").unwrap();

        let make_stale_index_entry = |rel: &str| PackedAssetEntry {
            guid: "00000000000000000000000000000001".into(),
            unity_path: format!("Assets/StreamingAssets/{rel}"),
            pack_path: format!("assets/Assets/StreamingAssets/{rel}"),
            kind: "binary".into(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        };

        // Case 1: Fresh Addressables arrive via BuildPlayerProcessor AdditionalStreamingAsset.
        let fresh_callback_aa = dir.join("callback_aa");
        fs::create_dir_all(fresh_callback_aa.join("Android")).unwrap();
        fs::write(fresh_callback_aa.join("settings.json"), b"fresh-cb").unwrap();
        fs::write(
            fresh_callback_aa.join("Android/fresh_newhash.bundle"),
            b"fresh-cb-bundle",
        )
        .unwrap();

        let stage1 = dir.join("stage1");
        let mut sync1 = SurgicalSync::open(&stage1, ".unbound-stage-manifest.json").unwrap();
        sync1
            .add_file(
                "assets/aa/settings.json",
                &dir.join("Assets/StreamingAssets/aa/settings.json"),
            )
            .unwrap();
        sync1
            .add_file(
                "assets/aa/Android/stale_oldhash.bundle",
                &stale_aa.join("stale_oldhash.bundle"),
            )
            .unwrap();
        sync1.add_file("assets/Audio/Init.bnk", &audio_bnk).unwrap();
        let mut packed1 = vec![
            "assets/Assets/StreamingAssets/aa/settings.json".to_string(),
            "assets/Assets/StreamingAssets/aa/Android/stale_oldhash.bundle".to_string(),
            "assets/Assets/StreamingAssets/Audio/Init.bnk".to_string(),
        ];
        let mut index1 = vec![
            make_stale_index_entry("aa/Android/stale_oldhash.bundle"),
            make_stale_index_entry("Audio/Init.bnk"),
        ];

        let (count1, replaced1) = stage_additional_android_streaming_assets_into_sync(
            &[crate::build_callbacks::AdditionalStreamingAsset {
                source_path: fresh_callback_aa,
                target_relative_path: "aa".into(),
            }],
            &mut sync1,
            &mut packed1,
            &mut index1,
        )
        .unwrap();
        sync1.commit(&[]).unwrap();

        assert_eq!(count1, 2);
        assert!(replaced1);
        assert_eq!(
            fs::read(stage1.join("assets/aa/settings.json")).unwrap(),
            b"fresh-cb"
        );
        assert!(
            stage1
                .join("assets/aa/Android/fresh_newhash.bundle")
                .is_file()
        );
        assert!(
            !stage1
                .join("assets/aa/Android/stale_oldhash.bundle")
                .exists(),
            "stale orphan bundle from Assets/StreamingAssets/aa must be purged"
        );
        assert_eq!(
            fs::read(stage1.join("assets/Audio/Init.bnk")).unwrap(),
            b"BKHD-keep"
        );
        assert!(!packed1.iter().any(|p| p.contains("stale_oldhash.bundle")));
        assert!(packed1.iter().any(|p| p.contains("fresh_newhash.bundle")));
        assert!(packed1.iter().any(|p| p.ends_with("Audio/Init.bnk")));
        assert_eq!(index1.len(), 1);
        assert!(index1[0].pack_path.ends_with("Audio/Init.bnk"));

        // Case 2: Fresh Addressables live in Library/com.unity.addressables/aa/Android/.
        let lib_aa = dir.join("Library/Unbound/Library/com.unity.addressables/aa/Android");
        fs::create_dir_all(lib_aa.join("Android")).unwrap();
        fs::write(lib_aa.join("settings.json"), b"fresh-lib").unwrap();
        fs::write(
            lib_aa.join("Android/lib_newhash.bundle"),
            b"fresh-lib-bundle",
        )
        .unwrap();

        let stage2 = dir.join("stage2");
        let mut sync2 = SurgicalSync::open(&stage2, ".unbound-stage-manifest.json").unwrap();
        sync2
            .add_file(
                "assets/aa/settings.json",
                &dir.join("Assets/StreamingAssets/aa/settings.json"),
            )
            .unwrap();
        sync2
            .add_file(
                "assets/aa/Android/stale_oldhash.bundle",
                &stale_aa.join("stale_oldhash.bundle"),
            )
            .unwrap();
        sync2.add_file("assets/Audio/Init.bnk", &audio_bnk).unwrap();
        let mut packed2 = vec![
            "assets/Assets/StreamingAssets/aa/settings.json".to_string(),
            "assets/Assets/StreamingAssets/aa/Android/stale_oldhash.bundle".to_string(),
            "assets/Assets/StreamingAssets/Audio/Init.bnk".to_string(),
        ];
        let mut index2 = vec![
            make_stale_index_entry("aa/Android/stale_oldhash.bundle"),
            make_stale_index_entry("Audio/Init.bnk"),
        ];

        let count2 = stage_addressables_into_sync(
            &dir,
            &dir.join("Library/Unbound"),
            &mut sync2,
            &mut packed2,
            &mut index2,
        )
        .unwrap();
        sync2.commit(&[]).unwrap();

        assert_eq!(count2, 2);
        assert_eq!(
            fs::read(stage2.join("assets/aa/settings.json")).unwrap(),
            b"fresh-lib"
        );
        assert!(
            stage2
                .join("assets/aa/Android/lib_newhash.bundle")
                .is_file()
        );
        assert!(
            !stage2
                .join("assets/aa/Android/stale_oldhash.bundle")
                .exists(),
            "stale orphan bundle must be purged when staging Library Addressables"
        );
        assert_eq!(
            fs::read(stage2.join("assets/Audio/Init.bnk")).unwrap(),
            b"BKHD-keep"
        );
        assert!(!packed2.iter().any(|p| p.contains("stale_oldhash.bundle")));
        assert!(packed2.iter().any(|p| p.contains("lib_newhash.bundle")));
        assert_eq!(index2.len(), 1);
        assert!(index2[0].pack_path.ends_with("Audio/Init.bnk"));

        // Case 3 (control): Another platform's Library/com.unity.addressables/aa/iOS/ (no Android
        // or root settings.json) must NOT purge or override valid Assets/StreamingAssets/aa/.
        let dir3 = std::env::temp_dir().join(format!(
            "unbound_android_aa_other_platform_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir3);
        let sa_aa3 = dir3.join("Assets/StreamingAssets/aa/Android");
        fs::create_dir_all(&sa_aa3).unwrap();
        fs::write(
            dir3.join("Assets/StreamingAssets/aa/settings.json"),
            b"sa-android",
        )
        .unwrap();
        fs::write(sa_aa3.join("valid_android.bundle"), b"valid-android").unwrap();
        let ios_lib_aa = dir3.join("Library/com.unity.addressables/aa/iOS");
        fs::create_dir_all(&ios_lib_aa).unwrap();
        fs::write(ios_lib_aa.join("settings.json"), b"ios-only").unwrap();
        fs::write(ios_lib_aa.join("ios_only.bundle"), b"ios-bytes").unwrap();

        let stage3 = dir3.join("stage3");
        let mut sync3 = SurgicalSync::open(&stage3, ".unbound-stage-manifest.json").unwrap();
        sync3
            .add_file(
                "assets/aa/settings.json",
                &dir3.join("Assets/StreamingAssets/aa/settings.json"),
            )
            .unwrap();
        sync3
            .add_file(
                "assets/aa/Android/valid_android.bundle",
                &sa_aa3.join("valid_android.bundle"),
            )
            .unwrap();
        let mut packed3 = vec![
            "assets/Assets/StreamingAssets/aa/settings.json".to_string(),
            "assets/Assets/StreamingAssets/aa/Android/valid_android.bundle".to_string(),
        ];
        let mut index3 = vec![make_stale_index_entry("aa/Android/valid_android.bundle")];

        let count3 = stage_addressables_into_sync(
            &dir3,
            &dir3.join("Library/Unbound"),
            &mut sync3,
            &mut packed3,
            &mut index3,
        )
        .unwrap();
        sync3.commit(&[]).unwrap();

        assert_eq!(count3, 2);
        assert_eq!(
            fs::read(stage3.join("assets/aa/settings.json")).unwrap(),
            b"sa-android"
        );
        assert!(
            stage3
                .join("assets/aa/Android/valid_android.bundle")
                .is_file()
        );
        assert!(!stage3.join("assets/aa/iOS/ios_only.bundle").exists());
        assert_eq!(index3.len(), 1);
        let _ = fs::remove_dir_all(&dir3);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn streaming_assets_apk_root_layout_zero_duplication_and_collision_guard() {
        // Regular StreamingAssets map directly to APK root `assets/<rel>`.
        assert_eq!(
            android_stage_rel_for_pack_path("assets/Assets/StreamingAssets/Audio/Init.bnk"),
            "assets/Audio/Init.bnk"
        );
        assert_eq!(
            android_stage_rel_for_pack_path("assets/Assets/StreamingAssets/aa/settings.json"),
            "assets/aa/settings.json"
        );
        assert_eq!(
            android_stage_rel_for_pack_path("assets/Assets/StreamingAssets/config.json"),
            "assets/config.json"
        );
        // Case-insensitive first-segment `unbound` collisions, backslashes, `.` prefixes, leading
        // slashes, and `..` traversal stay under `assets/unbound/...`.
        for guarded in [
            "assets/Assets/StreamingAssets/unbound/foo.bin",
            "assets/Assets/StreamingAssets/Unbound/foo.bin",
            "assets/Assets/StreamingAssets/UNBOUND/manifest.json",
            "assets/Assets/StreamingAssets/unbound",
            "assets/Assets/StreamingAssets/unbound\\foo.bin",
            "assets/Assets/StreamingAssets/./unbound/foo.bin",
            "assets/Assets/StreamingAssets////unbound/foo.bin",
            "assets/Assets/StreamingAssets/../unbound/manifest.json",
            "assets/Assets/StreamingAssets/sub/../unbound/manifest.json",
            "assets/Assets/StreamingAssets/.",
        ] {
            assert_eq!(
                android_stage_rel_for_pack_path(guarded),
                format!("assets/unbound/{guarded}"),
                "expected collision/traversal guard for {guarded}"
            );
        }
        // Nested `unbound` segment after another top-level folder does NOT collide with `assets/unbound/`.
        assert_eq!(
            android_stage_rel_for_pack_path("assets/Assets/StreamingAssets/data/unbound/file.bin"),
            "assets/data/unbound/file.bin"
        );
        // Non-StreamingAssets stay under `assets/unbound/...`.
        assert_eq!(
            android_stage_rel_for_pack_path("assets/Assets/Textures/hero.utex"),
            "assets/unbound/assets/Assets/Textures/hero.utex"
        );
        assert_eq!(
            android_stage_rel_for_pack_path("ProjectSettings/TagManager.asset"),
            "assets/unbound/ProjectSettings/TagManager.asset"
        );

        // End-to-end direct APK zip packaging check: `Audio/Init.bnk` and `aa/settings.json`
        // appear at APK root `assets/` with zero duplicates under `assets/unbound/assets/Assets/StreamingAssets/`,
        // while `unbound/foo.bin` stays under `assets/unbound/assets/Assets/StreamingAssets/unbound/foo.bin`
        // and `assets/unbound/manifest.json` is preserved intact.
        let dir = std::env::temp_dir().join(format!(
            "unbound_android_sa_apk_root_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let stage_dir = dir.join("stage");
        let src_dir = dir.join("src");
        fs::create_dir_all(&src_dir).unwrap();
        let init_bnk = src_dir.join("Init.bnk");
        let settings_json = src_dir.join("settings.json");
        let collision_bin = src_dir.join("foo.bin");
        let tex_utex = src_dir.join("hero.utex");
        fs::write(&init_bnk, b"BKHD-init-bank").unwrap();
        fs::write(&settings_json, b"{\"aa\":1}").unwrap();
        fs::write(&collision_bin, b"collision-payload").unwrap();
        fs::write(&tex_utex, b"UTEX-bytes").unwrap();

        let staged_asset_sources: BTreeMap<String, PathBuf> = BTreeMap::from([
            (
                "assets/Assets/StreamingAssets/Audio/Init.bnk".to_string(),
                init_bnk,
            ),
            (
                "assets/Assets/StreamingAssets/aa/settings.json".to_string(),
                settings_json,
            ),
            (
                "assets/Assets/StreamingAssets/unbound/foo.bin".to_string(),
                collision_bin,
            ),
            ("assets/Assets/Textures/hero.utex".to_string(), tex_utex),
        ]);

        let mut sync = SurgicalSync::open(&stage_dir, ".unbound-stage-manifest.json").unwrap();
        for (pack_rel, src_path) in &staged_asset_sources {
            let stage_rel = android_stage_rel_for_pack_path(pack_rel);
            sync.add_file(&stage_rel, src_path).unwrap();
        }
        sync.resolve_hashes().unwrap();
        let hash_before = sync.planned_tree_hash("assets/", Some("assets/unbound/manifest.json"));
        sync.add_bytes(
            "assets/unbound/manifest.json",
            b"{\"format_version\":4}".to_vec(),
        )
        .unwrap();
        let (_stats, stage_manifest) = sync.commit(&[]).unwrap();

        // Build a minimal base_apk + dex_dir + lib_stage and run `package_apk_incremental`.
        let base_apk = dir.join("base.apk");
        {
            let mut z = zip::ZipWriter::new(File::create(&base_apk).unwrap());
            z.start_file(
                "AndroidManifest.xml",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            std::io::Write::write_all(&mut z, b"manifest-bin").unwrap();
            z.finish().unwrap();
        }
        let dex_dir = dir.join("dex");
        let lib_stage = stage_dir.join("lib");
        fs::create_dir_all(&dex_dir).unwrap();
        fs::create_dir_all(&lib_stage).unwrap();
        fs::write(dex_dir.join("classes.dex"), b"dex").unwrap();

        let out_apk = dir.join("out.apk");
        android_incremental::package_apk_incremental(
            &base_apk,
            &dex_dir,
            &lib_stage,
            &stage_dir.join("assets"),
            &out_apk,
            &dir.join("prev.apk"),
            &dir.join("prev.json"),
            &stage_manifest.files,
        )
        .unwrap();

        let mut apk_zip = ZipArchive::new(File::open(&out_apk).unwrap()).unwrap();
        let mut names = BTreeSet::new();
        for i in 0..apk_zip.len() {
            names.insert(apk_zip.by_index(i).unwrap().name().unwrap().to_string());
        }
        assert!(names.contains("assets/Audio/Init.bnk"), "{names:?}");
        assert!(names.contains("assets/aa/settings.json"), "{names:?}");
        assert!(
            !names.contains("assets/unbound/assets/Assets/StreamingAssets/Audio/Init.bnk"),
            "duplicate Audio/Init.bnk must not exist under assets/unbound/"
        );
        assert!(
            !names.contains("assets/unbound/assets/Assets/StreamingAssets/aa/settings.json"),
            "duplicate aa/settings.json must not exist under assets/unbound/"
        );
        assert!(
            names.contains("assets/unbound/assets/Assets/StreamingAssets/unbound/foo.bin"),
            "colliding StreamingAssets/unbound/ entry must stay under assets/unbound/"
        );
        assert!(!names.contains("assets/unbound/foo.bin"));
        assert!(names.contains("assets/unbound/manifest.json"));
        assert!(names.contains("assets/unbound/assets/Assets/Textures/hero.utex"));

        // Verify `planned_tree_hash("assets/", ...)` changes when a root StreamingAsset changes.
        let mut sync2 = SurgicalSync::open(&stage_dir, ".unbound-stage-manifest.json").unwrap();
        sync2
            .add_bytes("assets/Audio/Init.bnk", b"BKHD-init-bank-v2".to_vec())
            .unwrap();
        sync2
            .add_bytes("assets/aa/settings.json", b"{\"aa\":1}".to_vec())
            .unwrap();
        sync2
            .add_bytes(
                "assets/unbound/assets/Assets/StreamingAssets/unbound/foo.bin",
                b"collision-payload".to_vec(),
            )
            .unwrap();
        sync2
            .add_bytes(
                "assets/unbound/assets/Assets/Textures/hero.utex",
                b"UTEX-bytes".to_vec(),
            )
            .unwrap();
        sync2.resolve_hashes().unwrap();
        let hash_after = sync2.planned_tree_hash("assets/", Some("assets/unbound/manifest.json"));
        assert_ne!(hash_before, hash_after);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn texture_meta_uncompressed_reads_real_unity_platform_settings() {
        let dir =
            std::env::temp_dir().join(format!("unbound_android_tex_meta_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let p_default_uncompressed = dir.join("a.png");
        fs::write(
            format!("{}.meta", p_default_uncompressed.display()),
            "fileFormatVersion: 2\nguid: 00000000000000000000000000000001\nTextureImporter:\n  serializedVersion: 12\n  platformSettings:\n  - serializedVersion: 3\n    buildTarget: DefaultTexturePlatform\n    textureCompression: 0\n",
        )
        .unwrap();
        assert!(texture_meta_compression_flags(&p_default_uncompressed).0);

        let p_android_rgba32 = dir.join("b.png");
        fs::write(
            format!("{}.meta", p_android_rgba32.display()),
            "fileFormatVersion: 2\nguid: 00000000000000000000000000000002\nTextureImporter:\n  serializedVersion: 12\n  platformSettings:\n  - serializedVersion: 3\n    buildTarget: DefaultTexturePlatform\n    textureCompression: 1\n  - serializedVersion: 3\n    buildTarget: Android\n    overridden: 1\n    textureFormat: 4\n    textureCompression: 1\n",
        )
        .unwrap();
        assert!(texture_meta_compression_flags(&p_android_rgba32).0);

        let p_android_compressed = dir.join("c.png");
        fs::write(
            format!("{}.meta", p_android_compressed.display()),
            "fileFormatVersion: 2\nguid: 00000000000000000000000000000003\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  platformSettings:\n  - serializedVersion: 3\n    buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n  - serializedVersion: 3\n    buildTarget: Android\n    overridden: 1\n    maxTextureSize: 512\n    textureFormat: 47\n    textureCompression: 1\n",
        )
        .unwrap();
        let (uncompressed, _dilate, max_size) =
            texture_meta_compression_flags(&p_android_compressed);
        assert!(!uncompressed);
        assert_eq!(max_size, Some(512));

        // Sprite textures also honor Android `maxTextureSize` downscaling (matching
        // `ANDROID_TEXTURE_META_POLICY.scale_sprites_to_imported_dims = true`).
        let p_android_sprite = dir.join("sprite.png");
        fs::write(
            format!("{}.meta", p_android_sprite.display()),
            "fileFormatVersion: 2\nguid: 00000000000000000000000000000004\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  alphaIsTransparency: 1\n  platformSettings:\n  - serializedVersion: 3\n    buildTarget: Android\n    overridden: 1\n    maxTextureSize: 512\n    textureCompression: 1\n",
        )
        .unwrap();
        let (sprite_uncompressed, sprite_dilate, sprite_max_size) =
            texture_meta_compression_flags(&p_android_sprite);
        assert!(!sprite_uncompressed);
        assert!(sprite_dilate);
        assert_eq!(sprite_max_size, Some(512));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn compress_android_textures_handles_headerless_tga_and_downscales_non_sprite() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_android_tga_compress_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let assets = dir.join("Assets");
        let settings = dir.join("ProjectSettings");
        let packages = dir.join("Packages");
        fs::create_dir_all(&assets).unwrap();
        fs::create_dir_all(&settings).unwrap();
        fs::create_dir_all(&packages).unwrap();
        fs::write(
            settings.join("ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(packages.join("manifest.json"), r#"{"dependencies":{}}"#).unwrap();

        // Build an uncompressed 64x64 32-bit BGRA TGA (headerless, no magic bytes) with a
        // solid bright-red left half and transparent-black right half.
        let (w, h) = (64u16, 64u16);
        let mut tga = vec![0u8; 18 + (w as usize) * (h as usize) * 4];
        tga[2] = 2; // uncompressed true-color
        tga[12..14].copy_from_slice(&w.to_le_bytes());
        tga[14..16].copy_from_slice(&h.to_le_bytes());
        tga[16] = 32; // 32 bpp BGRA
        tga[17] = 0x28; // top-left origin, 8 alpha bits
        for y in 0..h as usize {
            for x in 0..w as usize {
                let off = 18 + (y * w as usize + x) * 4;
                if x < 32 {
                    tga[off] = 0; // B
                    tga[off + 1] = 0; // G
                    tga[off + 2] = 255; // R
                    tga[off + 3] = 255; // A
                }
            }
        }
        let tga_path = assets.join("Hero.tga");
        fs::write(&tga_path, &tga).unwrap();
        fs::write(
            format!("{}.meta", tga_path.display()),
            "fileFormatVersion: 2\nguid: 00000000000000000000000000000009\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  alphaIsTransparency: 1\n  platformSettings:\n  - serializedVersion: 3\n    buildTarget: Android\n    overridden: 1\n    maxTextureSize: 32\n    textureCompression: 1\n",
        )
        .unwrap();

        let project = Project::open(&dir).unwrap();
        let unbound_assets = dir.join("stage/assets/unbound");
        let staged_tga = unbound_assets.join("assets/Assets/Hero.tga");
        fs::create_dir_all(staged_tga.parent().unwrap()).unwrap();
        fs::copy(&tga_path, &staged_tga).unwrap();

        let mut packed_assets = vec!["assets/Assets/Hero.tga".to_string()];
        let mut asset_index = vec![PackedAssetEntry {
            guid: "00000000000000000000000000000009".to_string(),
            unity_path: "Assets/Hero.tga".to_string(),
            pack_path: "assets/Assets/Hero.tga".to_string(),
            kind: "texture".to_string(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        }];

        compress_android_textures(
            &project,
            &unbound_assets,
            &mut packed_assets,
            &mut asset_index,
            AndroidTextureCompression::Astc4x4,
        )
        .unwrap();

        assert_eq!(asset_index[0].pack_path, "assets/Assets/Hero.tga.utex");
        assert_eq!(packed_assets, vec!["assets/Assets/Hero.tga.utex"]);
        let utex_bytes = fs::read(unbound_assets.join("assets/Assets/Hero.tga.utex")).unwrap();
        let parsed = unbound_bundle::utex::decode(&utex_bytes).unwrap();
        assert_eq!((parsed.width, parsed.height), (32, 32));
        assert_eq!(parsed.format, unbound_bundle::utex::UtexFormat::Astc4x4);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn compress_android_textures_decodes_psd_and_exr_including_small_and_uncompressed() {
        fn build_rgba_psd(w: u32, h: u32, rgba_top_down: &[u8]) -> Vec<u8> {
            let mut psd = Vec::new();
            psd.extend_from_slice(b"8BPS");
            psd.extend_from_slice(&1u16.to_be_bytes()); // version 1
            psd.extend_from_slice(&[0u8; 6]); // reserved
            psd.extend_from_slice(&4u16.to_be_bytes()); // 4 channels (RGBA)
            psd.extend_from_slice(&h.to_be_bytes());
            psd.extend_from_slice(&w.to_be_bytes());
            psd.extend_from_slice(&8u16.to_be_bytes()); // 8-bit depth
            psd.extend_from_slice(&3u16.to_be_bytes()); // RGB mode
            psd.extend_from_slice(&0u32.to_be_bytes()); // color mode data len
            psd.extend_from_slice(&0u32.to_be_bytes()); // image resources len
            psd.extend_from_slice(&0u32.to_be_bytes()); // layer/mask info len
            psd.extend_from_slice(&0u16.to_be_bytes()); // raw (uncompressed) image data
            for ch in 0..4 {
                for px in rgba_top_down.chunks_exact(4) {
                    psd.push(px[ch]);
                }
            }
            psd
        }

        let dir = std::env::temp_dir().join(format!(
            "unbound_android_psd_exr_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let assets = dir.join("Assets");
        let settings = dir.join("ProjectSettings");
        let packages = dir.join("Packages");
        fs::create_dir_all(&assets).unwrap();
        fs::create_dir_all(&settings).unwrap();
        fs::create_dir_all(&packages).unwrap();
        fs::write(
            settings.join("ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        // Linear color space (m_ActiveColorSpace: 1) preserves unclamped linear HDR EXR radiance.
        fs::write(
            settings.join("ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  m_ActiveColorSpace: 1\n",
        )
        .unwrap();
        fs::write(packages.join("manifest.json"), r#"{"dependencies":{}}"#).unwrap();

        // 1) 32x32 RGBA PSD (eligible for ETC2 block compression).
        let mut big_pixels = vec![0u8; 32 * 32 * 4];
        for px in big_pixels.chunks_exact_mut(4) {
            px.copy_from_slice(&[30, 144, 255, 180]);
        }
        let big_psd = assets.join("Gradient.psd");
        fs::write(&big_psd, build_rgba_psd(32, 32, &big_pixels)).unwrap();
        fs::write(
            format!("{}.meta", big_psd.display()),
            "fileFormatVersion: 2\nguid: 00000000000000000000000000000011\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  alphaIsTransparency: 1\n",
        )
        .unwrap();

        // 2) 16x4 ramp PSD (height < 16 -> must still be decoded to UtexFormat::Rgba8).
        let mut ramp_pixels = vec![0u8; 16 * 4 * 4];
        for px in ramp_pixels.chunks_exact_mut(4) {
            px.copy_from_slice(&[200, 100, 50, 255]);
        }
        let ramp_psd = assets.join("Ramp.psd");
        fs::write(&ramp_psd, build_rgba_psd(16, 4, &ramp_pixels)).unwrap();
        fs::write(
            format!("{}.meta", ramp_psd.display()),
            "fileFormatVersion: 2\nguid: 00000000000000000000000000000012\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n",
        )
        .unwrap();

        // 3) 16x16 opaque HDR EXR (must preserve HDR radiance > 1.0 as UtexFormat::Rgba16F).
        let exr_pixels: Vec<f32> = [3.5f32, 0.25, 2.25, 1.0].repeat(16 * 16);
        let exr_bytes =
            unbound_assets::image_io::encode_rgba_f32(16, 16, &exr_pixels, false).unwrap();
        let exr_path = assets.join("Probe.exr");
        fs::write(&exr_path, &exr_bytes).unwrap();
        fs::write(
            format!("{}.meta", exr_path.display()),
            "fileFormatVersion: 2\nguid: 00000000000000000000000000000013\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n",
        )
        .unwrap();

        let project = Project::open(&dir).unwrap();
        let unbound_assets = dir.join("stage/assets/unbound");
        for name in ["Gradient.psd", "Ramp.psd", "Probe.exr"] {
            let dst = unbound_assets.join("assets/Assets").join(name);
            fs::create_dir_all(dst.parent().unwrap()).unwrap();
            fs::copy(assets.join(name), &dst).unwrap();
        }

        let mut packed_assets = vec![
            "assets/Assets/Gradient.psd".to_string(),
            "assets/Assets/Ramp.psd".to_string(),
            "assets/Assets/Probe.exr".to_string(),
        ];
        let mut asset_index = vec![
            PackedAssetEntry {
                guid: "00000000000000000000000000000011".to_string(),
                unity_path: "Assets/Gradient.psd".to_string(),
                pack_path: "assets/Assets/Gradient.psd".to_string(),
                kind: "texture".to_string(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            },
            PackedAssetEntry {
                guid: "00000000000000000000000000000012".to_string(),
                unity_path: "Assets/Ramp.psd".to_string(),
                pack_path: "assets/Assets/Ramp.psd".to_string(),
                kind: "texture".to_string(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            },
            PackedAssetEntry {
                guid: "00000000000000000000000000000013".to_string(),
                unity_path: "Assets/Probe.exr".to_string(),
                pack_path: "assets/Assets/Probe.exr".to_string(),
                kind: "texture".to_string(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            },
        ];

        compress_android_textures(
            &project,
            &unbound_assets,
            &mut packed_assets,
            &mut asset_index,
            AndroidTextureCompression::Etc2,
        )
        .unwrap();

        assert_eq!(asset_index[0].pack_path, "assets/Assets/Gradient.psd.utex");
        assert_eq!(asset_index[1].pack_path, "assets/Assets/Ramp.psd.utex");
        assert_eq!(asset_index[2].pack_path, "assets/Assets/Probe.exr.utex");

        let g = unbound_bundle::utex::decode(
            &fs::read(unbound_assets.join("assets/Assets/Gradient.psd.utex")).unwrap(),
        )
        .unwrap();
        assert_eq!((g.width, g.height), (32, 32));
        assert_eq!(g.format, unbound_bundle::utex::UtexFormat::Etc2Rgba8);

        let r = unbound_bundle::utex::decode(
            &fs::read(unbound_assets.join("assets/Assets/Ramp.psd.utex")).unwrap(),
        )
        .unwrap();
        assert_eq!((r.width, r.height), (16, 4));
        assert_eq!(r.format, unbound_bundle::utex::UtexFormat::Rgba8);
        assert_eq!(&r.blocks()[0..4], &[200, 100, 50, 255]);

        let e = unbound_bundle::utex::decode(
            &fs::read(unbound_assets.join("assets/Assets/Probe.exr.utex")).unwrap(),
        )
        .unwrap();
        assert_eq!((e.width, e.height), (16, 16));
        assert_eq!(e.format, unbound_bundle::utex::UtexFormat::Rgba16F);
        assert!(!e.srgb);
        let e_hdr =
            unbound_bundle::utex::decode_to_rgba32f(e.format, e.width, e.height, e.blocks())
                .unwrap();
        let er = f32::from_le_bytes(e_hdr[0..4].try_into().unwrap());
        let eb = f32::from_le_bytes(e_hdr[8..12].try_into().unwrap());
        assert!((er - 3.5).abs() < 1e-2, "EXR HDR red={er} should stay ~3.5");
        assert!(
            (eb - 2.25).abs() < 1e-2,
            "EXR HDR blue={eb} should stay ~2.25"
        );

        // Control: AndroidTextureCompression::None still host-decodes PSD (including misnamed
        // .png with 8BPS magic) and EXR (preserving unclamped HDR Rgba16F).
        let misnamed_psd = assets.join("Misnamed.png");
        fs::write(&misnamed_psd, build_rgba_psd(16, 4, &ramp_pixels)).unwrap();
        let exr_alpha_pixels: Vec<f32> = [2.5f32, 0.25, 4.75, 0.5].repeat(8 * 8);
        let exr_alpha_bytes =
            unbound_assets::image_io::encode_rgba_f32(8, 8, &exr_alpha_pixels, false).unwrap();
        let exr_srgb = assets.join("ProbeSrgb.exr");
        let exr_linear = assets.join("ProbeLinear.exr");
        fs::write(&exr_srgb, &exr_alpha_bytes).unwrap();
        fs::write(&exr_linear, &exr_alpha_bytes).unwrap();

        let stage_none = dir.join("stage-none/assets/unbound");
        for (src, name) in [
            (&big_psd, "Gradient.psd"),
            (&misnamed_psd, "Misnamed.png"),
            (&exr_srgb, "ProbeSrgb.exr"),
            (&exr_linear, "ProbeLinear.exr"),
        ] {
            let dst = stage_none.join("assets/Assets").join(name);
            fs::create_dir_all(dst.parent().unwrap()).unwrap();
            fs::copy(src, &dst).unwrap();
        }
        let mut packed_none = vec![
            "assets/Assets/Gradient.psd".to_string(),
            "assets/Assets/Misnamed.png".to_string(),
            "assets/Assets/ProbeSrgb.exr".to_string(),
            "assets/Assets/ProbeLinear.exr".to_string(),
        ];
        let mut index_none = vec![
            PackedAssetEntry {
                guid: "00000000000000000000000000000011".to_string(),
                unity_path: "Assets/Gradient.psd".to_string(),
                pack_path: "assets/Assets/Gradient.psd".to_string(),
                kind: "texture".to_string(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            },
            PackedAssetEntry {
                guid: "00000000000000000000000000000014".to_string(),
                unity_path: "Assets/Misnamed.png".to_string(),
                pack_path: "assets/Assets/Misnamed.png".to_string(),
                kind: "texture".to_string(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            },
            PackedAssetEntry {
                guid: "00000000000000000000000000000015".to_string(),
                unity_path: "Assets/ProbeSrgb.exr".to_string(),
                pack_path: "assets/Assets/ProbeSrgb.exr".to_string(),
                kind: "texture".to_string(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: Some(PackedTextureMeta {
                    srgb: true,
                    filter_mode: 1,
                    wrap_u: 0,
                    wrap_v: 0,
                    wrap_w: 0,
                    aniso_level: 1,
                    readable: false,
                    alpha_is_transparency: false,
                    is_cubemap: false,
                    mipmaps: false,
                    usage_mode: 0,
                    ignore_mipmap_limit: false,
                    sprites: Vec::new(),
                    secondary_textures: Vec::new(),
                }),
                audio: None,
            },
            PackedAssetEntry {
                guid: "00000000000000000000000000000016".to_string(),
                unity_path: "Assets/ProbeLinear.exr".to_string(),
                pack_path: "assets/Assets/ProbeLinear.exr".to_string(),
                kind: "texture".to_string(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: Some(PackedTextureMeta {
                    srgb: false,
                    filter_mode: 1,
                    wrap_u: 0,
                    wrap_v: 0,
                    wrap_w: 0,
                    aniso_level: 1,
                    readable: false,
                    alpha_is_transparency: false,
                    is_cubemap: false,
                    mipmaps: false,
                    usage_mode: 0,
                    ignore_mipmap_limit: false,
                    sprites: Vec::new(),
                    secondary_textures: Vec::new(),
                }),
                audio: None,
            },
        ];
        compress_android_textures(
            &project,
            &stage_none,
            &mut packed_none,
            &mut index_none,
            AndroidTextureCompression::None,
        )
        .unwrap();
        assert_eq!(index_none[0].pack_path, "assets/Assets/Gradient.psd.utex");
        let g_none = unbound_bundle::utex::decode(
            &fs::read(stage_none.join("assets/Assets/Gradient.psd.utex")).unwrap(),
        )
        .unwrap();
        assert_eq!(g_none.format, unbound_bundle::utex::UtexFormat::Rgba8);

        assert_eq!(index_none[1].pack_path, "assets/Assets/Misnamed.png.utex");
        let m_none = unbound_bundle::utex::decode(
            &fs::read(stage_none.join("assets/Assets/Misnamed.png.utex")).unwrap(),
        )
        .unwrap();
        assert_eq!(m_none.format, unbound_bundle::utex::UtexFormat::Rgba8);
        assert_eq!(&m_none.blocks()[0..4], &[200, 100, 50, 255]);

        // HDR EXR preserves unclamped float16 radiance (> 1.0) and stays linear (srgb == false).
        assert_eq!(index_none[2].pack_path, "assets/Assets/ProbeSrgb.exr.utex");
        let s_none = unbound_bundle::utex::decode(
            &fs::read(stage_none.join("assets/Assets/ProbeSrgb.exr.utex")).unwrap(),
        )
        .unwrap();
        assert!(!s_none.srgb);
        assert_eq!(s_none.format, unbound_bundle::utex::UtexFormat::Rgba16F);
        let s_hdr = unbound_bundle::utex::decode_to_rgba32f(
            s_none.format,
            s_none.width,
            s_none.height,
            s_none.blocks(),
        )
        .unwrap();
        assert!((f32::from_le_bytes(s_hdr[0..4].try_into().unwrap()) - 2.5).abs() < 1e-2);
        assert!((f32::from_le_bytes(s_hdr[8..12].try_into().unwrap()) - 4.75).abs() < 1e-2);

        assert_eq!(
            index_none[3].pack_path,
            "assets/Assets/ProbeLinear.exr.utex"
        );
        let l_none = unbound_bundle::utex::decode(
            &fs::read(stage_none.join("assets/Assets/ProbeLinear.exr.utex")).unwrap(),
        )
        .unwrap();
        assert!(!l_none.srgb);
        assert_eq!(l_none.format, unbound_bundle::utex::UtexFormat::Rgba16F);
        let l_hdr = unbound_bundle::utex::decode_to_rgba32f(
            l_none.format,
            l_none.width,
            l_none.height,
            l_none.blocks(),
        )
        .unwrap();
        assert!((f32::from_le_bytes(l_hdr[0..4].try_into().unwrap()) - 2.5).abs() < 1e-2);
        assert!((f32::from_le_bytes(l_hdr[12..16].try_into().unwrap()) - 0.5).abs() < 1e-2);

        // Control: switching ProjectSettings.asset to Gamma color space (m_ActiveColorSpace: 0)
        // must invalidate the android-tex-cache entry and gamma-encode 2D HDR EXR radiance
        // (matching Unity 6000.0's TextureImporter and desktop .utex baking).
        fs::write(
            settings.join("ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  m_ActiveColorSpace: 0\n",
        )
        .unwrap();
        let project_gamma = Project::open(&dir).unwrap();
        let stage_gamma = dir.join("stage-gamma/assets/unbound");
        let dst_gamma = stage_gamma.join("assets/Assets/Probe.exr");
        fs::create_dir_all(dst_gamma.parent().unwrap()).unwrap();
        fs::copy(&exr_path, &dst_gamma).unwrap();
        let mut packed_gamma = vec!["assets/Assets/Probe.exr".to_string()];
        let mut index_gamma = vec![PackedAssetEntry {
            guid: "00000000000000000000000000000013".to_string(),
            unity_path: "Assets/Probe.exr".to_string(),
            pack_path: "assets/Assets/Probe.exr".to_string(),
            kind: "texture".to_string(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        }];
        compress_android_textures(
            &project_gamma,
            &stage_gamma,
            &mut packed_gamma,
            &mut index_gamma,
            AndroidTextureCompression::Etc2,
        )
        .unwrap();
        let g_exr = unbound_bundle::utex::decode(
            &fs::read(stage_gamma.join("assets/Assets/Probe.exr.utex")).unwrap(),
        )
        .unwrap();
        assert_eq!(g_exr.format, unbound_bundle::utex::UtexFormat::Rgba16F);
        let g_hdr = unbound_bundle::utex::decode_to_rgba32f(
            g_exr.format,
            g_exr.width,
            g_exr.height,
            g_exr.blocks(),
        )
        .unwrap();
        let gr = f32::from_le_bytes(g_hdr[0..4].try_into().unwrap());
        assert!(
            (gr - 1.768).abs() < 0.05,
            "Gamma-space Android EXR red should be gamma-encoded (~1.77), got {gr}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn android_physx_sources_and_fingerprint_are_deterministic_and_exclude_windows() {
        let root = find_workspace_root().unwrap();
        let sources = gather_android_physx_sources(&root).unwrap();
        assert!(
            !sources.physx_sources.is_empty(),
            "expected PhysX C++ sources"
        );
        assert!(
            !sources.nvcloth_sources.is_empty(),
            "expected NvCloth C++ sources"
        );
        assert!(
            !sources.mbedtls_sources.is_empty(),
            "expected Mbed TLS C sources"
        );
        assert!(
            !sources.tess_sources.is_empty(),
            "expected libtess2 C sources"
        );
        assert!(
            sources
                .physx_sources
                .iter()
                .all(|p| !p.components().any(|c| c.as_os_str() == "windows")),
            "Windows-only PhysX files must be excluded from Android builds"
        );
        assert!(sources.physx_shim.is_file());
        assert!(sources.cloth_shim.is_file());
        assert!(sources.tls_shim.is_file());

        let fp1 = compute_android_physx_fingerprint(
            &root,
            &sources,
            AndroidAbi::Arm64V8a,
            24,
            "clang-28",
        )
        .unwrap();
        let fp2 = compute_android_physx_fingerprint(
            &root,
            &sources,
            AndroidAbi::Arm64V8a,
            24,
            "clang-28",
        )
        .unwrap();
        let fp_x64 =
            compute_android_physx_fingerprint(&root, &sources, AndroidAbi::X86_64, 24, "clang-28")
                .unwrap();
        let fp_api = compute_android_physx_fingerprint(
            &root,
            &sources,
            AndroidAbi::Arm64V8a,
            28,
            "clang-28",
        )
        .unwrap();
        assert_eq!(fp1, fp2);
        assert_ne!(fp1, fp_x64);
        assert_ne!(fp1, fp_api);
    }

    #[test]
    fn android_physx_fingerprint_uses_relative_paths_not_basenames() {
        let base =
            std::env::temp_dir().join(format!("unbound-android-fp-relpath-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);

        // Place mbedtls outside every checkout root, lexicographically between `a_checkout` and
        // `z_checkout`, to exercise both `strip_prefix(&sources.mbedtls_root)` and checkout-order
        // independence when headers from both trees are combined and sorted.
        let shared_mbed_dir = base.join("m_external_mbedtls");
        fs::create_dir_all(shared_mbed_dir.join("include")).unwrap();
        let shared_mbed_src = shared_mbed_dir.join("aes.c");
        let shared_mbed_hdr = shared_mbed_dir.join("include/ssl.h");
        fs::write(&shared_mbed_src, b"int aes(void) { return 0; }\n").unwrap();
        fs::write(&shared_mbed_hdr, b"#define MBED_SSL 1\n").unwrap();

        let make_tree = |root: &Path, header_subdir: &str| -> AndroidPhysxSources {
            let shim_dir = root.join("native");
            let hdr_dir = shim_dir.join(header_subdir);
            fs::create_dir_all(&hdr_dir).unwrap();
            let hdr = hdr_dir.join("common.h");
            let physx_shim = shim_dir.join("unbound_physx.cpp");
            let cloth_shim = shim_dir.join("unbound_cloth.cpp");
            let tls_shim = shim_dir.join("unbound_tls.c");
            fs::write(&hdr, b"#define VAL 1\n").unwrap();
            fs::write(&physx_shim, b"").unwrap();
            fs::write(&cloth_shim, b"").unwrap();
            fs::write(&tls_shim, b"").unwrap();
            let mut headers = vec![hdr, shared_mbed_hdr.clone()];
            // Mimic gather_android_physx_sources sorting raw absolute paths before fingerprinting.
            headers.sort();
            AndroidPhysxSources {
                physx_includes: vec![],
                physx_sources: vec![],
                nvcloth_includes: vec![],
                nvcloth_sources: vec![],
                mbedtls_root: shared_mbed_dir.clone(),
                mbedtls_includes: vec![],
                mbedtls_sources: vec![shared_mbed_src.clone()],
                tess_includes: vec![],
                tess_sources: vec![],
                headers,
                physx_shim,
                cloth_shim,
                tls_shim,
            }
        };

        let root_a = base.join("a_checkout");
        let root_b = base.join("z_checkout");
        let src_a = make_tree(&root_a, "sub_one");
        let src_b_same = make_tree(&root_b, "sub_one");
        // Verify raw header sort orders actually differ between root_a and root_b.
        assert_ne!(
            src_a.headers[0].file_name(),
            src_b_same.headers[0].file_name(),
            "test setup must place mbedtls lexicographically between root_a and root_b"
        );
        let fp_a =
            compute_android_physx_fingerprint(&root_a, &src_a, AndroidAbi::Arm64V8a, 24, "clang")
                .unwrap();
        let fp_b_same = compute_android_physx_fingerprint(
            &root_b,
            &src_b_same,
            AndroidAbi::Arm64V8a,
            24,
            "clang",
        )
        .unwrap();
        assert_eq!(
            fp_a, fp_b_same,
            "identical relative layouts in different checkouts must share one fingerprint"
        );

        let root_c = base.join("c_checkout");
        let src_c_moved = make_tree(&root_c, "sub_two");
        let fp_c_moved = compute_android_physx_fingerprint(
            &root_c,
            &src_c_moved,
            AndroidAbi::Arm64V8a,
            24,
            "clang",
        )
        .unwrap();
        assert_ne!(
            fp_a, fp_c_moved,
            "moving a header to a different subdirectory with the same basename must change the fingerprint"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn bake_android_yaml_documents_bakes_scenes_and_assets_and_preserves_lighting_and_streaming() {
        let dir =
            std::env::temp_dir().join(format!("unbound_android_bake_udoc_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Assets")).unwrap();
        fs::create_dir_all(dir.join("ProjectSettings")).unwrap();
        fs::create_dir_all(dir.join("Packages")).unwrap();
        fs::write(
            dir.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(dir.join("Packages/manifest.json"), r#"{"dependencies":{}}"#).unwrap();
        let project = Project::open(&dir).unwrap();

        let unbound_assets = dir.join("stage/assets/unbound");
        fs::create_dir_all(unbound_assets.join("scenes")).unwrap();
        fs::create_dir_all(unbound_assets.join("assets/Assets/Data")).unwrap();
        fs::create_dir_all(unbound_assets.join("assets/Assets/StreamingAssets")).unwrap();

        let scene_yaml = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &100\nGameObject:\n  m_Name: Root\n";
        let asset_yaml = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: Config\n";
        let lighting_yaml = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1120 &11200000\nLightingDataAsset:\n  m_Name: LightingData\n";
        fs::write(unbound_assets.join("scenes/0.unity"), scene_yaml).unwrap();
        fs::write(
            unbound_assets.join("assets/Assets/Data/Config.asset"),
            asset_yaml,
        )
        .unwrap();
        fs::write(
            unbound_assets.join("assets/Assets/Data/LightingData.asset"),
            lighting_yaml,
        )
        .unwrap();
        fs::write(
            unbound_assets.join("assets/Assets/StreamingAssets/Raw.asset"),
            asset_yaml,
        )
        .unwrap();

        let mut packed_scenes = vec![PackedScene {
            build_index: 0,
            unity_path: "Assets/Scenes/Main.unity".into(),
            pack_path: "scenes/0.unity".into(),
        }];
        let mut packed_assets = vec![
            "assets/Assets/Data/Config.asset".into(),
            "assets/Assets/Data/LightingData.asset".into(),
            "assets/Assets/StreamingAssets/Raw.asset".into(),
        ];
        let mut asset_index = vec![
            PackedAssetEntry {
                guid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                unity_path: "Assets/Data/Config.asset".into(),
                pack_path: "assets/Assets/Data/Config.asset".into(),
                kind: "yaml".into(),
                main_file_id: 11400000,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            },
            PackedAssetEntry {
                guid: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
                unity_path: "Assets/Data/LightingData.asset".into(),
                pack_path: "assets/Assets/Data/LightingData.asset".into(),
                kind: "yaml".into(),
                main_file_id: 11200000,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            },
            PackedAssetEntry {
                guid: "cccccccccccccccccccccccccccccccc".into(),
                unity_path: "Assets/StreamingAssets/Raw.asset".into(),
                pack_path: "assets/Assets/StreamingAssets/Raw.asset".into(),
                kind: "yaml".into(),
                main_file_id: 11400000,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            },
        ];

        let asset_db = project.asset_db();
        bake_android_yaml_documents(
            &project,
            &asset_db,
            &unbound_assets,
            &mut packed_scenes,
            &mut packed_assets,
            &mut asset_index,
        )
        .unwrap();

        assert_eq!(packed_scenes[0].pack_path, "scenes/0.unity.udoc");
        let scene_bytes = fs::read(unbound_assets.join("scenes/0.unity.udoc")).unwrap();
        assert!(unbound_bundle::udoc::is_udoc(&scene_bytes));
        let scene_raw = unbound_bundle::udoc::decode(&scene_bytes).unwrap();
        assert_eq!(&scene_raw[..4], unbound_scene::BINARY_MAGIC);
        assert!(!unbound_assets.join("scenes/0.unity").exists());

        assert_eq!(
            asset_index[0].pack_path,
            "assets/Assets/Data/Config.asset.udoc"
        );
        let cfg_bytes =
            fs::read(unbound_assets.join("assets/Assets/Data/Config.asset.udoc")).unwrap();
        assert!(unbound_bundle::udoc::is_udoc(&cfg_bytes));
        let cfg_raw = unbound_bundle::udoc::decode(&cfg_bytes).unwrap();
        assert_eq!(&cfg_raw[..4], unbound_scene::BINARY_MAGIC);

        // LightingDataAsset and StreamingAssets must remain unbaked YAML.
        assert_eq!(
            asset_index[1].pack_path,
            "assets/Assets/Data/LightingData.asset"
        );
        assert!(
            unbound_assets
                .join("assets/Assets/Data/LightingData.asset")
                .is_file()
        );
        assert_eq!(
            asset_index[2].pack_path,
            "assets/Assets/StreamingAssets/Raw.asset"
        );
        assert!(
            unbound_assets
                .join("assets/Assets/StreamingAssets/Raw.asset")
                .is_file()
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn android_abi_selects_coreclr_for_64bit_and_mono_for_32bit() {
        assert_eq!(AndroidAbi::Arm64V8a.dotnet_rid(), "android-arm64");
        assert!(AndroidAbi::Arm64V8a.uses_coreclr());
        assert_eq!(AndroidAbi::X86_64.dotnet_rid(), "android-x64");
        assert!(AndroidAbi::X86_64.uses_coreclr());
        assert_eq!(AndroidAbi::ArmeabiV7a.dotnet_rid(), "linux-bionic-arm");
        assert!(!AndroidAbi::ArmeabiV7a.uses_coreclr());
        assert!(validate_android_abi_combination(&[AndroidAbi::Arm64V8a]).unwrap());
        assert!(validate_android_abi_combination(&[AndroidAbi::X86_64]).unwrap());
        assert!(!validate_android_abi_combination(&[AndroidAbi::ArmeabiV7a]).unwrap());
        assert!(
            validate_android_abi_combination(&[AndroidAbi::Arm64V8a, AndroidAbi::X86_64]).is_err()
        );
        assert!(
            validate_android_abi_combination(&[AndroidAbi::Arm64V8a, AndroidAbi::ArmeabiV7a])
                .is_err()
        );
    }

    #[test]
    fn normalize_il_only_pe_clears_32bit_flags_and_updates_pe32plus_machine() {
        fn synth_pe(magic: u16, machine: u16, cli_flags: u32, r2r_rva: u32) -> Vec<u8> {
            let mut img = vec![0u8; 0x400];
            img[0..2].copy_from_slice(b"MZ");
            let pe = 0x80usize;
            img[0x3c..0x40].copy_from_slice(&(pe as u32).to_le_bytes());
            img[pe..pe + 4].copy_from_slice(b"PE\0\0");
            img[pe + 4..pe + 6].copy_from_slice(&machine.to_le_bytes());
            img[pe + 6..pe + 8].copy_from_slice(&1u16.to_le_bytes()); // 1 section
            let opt_size: u16 = if magic == 0x20b { 240 } else { 224 };
            img[pe + 20..pe + 22].copy_from_slice(&opt_size.to_le_bytes());
            let opt = pe + 24;
            img[opt..opt + 2].copy_from_slice(&magic.to_le_bytes());
            let data_dirs = opt + if magic == 0x20b { 112 } else { 96 };
            img[data_dirs - 4..data_dirs].copy_from_slice(&16u32.to_le_bytes()); // NumberOfRvaAndSizes
            // CLI header RVA = 0x2000 -> mapped to file offset 0x300
            img[data_dirs + 14 * 8..data_dirs + 14 * 8 + 4]
                .copy_from_slice(&0x2000u32.to_le_bytes());
            let sec = opt + opt_size as usize;
            img[sec + 8..sec + 12].copy_from_slice(&0x100u32.to_le_bytes()); // VirtualSize
            img[sec + 12..sec + 16].copy_from_slice(&0x2000u32.to_le_bytes()); // VirtualAddress
            img[sec + 16..sec + 20].copy_from_slice(&0x100u32.to_le_bytes()); // RawSize
            img[sec + 20..sec + 24].copy_from_slice(&0x300u32.to_le_bytes()); // RawPointer
            let cli = 0x300usize;
            img[cli + 16..cli + 20].copy_from_slice(&cli_flags.to_le_bytes());
            img[cli + 64..cli + 68].copy_from_slice(&r2r_rva.to_le_bytes());
            img
        }

        // PE32 with ILONLY | 32BITREQUIRED -> clears 32BITREQUIRED, keeps machine 0x014c
        let mut pe32 = synth_pe(0x10b, 0x014c, 0x3, 0);
        assert!(normalize_il_only_pe_bytes(&mut pe32, Some(0xAA64)));
        assert_eq!(
            u32::from_le_bytes(pe32[0x310..0x314].try_into().unwrap()),
            0x1
        );
        assert_eq!(
            u16::from_le_bytes(pe32[0x84..0x86].try_into().unwrap()),
            0x014c
        );
        // Second call is a no-op
        assert!(!normalize_il_only_pe_bytes(&mut pe32, Some(0xAA64)));

        // Non-R2R PE32+ x64 IL-only -> retargets to arm64
        let mut pe64 = synth_pe(0x20b, 0x8664, 0x1, 0);
        assert!(normalize_il_only_pe_bytes(&mut pe64, Some(0xAA64)));
        assert_eq!(
            u16::from_le_bytes(pe64[0x84..0x86].try_into().unwrap()),
            0xAA64
        );

        // ReadyToRun PE32+ x64 keeps its machine
        let mut r2r = synth_pe(0x20b, 0x8664, 0x1, 0x2040);
        assert!(!normalize_il_only_pe_bytes(&mut r2r, Some(0xAA64)));
        assert_eq!(
            u16::from_le_bytes(r2r[0x84..0x86].try_into().unwrap()),
            0x8664
        );

        // Mixed-mode (non-ILONLY) is untouched
        let mut mixed = synth_pe(0x10b, 0x014c, 0x2, 0);
        assert!(!normalize_il_only_pe_bytes(&mut mixed, Some(0xAA64)));

        // Missing MZ magic is rejected
        let mut bad_mz = synth_pe(0x10b, 0x014c, 0x3, 0);
        bad_mz[0..2].copy_from_slice(b"NO");
        assert!(!normalize_il_only_pe_bytes(&mut bad_mz, Some(0xAA64)));

        // NumberOfRvaAndSizes <= 14 is rejected
        let mut small_dirs = synth_pe(0x10b, 0x014c, 0x3, 0);
        let data_dirs = 0x80 + 24 + 96;
        small_dirs[data_dirs - 4..data_dirs].copy_from_slice(&14u32.to_le_bytes());
        assert!(!normalize_il_only_pe_bytes(&mut small_dirs, Some(0xAA64)));

        // Truncated optional header (cannot hold data directory #14) is rejected
        let mut short_opt = synth_pe(0x10b, 0x014c, 0x3, 0);
        short_opt[0x80 + 20..0x80 + 22].copy_from_slice(&128u16.to_le_bytes());
        assert!(!normalize_il_only_pe_bytes(&mut short_opt, Some(0xAA64)));

        // Truncated CLI header (< 72 bytes) is rejected
        let mut trunc_cli = synth_pe(0x20b, 0x8664, 0x1, 0);
        trunc_cli.truncate(0x300 + 64);
        assert!(!normalize_il_only_pe_bytes(&mut trunc_cli, Some(0xAA64)));
    }

    #[test]
    fn merge_precompiled_shader_headers_adds_builtin_properties_without_overwriting() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_android_shader_headers_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let bundle_path = dir.join("shaders.ushader");

        let bundle = unbound_shaders::bundle::PrecompiledShaderBundle {
            device: "Vulkan".to_string(),
            unity_version: "6000.0.71f1".to_string(),
            shaders: vec![
                unbound_shaders::bundle::PackedShaderEntry {
                    name: "Hidden/Internal-DeferredReflections".to_string(),
                    guid: None,
                    virtual_path: "precompiled/Internal-DeferredReflections.shader".to_string(),
                    stripped_shaderlab: "Shader \"Hidden/Internal-DeferredReflections\" {\nProperties {\n    _SrcBlend (\"\", Float) = 1\n    _DstBlend (\"\", Float) = 1\n}\nSubShader {\nPass {\n    Blend [_SrcBlend] [_DstBlend]\nCGPROGRAM\n// __UNBOUND_PRECOMPILED__:abc\nENDCG\n}\n}\n}".to_string(),
                },
                unbound_shaders::bundle::PackedShaderEntry {
                    name: "Custom/Existing".to_string(),
                    guid: None,
                    virtual_path: "precompiled/Existing.shader".to_string(),
                    stripped_shaderlab: "Shader \"Custom/Existing\" { Properties { _New (\"\", Float) = 2 } }".to_string(),
                },
            ],
            variants: Vec::new(),
            compute_kernels: Vec::new(),
        };
        fs::write(&bundle_path, bundle.encode().unwrap()).unwrap();

        let mut headers = BTreeMap::new();
        headers.insert(
            "Custom/Existing".to_string(),
            "Shader \"Custom/Existing\" { Properties { _Orig (\"\", Float) = 1 } }".to_string(),
        );
        merge_precompiled_shader_headers(&bundle_path, &mut headers).unwrap();

        let deferred = headers
            .get("Hidden/Internal-DeferredReflections")
            .expect("deferred shader header inserted");
        assert!(deferred.contains("_SrcBlend"), "got: {deferred}");
        assert!(deferred.contains("_DstBlend"), "got: {deferred}");
        assert!(!deferred.contains("CGPROGRAM"), "got: {deferred}");
        assert!(
            headers["Custom/Existing"].contains("_Orig"),
            "existing project header must not be overwritten"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_android_target_dir_isolates_distinct_workspaces() {
        let cache = Path::new("/tmp/unbound-cache-test");
        let ws_a = Path::new("/tmp/unbound-ws-a");
        let ws_b = Path::new("/tmp/unbound-ws-b");
        let dir_a1 = default_android_target_dir(ws_a, Some(cache));
        let dir_a2 = default_android_target_dir(ws_a, Some(cache));
        let dir_b = default_android_target_dir(ws_b, Some(cache));
        assert_eq!(dir_a1, dir_a2);
        assert_ne!(dir_a1, dir_b);
        assert!(dir_a1.starts_with(cache.join("unbound/builds/android-targets")));
        assert_eq!(default_android_target_dir(ws_a, None), ws_a.join("target"));
    }

    #[test]
    fn packed_asset_kind_classifies_shadervariants_and_native_yaml_assets() {
        assert_eq!(
            packed_asset_kind(Path::new("Assets/Shaders/Warmup.shadervariants")),
            "yaml"
        );
        assert_eq!(
            packed_asset_kind(Path::new("Assets/Physics/Slippery.physicsmaterial")),
            "yaml"
        );
        assert_eq!(
            packed_asset_kind(Path::new("Assets/Fonts/Custom.fontsettings")),
            "yaml"
        );
        assert_eq!(
            packed_asset_kind(Path::new("Assets/Lighting/Default.giparams")),
            "yaml"
        );
    }

    #[test]
    fn compress_android_textures_encodes_exr_lightmaps_matching_target_lighting_encoding() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_android_lightmap_enc_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let assets = dir.join("Assets");
        let settings_dir = dir.join("ProjectSettings");
        let packages = dir.join("Packages");
        fs::create_dir_all(&assets).unwrap();
        fs::create_dir_all(&settings_dir).unwrap();
        fs::create_dir_all(&packages).unwrap();
        fs::write(
            settings_dir.join("ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(packages.join("manifest.json"), r#"{"dependencies":{}}"#).unwrap();

        // Linear radiance (1.0, 0.25, 0.0, 1.0) in a 16x16 Lightmap EXR (textureType: 6).
        let exr_pixels: Vec<f32> = [1.0f32, 0.25, 0.0, 1.0].repeat(16 * 16);
        let exr_bytes =
            unbound_assets::image_io::encode_rgba_f32(16, 16, &exr_pixels, false).unwrap();
        let lm_path = assets.join("Lightmap-0_comp_light.exr");
        fs::write(&lm_path, &exr_bytes).unwrap();
        fs::write(
            format!("{}.meta", lm_path.display()),
            "fileFormatVersion: 2\nguid: 00000000000000000000000000000021\nTextureImporter:\n  serializedVersion: 12\n  textureType: 6\n  mipmaps:\n    sRGBTexture: 1\n",
        )
        .unwrap();

        // 1) Default Unity 6000.0 Android lightmap encoding quality is Low -> DoubleLDR
        //    (matching UNITY_LIGHTMAP_DLDR_ENCODING shader define).
        fs::write(
            settings_dir.join("ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: Test\n",
        )
        .unwrap();
        let project_dldr = Project::open(&dir).unwrap();
        let lighting_dldr = project_dldr.settings.lighting_encodings("Android");
        assert_eq!(
            lighting_dldr.lightmap,
            unbound_compat::HdrEncoding::DoubleLdr
        );
        let meta_dldr = parse_packed_texture_meta(&lm_path, lighting_dldr).unwrap();
        assert_eq!(
            meta_dldr.usage_mode,
            unbound_assets::texture::usage_mode::LIGHTMAP_DOUBLE_LDR
        );
        assert!(meta_dldr.srgb);

        let stage_dldr = dir.join("stage_dldr");
        let dst_dldr = stage_dldr.join("assets/Assets/Lightmap-0_comp_light.exr");
        fs::create_dir_all(dst_dldr.parent().unwrap()).unwrap();
        fs::copy(&lm_path, &dst_dldr).unwrap();
        let mut packed_dldr = vec!["assets/Assets/Lightmap-0_comp_light.exr".to_string()];
        let mut index_dldr = vec![PackedAssetEntry {
            guid: "00000000000000000000000000000021".to_string(),
            unity_path: "Assets/Lightmap-0_comp_light.exr".to_string(),
            pack_path: "assets/Assets/Lightmap-0_comp_light.exr".to_string(),
            kind: "texture".to_string(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: Some(meta_dldr),
            audio: None,
        }];
        compress_android_textures(
            &project_dldr,
            &stage_dldr,
            &mut packed_dldr,
            &mut index_dldr,
            AndroidTextureCompression::None,
        )
        .unwrap();
        let decoded_dldr = unbound_bundle::utex::decode(
            &fs::read(stage_dldr.join("assets/Assets/Lightmap-0_comp_light.exr.utex")).unwrap(),
        )
        .unwrap();
        assert_eq!(decoded_dldr.format, unbound_bundle::utex::UtexFormat::Rgba8);
        assert!(decoded_dldr.srgb);
        // DoubleLDR encodes linear 1.0 -> sRGB 1.0 -> *0.5 -> ~128, 0.25 -> sRGB ~0.535 -> *0.5 -> ~68.
        let px = &decoded_dldr.blocks()[0..4];
        assert!(
            (120..=135).contains(&px[0]) && (60..=76).contains(&px[1]) && px[2] <= 2,
            "expected DoubleLDR encoded texel, got {px:?}"
        );

        // 2) Control: High quality (m_EncodingQuality: 2) selects Native HDR -> UtexFormat::Rgba16F,
        //    usage_mode == 0, srgb == false, and invalidates the previous DoubleLDR cache entry.
        fs::write(
            settings_dir.join("ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: Test\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - serializedVersion: 2\n    m_BuildTarget: Android\n    m_EncodingQuality: 2\n",
        )
        .unwrap();
        let project_hdr = Project::open(&dir).unwrap();
        let lighting_hdr = project_hdr.settings.lighting_encodings("Android");
        assert_eq!(lighting_hdr.lightmap, unbound_compat::HdrEncoding::Native);
        let meta_hdr = parse_packed_texture_meta(&lm_path, lighting_hdr).unwrap();
        assert_eq!(meta_hdr.usage_mode, 0);

        let stage_hdr = dir.join("stage_hdr");
        let dst_hdr = stage_hdr.join("assets/Assets/Lightmap-0_comp_light.exr");
        fs::create_dir_all(dst_hdr.parent().unwrap()).unwrap();
        fs::copy(&lm_path, &dst_hdr).unwrap();
        let mut packed_hdr = vec!["assets/Assets/Lightmap-0_comp_light.exr".to_string()];
        let mut index_hdr = vec![PackedAssetEntry {
            guid: "00000000000000000000000000000021".to_string(),
            unity_path: "Assets/Lightmap-0_comp_light.exr".to_string(),
            pack_path: "assets/Assets/Lightmap-0_comp_light.exr".to_string(),
            kind: "texture".to_string(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: Some(meta_hdr),
            audio: None,
        }];
        compress_android_textures(
            &project_hdr,
            &stage_hdr,
            &mut packed_hdr,
            &mut index_hdr,
            AndroidTextureCompression::Etc2,
        )
        .unwrap();
        let decoded_hdr = unbound_bundle::utex::decode(
            &fs::read(stage_hdr.join("assets/Assets/Lightmap-0_comp_light.exr.utex")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            decoded_hdr.format,
            unbound_bundle::utex::UtexFormat::Rgba16F
        );
        assert!(!decoded_hdr.srgb);

        // 3) Control: Normal quality (m_EncodingQuality: 1) selects RGBM -> UtexFormat::Rgba8,
        //    usage_mode == LIGHTMAP_RGBM, srgb == true.
        fs::write(
            settings_dir.join("ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: Test\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - serializedVersion: 2\n    m_BuildTarget: Android\n    m_EncodingQuality: 1\n",
        )
        .unwrap();
        let project_rgbm = Project::open(&dir).unwrap();
        let lighting_rgbm = project_rgbm.settings.lighting_encodings("Android");
        assert_eq!(lighting_rgbm.lightmap, unbound_compat::HdrEncoding::Rgbm);
        let meta_rgbm = parse_packed_texture_meta(&lm_path, lighting_rgbm).unwrap();
        assert_eq!(
            meta_rgbm.usage_mode,
            unbound_assets::texture::usage_mode::LIGHTMAP_RGBM
        );
        assert!(meta_rgbm.srgb);

        let stage_rgbm = dir.join("stage_rgbm");
        let dst_rgbm = stage_rgbm.join("assets/Assets/Lightmap-0_comp_light.exr");
        fs::create_dir_all(dst_rgbm.parent().unwrap()).unwrap();
        fs::copy(&lm_path, &dst_rgbm).unwrap();
        let mut packed_rgbm = vec!["assets/Assets/Lightmap-0_comp_light.exr".to_string()];
        let mut index_rgbm = vec![PackedAssetEntry {
            guid: "00000000000000000000000000000021".to_string(),
            unity_path: "Assets/Lightmap-0_comp_light.exr".to_string(),
            pack_path: "assets/Assets/Lightmap-0_comp_light.exr".to_string(),
            kind: "texture".to_string(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: Some(meta_rgbm),
            audio: None,
        }];
        compress_android_textures(
            &project_rgbm,
            &stage_rgbm,
            &mut packed_rgbm,
            &mut index_rgbm,
            AndroidTextureCompression::None,
        )
        .unwrap();
        let decoded_rgbm = unbound_bundle::utex::decode(
            &fs::read(stage_rgbm.join("assets/Assets/Lightmap-0_comp_light.exr.utex")).unwrap(),
        )
        .unwrap();
        assert_eq!(decoded_rgbm.format, unbound_bundle::utex::UtexFormat::Rgba8);
        assert!(decoded_rgbm.srgb);
        // RGBM encodes non-zero multiplier in alpha (< 255 for linear max 1.0).
        let rgbm_px = &decoded_rgbm.blocks()[0..4];
        assert!(
            rgbm_px[0] > 0 && rgbm_px[3] > 0 && rgbm_px[3] < 255,
            "expected RGBM encoded texel, got {rgbm_px:?}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn android_toolchain_discovers_managed_sdk_and_jdk_without_ndk() {
        let root =
            std::env::temp_dir().join(format!("unbound-bm01-android-tc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let cache_root = root.join("cache");
        let sdk = crate::modules::managed_android_sdk_dir(&cache_root);
        let bt = sdk.join("build-tools/35.0.0");
        let plat = sdk.join("platforms/android-35");
        fs::create_dir_all(&bt).unwrap();
        fs::create_dir_all(&plat).unwrap();
        fs::write(bt.join(exe("aapt2")), b"AAPT2").unwrap();
        fs::write(bt.join(bat_or_plain("d8")), b"D8").unwrap();
        fs::write(bt.join(exe("zipalign")), b"ZIPALIGN").unwrap();
        fs::write(bt.join(bat_or_plain("apksigner")), b"APKSIGNER").unwrap();
        fs::write(plat.join("android.jar"), b"JAR").unwrap();

        let jdk = crate::modules::managed_jdk_dir(&cache_root).join("jdk-17.0.13+11");
        let jdk_bin = jdk.join("bin");
        fs::create_dir_all(&jdk_bin).unwrap();
        fs::write(jdk_bin.join(exe("java")), b"JAVA").unwrap();
        fs::write(jdk_bin.join(exe("javac")), b"JAVAC").unwrap();
        fs::write(jdk_bin.join(exe("keytool")), b"KEYTOOL").unwrap();

        let tc =
            AndroidToolchain::discover_with_env(&cache_root, None, None, None, false, None, 24)
                .unwrap();
        assert_eq!(tc.sdk_root, sdk);
        assert_eq!(tc.target_sdk, 35);
        assert_eq!(tc.java_home.as_deref(), Some(jdk.as_path()));
        assert!(tc.ndk_root.is_none());
        assert!(tc.ndk_llvm_bin.is_none());
        // Control: requiring NDK when absent fails with a clear hint.
        let err = tc.require_ndk().unwrap_err();
        assert!(format!("{err:#}").contains("Android NDK"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stage_android_abi_from_precompiled_template_without_rust_or_ndk() {
        let root =
            std::env::temp_dir().join(format!("unbound-bm01-android-stage-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let tpl_dir = root.join("android-tpl");
        fs::create_dir_all(tpl_dir.join("lib/arm64-v8a")).unwrap();
        fs::create_dir_all(tpl_dir.join("dotnet/arm64-v8a")).unwrap();
        fs::write(tpl_dir.join("lib/arm64-v8a/libunbound.so"), b"UNBOUND_SO").unwrap();
        fs::write(
            tpl_dir.join("lib/arm64-v8a/libunbound_physx.so"),
            b"PHYSX_SO",
        )
        .unwrap();
        fs::write(tpl_dir.join("dotnet/arm64-v8a/libcoreclr.so"), b"CORECLR").unwrap();
        fs::write(tpl_dir.join("dotnet/arm64-v8a/libhostfxr.so"), b"SKIP_ME").unwrap();
        fs::write(
            tpl_dir.join("dotnet/arm64-v8a/Unbound.AndroidHost.dll"),
            b"HOST",
        )
        .unwrap();
        fs::write(
            tpl_dir.join("dotnet/arm64-v8a/UnityEngine.CoreModule.dll"),
            b"CORE",
        )
        .unwrap();
        fs::write(
            tpl_dir.join("dotnet/arm64-v8a/libSystem.Security.Cryptography.Native.Android.jar"),
            b"JAR",
        )
        .unwrap();
        fs::write(tpl_dir.join("VERSION"), "6.0.7\n").unwrap();
        fs::write(
            tpl_dir.join("manifest.json"),
            serde_json::to_string(&crate::modules::AndroidPlaybackManifest {
                platform: "android".into(),
                version: "6.0.7".into(),
                format: crate::modules::ANDROID_PLAYBACK_FORMAT.into(),
                abis: vec!["arm64-v8a".into()],
            })
            .unwrap(),
        )
        .unwrap();

        let template = crate::modules::validate_android_template_dir(
            &tpl_dir,
            Some("6.0.7"),
            &[AndroidAbi::Arm64V8a],
            crate::desktop_templates::TemplateSource::GlobalCache,
        )
        .unwrap();
        let abi_lib_dir = root.join("stage/lib/arm64-v8a");
        let managed_out = root.join("stage/assets/unbound/managed");
        let jars_out = root.join("stage/runtime-jars");
        let (so_bytes, dlls, jars, had_physx) = stage_android_abi_from_template(
            &template,
            AndroidAbi::Arm64V8a,
            &abi_lib_dir,
            &managed_out,
            &jars_out,
            true,
        )
        .unwrap();

        assert_eq!(so_bytes, b"UNBOUND_SO".len() as u64);
        assert!(had_physx);
        assert!(abi_lib_dir.join("libunbound.so").is_file());
        assert!(abi_lib_dir.join("libunbound_physx.so").is_file());
        assert!(abi_lib_dir.join("libcoreclr.so").is_file());
        assert!(!abi_lib_dir.join("libhostfxr.so").exists());
        assert_eq!(
            dlls,
            vec![
                "managed/Unbound.AndroidHost.dll",
                "managed/UnityEngine.CoreModule.dll",
            ]
        );
        assert_eq!(jars.len(), 1);
        assert!(jars[0].is_file());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn android_scripted_importer_detection_covers_shadergraph_and_package_scripted_assets() {
        let root = std::env::temp_dir().join(format!(
            "unbound-android-scripted-detect-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let pkg_dir = root.join("LocalPkg");
        fs::create_dir_all(root.join("Assets/Shaders")).unwrap();
        fs::create_dir_all(&pkg_dir).unwrap();

        let sg_guid = "11111111111111111111111111111111";
        let pkg_guid = "22222222222222222222222222222222";
        let png_guid = "33333333333333333333333333333333";

        let sg_file = root.join("Assets/Shaders/Effect.shadergraph");
        fs::write(&sg_file, "{}").unwrap();
        fs::write(
            root.join("Assets/Shaders/Effect.shadergraph.meta"),
            format!("fileFormatVersion: 2\nguid: {sg_guid}\nDefaultImporter:\n"),
        )
        .unwrap();

        let pkg_file = pkg_dir.join("Custom.myext");
        fs::write(&pkg_file, "hello").unwrap();
        fs::write(
            pkg_dir.join("Custom.myext.meta"),
            format!(
                "fileFormatVersion: 2\nguid: {pkg_guid}\nScriptedImporter:\n  script: {{fileID: 11500000, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}}\n"
            ),
        )
        .unwrap();

        let png_file = root.join("Assets/Shaders/Tex.png");
        fs::write(&png_file, b"").unwrap();
        fs::write(
            root.join("Assets/Shaders/Tex.png.meta"),
            format!("fileFormatVersion: 2\nguid: {png_guid}\nTextureImporter:\n"),
        )
        .unwrap();

        let assets_dir = root.join("Assets");
        let db = unbound_project::AssetDb::scan(&[
            unbound_project::assetdb::Root {
                dir: &assets_dir,
                virtual_path: "Assets".to_string(),
            },
            unbound_project::assetdb::Root {
                dir: &pkg_dir,
                virtual_path: "Packages/com.test.pkg".to_string(),
            },
        ]);

        let make_entry = |guid: &str, path: &str, kind: &str| PackedAssetEntry {
            guid: guid.to_string(),
            unity_path: path.to_string(),
            pack_path: format!("assets/{path}"),
            kind: kind.to_string(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: None,
            audio: None,
        };

        let sg_entry = make_entry(sg_guid, "Assets/Shaders/Effect.shadergraph", "shader");
        let pkg_entry = make_entry(pkg_guid, "Packages/com.test.pkg/Custom.myext", "texture");
        let png_entry = make_entry(png_guid, "Assets/Shaders/Tex.png", "texture");

        assert!(is_android_scripted_importer_entry(&db, &root, &sg_entry));
        assert!(is_android_scripted_importer_entry(&db, &root, &pkg_entry));
        assert!(!is_android_scripted_importer_entry(&db, &root, &png_entry));
        assert!(has_android_scripted_importer_assets(
            &db,
            &root,
            &[
                make_entry(png_guid, "Assets/Shaders/Tex.png", "texture"),
                sg_entry
            ]
        ));
        assert!(!has_android_scripted_importer_assets(
            &db,
            &root,
            &[png_entry]
        ));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn udoc_incremental_cache_tracks_nested_prefabs_and_previously_missing_prefabs() {
        let root = std::env::temp_dir().join(format!(
            "unbound_android_udoc_inc_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets/Scenes")).unwrap();
        fs::create_dir_all(root.join("Assets/Prefabs")).unwrap();
        fs::create_dir_all(root.join("Assets/Materials")).unwrap();

        let prefab_b_guid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let prefab_a_guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let prefab_c_guid = "cccccccccccccccccccccccccccccccc";
        let mat_guid = "dddddddddddddddddddddddddddddddd";

        let write_prefab = |path: &Path, guid: &str, yaml: &str| {
            fs::write(path, yaml).unwrap();
            fs::write(
                format!("{}.meta", path.display()),
                format!("fileFormatVersion: 2\nguid: {guid}\n"),
            )
            .unwrap();
        };

        let prefab_b_path = root.join("Assets/Prefabs/Inner.prefab");
        write_prefab(
            &prefab_b_path,
            prefab_b_guid,
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &100\nGameObject:\n  m_Name: Inner\n  m_TagString: TagV1\n  m_Component:\n  - component: {fileID: 101}\n--- !u!4 &101\nTransform:\n  m_GameObject: {fileID: 100}\n  m_LocalPosition: {x: 1, y: 0, z: 0}\n",
        );

        let prefab_a_path = root.join("Assets/Prefabs/Outer.prefab");
        write_prefab(
            &prefab_a_path,
            prefab_a_guid,
            &format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &200\nGameObject:\n  m_Name: OuterRoot\n  m_Component:\n  - component: {{fileID: 201}}\n--- !u!4 &201\nTransform:\n  m_GameObject: {{fileID: 200}}\n  m_Children: []\n--- !u!1001 &202\nPrefabInstance:\n  m_Modification:\n    m_TransformParent: {{fileID: 201}}\n    m_Modifications: []\n  m_SourcePrefab: {{fileID: 100100000, guid: {prefab_b_guid}, type: 3}}\n"
            ),
        );

        let mat_path = root.join("Assets/Materials/Unrelated.mat");
        write_prefab(
            &mat_path,
            mat_guid,
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!21 &2100000\nMaterial:\n  m_Name: UnrelatedMat\n",
        );

        let scene1_path = root.join("Assets/Scenes/Main.unity");
        fs::write(
            &scene1_path,
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1001 &300\nPrefabInstance:\n  m_Modification:\n    m_Modifications: []\n  m_SourcePrefab: {{fileID: 100100000, guid: {prefab_a_guid}, type: 3}}\n"
            ),
        )
        .unwrap();

        let scene2_path = root.join("Assets/Scenes/MissingRef.unity");
        fs::write(
            &scene2_path,
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &400\nGameObject:\n  m_Name: Anchor\n--- !u!1001 &401\nPrefabInstance:\n  m_Modification:\n    m_Modifications: []\n  m_SourcePrefab: {{fileID: 100100000, guid: {prefab_c_guid}, type: 3}}\n"
            ),
        )
        .unwrap();

        let cache_dir = root.join("cache");
        let run_bake = |include_c: bool| -> (
            Vec<PackedScene>,
            Vec<PackedAssetEntry>,
            BTreeMap<String, PathBuf>,
        ) {
            let assets_dir = root.join("Assets");
            let db = unbound_project::AssetDb::scan(&[unbound_project::assetdb::Root {
                dir: &assets_dir,
                virtual_path: "Assets".to_string(),
            }]);
            let mut scenes = vec![
                PackedScene {
                    build_index: 0,
                    unity_path: "Assets/Scenes/Main.unity".into(),
                    pack_path: "scenes/0.unity".into(),
                },
                PackedScene {
                    build_index: 1,
                    unity_path: "Assets/Scenes/MissingRef.unity".into(),
                    pack_path: "scenes/1.unity".into(),
                },
            ];
            let mut asset_index = vec![
                PackedAssetEntry {
                    guid: prefab_b_guid.into(),
                    unity_path: "Assets/Prefabs/Inner.prefab".into(),
                    pack_path: "assets/Assets/Prefabs/Inner.prefab".into(),
                    kind: "prefab".into(),
                    main_file_id: 0,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
                PackedAssetEntry {
                    guid: prefab_a_guid.into(),
                    unity_path: "Assets/Prefabs/Outer.prefab".into(),
                    pack_path: "assets/Assets/Prefabs/Outer.prefab".into(),
                    kind: "prefab".into(),
                    main_file_id: 0,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
                PackedAssetEntry {
                    guid: mat_guid.into(),
                    unity_path: "Assets/Materials/Unrelated.mat".into(),
                    pack_path: "assets/Assets/Materials/Unrelated.mat".into(),
                    kind: "yaml".into(),
                    main_file_id: 0,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
            ];
            let mut sources = BTreeMap::new();
            sources.insert("scenes/0.unity".into(), scene1_path.clone());
            sources.insert("scenes/1.unity".into(), scene2_path.clone());
            sources.insert(
                "assets/Assets/Prefabs/Inner.prefab".into(),
                prefab_b_path.clone(),
            );
            sources.insert(
                "assets/Assets/Prefabs/Outer.prefab".into(),
                prefab_a_path.clone(),
            );
            sources.insert(
                "assets/Assets/Materials/Unrelated.mat".into(),
                mat_path.clone(),
            );
            if include_c {
                let prefab_c_path = root.join("Assets/Prefabs/Late.prefab");
                asset_index.push(PackedAssetEntry {
                    guid: prefab_c_guid.into(),
                    unity_path: "Assets/Prefabs/Late.prefab".into(),
                    pack_path: "assets/Assets/Prefabs/Late.prefab".into(),
                    kind: "prefab".into(),
                    main_file_id: 0,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                });
                sources.insert("assets/Assets/Prefabs/Late.prefab".into(), prefab_c_path);
            }
            let mut packed_assets: Vec<String> =
                asset_index.iter().map(|e| e.pack_path.clone()).collect();
            bake_android_yaml_documents_incremental(
                &db,
                &cache_dir,
                &mut scenes,
                &mut packed_assets,
                &mut asset_index,
                &mut sources,
            )
            .unwrap();
            (scenes, asset_index, sources)
        };

        let decode_go_tags_and_names = |udoc_path: &Path| -> Vec<(String, String)> {
            let bytes = fs::read(udoc_path).unwrap();
            let raw = unbound_bundle::udoc::decode(&bytes).unwrap();
            let docs = unbound_scene::decode_documents(&raw).unwrap();
            docs.into_iter()
                .filter(|d| d.class_id == 1)
                .map(|d| {
                    let name = d
                        .body
                        .get("m_Name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let tag = d
                        .body
                        .get("m_TagString")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    (name, tag)
                })
                .collect()
        };

        // Pass 1: cold bake.
        let (_, _, sources1) = run_bake(false);
        let scene0_udoc_1 = sources1["scenes/0.unity.udoc"].clone();
        let mat_udoc_1 = sources1["assets/Assets/Materials/Unrelated.mat.udoc"].clone();
        let s0_1 = decode_go_tags_and_names(&scene0_udoc_1);
        assert!(
            s0_1.iter().any(|(n, t)| n == "Inner" && t == "TagV1"),
            "expected (Inner, TagV1) in {s0_1:?}"
        );
        assert!(
            decode_go_tags_and_names(&sources1["scenes/1.unity.udoc"])
                .iter()
                .all(|(n, _)| n != "Late")
        );
        let mat_mtime_1 = android_incremental::mtime_nanos(&fs::metadata(&mat_udoc_1).unwrap());
        let scene0_mtime_1 =
            android_incremental::mtime_nanos(&fs::metadata(&scene0_udoc_1).unwrap());

        // Pass 2: no-op must hit cache (exact same cached file mtime).
        let (_, _, sources2) = run_bake(false);
        assert_eq!(
            android_incremental::mtime_nanos(
                &fs::metadata(&sources2["scenes/0.unity.udoc"]).unwrap()
            ),
            scene0_mtime_1
        );
        assert_eq!(
            android_incremental::mtime_nanos(
                &fs::metadata(&sources2["assets/Assets/Materials/Unrelated.mat.udoc"]).unwrap()
            ),
            mat_mtime_1
        );

        // Pass 3: edit nested Prefab B -> Scene 0 & Prefab A must rebake with TagV2,
        // while unrelated Material M stays a cache hit!
        write_prefab(
            &prefab_b_path,
            prefab_b_guid,
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &100\nGameObject:\n  m_Name: Inner\n  m_TagString: TagV2\n  m_Component:\n  - component: {fileID: 101}\n--- !u!4 &101\nTransform:\n  m_GameObject: {fileID: 100}\n  m_LocalPosition: {x: 2, y: 0, z: 0}\n",
        );
        let (_, _, sources3) = run_bake(false);
        let s0_3 = decode_go_tags_and_names(&sources3["scenes/0.unity.udoc"]);
        assert!(
            s0_3.iter().any(|(n, t)| n == "Inner" && t == "TagV2"),
            "expected (Inner, TagV2) in {s0_3:?}"
        );
        assert!(
            !s0_3.iter().any(|(_, t)| t == "TagV1"),
            "stale TagV1 in {s0_3:?}"
        );
        assert_eq!(
            android_incremental::mtime_nanos(
                &fs::metadata(&sources3["assets/Assets/Materials/Unrelated.mat.udoc"]).unwrap()
            ),
            mat_mtime_1
        );

        // Pass 4: add previously-missing Prefab C -> Scene 1 must invalidate and flatten Late!
        let prefab_c_path = root.join("Assets/Prefabs/Late.prefab");
        write_prefab(
            &prefab_c_path,
            prefab_c_guid,
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &500\nGameObject:\n  m_Name: Late\n  m_TagString: LateTag\n--- !u!4 &501\nTransform:\n  m_GameObject: {fileID: 500}\n",
        );
        let (_, _, sources4) = run_bake(true);
        let s1_4 = decode_go_tags_and_names(&sources4["scenes/1.unity.udoc"]);
        assert!(s1_4.iter().any(|(n, _)| n == "Anchor"));
        assert!(s1_4.iter().any(|(n, t)| n == "Late" && t == "LateTag"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn compress_android_textures_incremental_caches_utex_and_negative_skips_and_invalidates() {
        let root = std::env::temp_dir().join(format!(
            "unbound_android_tex_inc_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - m_BuildTarget: Android\n    m_EncodingQuality: 1\n",
        )
        .unwrap();
        fs::write(
            root.join("Packages/manifest.json"),
            r#"{"dependencies":{}}"#,
        )
        .unwrap();

        // 32x32 compressible PNG + 10x10 non-4x4 skipped PNG.
        let make_png = |path: &Path, w: u32, h: u32, color: [u8; 4]| {
            let mut img = image::RgbaImage::new(w, h);
            for p in img.pixels_mut() {
                *p = image::Rgba(color);
            }
            img.save(path).unwrap();
        };
        let big_png = root.join("Assets/Big.png");
        let small_png = root.join("Assets/Small.png");
        make_png(&big_png, 32, 32, [200, 100, 50, 255]);
        make_png(&small_png, 10, 10, [50, 100, 200, 255]);
        fs::write(
            root.join("Assets/Big.png.meta"),
            "fileFormatVersion: 2\nguid: 11111111111111111111111111111111\nTextureImporter:\n  serializedVersion: 12\n  sRGBTexture: 1\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Small.png.meta"),
            "fileFormatVersion: 2\nguid: 22222222222222222222222222222222\nTextureImporter:\n  serializedVersion: 12\n  sRGBTexture: 1\n",
        )
        .unwrap();

        let project = Project::open_with_options(
            &root,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();

        let run_tex = |mode: AndroidTextureCompression, srgb: bool| -> BTreeMap<String, PathBuf> {
            let mut packed_assets = vec![
                "assets/Assets/Big.png".to_string(),
                "assets/Assets/Small.png".to_string(),
            ];
            let mut asset_index = vec![
                PackedAssetEntry {
                    guid: "11111111111111111111111111111111".into(),
                    unity_path: "Assets/Big.png".into(),
                    pack_path: "assets/Assets/Big.png".into(),
                    kind: "texture".into(),
                    main_file_id: 0,
                    main_name: None,
                    shader_name: None,
                    texture: Some(PackedTextureMeta {
                        srgb,
                        filter_mode: 1,
                        wrap_u: 0,
                        wrap_v: 0,
                        wrap_w: 0,
                        aniso_level: 1,
                        readable: false,
                        alpha_is_transparency: false,
                        is_cubemap: false,
                        mipmaps: false,
                        usage_mode: 0,
                        ignore_mipmap_limit: false,
                        sprites: Vec::new(),
                        secondary_textures: Vec::new(),
                    }),
                    audio: None,
                },
                PackedAssetEntry {
                    guid: "22222222222222222222222222222222".into(),
                    unity_path: "Assets/Small.png".into(),
                    pack_path: "assets/Assets/Small.png".into(),
                    kind: "texture".into(),
                    main_file_id: 0,
                    main_name: None,
                    shader_name: None,
                    texture: Some(PackedTextureMeta {
                        srgb: true,
                        filter_mode: 1,
                        wrap_u: 0,
                        wrap_v: 0,
                        wrap_w: 0,
                        aniso_level: 1,
                        readable: false,
                        alpha_is_transparency: false,
                        is_cubemap: false,
                        mipmaps: false,
                        usage_mode: 0,
                        ignore_mipmap_limit: false,
                        sprites: Vec::new(),
                        secondary_textures: Vec::new(),
                    }),
                    audio: None,
                },
            ];
            let mut sources = BTreeMap::new();
            sources.insert("assets/Assets/Big.png".into(), big_png.clone());
            sources.insert("assets/Assets/Small.png".into(), small_png.clone());
            compress_android_textures_incremental(
                &project,
                &mut packed_assets,
                &mut asset_index,
                &mut sources,
                mode,
            )
            .unwrap();
            sources
        };

        let s1 = run_tex(AndroidTextureCompression::Etc2, true);
        let utex_1 = s1["assets/Assets/Big.png.utex"].clone();
        assert!(utex_1.is_file());
        // Small.png stays raw PNG, and its negative .skip marker is cached.
        assert_eq!(s1["assets/Assets/Small.png"], small_png);
        let cache_dir = project.unbound_dir().join("android-tex-cache");
        let skip_files: Vec<PathBuf> = fs::read_dir(&cache_dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("skip"))
            .collect();
        assert_eq!(skip_files.len(), 1);
        let utex_mtime_1 = android_incremental::mtime_nanos(&fs::metadata(&utex_1).unwrap());
        let skip_mtime_1 = android_incremental::mtime_nanos(&fs::metadata(&skip_files[0]).unwrap());

        // Repeat run hits both .utex and .skip cache without rewriting either file.
        let s2 = run_tex(AndroidTextureCompression::Etc2, true);
        assert_eq!(s2["assets/Assets/Big.png.utex"], utex_1);
        assert_eq!(
            android_incremental::mtime_nanos(&fs::metadata(&utex_1).unwrap()),
            utex_mtime_1
        );
        assert_eq!(
            android_incremental::mtime_nanos(&fs::metadata(&skip_files[0]).unwrap()),
            skip_mtime_1
        );

        // Changing compression mode or sRGB meta invalidates to a distinct cache file.
        let s3 = run_tex(AndroidTextureCompression::Astc4x4, true);
        assert_ne!(s3["assets/Assets/Big.png.utex"], utex_1);
        let s4 = run_tex(AndroidTextureCompression::Etc2, false);
        assert_ne!(s4["assets/Assets/Big.png.utex"], utex_1);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn compress_android_textures_orients_cubemap_faces_top_down_and_preserves_controls() {
        use unbound_bundle::utex::{UtexDimension, UtexFormat};
        let root = std::env::temp_dir().join(format!(
            "unbound_android_cubemap_orient_test_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - m_BuildTarget: Android\n    m_EncodingQuality: 1\n",
        )
        .unwrap();
        fs::write(
            root.join("Packages/manifest.json"),
            r#"{"dependencies":{}}"#,
        )
        .unwrap();

        // 2:1 LatLong PNG (64x32 -> 16x16 cubemap faces): upper hemisphere red, lower hemisphere blue.
        let mut latlong = image::RgbaImage::new(64, 32);
        for y in 0..32 {
            let c = if y < 16 {
                image::Rgba([240, 20, 20, 255])
            } else {
                image::Rgba([20, 20, 240, 255])
            };
            for x in 0..64 {
                latlong.put_pixel(x, y, c);
            }
        }
        let cube_comp = root.join("Assets/EnvComp.png");
        let cube_raw = root.join("Assets/EnvRaw.png");
        latlong.save(&cube_comp).unwrap();
        latlong.save(&cube_raw).unwrap();

        // 2:1 LatLong HDR EXR (32x16 -> 8x8 cubemap faces) with explicit ASTC_HDR_4x4 override.
        // `encode_rgba_f32(..., true)` writes top-down rows directly to OpenEXR:
        // upper hemisphere (y=0..8) = [4.0, 0.25, 0.25, 1.0], lower hemisphere = [0.25, 0.25, 4.0, 1.0].
        let mut exr_px = Vec::with_capacity(32 * 16 * 4);
        for y in 0..16 {
            let c = if y < 8 {
                [4.0f32, 0.25, 0.25, 1.0]
            } else {
                [0.25f32, 0.25, 4.0, 1.0]
            };
            for _x in 0..32 {
                exr_px.extend_from_slice(&c);
            }
        }
        let exr_bytes = unbound_assets::image_io::encode_rgba_f32(32, 16, &exr_px, true).unwrap();
        let cube_hdr = root.join("Assets/EnvHdr.exr");
        fs::write(&cube_hdr, &exr_bytes).unwrap();

        // 2D control (16x16 PNG: top half red, bottom half blue).
        let mut ctrl = image::RgbaImage::new(16, 16);
        for y in 0..16 {
            let c = if y < 8 {
                image::Rgba([240, 20, 20, 255])
            } else {
                image::Rgba([20, 20, 240, 255])
            };
            for x in 0..16 {
                ctrl.put_pixel(x, y, c);
            }
        }
        let ctrl_2d = root.join("Assets/Ctrl2D.png");
        ctrl.save(&ctrl_2d).unwrap();

        fs::write(
            root.join("Assets/EnvComp.png.meta"),
            "fileFormatVersion: 2\nguid: 30000000000000000000000000000001\nTextureImporter:\n  serializedVersion: 12\n  textureShape: 2\n  generateCubemap: 6\n  enableMipMap: 1\n  sRGBTexture: 1\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/EnvRaw.png.meta"),
            "fileFormatVersion: 2\nguid: 30000000000000000000000000000002\nTextureImporter:\n  serializedVersion: 12\n  textureShape: 2\n  generateCubemap: 6\n  enableMipMap: 1\n  isReadable: 1\n  sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    textureCompression: 0\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/EnvHdr.exr.meta"),
            "fileFormatVersion: 2\nguid: 30000000000000000000000000000003\nTextureImporter:\n  serializedVersion: 12\n  textureShape: 2\n  generateCubemap: 6\n  enableMipMap: 1\n  sRGBTexture: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    textureFormat: 66\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Ctrl2D.png.meta"),
            "fileFormatVersion: 2\nguid: 30000000000000000000000000000004\nTextureImporter:\n  serializedVersion: 12\n  textureShape: 1\n  enableMipMap: 0\n  sRGBTexture: 1\n",
        )
        .unwrap();

        let project = Project::open_with_options(
            &root,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();

        let make_entry = |guid: &str,
                          name: &str,
                          srgb: bool,
                          readable: bool,
                          is_cubemap: bool,
                          mipmaps: bool| {
            PackedAssetEntry {
                guid: guid.into(),
                unity_path: format!("Assets/{name}"),
                pack_path: format!("assets/Assets/{name}"),
                kind: "texture".into(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: Some(PackedTextureMeta {
                    srgb,
                    filter_mode: 1,
                    wrap_u: 1,
                    wrap_v: 1,
                    wrap_w: 1,
                    aniso_level: 1,
                    readable,
                    alpha_is_transparency: false,
                    is_cubemap,
                    mipmaps,
                    usage_mode: 0,
                    ignore_mipmap_limit: false,
                    sprites: Vec::new(),
                    secondary_textures: Vec::new(),
                }),
                audio: None,
            }
        };

        for (mode, expected_fmt) in [
            (AndroidTextureCompression::Etc2, UtexFormat::Etc2Rgb8),
            (AndroidTextureCompression::Astc4x4, UtexFormat::Astc4x4),
        ] {
            let mut packed_assets = vec![
                "assets/Assets/EnvComp.png".to_string(),
                "assets/Assets/EnvRaw.png".to_string(),
                "assets/Assets/EnvHdr.exr".to_string(),
                "assets/Assets/Ctrl2D.png".to_string(),
            ];
            let mut asset_index = vec![
                make_entry(
                    "30000000000000000000000000000001",
                    "EnvComp.png",
                    true,
                    false,
                    true,
                    true,
                ),
                make_entry(
                    "30000000000000000000000000000002",
                    "EnvRaw.png",
                    true,
                    true,
                    true,
                    true,
                ),
                make_entry(
                    "30000000000000000000000000000003",
                    "EnvHdr.exr",
                    false,
                    false,
                    true,
                    true,
                ),
                make_entry(
                    "30000000000000000000000000000004",
                    "Ctrl2D.png",
                    true,
                    false,
                    false,
                    false,
                ),
            ];
            let mut sources = BTreeMap::new();
            sources.insert("assets/Assets/EnvComp.png".into(), cube_comp.clone());
            sources.insert("assets/Assets/EnvRaw.png".into(), cube_raw.clone());
            sources.insert("assets/Assets/EnvHdr.exr".into(), cube_hdr.clone());
            sources.insert("assets/Assets/Ctrl2D.png".into(), ctrl_2d.clone());

            compress_android_textures_incremental(
                &project,
                &mut packed_assets,
                &mut asset_index,
                &mut sources,
                mode,
            )
            .unwrap();

            // 1) Compressed LDR cubemap (ETC2 / ASTC): top-down on every side face across mips.
            let comp_utex = unbound_bundle::utex::decode(
                &fs::read(&sources["assets/Assets/EnvComp.png.utex"]).unwrap(),
            )
            .unwrap();
            assert_eq!(comp_utex.dimension, UtexDimension::Cube);
            assert_eq!(comp_utex.format, expected_fmt);
            for face in [0u32, 1, 4, 5] {
                for mip in [0u16, 1] {
                    let sub = comp_utex.subresource(face, mip).unwrap();
                    let rgba = unbound_bundle::utex::decode_to_rgba8(
                        comp_utex.format,
                        sub.width,
                        sub.height,
                        &sub.data,
                    )
                    .unwrap();
                    let w = sub.width as usize;
                    let h = sub.height as usize;
                    let top = &rgba[(w / 2) * 4..(w / 2) * 4 + 4];
                    let bot_off = ((h - 1) * w + (w / 2)) * 4;
                    let bot = &rgba[bot_off..bot_off + 4];
                    assert!(
                        top[0] > 180 && top[2] < 80,
                        "{mode:?} face {face} mip {mip} top row must be red upper hemisphere, got {top:?}"
                    );
                    assert!(
                        bot[2] > 180 && bot[0] < 80,
                        "{mode:?} face {face} mip {mip} bottom row must be blue lower hemisphere, got {bot:?}"
                    );
                }
            }

            // 2) Compressed ASTC_HDR cubemap: top-down on side faces (row 0 high-red, last row high-blue).
            let hdr_utex = unbound_bundle::utex::decode(
                &fs::read(&sources["assets/Assets/EnvHdr.exr.utex"]).unwrap(),
            )
            .unwrap();
            assert_eq!(hdr_utex.dimension, UtexDimension::Cube);
            assert_eq!(hdr_utex.format, UtexFormat::AstcHdr4x4);
            for face in [0u32, 1, 4, 5] {
                let sub = hdr_utex.subresource(face, 0).unwrap();
                let f32_bytes = unbound_bundle::utex::decode_to_rgba32f(
                    hdr_utex.format,
                    sub.width,
                    sub.height,
                    &sub.data,
                )
                .unwrap();
                let w = sub.width as usize;
                let h = sub.height as usize;
                let top_off = (w / 2) * 16;
                let bot_off = ((h - 1) * w + (w / 2)) * 16;
                let top_r = f32::from_le_bytes(f32_bytes[top_off..top_off + 4].try_into().unwrap());
                let top_b =
                    f32::from_le_bytes(f32_bytes[top_off + 8..top_off + 12].try_into().unwrap());
                let bot_r = f32::from_le_bytes(f32_bytes[bot_off..bot_off + 4].try_into().unwrap());
                let bot_b =
                    f32::from_le_bytes(f32_bytes[bot_off + 8..bot_off + 12].try_into().unwrap());
                assert!(
                    top_r > 1.5 && top_b < 0.75 && top_r > top_b * 2.0,
                    "{mode:?} HDR face {face} top row must be upper-hemisphere red radiance, got r={top_r} b={top_b}"
                );
                assert!(
                    bot_b > 1.5 && bot_r < 0.75 && bot_b > bot_r * 2.0,
                    "{mode:?} HDR face {face} bottom row must be lower-hemisphere blue radiance, got r={bot_r} b={bot_b}"
                );
            }

            // 3) Uncompressed readable cubemap: `.utex` stays bottom-up for CPU GetPixels
            //    (row 0 = blue, last row = red); mobile runtime flips it on GPU upload.
            let raw_utex = unbound_bundle::utex::decode(
                &fs::read(&sources["assets/Assets/EnvRaw.png.utex"]).unwrap(),
            )
            .unwrap();
            assert_eq!(raw_utex.dimension, UtexDimension::Cube);
            assert_eq!(raw_utex.format, UtexFormat::Rgba8);
            let raw_f0 = raw_utex.subresource(0, 0).unwrap();
            let rw = raw_f0.width as usize;
            let rh = raw_f0.height as usize;
            let r0 = &raw_f0.data[(rw / 2) * 4..(rw / 2) * 4 + 4];
            let rl_off = ((rh - 1) * rw + (rw / 2)) * 4;
            let rl = &raw_f0.data[rl_off..rl_off + 4];
            assert!(
                r0[2] > 180 && r0[0] < 80,
                "{mode:?} uncompressed cubemap `.utex` row 0 must stay bottom-up blue, got {r0:?}"
            );
            assert!(
                rl[0] > 180 && rl[2] < 80,
                "{mode:?} uncompressed cubemap `.utex` last row must stay bottom-up red, got {rl:?}"
            );

            // 4) Control: 2D compressed texture stays bottom-up (row 0 = blue, last row = red).
            let c2d_utex = unbound_bundle::utex::decode(
                &fs::read(&sources["assets/Assets/Ctrl2D.png.utex"]).unwrap(),
            )
            .unwrap();
            assert_eq!(c2d_utex.dimension, UtexDimension::Tex2D);
            assert_eq!(c2d_utex.format, expected_fmt);
            let sub2d = c2d_utex.subresource(0, 0).unwrap();
            let rgba2d = unbound_bundle::utex::decode_to_rgba8(
                c2d_utex.format,
                sub2d.width,
                sub2d.height,
                &sub2d.data,
            )
            .unwrap();
            let w2 = sub2d.width as usize;
            let h2 = sub2d.height as usize;
            let t0 = &rgba2d[(w2 / 2) * 4..(w2 / 2) * 4 + 4];
            let tl_off = ((h2 - 1) * w2 + (w2 / 2)) * 4;
            let tl = &rgba2d[tl_off..tl_off + 4];
            assert!(
                t0[2] > 180 && t0[0] < 80,
                "{mode:?} 2D control row 0 must remain bottom-up blue, got {t0:?}"
            );
            assert!(
                tl[0] > 180 && tl[2] < 80,
                "{mode:?} 2D control last row must remain bottom-up red, got {tl:?}"
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn compress_android_textures_downscales_sprites_to_utex_and_non_4x4_png() {
        let root = std::env::temp_dir().join(format!(
            "unbound_android_sprite_downscale_test_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - m_BuildTarget: Android\n    m_EncodingQuality: 1\n",
        )
        .unwrap();
        fs::write(
            root.join("Packages/manifest.json"),
            r#"{"dependencies":{}}"#,
        )
        .unwrap();

        let make_two_tone_png = |path: &Path, w: u32, h: u32, top: [u8; 4], bottom: [u8; 4]| {
            let mut img = image::RgbaImage::new(w, h);
            for y in 0..h {
                let c = if y < h / 2 { top } else { bottom };
                for x in 0..w {
                    img.put_pixel(x, y, image::Rgba(c));
                }
            }
            img.save(path).unwrap();
        };
        let make_two_tone_jpg = |path: &Path, w: u32, h: u32, top: [u8; 3], bottom: [u8; 3]| {
            let mut img = image::RgbImage::new(w, h);
            for y in 0..h {
                let c = if y < h / 2 { top } else { bottom };
                for x in 0..w {
                    img.put_pixel(x, y, image::Rgb(c));
                }
            }
            img.save(path).unwrap();
        };
        // 1. 128x128 Sprite with DefaultTexturePlatform maxTextureSize=64 (Android overridden=0)
        //    -> downscales to 64x64 (4x4 aligned) -> ETC2 .utex!
        let pot_sprite = root.join("Assets/Icon.png");
        make_two_tone_png(
            &pot_sprite,
            128,
            128,
            [220, 40, 80, 200],
            [40, 80, 220, 200],
        );
        fs::write(
            root.join("Assets/Icon.png.meta"),
            "fileFormatVersion: 2\nguid: 33333333333333333333333333333333\nTextureImporter:\n  textureType: 8\n  alphaIsTransparency: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 64\n    textureCompression: 1\n    overridden: 0\n  - buildTarget: Android\n    maxTextureSize: 2048\n    textureCompression: 1\n    overridden: 0\n",
        )
        .unwrap();

        // 2. 100x256 non-4x4-ratio alpha Sprite with Android maxTextureSize=64 & textureCompression=1
        //    -> fit_max_size(100, 256, 64) = 25x64 (25 % 4 != 0) -> NPOT ETC2 RGBA8 `.utex`
        //    preserving exact 25x64 logical dimensions and bottom-up row orientation!
        let non4_sprite = root.join("Assets/TallBanner.png");
        make_two_tone_png(
            &non4_sprite,
            100,
            256,
            [240, 20, 30, 180],
            [20, 40, 240, 180],
        );
        fs::write(
            root.join("Assets/TallBanner.png.meta"),
            "fileFormatVersion: 2\nguid: 44444444444444444444444444444444\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  alphaIsTransparency: 1\n  mipmaps:\n    enableMipMap: 0\n  platformSettings:\n  - buildTarget: Android\n    maxTextureSize: 64\n    textureCompression: 1\n    overridden: 1\n",
        )
        .unwrap();

        // 2b. 100x256 uncompressed non-4x4 alpha Sprite with Android maxTextureSize=64
        //     -> downscaled to 25x64 cached RGBA8 `.resized.png` preserving top=red, bottom=blue!
        let uncomp_non4_alpha = root.join("Assets/CrispAlphaBanner.png");
        make_two_tone_png(
            &uncomp_non4_alpha,
            100,
            256,
            [240, 20, 30, 180],
            [20, 40, 240, 180],
        );
        fs::write(
            root.join("Assets/CrispAlphaBanner.png.meta"),
            "fileFormatVersion: 2\nguid: 44444444444444444444444444444445\nTextureImporter:\n  textureType: 8\n  alphaIsTransparency: 1\n  platformSettings:\n  - buildTarget: Android\n    maxTextureSize: 64\n    textureCompression: 0\n    overridden: 1\n",
        )
        .unwrap();

        // 3. 128x128 uncompressed opaque Sprite with Android maxTextureSize=32
        //    -> downscaled to 32x32 cached RGB8 .resized.png preserving top=green, bottom=yellow!
        let uncomp_sprite = root.join("Assets/CrispUi.png");
        make_two_tone_png(
            &uncomp_sprite,
            128,
            128,
            [20, 230, 30, 255],
            [240, 230, 20, 255],
        );
        fs::write(
            root.join("Assets/CrispUi.png.meta"),
            "fileFormatVersion: 2\nguid: 55555555555555555555555555555555\nTextureImporter:\n  textureType: 8\n  platformSettings:\n  - buildTarget: Android\n    maxTextureSize: 32\n    textureCompression: 0\n    overridden: 1\n",
        )
        .unwrap();

        // 4. 100x256 opaque JPEG with Android maxTextureSize=64
        //    -> downscaled to 25x64 cached .resized.jpg preserving top=red, bottom=cyan!
        let non4_jpg = root.join("Assets/SkyCard.jpg");
        make_two_tone_jpg(&non4_jpg, 100, 256, [240, 20, 20], [20, 230, 230]);
        fs::write(
            root.join("Assets/SkyCard.jpg.meta"),
            "fileFormatVersion: 2\nguid: 66666666666666666666666666666666\nTextureImporter:\n  textureType: 8\n  platformSettings:\n  - buildTarget: Android\n    maxTextureSize: 64\n    textureCompression: 1\n    overridden: 1\n",
        )
        .unwrap();

        let project = Project::open_with_options(
            &root,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();

        let make_entry = |guid: &str, upath: &str, ppath: &str| PackedAssetEntry {
            guid: guid.into(),
            unity_path: upath.into(),
            pack_path: ppath.into(),
            kind: "texture".into(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: Some(PackedTextureMeta {
                srgb: true,
                filter_mode: 1,
                wrap_u: 1,
                wrap_v: 1,
                wrap_w: 1,
                aniso_level: 1,
                readable: false,
                alpha_is_transparency: true,
                is_cubemap: false,
                mipmaps: false,
                usage_mode: 0,
                ignore_mipmap_limit: false,
                sprites: Vec::new(),
                secondary_textures: Vec::new(),
            }),
            audio: None,
        };

        let mut packed_assets = vec![
            "assets/Assets/Icon.png".to_string(),
            "assets/Assets/TallBanner.png".to_string(),
            "assets/Assets/CrispUi.png".to_string(),
            "assets/Assets/SkyCard.jpg".to_string(),
            "assets/Assets/CrispAlphaBanner.png".to_string(),
        ];
        let mut asset_index = vec![
            make_entry(
                "33333333333333333333333333333333",
                "Assets/Icon.png",
                "assets/Assets/Icon.png",
            ),
            make_entry(
                "44444444444444444444444444444444",
                "Assets/TallBanner.png",
                "assets/Assets/TallBanner.png",
            ),
            make_entry(
                "55555555555555555555555555555555",
                "Assets/CrispUi.png",
                "assets/Assets/CrispUi.png",
            ),
            make_entry(
                "66666666666666666666666666666666",
                "Assets/SkyCard.jpg",
                "assets/Assets/SkyCard.jpg",
            ),
            make_entry(
                "44444444444444444444444444444445",
                "Assets/CrispAlphaBanner.png",
                "assets/Assets/CrispAlphaBanner.png",
            ),
        ];
        let mut sources = BTreeMap::new();
        sources.insert("assets/Assets/Icon.png".into(), pot_sprite.clone());
        sources.insert("assets/Assets/TallBanner.png".into(), non4_sprite.clone());
        sources.insert("assets/Assets/CrispUi.png".into(), uncomp_sprite.clone());
        sources.insert("assets/Assets/SkyCard.jpg".into(), non4_jpg.clone());
        sources.insert(
            "assets/Assets/CrispAlphaBanner.png".into(),
            uncomp_non4_alpha.clone(),
        );

        compress_android_textures_incremental(
            &project,
            &mut packed_assets,
            &mut asset_index,
            &mut sources,
            AndroidTextureCompression::Etc2,
        )
        .unwrap();

        // 1. Icon.png -> 64x64 ETC2 .utex
        assert_eq!(asset_index[0].pack_path, "assets/Assets/Icon.png.utex");
        let utex_bytes = fs::read(&sources["assets/Assets/Icon.png.utex"]).unwrap();
        let parsed = unbound_bundle::utex::decode(&utex_bytes).unwrap();
        assert_eq!((parsed.width, parsed.height), (64, 64));

        // 2. TallBanner.png (compressed NPOT alpha sprite) -> 25x64 NPOT ETC2 RGBA8 .utex
        //    preserving exact logical dimensions and bottom-up Unity orientation (row 59=red, row 4=blue).
        assert_eq!(
            asset_index[1].pack_path,
            "assets/Assets/TallBanner.png.utex"
        );
        let banner_utex_bytes = fs::read(&sources["assets/Assets/TallBanner.png.utex"]).unwrap();
        let banner_parsed = unbound_bundle::utex::decode(&banner_utex_bytes).unwrap();
        assert_eq!((banner_parsed.width, banner_parsed.height), (25, 64));
        assert_eq!(
            banner_parsed.format,
            unbound_bundle::utex::UtexFormat::Etc2Rgba8
        );
        let banner_rgba = unbound_bundle::utex::decode_to_rgba8(
            banner_parsed.format,
            banner_parsed.width,
            banner_parsed.height,
            banner_parsed.blocks(),
        )
        .unwrap();
        let banner_top = &banner_rgba[(59 * 25 + 12) * 4..][..4];
        let banner_bot = &banner_rgba[(4 * 25 + 12) * 4..][..4];
        assert!(
            banner_top[0] > 200 && banner_top[2] < 60 && banner_top[3] > 150,
            "TallBanner.utex top pixel (bottom-up row 59) should be red: {banner_top:?}"
        );
        assert!(
            banner_bot[2] > 200 && banner_bot[0] < 60 && banner_bot[3] > 150,
            "TallBanner.utex bottom pixel (bottom-up row 4) should be blue: {banner_bot:?}"
        );

        // 2b. CrispAlphaBanner.png (uncompressed NPOT alpha) -> 25x64 cached PNG with preserved top-down orientation
        assert_eq!(
            asset_index[4].pack_path,
            "assets/Assets/CrispAlphaBanner.png"
        );
        let alpha_banner_file = &sources["assets/Assets/CrispAlphaBanner.png"];
        assert_ne!(alpha_banner_file, &uncomp_non4_alpha);
        let alpha_banner_img = image::open(alpha_banner_file).unwrap().to_rgba8();
        assert_eq!(
            (alpha_banner_img.width(), alpha_banner_img.height()),
            (25, 64)
        );
        let alpha_top = alpha_banner_img.get_pixel(12, 4).0;
        let alpha_bot = alpha_banner_img.get_pixel(12, 59).0;
        assert!(
            alpha_top[0] > 200 && alpha_top[2] < 60 && alpha_top[3] > 150,
            "CrispAlphaBanner top pixel should be red (not inverted): {alpha_top:?}"
        );
        assert!(
            alpha_bot[2] > 200 && alpha_bot[0] < 60 && alpha_bot[3] > 150,
            "CrispAlphaBanner bottom pixel should be blue (not inverted): {alpha_bot:?}"
        );

        // 3. CrispUi.png (opaque uncompressed) -> 32x32 cached RGB8 PNG preserving orientation
        assert_eq!(asset_index[2].pack_path, "assets/Assets/CrispUi.png");
        let crisp_file = &sources["assets/Assets/CrispUi.png"];
        assert_ne!(crisp_file, &uncomp_sprite);
        let crisp_img = image::open(crisp_file).unwrap().to_rgb8();
        assert_eq!((crisp_img.width(), crisp_img.height()), (32, 32));
        let crisp_top = crisp_img.get_pixel(16, 4).0;
        let crisp_bot = crisp_img.get_pixel(16, 27).0;
        assert!(
            crisp_top[1] > 200 && crisp_top[0] < 60,
            "CrispUi top pixel should be green (not inverted): {crisp_top:?}"
        );
        assert!(
            crisp_bot[0] > 200 && crisp_bot[1] > 200 && crisp_bot[2] < 60,
            "CrispUi bottom pixel should be yellow (not inverted): {crisp_bot:?}"
        );

        // 4. SkyCard.jpg (opaque JPEG) -> 25x64 cached JPEG preserving top-down orientation
        assert_eq!(asset_index[3].pack_path, "assets/Assets/SkyCard.jpg");
        let jpg_file = &sources["assets/Assets/SkyCard.jpg"];
        assert_ne!(jpg_file, &non4_jpg);
        let jpg_img = image::open(jpg_file).unwrap().to_rgb8();
        assert_eq!((jpg_img.width(), jpg_img.height()), (25, 64));
        let jpg_top = jpg_img.get_pixel(12, 4).0;
        let jpg_bot = jpg_img.get_pixel(12, 59).0;
        assert!(
            jpg_top[0] > 200 && jpg_top[1] < 60 && jpg_top[2] < 60,
            "SkyCard JPEG top pixel should be red (not inverted): {jpg_top:?}"
        );
        assert!(
            jpg_bot[1] > 190 && jpg_bot[2] > 190 && jpg_bot[0] < 60,
            "SkyCard JPEG bottom pixel should be cyan (not inverted): {jpg_bot:?}"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn bake_android_models_incremental_ignores_unrelated_cs_and_invalidates_on_mask_edit() {
        let root = std::env::temp_dir().join(format!(
            "unbound_android_model_inc_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets/Models")).unwrap();
        fs::create_dir_all(root.join("Assets/Scripts")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - m_BuildTarget: Android\n    m_EncodingQuality: 1\n",
        )
        .unwrap();
        fs::write(
            root.join("Packages/manifest.json"),
            r#"{"dependencies":{}}"#,
        )
        .unwrap();

        let obj_path = root.join("Assets/Models/Tri.obj");
        fs::write(&obj_path, "o Tri\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        fs::write(
            root.join("Assets/Models/Tri.obj.meta"),
            "fileFormatVersion: 2\nguid: 33333333333333333333333333333333\nModelImporter:\n",
        )
        .unwrap();

        let mask_path = root.join("Assets/Models/Body.mask");
        fs::write(
            &mask_path,
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!319 &31900000\nAvatarMask:\n  m_Name: BodyV1\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Models/Body.mask.meta"),
            "fileFormatVersion: 2\nguid: 44444444444444444444444444444444\n",
        )
        .unwrap();

        let project = Project::open_with_options(
            &root,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();

        let run_models = || -> PathBuf {
            let db = project.asset_db();
            let mut packed_assets = vec!["assets/Assets/Models/Tri.obj".to_string()];
            let mut asset_index = vec![PackedAssetEntry {
                guid: "33333333333333333333333333333333".into(),
                unity_path: "Assets/Models/Tri.obj".into(),
                pack_path: "assets/Assets/Models/Tri.obj".into(),
                kind: "model".into(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            }];
            let mut sources = BTreeMap::new();
            sources.insert("assets/Assets/Models/Tri.obj".into(), obj_path.clone());
            bake_android_models_incremental(
                &project,
                &db,
                &mut packed_assets,
                &mut asset_index,
                &mut sources,
            )
            .unwrap();
            sources["assets/Assets/Models/Tri.obj.umesh"].clone()
        };

        let umesh_1 = run_models();
        assert!(umesh_1.is_file());
        let umesh_mtime_1 = android_incremental::mtime_nanos(&fs::metadata(&umesh_1).unwrap());

        // Adding/editing/renaming an unrelated C# script must NOT invalidate the model cache.
        fs::write(root.join("Assets/Scripts/Foo.cs"), "public class Foo {}").unwrap();
        fs::write(
            root.join("Assets/Scripts/Foo.cs.meta"),
            "fileFormatVersion: 2\nguid: 55555555555555555555555555555555\n",
        )
        .unwrap();
        let umesh_2 = run_models();
        assert_eq!(umesh_2, umesh_1);
        assert_eq!(
            android_incremental::mtime_nanos(&fs::metadata(&umesh_2).unwrap()),
            umesh_mtime_1
        );

        fs::rename(
            root.join("Assets/Scripts/Foo.cs"),
            root.join("Assets/Scripts/Bar.cs"),
        )
        .unwrap();
        fs::rename(
            root.join("Assets/Scripts/Foo.cs.meta"),
            root.join("Assets/Scripts/Bar.cs.meta"),
        )
        .unwrap();
        let umesh_2b = run_models();
        assert_eq!(
            umesh_2b, umesh_1,
            "renaming unrelated .cs must keep model cache"
        );
        assert_eq!(
            android_incremental::mtime_nanos(&fs::metadata(&umesh_2b).unwrap()),
            umesh_mtime_1
        );

        // Editing the .mask file's contents MUST invalidate to a new .umesh cache file.
        fs::write(
            &mask_path,
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!319 &31900000\nAvatarMask:\n  m_Name: BodyV2\n",
        )
        .unwrap();
        let umesh_3 = run_models();
        assert_ne!(umesh_3, umesh_1);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn udoc_incremental_cache_invalidates_on_prefab_rename_and_missing_parent_variant() {
        let root = std::env::temp_dir().join(format!(
            "unbound_android_udoc_rename_variant_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets/Scenes")).unwrap();
        fs::create_dir_all(root.join("Assets/Prefabs")).unwrap();

        let inner_guid = "11111111111111111111111111111111";
        let parent_guid = "22222222222222222222222222222222";
        let variant_guid = "33333333333333333333333333333333";

        let write_with_meta = |path: &Path, guid: &str, yaml: &str| {
            fs::write(path, yaml).unwrap();
            fs::write(
                format!("{}.meta", path.display()),
                format!("fileFormatVersion: 2\nguid: {guid}\n"),
            )
            .unwrap();
        };

        // 1. Inner prefab whose root m_Name is derived from its filename stem (`Inner`).
        let inner_yaml = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &100\nGameObject:\n  m_Name: IgnoredOriginal\n  m_Component:\n  - component: {fileID: 101}\n--- !u!4 &101\nTransform:\n  m_GameObject: {fileID: 100}\n";
        let inner_v1 = root.join("Assets/Prefabs/Inner.prefab");
        write_with_meta(&inner_v1, inner_guid, inner_yaml);

        // 2. Variant prefab whose root is an instance of `parent_guid` (initially missing!).
        let variant_path = root.join("Assets/Prefabs/MissingParentVariant.prefab");
        write_with_meta(
            &variant_path,
            variant_guid,
            &format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1001 &500\nPrefabInstance:\n  m_Modification:\n    m_Modifications: []\n  m_SourcePrefab: {{fileID: 100100000, guid: {parent_guid}, type: 3}}\n"
            ),
        );

        // 3. Scene referencing both `inner_guid` and `variant_guid`.
        let scene_path = root.join("Assets/Scenes/Check.unity");
        fs::write(
            &scene_path,
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1001 &600\nPrefabInstance:\n  m_Modification:\n    m_Modifications: []\n  m_SourcePrefab: {{fileID: 100100000, guid: {inner_guid}, type: 3}}\n--- !u!1001 &601\nPrefabInstance:\n  m_Modification:\n    m_Modifications: []\n  m_SourcePrefab: {{fileID: 100100000, guid: {variant_guid}, type: 3}}\n"
            ),
        )
        .unwrap();

        let cache_dir = root.join("cache");
        let run_bake = |inner_rel: &str,
                        inner_abs: &Path,
                        include_parent: bool|
         -> BTreeMap<String, PathBuf> {
            let assets_dir = root.join("Assets");
            let db = unbound_project::AssetDb::scan(&[unbound_project::assetdb::Root {
                dir: &assets_dir,
                virtual_path: "Assets".to_string(),
            }]);
            let mut scenes = vec![PackedScene {
                build_index: 0,
                unity_path: "Assets/Scenes/Check.unity".into(),
                pack_path: "scenes/0.unity".into(),
            }];
            let mut asset_index = vec![
                PackedAssetEntry {
                    guid: inner_guid.into(),
                    unity_path: inner_rel.into(),
                    pack_path: format!("assets/{inner_rel}"),
                    kind: "prefab".into(),
                    main_file_id: 0,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
                PackedAssetEntry {
                    guid: variant_guid.into(),
                    unity_path: "Assets/Prefabs/MissingParentVariant.prefab".into(),
                    pack_path: "assets/Assets/Prefabs/MissingParentVariant.prefab".into(),
                    kind: "prefab".into(),
                    main_file_id: 0,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
            ];
            let mut sources = BTreeMap::new();
            sources.insert("scenes/0.unity".into(), scene_path.clone());
            sources.insert(format!("assets/{inner_rel}"), inner_abs.to_path_buf());
            sources.insert(
                "assets/Assets/Prefabs/MissingParentVariant.prefab".into(),
                variant_path.clone(),
            );
            if include_parent {
                let parent_path = root.join("Assets/Prefabs/LateParent.prefab");
                asset_index.push(PackedAssetEntry {
                    guid: parent_guid.into(),
                    unity_path: "Assets/Prefabs/LateParent.prefab".into(),
                    pack_path: "assets/Assets/Prefabs/LateParent.prefab".into(),
                    kind: "prefab".into(),
                    main_file_id: 0,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                });
                sources.insert(
                    "assets/Assets/Prefabs/LateParent.prefab".into(),
                    parent_path,
                );
            }
            let mut packed_assets: Vec<String> =
                asset_index.iter().map(|e| e.pack_path.clone()).collect();
            bake_android_yaml_documents_incremental(
                &db,
                &cache_dir,
                &mut scenes,
                &mut packed_assets,
                &mut asset_index,
                &mut sources,
            )
            .unwrap();
            sources
        };

        let decode_go_names = |udoc_path: &Path| -> Vec<String> {
            let bytes = fs::read(udoc_path).unwrap();
            let raw = unbound_bundle::udoc::decode(&bytes).unwrap();
            let docs = unbound_scene::decode_documents(&raw).unwrap();
            docs.into_iter()
                .filter(|d| d.class_id == 1)
                .map(|d| {
                    d.body
                        .get("m_Name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string()
                })
                .collect()
        };

        // Run 1: Inner is named `Inner`; parent of variant is missing.
        let s1 = run_bake("Assets/Prefabs/Inner.prefab", &inner_v1, false);
        let names1 = decode_go_names(&s1["scenes/0.unity.udoc"]);
        assert!(names1.contains(&"Inner".to_string()), "got {names1:?}");
        assert!(!names1.contains(&"MissingParentVariant".to_string()));

        // Run 2: Rename Inner.prefab -> RenamedInner.prefab with IDENTICAL bytes & GUID!
        let inner_v2 = root.join("Assets/Prefabs/RenamedInner.prefab");
        fs::rename(&inner_v1, &inner_v2).unwrap();
        fs::rename(
            format!("{}.meta", inner_v1.display()),
            format!("{}.meta", inner_v2.display()),
        )
        .unwrap();
        let s2 = run_bake("Assets/Prefabs/RenamedInner.prefab", &inner_v2, false);
        let names2 = decode_go_names(&s2["scenes/0.unity.udoc"]);
        assert!(
            names2.contains(&"RenamedInner".to_string()),
            "renaming prefab with identical bytes/GUID must invalidate scene .udoc; got {names2:?}"
        );

        // Run 3: Add the previously missing parent prefab (without editing the variant or scene!).
        let parent_path = root.join("Assets/Prefabs/LateParent.prefab");
        write_with_meta(
            &parent_path,
            parent_guid,
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &700\nGameObject:\n  m_Name: LateParent\n  m_Component:\n  - component: {fileID: 701}\n--- !u!4 &701\nTransform:\n  m_GameObject: {fileID: 700}\n",
        );
        let s3 = run_bake("Assets/Prefabs/RenamedInner.prefab", &inner_v2, true);
        let names3 = decode_go_names(&s3["scenes/0.unity.udoc"]);
        assert!(
            names3.contains(&"MissingParentVariant".to_string()),
            "adding missing parent prefab must invalidate both variant and scene .udoc; got {names3:?}"
        );
        let variant_names3 =
            decode_go_names(&s3["assets/Assets/Prefabs/MissingParentVariant.prefab.udoc"]);
        assert!(
            variant_names3.contains(&"MissingParentVariant".to_string()),
            "adding missing parent prefab must invalidate variant .udoc; got {variant_names3:?}"
        );

        let _ = fs::remove_dir_all(&root);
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
    fn android_openssl_cache_dir_scopes_by_min_sdk_and_verifies_sha256() {
        let base = Path::new("/tmp/openssl-cache");
        let dir_21 = android_openssl_abi_cache_dir(base, AndroidAbi::Arm64V8a, 21);
        let dir_24 = android_openssl_abi_cache_dir(base, AndroidAbi::Arm64V8a, 24);
        let dir_28 = android_openssl_abi_cache_dir(base, AndroidAbi::Arm64V8a, 28);
        assert_eq!(dir_21, dir_24, "min_sdk < 24 clamps to effective API 24");
        assert_ne!(
            dir_24, dir_28,
            "distinct min_sdk values must not share OpenSSL cache directories"
        );
        assert!(dir_28.to_string_lossy().contains("api-28"));

        let root = std::env::temp_dir().join(format!(
            "unbound_android_openssl_sha256_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let file = root.join("sample.tar.gz");
        fs::write(&file, b"hello openssl").unwrap();
        // SHA-256("hello openssl")
        let good = "853867ce5b3bea173bc7b3b2c5f5f74445c9be20f9fcfe96eb65e2b9ce62fa29";
        verify_file_sha256(&file, good).unwrap();
        let err = verify_file_sha256(&file, ANDROID_OPENSSL_SHA256).unwrap_err();
        assert!(
            err.to_string().contains("SHA-256 mismatch"),
            "unexpected error: {err}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn android_tex_cache_key_includes_identity_version_gamma_and_length_framing() {
        let base = android_tex_cache_key(
            17,
            3,
            unbound_assets::TextureImporter::VERSION,
            "id-a",
            "etc2",
            "png",
            &[1, 0, 0, 0, 1, 1, 0, 0],
            1024,
            "src-hash",
            b"meta",
        );
        let diff_gamma = android_tex_cache_key(
            17,
            3,
            unbound_assets::TextureImporter::VERSION,
            "id-a",
            "etc2",
            "png",
            &[1, 0, 0, 0, 0, 1, 0, 0],
            1024,
            "src-hash",
            b"meta",
        );
        let diff_importer = android_tex_cache_key(
            17,
            3,
            unbound_assets::TextureImporter::VERSION + 1,
            "id-a",
            "etc2",
            "png",
            &[1, 0, 0, 0, 1, 1, 0, 0],
            1024,
            "src-hash",
            b"meta",
        );
        let diff_identity = android_tex_cache_key(
            17,
            3,
            unbound_assets::TextureImporter::VERSION,
            "id-b",
            "etc2",
            "png",
            &[1, 0, 0, 0, 1, 1, 0, 0],
            1024,
            "src-hash",
            b"meta",
        );
        // Length-framing prevents concatenation boundary ambiguity ("ab"+"c" vs "a"+"bc").
        let split_a = android_tex_cache_key(17, 3, 1, "id", "ab", "c", &[0], 0, "h", b"");
        let split_b = android_tex_cache_key(17, 3, 1, "id", "a", "bc", &[0], 0, "h", b"");

        assert_ne!(base, diff_gamma, "gamma color space must affect cache key");
        assert_ne!(
            base, diff_importer,
            "TextureImporter::VERSION must affect cache key"
        );
        assert_ne!(base, diff_identity, "source identity must affect cache key");
        assert_ne!(
            split_a, split_b,
            "length-framed cache keys must not collide across field boundaries"
        );
    }

    #[test]
    fn android_mbedtls_compile_flags_enable_pthread_threading() {
        let flags = android_mbedtls_compile_flags(&[PathBuf::from("/tmp/mbedtls/include")]);
        assert!(
            flags.iter().any(|f| f == "-DMBEDTLS_THREADING_C"),
            "Android mbedTLS flags must enable MBEDTLS_THREADING_C: {flags:?}"
        );
        assert!(
            flags.iter().any(|f| f == "-DMBEDTLS_THREADING_PTHREAD"),
            "Android mbedTLS flags must enable MBEDTLS_THREADING_PTHREAD: {flags:?}"
        );
    }

    #[test]
    fn android_ui_default_theme_staging_exports_or_skips_cleanly_and_caches() {
        let root = std::env::temp_dir().join(format!(
            "unbound_android_ui_theme_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - m_BuildTarget: Android\n    m_EncodingQuality: 1\n",
        )
        .unwrap();
        fs::write(
            root.join("Packages/manifest.json"),
            r#"{"dependencies":{}}"#,
        )
        .unwrap();
        let cache_dir = root.join("cache");
        let project = Project::open_with_options(
            &root,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();

        let editor_res = project
            .install
            .data
            .join("Resources/unity editor resources");
        let default_res = project
            .install
            .data
            .join("Resources/unity default resources");
        let first = stage_android_ui_default_theme_cached(&project, &cache_dir, true).unwrap();
        if editor_res.is_file() || default_res.is_file() {
            let p1 = first.as_ref().expect(
                "expected cached ui_default_theme.bin when editor or default resources exist",
            );
            assert!(p1.is_file());
            let bytes = fs::read(p1).unwrap();
            assert!(
                bytes.starts_with(b"UER1"),
                "baked UI theme must have UER1 header"
            );
            let mtime_1 = android_incremental::mtime_nanos(&fs::metadata(p1).unwrap());
            let p2 = stage_android_ui_default_theme_cached(&project, &cache_dir, true)
                .unwrap()
                .expect("second call must hit cached theme");
            assert_eq!(p1, &p2);
            assert_eq!(
                android_incremental::mtime_nanos(&fs::metadata(&p2).unwrap()),
                mtime_1
            );
        } else {
            assert!(first.is_none());
        }

        // Control: non-UI-Toolkit builds still stage GameSkin when unity default resources exist,
        // under a distinct cache key.
        let skin_only = stage_android_ui_default_theme_cached(&project, &cache_dir, false).unwrap();
        if default_res.is_file() {
            let p_skin =
                skin_only.expect("expected GameSkin-only ui_default_theme.bin without UI Toolkit");
            assert!(p_skin.is_file());
            assert!(fs::read(&p_skin).unwrap().starts_with(b"UER1"));
            if editor_res.is_file() {
                assert_ne!(&p_skin, first.as_ref().unwrap());
            }
        } else {
            assert!(skin_only.is_none());
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn android_entry_sets_color_space_and_registers_compute_importer() {
        let root = find_workspace_root().unwrap();
        let entry_cs = fs::read_to_string(root.join("managed/Unbound.AndroidHost/AndroidEntry.cs"))
            .expect("read AndroidEntry.cs");
        let runtime_cs = fs::read_to_string(
            root.join("managed/Unbound.StandaloneHost/StandaloneHostRuntime.cs"),
        )
        .expect("read StandaloneHostRuntime.cs");
        let shader_cs =
            fs::read_to_string(root.join("managed/Unbound.StandaloneHost/PackedShaderRegistry.cs"))
                .expect("read PackedShaderRegistry.cs");
        assert!(
            entry_cs.contains("StandaloneHostRuntime.ApplyColorSpaceAndGraphicsSettings(")
                && runtime_cs.contains("GfxStream.SetColorSpace(QualitySettings.s_ColorSpace);"),
            "AndroidEntry.cs must propagate active color space to GfxStream at startup via StandaloneHostRuntime"
        );
        assert!(
            entry_cs.contains("PackedShaderRegistry.RegisterImporters(")
                && shader_cs.contains("AssetDatabaseRuntime.Importers[\"compute\"] =")
                && shader_cs.contains("ImportPackedComputeShaderWithFileFallback"),
            "AndroidEntry.cs must register the packed compute shader importer via PackedShaderRegistry"
        );
    }

    #[test]
    fn android_compute_shader_headers_populated_from_source_and_precompiled_bundle() {
        let root = std::env::temp_dir().join(format!(
            "unbound_android_compute_headers_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets/Resources")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - m_BuildTarget: Android\n    m_EncodingQuality: 1\n",
        )
        .unwrap();
        fs::write(
            root.join("Packages/manifest.json"),
            r#"{"dependencies":{}}"#,
        )
        .unwrap();
        let compute_src = root.join("Assets/Resources/Sim.compute");
        fs::write(
            &compute_src,
            "// header\n#pragma kernel CSMain\n  #pragma kernel CSReset FOO\n[numthreads(8,1,1)]\nvoid CSMain() {}\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Resources/Sim.compute.meta"),
            "fileFormatVersion: 2\nguid: 77777777777777777777777777777777\n",
        )
        .unwrap();

        let project = Project::open_with_options(
            &root,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();
        let db = project.asset_db();
        let (_, _, _, _, mut headers, _) =
            discover_android_scenes_and_assets(&project, &db, &[]).unwrap();
        assert_eq!(
            headers
                .get("Assets/Resources/Sim.compute")
                .map(String::as_str),
            Some("#pragma kernel CSMain\n#pragma kernel CSReset FOO\n"),
            "Android asset discovery must record #pragma kernel headers for .compute assets"
        );

        let bundle = unbound_shaders::bundle::PrecompiledShaderBundle {
            device: "Vulkan".into(),
            unity_version: "6000.0.71f1".into(),
            shaders: Vec::new(),
            variants: Vec::new(),
            compute_kernels: vec![
                unbound_shaders::bundle::PrecompiledComputeKernel {
                    file: "GeneratedShaders/Vfx.compute".into(),
                    kernel: "UpdateParticles".into(),
                    keywords: Vec::new(),
                    compiled: unbound_shaders::compute::CompiledKernel {
                        wgsl: String::new(),
                        entry: "UpdateParticles".into(),
                        workgroup_size: [64, 1, 1],
                        blocks: Vec::new(),
                        resources: Vec::new(),
                        keywords: Vec::new(),
                    },
                },
                unbound_shaders::bundle::PrecompiledComputeKernel {
                    file: "GeneratedShaders/Vfx.compute".into(),
                    kernel: "InitParticles".into(),
                    keywords: vec!["FOO".into()],
                    compiled: unbound_shaders::compute::CompiledKernel {
                        wgsl: String::new(),
                        entry: "InitParticles".into(),
                        workgroup_size: [64, 1, 1],
                        blocks: Vec::new(),
                        resources: Vec::new(),
                        keywords: vec!["FOO".into()],
                    },
                },
            ],
        };
        let bundle_path = root.join("shaders.ushader");
        fs::write(&bundle_path, bundle.encode().unwrap()).unwrap();
        merge_precompiled_shader_headers(&bundle_path, &mut headers).unwrap();
        assert_eq!(
            headers
                .get("GeneratedShaders/Vfx.compute")
                .map(String::as_str),
            Some("#pragma kernel InitParticles\n#pragma kernel UpdateParticles\n")
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn compress_android_audio_encodes_vorbis_wav_and_respects_pcm_override() {
        let root = std::env::temp_dir().join(format!(
            "unbound-android-audio-compress-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets/Audio")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::write(root.join("Packages/manifest.json"), "{}\n").unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();

        // Build a valid 1-second 44.1 kHz mono 16-bit PCM WAV (~88 KB).
        let sample_rate: u32 = 44_100;
        let num_samples: usize = 44_100;
        let data_bytes = (num_samples * 2) as u32;
        let mut wav = Vec::with_capacity(44 + data_bytes as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // mono
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_bytes.to_le_bytes());
        for i in 0..num_samples {
            let s = (2.0 * std::f32::consts::PI * 440.0 * (i as f32) / (sample_rate as f32)).sin();
            wav.extend_from_slice(&((s * 16000.0) as i16).to_le_bytes());
        }

        let vorbis_wav = root.join("Assets/Audio/sfx_vorbis.wav");
        let pcm_wav = root.join("Assets/Audio/sfx_pcm.wav");
        fs::write(&vorbis_wav, &wav).unwrap();
        fs::write(&pcm_wav, &wav).unwrap();
        fs::write(
            root.join("Assets/Audio/sfx_vorbis.wav.meta"),
            "fileFormatVersion: 2\nguid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\nAudioImporter:\n  serializedVersion: 6\n  defaultSettings:\n    loadType: 0\n    sampleRateSetting: 0\n    sampleRateOverride: 44100\n    compressionFormat: 1\n    quality: 0.7\n  platformSettingOverrides: {}\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Audio/sfx_pcm.wav.meta"),
            "fileFormatVersion: 2\nguid: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\nAudioImporter:\n  serializedVersion: 6\n  defaultSettings:\n    loadType: 0\n    sampleRateSetting: 0\n    sampleRateOverride: 44100\n    compressionFormat: 1\n    quality: 0.7\n  platformSettingOverrides:\n    Android:\n      loadType: 0\n      sampleRateSetting: 0\n      sampleRateOverride: 44100\n      compressionFormat: 0\n      quality: 1\n",
        )
        .unwrap();

        let project = Project::open(&root).unwrap();
        let run = || {
            let mut packed_assets = vec![
                "assets/Assets/Audio/sfx_vorbis.wav".to_string(),
                "assets/Assets/Audio/sfx_pcm.wav".to_string(),
            ];
            let mut asset_index = vec![
                PackedAssetEntry {
                    guid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                    unity_path: "Assets/Audio/sfx_vorbis.wav".into(),
                    pack_path: "assets/Assets/Audio/sfx_vorbis.wav".into(),
                    kind: "audio".into(),
                    main_file_id: 8300000,
                    main_name: Some("sfx_vorbis".into()),
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
                PackedAssetEntry {
                    guid: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
                    unity_path: "Assets/Audio/sfx_pcm.wav".into(),
                    pack_path: "assets/Assets/Audio/sfx_pcm.wav".into(),
                    kind: "audio".into(),
                    main_file_id: 8300000,
                    main_name: Some("sfx_pcm".into()),
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
            ];
            let mut sources = BTreeMap::new();
            sources.insert(
                "assets/Assets/Audio/sfx_vorbis.wav".into(),
                vorbis_wav.clone(),
            );
            sources.insert("assets/Assets/Audio/sfx_pcm.wav".into(), pcm_wav.clone());
            compress_android_audio_incremental(
                &project,
                &mut packed_assets,
                &mut asset_index,
                &mut sources,
            )
            .unwrap();
            (packed_assets, asset_index, sources)
        };

        let (packed1, idx1, src1) = run();
        assert_eq!(idx1[0].pack_path, "assets/Assets/Audio/sfx_vorbis.wav.ogg");
        assert!(packed1.contains(&"assets/Assets/Audio/sfx_vorbis.wav.ogg".to_string()));
        let ogg_path = &src1["assets/Assets/Audio/sfx_vorbis.wav.ogg"];
        let ogg_bytes = fs::read(ogg_path).unwrap();
        assert!(ogg_bytes.starts_with(b"OggS"), "expected Ogg Vorbis header");
        assert!(
            ogg_bytes.len() < wav.len() / 2,
            "expected significant Vorbis compression: {} vs {}",
            ogg_bytes.len(),
            wav.len()
        );

        // Android PCM override packs into lossless FSB5 PCM16 (`.wav.fsb`, never lossy Vorbis
        // and never leaking a raw `.wav` outside `StreamingAssets/`).
        assert_eq!(idx1[1].pack_path, "assets/Assets/Audio/sfx_pcm.wav.fsb");
        assert!(packed1.contains(&"assets/Assets/Audio/sfx_pcm.wav.fsb".to_string()));
        let fsb_path = &src1["assets/Assets/Audio/sfx_pcm.wav.fsb"];
        let fsb_bytes = fs::read(fsb_path).unwrap();
        assert!(fsb_bytes.starts_with(b"FSB5"), "expected FSB5 header");
        let decoded_pcm = unbound_bundle::fsb5::decode(&fsb_bytes, 0).unwrap();
        assert_eq!(decoded_pcm.channels, 1);
        assert_eq!(decoded_pcm.rate, 44_100);
        assert_eq!(decoded_pcm.samples.len(), num_samples);
        // PackedAudioMeta must be populated for both Vorbis-transcoded and PCM-overridden clips.
        let vorbis_meta = idx1[0]
            .audio
            .as_ref()
            .expect("Vorbis clip must serialize PackedAudioMeta");
        assert_eq!(vorbis_meta.channels, 1);
        assert_eq!(vorbis_meta.frequency, 44_100);
        assert_eq!(vorbis_meta.load_type, 0);
        assert_eq!(vorbis_meta.compression_format, 1);
        assert!(vorbis_meta.frames > 0);
        let pcm_meta = idx1[1]
            .audio
            .as_ref()
            .expect("PCM clip must serialize PackedAudioMeta");
        assert_eq!(pcm_meta.channels, 1);
        assert_eq!(pcm_meta.frequency, 44_100);
        assert_eq!(pcm_meta.compression_format, 0);
        assert_eq!(pcm_meta.frames, vorbis_meta.frames);

        // Second run must hit cache and produce the exact same cached files and PackedAudioMeta.
        let mtime1 = android_incremental::mtime_nanos(&fs::metadata(ogg_path).unwrap());
        let fsb_mtime1 = android_incremental::mtime_nanos(&fs::metadata(fsb_path).unwrap());
        let (_packed2, idx2, src2) = run();
        assert_eq!(idx2[0].pack_path, "assets/Assets/Audio/sfx_vorbis.wav.ogg");
        assert_eq!(src2["assets/Assets/Audio/sfx_vorbis.wav.ogg"], *ogg_path);
        assert_eq!(idx2[1].pack_path, "assets/Assets/Audio/sfx_pcm.wav.fsb");
        assert_eq!(src2["assets/Assets/Audio/sfx_pcm.wav.fsb"], *fsb_path);
        assert_eq!(idx2[0].audio.as_ref(), Some(vorbis_meta));
        assert_eq!(idx2[1].audio.as_ref(), Some(pcm_meta));
        assert_eq!(
            android_incremental::mtime_nanos(&fs::metadata(ogg_path).unwrap()),
            mtime1
        );
        assert_eq!(
            android_incremental::mtime_nanos(&fs::metadata(fsb_path).unwrap()),
            fsb_mtime1
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn compress_android_audio_packs_pcm_adpcm_and_tiny_wav_into_fsb5_while_preserving_streaming_assets()
     {
        let root = std::env::temp_dir().join(format!(
            "unbound-android-audio-fsb5-controls-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets/Audio")).unwrap();
        fs::create_dir_all(root.join("Assets/StreamingAssets")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::write(root.join("Packages/manifest.json"), "{}\n").unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();

        let make_wav = |num_samples: usize| -> Vec<u8> {
            let sample_rate: u32 = 44_100;
            let data_bytes = (num_samples * 2) as u32;
            let mut wav = Vec::with_capacity(44 + data_bytes as usize);
            wav.extend_from_slice(b"RIFF");
            wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
            wav.extend_from_slice(b"WAVEfmt ");
            wav.extend_from_slice(&16u32.to_le_bytes());
            wav.extend_from_slice(&1u16.to_le_bytes());
            wav.extend_from_slice(&1u16.to_le_bytes());
            wav.extend_from_slice(&sample_rate.to_le_bytes());
            wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
            wav.extend_from_slice(&2u16.to_le_bytes());
            wav.extend_from_slice(&16u16.to_le_bytes());
            wav.extend_from_slice(b"data");
            wav.extend_from_slice(&data_bytes.to_le_bytes());
            for i in 0..num_samples {
                let s =
                    (2.0 * std::f32::consts::PI * 440.0 * (i as f32) / (sample_rate as f32)).sin();
                wav.extend_from_slice(&((s * 16000.0) as i16).to_le_bytes());
            }
            wav
        };

        let wav_1s = make_wav(44_100);
        // Tiny 64-sample WAV (172 bytes): Ogg Vorbis headers are larger than 172 B, so Vorbis
        // encoding cannot shrink it and must fall back to FSB5 PCM16 instead of leaking raw .wav.
        let wav_tiny = make_wav(64);
        // Degenerate 0-frame (44-byte) placeholder WAV: must also pack into a valid 0-frame FSB5.
        let wav_empty = make_wav(0);

        let pcm_path = root.join("Assets/Audio/default_pcm.wav");
        let adpcm_path = root.join("Assets/Audio/adpcm_sfx.wav");
        let tiny_vorbis_path = root.join("Assets/Audio/tiny_click.wav");
        let empty_wav_path = root.join("Assets/Audio/empty_placeholder.wav");
        let sa_wav_path = root.join("Assets/StreamingAssets/streamed_raw.wav");
        fs::write(&pcm_path, &wav_1s).unwrap();
        fs::write(&adpcm_path, &wav_1s).unwrap();
        fs::write(&tiny_vorbis_path, &wav_tiny).unwrap();
        fs::write(&empty_wav_path, &wav_empty).unwrap();
        fs::write(&sa_wav_path, &wav_1s).unwrap();

        fs::write(
            root.join("Assets/Audio/default_pcm.wav.meta"),
            "fileFormatVersion: 2\nguid: 10000000000000000000000000000001\nAudioImporter:\n  serializedVersion: 6\n  defaultSettings:\n    loadType: 0\n    sampleRateSetting: 0\n    sampleRateOverride: 44100\n    compressionFormat: 0\n    quality: 1\n  platformSettingOverrides: {}\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Audio/adpcm_sfx.wav.meta"),
            "fileFormatVersion: 2\nguid: 10000000000000000000000000000002\nAudioImporter:\n  serializedVersion: 6\n  defaultSettings:\n    loadType: 0\n    sampleRateSetting: 0\n    sampleRateOverride: 44100\n    compressionFormat: 2\n    quality: 1\n  platformSettingOverrides: {}\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Audio/tiny_click.wav.meta"),
            "fileFormatVersion: 2\nguid: 10000000000000000000000000000003\nAudioImporter:\n  serializedVersion: 6\n  defaultSettings:\n    loadType: 0\n    sampleRateSetting: 0\n    sampleRateOverride: 44100\n    compressionFormat: 1\n    quality: 0.7\n  platformSettingOverrides: {}\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Audio/empty_placeholder.wav.meta"),
            "fileFormatVersion: 2\nguid: 10000000000000000000000000000005\nAudioImporter:\n  serializedVersion: 6\n  defaultSettings:\n    loadType: 0\n    sampleRateSetting: 0\n    sampleRateOverride: 44100\n    compressionFormat: 1\n    quality: 0.7\n  platformSettingOverrides: {}\n",
        )
        .unwrap();

        let project = Project::open(&root).unwrap();
        let mut packed_assets = vec![
            "assets/Assets/Audio/default_pcm.wav".to_string(),
            "assets/Assets/Audio/adpcm_sfx.wav".to_string(),
            "assets/Assets/Audio/tiny_click.wav".to_string(),
            "assets/Assets/Audio/empty_placeholder.wav".to_string(),
            "assets/Assets/StreamingAssets/streamed_raw.wav".to_string(),
        ];
        let mut asset_index = vec![
            PackedAssetEntry {
                guid: "10000000000000000000000000000001".into(),
                unity_path: "Assets/Audio/default_pcm.wav".into(),
                pack_path: "assets/Assets/Audio/default_pcm.wav".into(),
                kind: "audio".into(),
                main_file_id: 8300000,
                main_name: Some("default_pcm".into()),
                shader_name: None,
                texture: None,
                audio: None,
            },
            PackedAssetEntry {
                guid: "10000000000000000000000000000002".into(),
                unity_path: "Assets/Audio/adpcm_sfx.wav".into(),
                pack_path: "assets/Assets/Audio/adpcm_sfx.wav".into(),
                kind: "audio".into(),
                main_file_id: 8300000,
                main_name: Some("adpcm_sfx".into()),
                shader_name: None,
                texture: None,
                audio: None,
            },
            PackedAssetEntry {
                guid: "10000000000000000000000000000003".into(),
                unity_path: "Assets/Audio/tiny_click.wav".into(),
                pack_path: "assets/Assets/Audio/tiny_click.wav".into(),
                kind: "audio".into(),
                main_file_id: 8300000,
                main_name: Some("tiny_click".into()),
                shader_name: None,
                texture: None,
                audio: None,
            },
            PackedAssetEntry {
                guid: "10000000000000000000000000000005".into(),
                unity_path: "Assets/Audio/empty_placeholder.wav".into(),
                pack_path: "assets/Assets/Audio/empty_placeholder.wav".into(),
                kind: "audio".into(),
                main_file_id: 8300000,
                main_name: Some("empty_placeholder".into()),
                shader_name: None,
                texture: None,
                audio: None,
            },
            PackedAssetEntry {
                guid: "10000000000000000000000000000004".into(),
                unity_path: "Assets/StreamingAssets/streamed_raw.wav".into(),
                pack_path: "assets/Assets/StreamingAssets/streamed_raw.wav".into(),
                kind: "audio".into(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            },
        ];
        let mut sources = BTreeMap::new();
        sources.insert("assets/Assets/Audio/default_pcm.wav".into(), pcm_path);
        sources.insert("assets/Assets/Audio/adpcm_sfx.wav".into(), adpcm_path);
        sources.insert(
            "assets/Assets/Audio/tiny_click.wav".into(),
            tiny_vorbis_path,
        );
        sources.insert(
            "assets/Assets/Audio/empty_placeholder.wav".into(),
            empty_wav_path,
        );
        sources.insert(
            "assets/Assets/StreamingAssets/streamed_raw.wav".into(),
            sa_wav_path.clone(),
        );

        compress_android_audio_incremental(
            &project,
            &mut packed_assets,
            &mut asset_index,
            &mut sources,
        )
        .unwrap();

        // 1. Default-settings PCM WAV -> FSB5 PCM16.
        assert_eq!(
            asset_index[0].pack_path,
            "assets/Assets/Audio/default_pcm.wav.fsb"
        );
        let pcm_fsb = fs::read(&sources["assets/Assets/Audio/default_pcm.wav.fsb"]).unwrap();
        assert!(pcm_fsb.starts_with(b"FSB5"));
        assert_eq!(
            unbound_bundle::fsb5::decode(&pcm_fsb, 0)
                .unwrap()
                .samples
                .len(),
            44_100
        );

        // 2. ADPCM WAV -> 4:1 FSB5 IMA-ADPCM.
        assert_eq!(
            asset_index[1].pack_path,
            "assets/Assets/Audio/adpcm_sfx.wav.fsb"
        );
        let adpcm_fsb = fs::read(&sources["assets/Assets/Audio/adpcm_sfx.wav.fsb"]).unwrap();
        assert!(adpcm_fsb.starts_with(b"FSB5"));
        assert!(
            adpcm_fsb.len() < wav_1s.len() / 3,
            "expected >3x ADPCM shrink ({} vs {} B)",
            adpcm_fsb.len(),
            wav_1s.len()
        );
        let adpcm_decoded = unbound_bundle::fsb5::decode(&adpcm_fsb, 0).unwrap();
        assert!(
            adpcm_decoded.samples.len() >= 44_100 && adpcm_decoded.samples.len() < 44_100 + 64,
            "expected IMA-ADPCM decoded samples within one 64-sample block of 44100, got {}",
            adpcm_decoded.samples.len()
        );

        // 3. Tiny Vorbis WAV fallback -> FSB5 PCM16 (no raw .wav leak).
        assert_eq!(
            asset_index[2].pack_path,
            "assets/Assets/Audio/tiny_click.wav.fsb"
        );
        let tiny_fsb = fs::read(&sources["assets/Assets/Audio/tiny_click.wav.fsb"]).unwrap();
        assert!(tiny_fsb.starts_with(b"FSB5"));
        assert_eq!(
            unbound_bundle::fsb5::decode(&tiny_fsb, 0)
                .unwrap()
                .samples
                .len(),
            64
        );

        // 4. Degenerate 0-frame placeholder WAV -> valid 0-frame FSB5 PCM16 (no raw .wav leak).
        assert_eq!(
            asset_index[3].pack_path,
            "assets/Assets/Audio/empty_placeholder.wav.fsb"
        );
        let empty_fsb =
            fs::read(&sources["assets/Assets/Audio/empty_placeholder.wav.fsb"]).unwrap();
        assert!(empty_fsb.starts_with(b"FSB5"));
        assert_eq!(
            unbound_bundle::fsb5::decode(&empty_fsb, 0)
                .unwrap()
                .samples
                .len(),
            0
        );

        // 5. Control: StreamingAssets WAV stays completely untouched raw .wav.
        assert_eq!(
            asset_index[4].pack_path,
            "assets/Assets/StreamingAssets/streamed_raw.wav"
        );
        assert_eq!(
            sources["assets/Assets/StreamingAssets/streamed_raw.wav"],
            sa_wav_path
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn bake_android_models_incremental_prunes_submeshes_respects_controls_and_invalidates_cache() {
        let root = std::env::temp_dir().join(format!(
            "unbound-android-model-prune-e2e-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets/Models/AaFolder")).unwrap();
        fs::create_dir_all(root.join("Assets/Resources")).unwrap();
        fs::create_dir_all(root.join("Assets/Scenes")).unwrap();
        fs::create_dir_all(root.join("Assets/AddressableAssetsData/AssetGroups")).unwrap();
        fs::create_dir_all(root.join("Assets/StreamingAssets/aa")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::write(root.join("Packages/manifest.json"), "{}\n").unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            root.join("ProjectSettings/EditorBuildSettings.asset"),
            "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n",
        )
        .unwrap();

        // Build a 3-group OBJ yielding 3 distinct Mesh sub-assets.
        let mut obj = String::new();
        let mut v_base = 1usize;
        for (idx, name) in ["ShardA", "ShardB", "ShardC"].iter().enumerate() {
            obj.push_str(&format!("g {name}\n"));
            let tris = 80usize;
            for t in 0..tris {
                let x = (idx as f32) * 10.0 + (t as f32) * 0.05;
                obj.push_str(&format!("v {x} 0 0\nv {x} 1 0\nv {x} 0 1\n"));
            }
            for t in 0..tris {
                let a = v_base + t * 3;
                obj.push_str(&format!("f {a} {} {}\n", a + 1, a + 2));
            }
            v_base += tris * 3;
        }

        let g_pruned = "aa000000000000000000000000000001";
        let g_resources = "aa000000000000000000000000000002";
        let g_aa_group = "aa000000000000000000000000000003";
        let g_aa_folder = "aa000000000000000000000000000004";
        let g_aa_folder_model = "aa000000000000000000000000000005";
        let g_catalog = "aa000000000000000000000000000006";
        let g_prefab = "aa000000000000000000000000000007";

        fs::write(
            root.join("Assets/Models/AaFolder.meta"),
            format!("fileFormatVersion: 2\nguid: {g_aa_folder}\nfolderAsset: yes\n"),
        )
        .unwrap();

        let models = [
            ("Assets/Models/Props.obj", g_pruned),
            ("Assets/Resources/DynProps.obj", g_resources),
            ("Assets/Models/AaGroupProps.obj", g_aa_group),
            ("Assets/Models/AaFolder/FolderProps.obj", g_aa_folder_model),
            ("Assets/Models/CatalogProps.obj", g_catalog),
            ("Assets/Models/PrefabProps.obj", g_prefab),
        ];
        for (rel, guid) in models {
            fs::write(root.join(rel), &obj).unwrap();
            fs::write(
                root.join(format!("{rel}.meta")),
                format!(
                    "fileFormatVersion: 2\nguid: {guid}\nModelImporter:\n  serializedVersion: 22200\n  isReadable: 1\n"
                ),
            )
            .unwrap();
        }

        // Addressables authoring group pins `g_aa_group` directly and `g_aa_folder` as a folder.
        fs::write(
            root.join("Assets/AddressableAssetsData/AssetGroups/Default.asset"),
            format!(
                "%YAML 1.1\n--- !u!114 &11400000\nMonoBehaviour:\n  m_SerializeEntries:\n  - m_GUID: {g_aa_group}\n  - m_GUID: {g_aa_folder}\n"
            ),
        )
        .unwrap();
        // Prebuilt Addressables catalog pins `Assets/Models/CatalogProps.obj`.
        fs::write(
            root.join("Assets/StreamingAssets/aa/catalog.json"),
            r#"{"m_InternalIds":["Assets/Models/CatalogProps.obj"]}"#,
        )
        .unwrap();

        // Discover the exact Mesh sub-asset fileIDs produced by the importer for this OBJ.
        let mtl = unbound_compat::MtlRules::of(&unbound_compat::UnityVersion::new(6000, 0, 71));
        let imported = unbound_assets::model::import_model(
            Path::new("Assets/Models/Props.obj"),
            obj.as_bytes(),
            &unbound_yaml::Value::Null,
            mtl,
        )
        .unwrap();
        assert_eq!(imported.meshes.len(), 3);
        let fid0 = imported.meshes[0].file_id.id;
        let fid1 = imported.meshes[1].file_id.id;

        // Scene references ONLY sub-mesh `fid0` on all 5 mesh-referenced models, and uses a
        // PrefabInstance (`100100000`) reference on `g_prefab`.
        let scene_path = root.join("Assets/Scenes/Main.unity");
        let write_scene = |extra_pruned_fid: Option<i64>| {
            let mut s = format!(
                "%YAML 1.1\n--- !u!33 &10\nMeshFilter:\n  m_Mesh: {{fileID: {fid0}, guid: {g_pruned}, type: 3}}\n\
                 --- !u!33 &11\nMeshFilter:\n  m_Mesh: {{fileID: {fid0}, guid: {g_resources}, type: 3}}\n\
                 --- !u!33 &12\nMeshFilter:\n  m_Mesh: {{fileID: {fid0}, guid: {g_aa_group}, type: 3}}\n\
                 --- !u!33 &13\nMeshFilter:\n  m_Mesh: {{fileID: {fid0}, guid: {g_aa_folder_model}, type: 3}}\n\
                 --- !u!33 &14\nMeshFilter:\n  m_Mesh: {{fileID: {fid0}, guid: {g_catalog}, type: 3}}\n\
                 --- !u!1001 &15\nPrefabInstance:\n  m_SourcePrefab: {{fileID: 100100000, guid: {g_prefab}, type: 3}}\n"
            );
            if let Some(fid) = extra_pruned_fid {
                s.push_str(&format!(
                    "--- !u!33 &16\nMeshFilter:\n  m_Mesh: {{fileID: {fid}, guid: {g_pruned}, type: 3}}\n"
                ));
            }
            fs::write(&scene_path, s).unwrap();
        };
        write_scene(None);

        let project = Project::open(&root).unwrap();
        let db = project.asset_db();
        let run_bake = || {
            let mut packed_assets: Vec<String> = models
                .iter()
                .map(|(rel, _)| format!("assets/{rel}"))
                .collect();
            let mut asset_index: Vec<PackedAssetEntry> = models
                .iter()
                .map(|(rel, guid)| PackedAssetEntry {
                    guid: (*guid).into(),
                    unity_path: (*rel).into(),
                    pack_path: format!("assets/{rel}"),
                    kind: "model".into(),
                    main_file_id: 0,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                })
                .collect();
            let mut staged = BTreeMap::new();
            for (rel, _) in models {
                staged.insert(format!("assets/{rel}"), root.join(rel));
            }
            bake_android_models_incremental(
                &project,
                &db,
                &mut packed_assets,
                &mut asset_index,
                &mut staged,
            )
            .unwrap();
            staged
        };

        let count_meshes = |staged: &BTreeMap<String, PathBuf>, rel: &str| -> usize {
            let umesh = fs::read(staged.get(&format!("assets/{rel}.umesh")).unwrap()).unwrap();
            let mut n = 0usize;
            while unbound_bundle::umesh::read_mesh_payload(&umesh, n).is_ok() {
                n += 1;
            }
            n
        };

        // Run 1: Props.obj pruned to 1 sub-mesh; all 5 negative controls retain all 3 sub-meshes.
        let staged1 = run_bake();
        assert_eq!(count_meshes(&staged1, "Assets/Models/Props.obj"), 1);
        assert_eq!(count_meshes(&staged1, "Assets/Resources/DynProps.obj"), 3);
        assert_eq!(count_meshes(&staged1, "Assets/Models/AaGroupProps.obj"), 3);
        assert_eq!(
            count_meshes(&staged1, "Assets/Models/AaFolder/FolderProps.obj"),
            3
        );
        assert_eq!(count_meshes(&staged1, "Assets/Models/CatalogProps.obj"), 3);
        assert_eq!(count_meshes(&staged1, "Assets/Models/PrefabProps.obj"), 3);

        // Run 2 (cache invalidation control): add a second sub-mesh ref to Props.obj -> cache key
        // changes and bake emits 2 sub-meshes instead of stale 1-mesh cache entry.
        write_scene(Some(fid1));
        let staged2 = run_bake();
        assert_eq!(count_meshes(&staged2, "Assets/Models/Props.obj"), 2);
        assert_ne!(
            staged1.get("assets/Assets/Models/Props.obj.umesh"),
            staged2.get("assets/Assets/Models/Props.obj.umesh"),
            "changing model_ref_fids must produce a distinct .umesh cache key"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn compress_android_audio_incremental_transcodes_high_bitrate_ogg_and_skips_compact_ogg() {
        let root = std::env::temp_dir().join(format!(
            "unbound-android-audio-ogg-transcode-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets/Audio")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::write(
            root.join("Packages/manifest.json"),
            r#"{"dependencies":{}}"#,
        )
        .unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();

        // Synthesize 2 seconds of stereo 44.1kHz multi-harmonic audio encoded at max Vorbis
        // quality so downmixing to mono at quality 0.25 shrinks well past the 15% threshold.
        let sample_rate = 44_100u32;
        let frames = sample_rate as usize * 2;
        let mut stereo = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let t = i as f32 / sample_rate as f32;
            let l = 0.5 * (2.0 * std::f32::consts::PI * 330.0 * t).sin()
                + 0.3 * (2.0 * std::f32::consts::PI * 880.0 * t).sin();
            let r = 0.5 * (2.0 * std::f32::consts::PI * 440.0 * t).sin()
                + 0.3 * (2.0 * std::f32::consts::PI * 1320.0 * t).sin();
            stereo.push(l);
            stereo.push(r);
        }
        let high_ogg = unbound_bundle::vorbis::encode_ogg(2, sample_rate, 1.0, &stereo).unwrap();
        let compact_ogg = unbound_bundle::vorbis::encode_ogg(
            1,
            sample_rate,
            0.0,
            &stereo.iter().step_by(2).copied().collect::<Vec<_>>(),
        )
        .unwrap();

        let transcode_path = root.join("Assets/Audio/bgm_high.ogg");
        let keep_path = root.join("Assets/Audio/sfx_small.ogg");
        let pcm_path = root.join("Assets/Audio/bgm_pcm.ogg");
        fs::write(&transcode_path, &high_ogg).unwrap();
        fs::write(&keep_path, &compact_ogg).unwrap();
        fs::write(&pcm_path, &high_ogg).unwrap();

        fs::write(
            root.join("Assets/Audio/bgm_high.ogg.meta"),
            "fileFormatVersion: 2\nguid: 11111111111111111111111111111111\nAudioImporter:\n  serializedVersion: 6\n  forceToMono: 1\n  defaultSettings:\n    loadType: 0\n    sampleRateSetting: 0\n    sampleRateOverride: 44100\n    compressionFormat: 1\n    quality: 0.25\n  platformSettingOverrides: {}\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Audio/sfx_small.ogg.meta"),
            "fileFormatVersion: 2\nguid: 22222222222222222222222222222222\nAudioImporter:\n  serializedVersion: 6\n  forceToMono: 0\n  defaultSettings:\n    loadType: 0\n    sampleRateSetting: 0\n    sampleRateOverride: 44100\n    compressionFormat: 1\n    quality: 1.0\n  platformSettingOverrides: {}\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Audio/bgm_pcm.ogg.meta"),
            "fileFormatVersion: 2\nguid: 33333333333333333333333333333333\nAudioImporter:\n  serializedVersion: 6\n  forceToMono: 1\n  defaultSettings:\n    loadType: 0\n    sampleRateSetting: 0\n    sampleRateOverride: 44100\n    compressionFormat: 0\n    quality: 1.0\n  platformSettingOverrides: {}\n",
        )
        .unwrap();

        let project = Project::open(&root).unwrap();
        let mut packed_assets = vec![
            "assets/Assets/Audio/bgm_high.ogg".to_string(),
            "assets/Assets/Audio/sfx_small.ogg".to_string(),
            "assets/Assets/Audio/bgm_pcm.ogg".to_string(),
        ];
        let mut asset_index = vec![
            PackedAssetEntry {
                guid: "11111111111111111111111111111111".into(),
                unity_path: "Assets/Audio/bgm_high.ogg".into(),
                pack_path: "assets/Assets/Audio/bgm_high.ogg".into(),
                kind: "audio".into(),
                main_file_id: 8300000,
                main_name: Some("bgm_high".into()),
                shader_name: None,
                texture: None,
                audio: None,
            },
            PackedAssetEntry {
                guid: "22222222222222222222222222222222".into(),
                unity_path: "Assets/Audio/sfx_small.ogg".into(),
                pack_path: "assets/Assets/Audio/sfx_small.ogg".into(),
                kind: "audio".into(),
                main_file_id: 8300000,
                main_name: Some("sfx_small".into()),
                shader_name: None,
                texture: None,
                audio: None,
            },
            PackedAssetEntry {
                guid: "33333333333333333333333333333333".into(),
                unity_path: "Assets/Audio/bgm_pcm.ogg".into(),
                pack_path: "assets/Assets/Audio/bgm_pcm.ogg".into(),
                kind: "audio".into(),
                main_file_id: 8300000,
                main_name: Some("bgm_pcm".into()),
                shader_name: None,
                texture: None,
                audio: None,
            },
        ];
        let mut sources = BTreeMap::new();
        sources.insert(
            "assets/Assets/Audio/bgm_high.ogg".into(),
            transcode_path.clone(),
        );
        sources.insert(
            "assets/Assets/Audio/sfx_small.ogg".into(),
            keep_path.clone(),
        );
        sources.insert("assets/Assets/Audio/bgm_pcm.ogg".into(), pcm_path.clone());

        compress_android_audio_incremental(
            &project,
            &mut packed_assets,
            &mut asset_index,
            &mut sources,
        )
        .unwrap();

        // High-bitrate stereo OGG with forceToMono+low quality is replaced in-place (no .ogg.ogg).
        assert_eq!(asset_index[0].pack_path, "assets/Assets/Audio/bgm_high.ogg");
        let cached_out = &sources["assets/Assets/Audio/bgm_high.ogg"];
        assert_ne!(cached_out, &transcode_path);
        let out_bytes = fs::read(cached_out).unwrap();
        assert!(out_bytes.starts_with(b"OggS"));
        assert!(
            out_bytes.len() < high_ogg.len() / 2,
            "expected >50% shrink from stereo high-Q to mono low-Q: {} vs {}",
            out_bytes.len(),
            high_ogg.len()
        );
        let (ch, sr, _) = unbound_assets::audio::decode(cached_out, &out_bytes).unwrap();
        assert_eq!(ch, 1);
        assert_eq!(sr, sample_rate);

        // Control 1: already-compact OGG without transform is skipped untouched.
        assert_eq!(sources["assets/Assets/Audio/sfx_small.ogg"], keep_path);
        // Control 2: PCM-overridden OGG is skipped untouched.
        assert_eq!(sources["assets/Assets/Audio/bgm_pcm.ogg"], pcm_path);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn android_udoc_cache_key_changes_when_pinned_file_ids_change() {
        let k_none = android_udoc_cache_key("prefab", "Assets/Hero.prefab", "abc", None, None);
        let k_empty = android_udoc_cache_key(
            "prefab",
            "Assets/Hero.prefab",
            "abc",
            None,
            Some(&BTreeSet::new()),
        );
        let k_one = android_udoc_cache_key(
            "prefab",
            "Assets/Hero.prefab",
            "abc",
            None,
            Some(&BTreeSet::from([100_100_000])),
        );
        let k_two = android_udoc_cache_key(
            "prefab",
            "Assets/Hero.prefab",
            "abc",
            None,
            Some(&BTreeSet::from([100_100_000, 999_999_999])),
        );
        assert_ne!(k_none, k_empty);
        assert_ne!(k_empty, k_one);
        assert_ne!(k_one, k_two);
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

    #[test]
    fn collect_android_managed_runtime_files_excludes_pdb_xml_and_deduplicates() {
        let root =
            std::env::temp_dir().join(format!("unbound-android-rt-collect-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        fs::write(root.join("libcoreclr.so"), b"ELF").unwrap();
        fs::write(root.join("System.Runtime.dll"), b"MZ").unwrap();
        fs::write(root.join("System.Runtime.pdb"), b"PDB").unwrap();
        fs::write(root.join("System.Runtime.xml"), b"<doc/>").unwrap();
        fs::write(root.join("System.Runtime.dll.mdb"), b"MDB").unwrap();
        fs::write(root.join("UnityEngine.CoreModule.dll"), b"MZ").unwrap();
        fs::write(root.join("UnityEngine.CoreModule.pdb"), b"PDB").unwrap();
        fs::write(root.join("runtime.jar"), b"PK").unwrap();

        let (sos, dlls, jars) =
            collect_android_managed_runtime_files(&root, "android-arm64", true).unwrap();
        let dll_names: Vec<&str> = dlls.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(sos.len(), 1);
        assert_eq!(jars.len(), 1);
        assert_eq!(
            dll_names,
            vec!["System.Runtime.dll", "UnityEngine.CoreModule.dll"]
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn bake_android_yaml_documents_incremental_collects_and_caches_serialized_class_ids() {
        let root = std::env::temp_dir().join(format!(
            "unbound-android-udoc-classids-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets/Scenes")).unwrap();
        fs::create_dir_all(root.join("Assets/Prefabs")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::write(root.join("Packages/manifest.json"), "{}\n").unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();

        // Scene with GameObject (1), Transform (4), Camera (20), Terrain (218).
        let scene_path = root.join("Assets/Scenes/Main.unity");
        fs::write(
            &scene_path,
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n\
--- !u!1 &10\nGameObject:\n  m_Name: MainCamera\n\
--- !u!4 &20\nTransform:\n  m_GameObject: {fileID: 10}\n\
--- !u!20 &30\nCamera:\n  m_GameObject: {fileID: 10}\n\
--- !u!218 &40\nTerrain:\n  m_GameObject: {fileID: 10}\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Scenes/Main.unity.meta"),
            "fileFormatVersion: 2\nguid: 11111111111111111111111111111111\n",
        )
        .unwrap();

        // Prefab with Rigidbody (54) and NavMeshAgent (195).
        let prefab_path = root.join("Assets/Prefabs/Bot.prefab");
        fs::write(
            &prefab_path,
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n\
--- !u!1 &100\nGameObject:\n  m_Name: Bot\n\
--- !u!4 &101\nTransform:\n  m_GameObject: {fileID: 100}\n\
--- !u!54 &102\nRigidbody:\n  m_GameObject: {fileID: 100}\n\
--- !u!195 &103\nNavMeshAgent:\n  m_GameObject: {fileID: 100}\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Prefabs/Bot.prefab.meta"),
            "fileFormatVersion: 2\nguid: 22222222222222222222222222222222\n",
        )
        .unwrap();

        let project = Project::open(&root).unwrap();
        let asset_db = project.asset_db();
        let cache_dir = root.join("cache");

        let run_once = || {
            let mut scenes = vec![PackedScene {
                build_index: 0,
                unity_path: "Assets/Scenes/Main.unity".into(),
                pack_path: "scenes/0.unity".into(),
            }];
            let mut packed_assets = vec!["assets/Assets/Prefabs/Bot.prefab".to_string()];
            let mut asset_index = vec![PackedAssetEntry {
                guid: "22222222222222222222222222222222".into(),
                unity_path: "Assets/Prefabs/Bot.prefab".into(),
                pack_path: "assets/Assets/Prefabs/Bot.prefab".into(),
                kind: "prefab".into(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            }];
            let mut sources = BTreeMap::new();
            sources.insert("scenes/0.unity".into(), scene_path.clone());
            sources.insert(
                "assets/Assets/Prefabs/Bot.prefab".into(),
                prefab_path.clone(),
            );
            bake_android_yaml_documents_incremental(
                &asset_db,
                &cache_dir,
                &mut scenes,
                &mut packed_assets,
                &mut asset_index,
                &mut sources,
            )
            .unwrap()
        };

        // Cold bake extracts Terrain (218), Rigidbody (54), NavMeshAgent (195).
        let cold_ids = run_once();
        for expected in [1, 4, 20, 54, 195, 218] {
            assert!(
                cold_ids.contains(&expected),
                "cold bake missing class_id {expected}: {cold_ids:?}"
            );
        }
        // Warm cache hit MUST return the exact same serialized class IDs from UdocCacheEntryMeta.
        let warm_ids = run_once();
        assert_eq!(
            cold_ids, warm_ids,
            "cached .udoc hit must preserve serialized class_ids"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn compress_android_textures_bakes_normal_maps_npot_and_oversized_uncompressed_to_utex() {
        let root = std::env::temp_dir().join(format!(
            "unbound_android_normal_utex_test_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets/StreamingAssets")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - m_BuildTarget: Android\n    m_EncodingQuality: 1\n",
        )
        .unwrap();
        fs::write(
            root.join("Packages/manifest.json"),
            r#"{"dependencies":{}}"#,
        )
        .unwrap();

        let write_png =
            |path: &Path, w: u32, h: u32, mut f: Box<dyn FnMut(u32, u32) -> [u8; 4]>| {
                let mut img = image::RgbaImage::new(w, h);
                for y in 0..h {
                    for x in 0..w {
                        img.put_pixel(x, y, image::Rgba(f(x, y)));
                    }
                }
                img.save(path).unwrap();
            };

        // 1) NPOT 70x70 NormalMap PNG with non-255 alpha (alpha=128):
        //    must scale to 64x64 (default nPOTScale: ToNearest), bake to 4 bpp Etc2Rgb8 (opaque),
        //    linear (srgb == false), with UTZ1 LZ4 envelope.
        let npot_norm = root.join("Assets/Brick_Normal.png");
        write_png(&npot_norm, 70, 70, Box::new(|_, _| [128, 128, 255, 128]));
        fs::write(
            root.join("Assets/Brick_Normal.png.meta"),
            "fileFormatVersion: 2\nguid: 10101010101010101010101010101001\nTextureImporter:\n  serializedVersion: 12\n  textureType: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
        )
        .unwrap();

        // 2) Height-to-normal (`convertToNormalMap: 1`, `flipGreenChannel: 1`) 64x64 PNG:
        //    must route through import_texture (normal_maps_xyz = true) and emit Etc2Rgb8 linear.
        let height_norm = root.join("Assets/Bump_Normal.png");
        write_png(
            &height_norm,
            64,
            64,
            Box::new(|x, y| {
                let v = (((x * 4) + (y * 2)) % 256) as u8;
                [v, v, v, 255]
            }),
        );
        fs::write(
            root.join("Assets/Bump_Normal.png.meta"),
            "fileFormatVersion: 2\nguid: 10101010101010101010101010101002\nTextureImporter:\n  serializedVersion: 12\n  textureType: 1\n  bumpmap:\n    convertToNormalMap: 1\n    heightScale: 0.25\n    normalMapFilter: 0\n    flipGreenChannel: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
        )
        .unwrap();

        // 3) Uncompressed (`textureCompression: 0`) 64x64 NormalMap PNG:
        //    must NOT escape as raw .png; must bake to lossless UTZ1 Rgba8 .utex (linear).
        let uncomp_norm = root.join("Assets/Baked_Normal.png");
        write_png(&uncomp_norm, 64, 64, Box::new(|_, _| [140, 120, 250, 100]));
        fs::write(
            root.join("Assets/Baked_Normal.png.meta"),
            "fileFormatVersion: 2\nguid: 10101010101010101010101010101003\nTextureImporter:\n  serializedVersion: 12\n  textureType: 1\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureCompression: 0\n",
        )
        .unwrap();

        // 4a) Large uncompressed 512x512 `isReadable: 1` + `textureCompression: 0` TGA (>= 1 MiB source):
        //     must stay lossless Rgba8 (for CPU GetPixels32) inside .utex, shrinking raw TGA.
        let readable_tga = root.join("Assets/ReadableBig.tga");
        {
            let mut tga = Vec::with_capacity(18 + 512 * 512 * 4);
            tga.extend_from_slice(&[0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 2, 32, 8]);
            for _ in 0..(512 * 512) {
                tga.extend_from_slice(&[99, 66, 33, 200]); // BGRA -> RGBA [33, 66, 99, 200]
            }
            fs::write(&readable_tga, &tga).unwrap();
            assert!(fs::metadata(&readable_tga).unwrap().len() >= 1024 * 1024);
        }
        fs::write(
            root.join("Assets/ReadableBig.tga.meta"),
            "fileFormatVersion: 2\nguid: 10101010101010101010101010101004\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  isReadable: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 0\n",
        )
        .unwrap();

        // 4b) Control: realistic detailed 512x512 `isReadable: 1` + `textureCompression: 0` PNG
        //     (< 1 MiB source) where PNG filtering + deflate is smaller than uncompressed Rgba8
        //     .utex must remain compact PNG instead of bloating APK size.
        let readable_noisy_png = root.join("Assets/ReadableNoisy.png");
        write_png(
            &readable_noisy_png,
            512,
            512,
            Box::new(|x, y| {
                let h = (x.wrapping_mul(2654435761) ^ y.wrapping_mul(2246822519))
                    .wrapping_mul(0x9e3779b1);
                [
                    (((x / 2) + (h & 0x0f)) & 0xff) as u8,
                    (((y / 2) + ((h >> 8) & 0x0f)) & 0xff) as u8,
                    ((((x + y) / 4) + ((h >> 16) & 0x0f)) & 0xff) as u8,
                    255,
                ]
            }),
        );
        assert!(
            fs::metadata(&readable_noisy_png).unwrap().len() < 1024 * 1024,
            "noisy 512x512 control PNG must be below the 1 MiB budget"
        );
        fs::write(
            root.join("Assets/ReadableNoisy.png.meta"),
            "fileFormatVersion: 2\nguid: 10101010101010101010101010101007\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  isReadable: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 0\n",
        )
        .unwrap();

        // 5) 64x64 texture with `alphaUsage: 0` (`AlphaSource::None`) and stray alpha=50:
        //    must be treated as opaque -> 4 bpp Etc2Rgb8 (2x smaller VRAM than Etc2Rgba8).
        let alpha_none = root.join("Assets/OpaqueAlbedo.png");
        write_png(&alpha_none, 64, 64, Box::new(|_, _| [200, 150, 100, 50]));
        fs::write(
            root.join("Assets/OpaqueAlbedo.png.meta"),
            "fileFormatVersion: 2\nguid: 10101010101010101010101010101005\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  alphaUsage: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
        )
        .unwrap();

        // 6) Control: 512x512 PNG inside StreamingAssets/ must stay untouched raw PNG.
        let sa_png = root.join("Assets/StreamingAssets/RawNormal.png");
        write_png(&sa_png, 512, 512, Box::new(|_, _| [128, 128, 255, 255]));

        // 7) RGBM Lightmap (`textureType: 6`, `alphaUsage: 0`) under Android Normal quality:
        //    must preserve the RGBM multiplier alpha channel in Etc2Rgba8 (never strip to Etc2Rgb8!).
        let lightmap_png = root.join("Assets/Scene_Lightmap.png");
        write_png(&lightmap_png, 64, 64, Box::new(|_, _| [128, 128, 128, 255]));
        fs::write(
            root.join("Assets/Scene_Lightmap.png.meta"),
            "fileFormatVersion: 2\nguid: 10101010101010101010101010101008\nTextureImporter:\n  serializedVersion: 12\n  textureType: 6\n  alphaUsage: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
        )
        .unwrap();

        // 8) Shadowmask (`textureType: 11`, `alphaUsage: 0`) with 4th occlusion channel = 100:
        //    must preserve alpha channel in Etc2Rgba8 (never strip to Etc2Rgb8!).
        let shadowmask_png = root.join("Assets/Scene_Shadowmask.png");
        write_png(
            &shadowmask_png,
            64,
            64,
            Box::new(|_, _| [200, 150, 100, 100]),
        );
        fs::write(
            root.join("Assets/Scene_Shadowmask.png.meta"),
            "fileFormatVersion: 2\nguid: 10101010101010101010101010101009\nTextureImporter:\n  serializedVersion: 12\n  textureType: 11\n  alphaUsage: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
        )
        .unwrap();

        // 9) DirectionalLightmap (`textureType: 12`, `alphaUsage: 0`) with directionality = 110:
        //    must preserve directionality alpha channel in Etc2Rgba8 (never strip to Etc2Rgb8!).
        let dir_lightmap_png = root.join("Assets/Scene_DirLightmap.png");
        write_png(
            &dir_lightmap_png,
            64,
            64,
            Box::new(|_, _| [128, 128, 255, 110]),
        );
        fs::write(
            root.join("Assets/Scene_DirLightmap.png.meta"),
            "fileFormatVersion: 2\nguid: 1010101010101010101010101010100a\nTextureImporter:\n  serializedVersion: 12\n  textureType: 12\n  alphaUsage: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
        )
        .unwrap();

        let project = Project::open_with_options(
            &root,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();
        let lighting = project.settings.lighting_encodings("Android");

        let items = [
            (
                "10101010101010101010101010101001",
                "Assets/Brick_Normal.png",
                &npot_norm,
            ),
            (
                "10101010101010101010101010101002",
                "Assets/Bump_Normal.png",
                &height_norm,
            ),
            (
                "10101010101010101010101010101003",
                "Assets/Baked_Normal.png",
                &uncomp_norm,
            ),
            (
                "10101010101010101010101010101004",
                "Assets/ReadableBig.tga",
                &readable_tga,
            ),
            (
                "10101010101010101010101010101005",
                "Assets/OpaqueAlbedo.png",
                &alpha_none,
            ),
            (
                "10101010101010101010101010101006",
                "Assets/StreamingAssets/RawNormal.png",
                &sa_png,
            ),
            (
                "10101010101010101010101010101007",
                "Assets/ReadableNoisy.png",
                &readable_noisy_png,
            ),
            (
                "10101010101010101010101010101008",
                "Assets/Scene_Lightmap.png",
                &lightmap_png,
            ),
            (
                "10101010101010101010101010101009",
                "Assets/Scene_Shadowmask.png",
                &shadowmask_png,
            ),
            (
                "1010101010101010101010101010100a",
                "Assets/Scene_DirLightmap.png",
                &dir_lightmap_png,
            ),
        ];

        let mut packed_assets = Vec::new();
        let mut asset_index = Vec::new();
        let mut sources = BTreeMap::new();
        for (guid, upath, src) in items {
            let ppath = format!("assets/{upath}");
            packed_assets.push(ppath.clone());
            sources.insert(ppath.clone(), src.clone());
            asset_index.push(PackedAssetEntry {
                guid: guid.into(),
                unity_path: upath.into(),
                pack_path: ppath,
                kind: "texture".into(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: parse_packed_texture_meta(src, lighting),
                audio: None,
            });
        }

        compress_android_textures_incremental(
            &project,
            &mut packed_assets,
            &mut asset_index,
            &mut sources,
            AndroidTextureCompression::Etc2,
        )
        .unwrap();

        // 1) NPOT normal map -> 64x64 linear Etc2Rgb8 raw .utex (compressed once by APK DEFLATE).
        assert_eq!(
            asset_index[0].pack_path,
            "assets/Assets/Brick_Normal.png.utex"
        );
        let b0 = fs::read(&sources["assets/Assets/Brick_Normal.png.utex"]).unwrap();
        assert_eq!(&b0[..4], unbound_bundle::utex::UTEX_MAGIC);
        let d0 = unbound_bundle::utex::decode(&b0).unwrap();
        assert_eq!((d0.width, d0.height), (64, 64));
        assert_eq!(d0.format, unbound_bundle::utex::UtexFormat::Etc2Rgb8);
        assert!(!d0.srgb);

        // 2) Height-to-normal + flipGreenChannel -> 64x64 linear Etc2Rgb8 .utex with Z-up blue channel.
        assert_eq!(
            asset_index[1].pack_path,
            "assets/Assets/Bump_Normal.png.utex"
        );
        let b1 = fs::read(&sources["assets/Assets/Bump_Normal.png.utex"]).unwrap();
        let d1 = unbound_bundle::utex::decode(&b1).unwrap();
        assert_eq!((d1.width, d1.height), (64, 64));
        assert_eq!(d1.format, unbound_bundle::utex::UtexFormat::Etc2Rgb8);
        assert!(!d1.srgb);
        let rgba1 =
            unbound_bundle::utex::decode_to_rgba8(d1.format, d1.width, d1.height, d1.blocks())
                .unwrap();
        // Tangent-space normals always have dominant positive Z (blue > 180) unlike grayscale ramp.
        let sample_px = &rgba1[(16 * 64 + 16) * 4..][..4];
        assert!(
            sample_px[2] > 180,
            "expected converted tangent-space normal with high Z/blue channel, got {sample_px:?}"
        );

        // 3) Uncompressed normal map -> lossless raw Rgba8 .utex (never raw .png!).
        assert_eq!(
            asset_index[2].pack_path,
            "assets/Assets/Baked_Normal.png.utex"
        );
        let b2 = fs::read(&sources["assets/Assets/Baked_Normal.png.utex"]).unwrap();
        assert_eq!(&b2[..4], unbound_bundle::utex::UTEX_MAGIC);
        assert!(deflate_size_for_apk(&b2) < 64 * 64 * 4);
        let d2 = unbound_bundle::utex::decode(&b2).unwrap();
        assert_eq!((d2.width, d2.height), (64, 64));
        assert_eq!(d2.format, unbound_bundle::utex::UtexFormat::Rgba8);
        assert!(!d2.srgb);
        assert_eq!(&d2.blocks()[0..4], &[140, 120, 250, 255]);

        // 4a) Large uncompressed isReadable TGA (>= 1 MiB) -> lossless raw Rgba8 .utex with exact pixels.
        assert_eq!(
            asset_index[3].pack_path,
            "assets/Assets/ReadableBig.tga.utex"
        );
        let b3 = fs::read(&sources["assets/Assets/ReadableBig.tga.utex"]).unwrap();
        assert_eq!(&b3[..4], unbound_bundle::utex::UTEX_MAGIC);
        assert!(
            deflate_size_for_apk(&b3) < 512 * 512 * 4 / 10,
            "APK DEFLATE should shrink uniform 512x512 RGBA8 dramatically"
        );
        let d3 = unbound_bundle::utex::decode(&b3).unwrap();
        assert_eq!((d3.width, d3.height), (512, 512));
        assert_eq!(d3.format, unbound_bundle::utex::UtexFormat::Rgba8);
        assert_eq!(&d3.blocks()[0..4], &[33, 66, 99, 200]);

        // 5) AlphaSource::None with stray alpha -> 4 bpp Etc2Rgb8.
        assert_eq!(
            asset_index[4].pack_path,
            "assets/Assets/OpaqueAlbedo.png.utex"
        );
        let b4 = fs::read(&sources["assets/Assets/OpaqueAlbedo.png.utex"]).unwrap();
        let d4 = unbound_bundle::utex::decode(&b4).unwrap();
        assert_eq!(d4.format, unbound_bundle::utex::UtexFormat::Etc2Rgb8);

        // 6) Control: StreamingAssets/ stays untouched raw .png.
        assert_eq!(
            asset_index[5].pack_path,
            "assets/Assets/StreamingAssets/RawNormal.png"
        );
        assert_eq!(
            sources["assets/Assets/StreamingAssets/RawNormal.png"],
            sa_png
        );

        // 4b) Control: noisy 512x512 isReadable PNG stays compact lossless PNG (< 512 KiB budget,
        //     never bloats into UTZ1) and decodes bit-identically pixel-for-pixel.
        assert_eq!(asset_index[6].pack_path, "assets/Assets/ReadableNoisy.png");
        let staged_noisy_bytes = fs::read(&sources["assets/Assets/ReadableNoisy.png"]).unwrap();
        let orig_noisy_bytes = fs::read(&readable_noisy_png).unwrap();
        assert!(
            staged_noisy_bytes.len() < 512 * 1024,
            "staged ReadableNoisy.png must stay strictly under the 512 KiB budget (got {} B)",
            staged_noisy_bytes.len()
        );
        assert!(staged_noisy_bytes.len() <= orig_noisy_bytes.len());
        assert_eq!(
            image::load_from_memory(&staged_noisy_bytes)
                .unwrap()
                .to_rgba8()
                .as_raw(),
            image::load_from_memory(&orig_noisy_bytes)
                .unwrap()
                .to_rgba8()
                .as_raw(),
            "losslessly optimized ReadableNoisy.png must decode bit-identical RGBA8"
        );

        // 7) RGBM Lightmap with alphaUsage: 0 -> Etc2Rgba8 preserving RGBM multiplier alpha (< 255).
        assert_eq!(
            asset_index[7].pack_path,
            "assets/Assets/Scene_Lightmap.png.utex"
        );
        let b7 = fs::read(&sources["assets/Assets/Scene_Lightmap.png.utex"]).unwrap();
        let d7 = unbound_bundle::utex::decode(&b7).unwrap();
        assert_eq!(d7.format, unbound_bundle::utex::UtexFormat::Etc2Rgba8);
        let rgba7 =
            unbound_bundle::utex::decode_to_rgba8(d7.format, d7.width, d7.height, d7.blocks())
                .unwrap();
        assert!(
            rgba7[3] < 200,
            "RGBM lightmap multiplier alpha must not be clobbered to 255, got {}",
            rgba7[3]
        );

        // 8) Shadowmask with alphaUsage: 0 -> Etc2Rgba8 preserving 4th occlusion channel (~100).
        assert_eq!(
            asset_index[8].pack_path,
            "assets/Assets/Scene_Shadowmask.png.utex"
        );
        let b8 = fs::read(&sources["assets/Assets/Scene_Shadowmask.png.utex"]).unwrap();
        let d8 = unbound_bundle::utex::decode(&b8).unwrap();
        assert_eq!(d8.format, unbound_bundle::utex::UtexFormat::Etc2Rgba8);
        let rgba8 =
            unbound_bundle::utex::decode_to_rgba8(d8.format, d8.width, d8.height, d8.blocks())
                .unwrap();
        assert!(
            (rgba8[3] as i32 - 100).abs() <= 8,
            "Shadowmask 4th channel alpha must be preserved (~100), got {}",
            rgba8[3]
        );

        // 9) DirectionalLightmap with alphaUsage: 0 -> Etc2Rgba8 preserving directionality alpha (~110).
        assert_eq!(
            asset_index[9].pack_path,
            "assets/Assets/Scene_DirLightmap.png.utex"
        );
        let b9 = fs::read(&sources["assets/Assets/Scene_DirLightmap.png.utex"]).unwrap();
        let d9 = unbound_bundle::utex::decode(&b9).unwrap();
        assert_eq!(d9.format, unbound_bundle::utex::UtexFormat::Etc2Rgba8);
        let rgba9 =
            unbound_bundle::utex::decode_to_rgba8(d9.format, d9.width, d9.height, d9.blocks())
                .unwrap();
        assert!(
            (rgba9[3] as i32 - 110).abs() <= 8,
            "DirectionalLightmap directionality alpha must be preserved (~110), got {}",
            rgba9[3]
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn plan_android_il_dotnet_cache_skips_pure_il_and_reuses_per_dll_cache_entries() {
        let root =
            std::env::temp_dir().join(format!("unbound-android-r2r-plan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let src_dir = root.join("src");
        let cache_dir = root.join("cache");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&cache_dir).unwrap();

        // Build minimal PE32 images: one pure-IL (ManagedNativeHeader size=0) and two R2R (size=16).
        let make_pe = |has_r2r: bool, tag: u8| -> Vec<u8> {
            let mut img = vec![0u8; 0x300];
            img[0..2].copy_from_slice(b"MZ");
            img[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
            let pe = 0x80usize;
            img[pe..pe + 4].copy_from_slice(b"PE\0\0");
            img[pe + 6..pe + 8].copy_from_slice(&1u16.to_le_bytes()); // 1 section
            img[pe + 20..pe + 22].copy_from_slice(&224u16.to_le_bytes()); // PE32 optional header
            let opt = pe + 24;
            img[opt..opt + 2].copy_from_slice(&0x10bu16.to_le_bytes()); // PE32 magic
            img[opt + 92..opt + 96].copy_from_slice(&16u32.to_le_bytes()); // NumRvaAndSizes
            // CLI header data dir (index 14) -> RVA 0x2000, size 72
            let dd = opt + 96;
            img[dd + 14 * 8..dd + 14 * 8 + 4].copy_from_slice(&0x2000u32.to_le_bytes());
            img[dd + 14 * 8 + 4..dd + 14 * 8 + 8].copy_from_slice(&72u32.to_le_bytes());
            // Section header at opt + 224: VA 0x2000, RawPtr 0x200, RawSize 0x100
            let sec = opt + 224;
            img[sec + 8..sec + 12].copy_from_slice(&0x100u32.to_le_bytes());
            img[sec + 12..sec + 16].copy_from_slice(&0x2000u32.to_le_bytes());
            img[sec + 16..sec + 20].copy_from_slice(&0x100u32.to_le_bytes());
            img[sec + 20..sec + 24].copy_from_slice(&0x200u32.to_le_bytes());
            // CLI header at file offset 0x200
            let cli = 0x200usize;
            img[cli..cli + 4].copy_from_slice(&72u32.to_le_bytes());
            if has_r2r {
                // ManagedNativeHeader at CLI + 64: RVA 0x2080, size 16
                img[cli + 64..cli + 68].copy_from_slice(&0x2080u32.to_le_bytes());
                img[cli + 68..cli + 72].copy_from_slice(&16u32.to_le_bytes());
            }
            img[0x2ff] = tag;
            img
        };

        let pure_path = src_dir.join("PureIl.dll");
        let r2r_cached_path = src_dir.join("CachedR2r.dll");
        let r2r_miss_path = src_dir.join("MissR2r.dll");
        let corelib_path = src_dir.join("System.Private.CoreLib.dll");
        fs::write(&pure_path, make_pe(false, 1)).unwrap();
        fs::write(&r2r_cached_path, make_pe(true, 2)).unwrap();
        fs::write(&r2r_miss_path, make_pe(true, 3)).unwrap();
        fs::write(&corelib_path, make_pe(true, 4)).unwrap();

        let cached_hash = android_incremental::hash_file_blake3(&r2r_cached_path).unwrap();
        let cached_out = cache_dir.join(format!("{cached_hash}.dll"));
        fs::write(&cached_out, b"STRIPPED-IL").unwrap();

        let kept = vec![
            ("PureIl.dll".to_string(), pure_path),
            ("CachedR2r.dll".to_string(), r2r_cached_path),
            ("MissR2r.dll".to_string(), r2r_miss_path),
            ("System.Private.CoreLib.dll".to_string(), corelib_path),
        ];
        let mut precomputed = std::collections::HashMap::new();
        precomputed.insert("CachedR2r.dll".to_string(), cached_hash);

        let plan =
            plan_android_il_dotnet_cache_entries(&cache_dir, &kept, &precomputed, true).unwrap();
        assert_eq!(plan.hits, vec![(1, cached_out)]);
        assert_eq!(plan.skipped_pure_or_excluded, 2); // PureIl.dll + System.Private.CoreLib.dll
        assert_eq!(plan.misses.len(), 1);
        assert_eq!(plan.misses[0].0, 2);
        assert_eq!(plan.misses[0].1, "MissR2r.dll");

        // Verify install_stripped_android_il_dotnet_outputs never writes `.keep` on failure or
        // missing output, and DOES write `.keep` when report_failed == 0 and output didn't shrink.
        let tmp_out = root.join("tmp_out");
        fs::create_dir_all(&tmp_out).unwrap();
        let mut kept_fail = kept.clone();
        // Missing output + report_failed == 0 -> must NOT poison cache with `.keep`.
        install_stripped_android_il_dotnet_outputs(
            &cache_dir,
            &tmp_out,
            vec![(2, "MissR2r.dll".into(), "hash_missing".into(), 1000)],
            0,
            &mut kept_fail,
        )
        .unwrap();
        assert!(!cache_dir.join("hash_missing.keep").exists());

        // Verbatim output + report_failed == 1 -> must NOT poison cache with `.keep`.
        fs::write(tmp_out.join("MissR2r.dll"), vec![0u8; 1000]).unwrap();
        install_stripped_android_il_dotnet_outputs(
            &cache_dir,
            &tmp_out,
            vec![(2, "MissR2r.dll".into(), "hash_transient_fail".into(), 1000)],
            1,
            &mut kept_fail,
        )
        .unwrap();
        assert!(!cache_dir.join("hash_transient_fail.keep").exists());

        // Control: verbatim output + report_failed == 0 -> legitimately writes `.keep`.
        install_stripped_android_il_dotnet_outputs(
            &cache_dir,
            &tmp_out,
            vec![(2, "MissR2r.dll".into(), "hash_clean_no_shrink".into(), 1000)],
            0,
            &mut kept_fail,
        )
        .unwrap();
        assert!(cache_dir.join("hash_clean_no_shrink.keep").is_file());

        // Control: smaller output -> installs cached `{hash}.dll` and updates `kept_dlls[idx]`.
        fs::write(tmp_out.join("MissR2r.dll"), vec![0u8; 400]).unwrap();
        let (installed, before, after) = install_stripped_android_il_dotnet_outputs(
            &cache_dir,
            &tmp_out,
            vec![(2, "MissR2r.dll".into(), "hash_shrunk".into(), 1000)],
            0,
            &mut kept_fail,
        )
        .unwrap();
        assert_eq!((installed, before, after), (1, 1000, 400));
        assert_eq!(kept_fail[2].1, cache_dir.join("hash_shrunk.dll"));

        // Verify distinct host managed fingerprints isolate per-DLL R2R cache directories.
        let dir_a = android_il_dotnet_per_dll_cache_dir(
            &root,
            "linux-bionic-arm64",
            "0123456789abcdef0000000000000000",
        );
        let dir_b = android_il_dotnet_per_dll_cache_dir(
            &root,
            "linux-bionic-arm64",
            "fedcba98765432100000000000000000",
        );
        assert_ne!(dir_a, dir_b);
        assert!(
            dir_a
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .contains("0123456789abcdef")
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn compress_android_textures_astc_modes_and_block_alignment_guard() {
        use unbound_assets::texture::TextureType;
        use unbound_bundle::utex::UtexFormat;

        assert_eq!(
            AndroidTextureCompression::parse("auto").unwrap(),
            AndroidTextureCompression::Auto
        );
        assert_eq!(
            AndroidTextureCompression::parse("etc2").unwrap(),
            AndroidTextureCompression::Etc2
        );
        assert_eq!(
            AndroidTextureCompression::parse("astc").unwrap(),
            AndroidTextureCompression::AstcAuto
        );
        assert_eq!(
            AndroidTextureCompression::parse("astc4x4").unwrap(),
            AndroidTextureCompression::Astc4x4
        );
        assert_eq!(
            AndroidTextureCompression::parse("astc5x5").unwrap(),
            AndroidTextureCompression::Astc5x5
        );
        assert_eq!(
            AndroidTextureCompression::parse("astc6x6").unwrap(),
            AndroidTextureCompression::Astc6x6
        );
        assert_eq!(
            AndroidTextureCompression::parse("astc8x8").unwrap(),
            AndroidTextureCompression::Astc8x8
        );
        assert_eq!(
            AndroidTextureCompression::parse("astc10x10").unwrap(),
            AndroidTextureCompression::Astc10x10
        );
        assert_eq!(
            AndroidTextureCompression::parse("astc12x12").unwrap(),
            AndroidTextureCompression::Astc12x12
        );
        assert_eq!(
            AndroidTextureCompression::parse("none").unwrap(),
            AndroidTextureCompression::None
        );

        // Unity 6000.0.71f1 parity: POT dimensions (64x64, 1024x1024, etc.) keep their exact
        // ASTC 6x6 footprint — never upgraded to 4x4 (2.25x bloat) and never downgraded to 8x8!
        assert_eq!(
            select_android_block_format(
                AndroidTextureCompression::Astc6x6,
                64,
                64,
                true,
                None,
                1,
                TextureType::Default
            ),
            Some(UtexFormat::Astc6x6)
        );
        assert_eq!(
            select_android_block_format(
                AndroidTextureCompression::Astc6x6,
                48,
                48,
                true,
                None,
                1,
                TextureType::Default
            ),
            Some(UtexFormat::Astc6x6)
        );
        // AstcAuto matches Unity 6000.0.71f1 AndroidASTC: Normal (1) -> Astc6x6 (for Default,
        // NormalMap, Sprite, Gui, SingleChannel), High (2) -> Astc4x4, Low (3) -> Astc8x8.
        assert_eq!(
            select_android_block_format(
                AndroidTextureCompression::AstcAuto,
                64,
                64,
                false,
                None,
                1,
                TextureType::Default
            ),
            Some(UtexFormat::Astc6x6)
        );
        assert_eq!(
            select_android_block_format(
                AndroidTextureCompression::AstcAuto,
                64,
                64,
                true,
                None,
                1,
                TextureType::NormalMap
            ),
            Some(UtexFormat::Astc6x6)
        );
        assert_eq!(
            select_android_block_format(
                AndroidTextureCompression::AstcAuto,
                64,
                64,
                false,
                None,
                2, // High quality
                TextureType::Default
            ),
            Some(UtexFormat::Astc4x4)
        );
        assert_eq!(
            select_android_block_format(
                AndroidTextureCompression::AstcAuto,
                64,
                64,
                false,
                None,
                3, // Low quality
                TextureType::Default
            ),
            Some(UtexFormat::Astc8x8)
        );
        // Unsupported explicit Android overrides (e.g. ETC2_RGBA8 (47) on a NormalMap, EAC_R (41),
        // EAC_RG (43)) must return None (lossless uncompressed) rather than falling through to
        // automatic Astc6x6 / Etc2Rgb8.
        for (explicit_code, tex_type) in [
            (47i64, TextureType::NormalMap),
            (41, TextureType::SingleChannel),
            (43, TextureType::Default),
        ] {
            for mode in [
                AndroidTextureCompression::AstcAuto,
                AndroidTextureCompression::Etc2,
            ] {
                assert_eq!(
                    select_android_block_format(
                        mode,
                        64,
                        64,
                        true,
                        Some(explicit_code),
                        1,
                        tex_type
                    ),
                    None,
                    "unsupported explicit format {explicit_code} on {tex_type:?} under {mode:?} must stay uncompressed"
                );
            }
        }

        // End-to-end AstcAuto encode of a 64x64 albedo (downscaled from 128x128 via Android maxTextureSize)
        // plus a legacy ASTC_RGBA_4x4 (textureFormat: 54) transparent sprite preserving alpha.
        let root = std::env::temp_dir().join(format!(
            "unbound_android_astc_auto_test_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(root.join("Packages/manifest.json"), "{}\n").unwrap();

        let tex_path = root.join("Assets/Terrain.png");
        let mut img = image::RgbaImage::new(128, 128);
        for (x, y, p) in img.enumerate_pixels_mut() {
            *p = image::Rgba([(x * 2) as u8, (y * 2) as u8, 120, 255]);
        }
        img.save(&tex_path).unwrap();
        fs::write(
            root.join("Assets/Terrain.png.meta"),
            "fileFormatVersion: 2\nguid: 20202020202020202020202020202001\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 64\n    textureCompression: 1\n",
        )
        .unwrap();

        let legacy_astc_path = root.join("Assets/LegacyAstcRgba.png");
        let mut legacy_img = image::RgbaImage::new(64, 64);
        for (x, _y, p) in legacy_img.enumerate_pixels_mut() {
            *p = if x < 32 {
                image::Rgba([220, 60, 30, 90])
            } else {
                image::Rgba([0, 0, 0, 0])
            };
        }
        legacy_img.save(&legacy_astc_path).unwrap();
        fs::write(
            root.join("Assets/LegacyAstcRgba.png.meta"),
            "fileFormatVersion: 2\nguid: 20202020202020202020202020202002\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  alphaUsage: 0\n  alphaIsTransparency: 1\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureFormat: 54\n    textureCompression: 1\n",
        )
        .unwrap();
        assert!(
            AndroidTextureMeta::read(&legacy_astc_path).dilate,
            "legacy ASTC_RGBA_4x4 (54) with alphaIsTransparency: 1 must enable dilation"
        );

        let project = Project::open_with_options(
            &root,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mut packed_assets = vec![
            "assets/Assets/Terrain.png".to_string(),
            "assets/Assets/LegacyAstcRgba.png".to_string(),
        ];
        let mut asset_index = vec![
            PackedAssetEntry {
                guid: "20202020202020202020202020202001".into(),
                unity_path: "Assets/Terrain.png".into(),
                pack_path: "assets/Assets/Terrain.png".into(),
                kind: "texture".into(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            },
            PackedAssetEntry {
                guid: "20202020202020202020202020202002".into(),
                unity_path: "Assets/LegacyAstcRgba.png".into(),
                pack_path: "assets/Assets/LegacyAstcRgba.png".into(),
                kind: "texture".into(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            },
        ];
        let mut sources = BTreeMap::new();
        sources.insert("assets/Assets/Terrain.png".into(), tex_path.clone());
        sources.insert(
            "assets/Assets/LegacyAstcRgba.png".into(),
            legacy_astc_path.clone(),
        );

        compress_android_textures_incremental(
            &project,
            &mut packed_assets,
            &mut asset_index,
            &mut sources,
            AndroidTextureCompression::AstcAuto,
        )
        .unwrap();

        assert_eq!(asset_index[0].pack_path, "assets/Assets/Terrain.png.utex");
        let decoded = unbound_bundle::utex::decode(
            &fs::read(&sources["assets/Assets/Terrain.png.utex"]).unwrap(),
        )
        .unwrap();
        assert_eq!((decoded.width, decoded.height), (64, 64));
        assert_eq!(decoded.format, UtexFormat::Astc6x6);
        assert_eq!(
            decoded.blocks().len(),
            64usize.div_ceil(6) * 64usize.div_ceil(6) * 16
        );

        // Legacy ASTC_RGBA_4x4 (textureFormat: 54) must keep Astc4x4 and preserve alpha (~90).
        assert_eq!(
            asset_index[1].pack_path,
            "assets/Assets/LegacyAstcRgba.png.utex"
        );
        let legacy_dec = unbound_bundle::utex::decode(
            &fs::read(&sources["assets/Assets/LegacyAstcRgba.png.utex"]).unwrap(),
        )
        .unwrap();
        assert_eq!(legacy_dec.format, UtexFormat::Astc4x4);
        let legacy_rgba = unbound_bundle::utex::decode_to_rgba8(
            legacy_dec.format,
            legacy_dec.width,
            legacy_dec.height,
            legacy_dec.blocks(),
        )
        .unwrap();
        assert!(
            (legacy_rgba[3] as i32 - 90).abs() <= 12,
            "legacy ASTC_RGBA_4x4 (54) alpha must not be clobbered to 255, got {}",
            legacy_rgba[3]
        );
        // Transparent neighbor pixel just across x == 32 boundary must receive dilated red RGB.
        let dilated_px = &legacy_rgba[(16 * 64 + 32) * 4..][..4];
        assert!(
            dilated_px[3] <= 12 && dilated_px[0] > 160,
            "legacy ASTC_RGBA_4x4 (54) transparent neighbor must dilate red RGB while staying alpha ~0, got {dilated_px:?}"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn android_astc_unity_6000_parity_matrix_psnr_and_size() {
        use unbound_assets::texture::{
            COMPRESSION_ASTC, COMPRESSION_ETC, COMPRESSION_ETC2, COMPRESSION_UNKNOWN,
            ProjectCompression, TextureType,
        };
        use unbound_bundle::utex::UtexFormat;

        // 1. Project-level `AndroidTextureCompression::Auto` resolution against
        //    `ProjectSettings/ProjectSettings.asset` `m_BuildTargetDefaultTextureCompressionFormat`.
        let proj_astc = ProjectCompression {
            default_formats: vec![("Android".into(), COMPRESSION_ASTC)],
            ..ProjectCompression::default()
        };
        let proj_unknown = ProjectCompression {
            default_formats: vec![("Android".into(), COMPRESSION_UNKNOWN)],
            ..ProjectCompression::default()
        };
        let proj_etc2 = ProjectCompression {
            default_formats: vec![("Android".into(), COMPRESSION_ETC2)],
            ..ProjectCompression::default()
        };
        let proj_etc = ProjectCompression {
            default_formats: vec![("Android".into(), COMPRESSION_ETC)],
            ..ProjectCompression::default()
        };
        let proj_unset = ProjectCompression::default();
        assert_eq!(
            AndroidTextureCompression::Auto.resolve_for_project(&proj_astc),
            AndroidTextureCompression::AstcAuto
        );
        assert_eq!(
            AndroidTextureCompression::Auto.resolve_for_project(&proj_unknown),
            AndroidTextureCompression::AstcAuto
        );
        assert_eq!(
            AndroidTextureCompression::Auto.resolve_for_project(&proj_etc2),
            AndroidTextureCompression::Etc2
        );
        assert_eq!(
            AndroidTextureCompression::Auto.resolve_for_project(&proj_etc),
            AndroidTextureCompression::Etc2
        );
        assert_eq!(
            AndroidTextureCompression::Auto.resolve_for_project(&proj_unset),
            AndroidTextureCompression::Etc2
        );
        // Explicit CLI modes override project settings verbatim.
        assert_eq!(
            AndroidTextureCompression::AstcAuto.resolve_for_project(&proj_etc),
            AndroidTextureCompression::AstcAuto
        );
        assert_eq!(
            AndroidTextureCompression::Etc2.resolve_for_project(&proj_astc),
            AndroidTextureCompression::Etc2
        );
        assert_eq!(
            AndroidTextureCompression::Etc2.resolve_for_project(&proj_unknown),
            AndroidTextureCompression::Etc2
        );

        // 2. Complete Unity 6000.0.71f1 format selection matrix on POT (1024x1024) and NPOT
        //    (301x151): explicit ASTC 4x4..12x12 + legacy ASTC_RGBA_* + ETC2 + Uncompressed,
        //    plus Automatic tiers (Uncompressed=0, Normal=1, High=2, Low=3) across texture types.
        for &(unity_code, expected) in &[
            (48i64, UtexFormat::Astc4x4),
            (54, UtexFormat::Astc4x4),
            (49, UtexFormat::Astc5x5),
            (55, UtexFormat::Astc5x5),
            (50, UtexFormat::Astc6x6),
            (56, UtexFormat::Astc6x6),
            (51, UtexFormat::Astc8x8),
            (57, UtexFormat::Astc8x8),
            (52, UtexFormat::Astc10x10),
            (58, UtexFormat::Astc10x10),
            (53, UtexFormat::Astc12x12),
            (59, UtexFormat::Astc12x12),
            (34, UtexFormat::Etc2Rgb8),
            (45, UtexFormat::Etc2Rgb8),
            (47, UtexFormat::Etc2Rgba8),
        ] {
            for mode in [
                AndroidTextureCompression::Etc2,
                AndroidTextureCompression::AstcAuto,
            ] {
                assert_eq!(
                    select_android_block_format(
                        mode,
                        1024,
                        1024,
                        false,
                        Some(unity_code),
                        1,
                        TextureType::Default
                    ),
                    Some(expected),
                    "POT 1024x1024 explicit code {unity_code} under {mode:?} must map exactly to {expected:?}"
                );
                assert_eq!(
                    select_android_npot_block_format(
                        mode,
                        301,
                        151,
                        false,
                        Some(unity_code),
                        1,
                        TextureType::Sprite
                    ),
                    Some(expected),
                    "NPOT 301x151 explicit code {unity_code} under {mode:?} must map exactly to {expected:?}"
                );
            }
        }
        for &(hdr_code, expected) in &[
            (66i64, UtexFormat::AstcHdr4x4),
            (67, UtexFormat::AstcHdr5x5),
            (68, UtexFormat::AstcHdr6x6),
            (69, UtexFormat::AstcHdr8x8),
            (70, UtexFormat::AstcHdr10x10),
            (71, UtexFormat::AstcHdr12x12),
        ] {
            assert_eq!(
                explicit_android_hdr_block_format(Some(hdr_code)),
                Some(expected)
            );
        }

        // Automatic AstcAuto tiers (matching Unity 6000.0.71f1 AndroidASTC):
        //   0 (Uncompressed) -> None
        //   1 (Normal)       -> Astc6x6 (Default, NormalMap, Sprite, Gui, SingleChannel)
        //   2 (High)         -> Astc4x4
        //   3 (Low)          -> Astc8x8
        for tex_type in [
            TextureType::Default,
            TextureType::NormalMap,
            TextureType::Sprite,
            TextureType::Gui,
            TextureType::SingleChannel,
        ] {
            assert_eq!(
                select_android_block_format(
                    AndroidTextureCompression::AstcAuto,
                    512,
                    512,
                    false,
                    None,
                    0,
                    tex_type
                ),
                None
            );
            assert_eq!(
                select_android_block_format(
                    AndroidTextureCompression::AstcAuto,
                    512,
                    512,
                    false,
                    None,
                    1,
                    tex_type
                ),
                Some(UtexFormat::Astc6x6)
            );
            assert_eq!(
                select_android_block_format(
                    AndroidTextureCompression::AstcAuto,
                    512,
                    512,
                    false,
                    None,
                    2,
                    tex_type
                ),
                Some(UtexFormat::Astc4x4)
            );
            assert_eq!(
                select_android_block_format(
                    AndroidTextureCompression::AstcAuto,
                    512,
                    512,
                    false,
                    None,
                    3,
                    tex_type
                ),
                Some(UtexFormat::Astc8x8)
            );
        }

        // 3. End-to-end project compression under `AndroidTextureCompression::Auto` when
        //    `ProjectSettings/ProjectSettings.asset` selects ASTC (`03000000`).
        let root = std::env::temp_dir().join(format!(
            "unbound_android_astc_unity6_parity_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetDefaultTextureCompressionFormat:\n  - serializedVersion: 3\n    m_BuildTarget: Android\n    m_Formats: 03000000\n",
        )
        .unwrap();
        fs::write(root.join("Packages/manifest.json"), "{}\n").unwrap();

        let make_grad_png = |path: &Path, w: u32, h: u32, with_alpha: bool| {
            let mut img = image::RgbaImage::new(w, h);
            for (x, y, p) in img.enumerate_pixels_mut() {
                let r = ((x * 255) / w.max(1)) as u8;
                let g = ((y * 255) / h.max(1)) as u8;
                let b = (((x + y) * 127) / (w + h).max(1)) as u8;
                let a = if with_alpha {
                    (((x * 2 + y) * 200) / (w * 2 + h).max(1) + 40).min(255) as u8
                } else {
                    255
                };
                *p = image::Rgba([r, g, b, a]);
            }
            img.save(path).unwrap();
        };

        let cases: &[(&str, &str, u32, u32, bool, &str, bool)] = &[
            (
                "30303030303030303030303030303001",
                "Assets/AlbedoNormal.png",
                128,
                128,
                true,
                "textureType: 0\n  mipmaps:\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
                true,
            ),
            (
                "30303030303030303030303030303002",
                "Assets/AlbedoHigh.png",
                128,
                128,
                true,
                "textureType: 0\n  mipmaps:\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 2\n",
                true,
            ),
            (
                "30303030303030303030303030303003",
                "Assets/AlbedoLow.png",
                128,
                128,
                true,
                "textureType: 0\n  mipmaps:\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 3\n",
                true,
            ),
            (
                "30303030303030303030303030303004",
                "Assets/NormalNormal.png",
                128,
                128,
                false,
                "textureType: 1\n  mipmaps:\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
                false,
            ),
            (
                "30303030303030303030303030303005",
                "Assets/ExplicitAstc5x5.png",
                128,
                128,
                true,
                "textureType: 0\n  mipmaps:\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureFormat: 49\n    textureCompression: 1\n",
                true,
            ),
            (
                "30303030303030303030303030303006",
                "Assets/ExplicitAstc10x10.png",
                128,
                128,
                false,
                "textureType: 0\n  mipmaps:\n    sRGBTexture: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureFormat: 52\n    textureCompression: 1\n",
                false,
            ),
            (
                "30303030303030303030303030303007",
                "Assets/ExplicitAstc12x12.png",
                128,
                128,
                false,
                "textureType: 0\n  mipmaps:\n    sRGBTexture: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureFormat: 53\n    textureCompression: 1\n",
                false,
            ),
            (
                "30303030303030303030303030303008",
                "Assets/UncompressedData.png",
                128,
                128,
                true,
                "textureType: 0\n  mipmaps:\n    sRGBTexture: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureCompression: 0\n",
                false,
            ),
        ];

        let mut packed_assets = Vec::new();
        let mut asset_index = Vec::new();
        let mut sources = BTreeMap::new();
        for &(guid, upath, w, h, alpha, body, _) in cases {
            let p = root.join(upath);
            make_grad_png(&p, w, h, alpha);
            fs::write(
                format!("{}.meta", p.display()),
                format!("fileFormatVersion: 2\nguid: {guid}\nTextureImporter:\n  serializedVersion: 12\n  {body}"),
            )
            .unwrap();
            let ppath = format!("assets/{upath}");
            packed_assets.push(ppath.clone());
            sources.insert(ppath.clone(), p);
            asset_index.push(PackedAssetEntry {
                guid: guid.into(),
                unity_path: upath.into(),
                pack_path: ppath,
                kind: "texture".into(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            });
        }

        let project = Project::open_with_options(
            &root,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();
        compress_android_textures_incremental(
            &project,
            &mut packed_assets,
            &mut asset_index,
            &mut sources,
            AndroidTextureCompression::Auto,
        )
        .unwrap();

        let expected_formats: &[(usize, Option<UtexFormat>, bool)] = &[
            (0, Some(UtexFormat::Astc6x6), true),
            (1, Some(UtexFormat::Astc4x4), true),
            (2, Some(UtexFormat::Astc8x8), true),
            (3, Some(UtexFormat::Astc6x6), false),
            (4, Some(UtexFormat::Astc5x5), true),
            (5, Some(UtexFormat::Astc10x10), false),
            (6, Some(UtexFormat::Astc12x12), false),
            (7, None, false), // Uncompressed must NEVER be block-compressed to ASTC!
        ];
        for &(idx, exp_fmt, exp_srgb) in expected_formats {
            let entry = &asset_index[idx];
            if let Some(fmt) = exp_fmt {
                assert!(
                    entry.pack_path.ends_with(".utex"),
                    "case {idx} ({}) must produce .utex",
                    entry.unity_path
                );
                let dec =
                    unbound_bundle::utex::decode(&fs::read(&sources[&entry.pack_path]).unwrap())
                        .unwrap();
                assert_eq!(
                    dec.format, fmt,
                    "case {idx} ({}) format mismatch",
                    entry.unity_path
                );
                assert_eq!(
                    dec.srgb, exp_srgb,
                    "case {idx} ({}) sRGB mismatch",
                    entry.unity_path
                );
            } else if entry.pack_path.ends_with(".utex") {
                let dec =
                    unbound_bundle::utex::decode(&fs::read(&sources[&entry.pack_path]).unwrap())
                        .unwrap();
                assert_eq!(
                    dec.format,
                    UtexFormat::Rgba8,
                    "uncompressed case {idx} must stay lossless Rgba8, never block-compressed"
                );
            }
        }

        // 4. Round-trip encode -> .utex -> decode pixel-accuracy (PSNR / MAE) across all 6 ASTC
        //    footprints on both POT (128x128) and NPOT (93x71) alpha-gradient images, plus
        //    ASTC 6x6 vs ETC2 RGBA8 size comparison (~55% smaller at 3.56 bpp vs 8 bpp).
        let build_rgba_gradient = |w: u32, h: u32| -> Vec<u8> {
            let mut rgba = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h {
                for x in 0..w {
                    let r = ((x * 235) / w.max(1) + 10) as u8;
                    let g = ((y * 235) / h.max(1) + 10) as u8;
                    let b = ((((x + y) * 180) / (w + h).max(1)) + 30) as u8;
                    let a = (((x * 160) / w.max(1)) + ((y * 80) / h.max(1)) + 15).min(255) as u8;
                    rgba.extend_from_slice(&[r, g, b, a]);
                }
            }
            rgba
        };
        let psnr_and_mae = |orig: &[u8], dec: &[u8]| -> (f64, f64) {
            assert_eq!(orig.len(), dec.len());
            let mut mse = 0.0f64;
            let mut abs_sum = 0.0f64;
            for (&a, &b) in orig.iter().zip(dec.iter()) {
                let d = f64::from(a) - f64::from(b);
                mse += d * d;
                abs_sum += d.abs();
            }
            let n = orig.len() as f64;
            mse /= n;
            let mae = abs_sum / n;
            let psnr = if mse <= 1e-12 {
                99.0
            } else {
                10.0 * (255.0f64 * 255.0 / mse).log10()
            };
            (psnr, mae)
        };

        for &(w, h) in &[(128u32, 128u32), (93, 71)] {
            let rgba = build_rgba_gradient(w, h);
            for &(fmt, min_psnr, max_mae) in &[
                (UtexFormat::Astc4x4, 38.0, 3.0),
                (UtexFormat::Astc5x5, 36.0, 4.0),
                (UtexFormat::Astc6x6, 34.0, 5.0),
                (UtexFormat::Astc8x8, 30.0, 7.0),
                (UtexFormat::Astc10x10, 27.0, 10.0),
                (UtexFormat::Astc12x12, 24.0, 12.0),
            ] {
                let blocks = compress_android_block_slice(fmt, &rgba, w, h, 50)
                    .unwrap_or_else(|| panic!("encode {fmt:?} {w}x{h} failed"));
                let utex_raw = unbound_bundle::utex::encode(fmt, true, w, h, &blocks).unwrap();
                let utex_dec = unbound_bundle::utex::decode(&utex_raw).unwrap();
                assert_eq!(utex_dec.format, fmt);
                assert_eq!((utex_dec.width, utex_dec.height), (w, h));
                let decoded = unbound_bundle::utex::decode_to_rgba8(
                    utex_dec.format,
                    utex_dec.width,
                    utex_dec.height,
                    utex_dec.blocks(),
                )
                .unwrap();
                let (psnr, mae) = psnr_and_mae(&rgba, &decoded);
                assert!(
                    psnr >= min_psnr && mae <= max_mae,
                    "{fmt:?} {w}x{h} quality regression: PSNR={psnr:.2} dB (min {min_psnr}), MAE={mae:.2} (max {max_mae})"
                );
            }
        }

        // Size comparison: 256x256 RGBA ASTC 6x6 (~3.56 bpp) vs ETC2 RGBA8 (8 bpp).
        let rgba_256 = build_rgba_gradient(256, 256);
        let astc6_blocks =
            compress_android_block_slice(UtexFormat::Astc6x6, &rgba_256, 256, 256, 50).unwrap();
        let etc2_blocks =
            compress_android_block_slice(UtexFormat::Etc2Rgba8, &rgba_256, 256, 256, 50).unwrap();
        // Raw GPU block payload: 43*43*16 = 29,584 B vs 64*64*16 = 65,536 B (~54.9% smaller).
        assert_eq!(astc6_blocks.len(), 43 * 43 * 16);
        assert_eq!(etc2_blocks.len(), 64 * 64 * 16);
        let reduction_pct = (1.0 - (astc6_blocks.len() as f64 / etc2_blocks.len() as f64)) * 100.0;
        assert!(
            (53.0..=57.0).contains(&reduction_pct),
            "ASTC 6x6 block payload must be ~55% smaller than ETC2 RGBA8, got {reduction_pct:.2}%"
        );
        let astc6_dec =
            unbound_bundle::utex::decode_to_rgba8(UtexFormat::Astc6x6, 256, 256, &astc6_blocks)
                .unwrap();
        let (astc6_psnr, astc6_mae) = psnr_and_mae(&rgba_256, &astc6_dec);
        assert!(
            astc6_psnr >= 35.0 && astc6_mae <= 4.0,
            "256x256 ASTC 6x6 quality must stay high: PSNR={astc6_psnr:.2} dB, MAE={astc6_mae:.2}"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn android_unknown_default_compression_packs_astc_utex_without_palette_bleed() {
        use unbound_bundle::utex::UtexFormat;

        let root = std::env::temp_dir().join(format!(
            "unbound_android_unknown_astc_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetDefaultTextureCompressionFormat:\n  - serializedVersion: 3\n    m_BuildTarget: Android\n    m_Formats: 00000000\n",
        )
        .unwrap();
        fs::write(root.join("Packages/manifest.json"), "{}\n").unwrap();

        // High-contrast 2x2 palette atlas: blue next to pure white and bronze next to bright blue.
        let swatch_blue = [42u8, 130, 238, 255];
        let swatch_white = [255u8, 255, 255, 255];
        let swatch_bronze = [159u8, 118, 42, 255];
        let swatch_cyan_blue = [56u8, 135, 234, 255];
        let mut palette_img = image::RgbaImage::new(64, 64);
        for (x, y, p) in palette_img.enumerate_pixels_mut() {
            *p = image::Rgba(match ((x / 2) % 2, (y / 2) % 2) {
                (0, 0) => swatch_blue,
                (1, 0) => swatch_white,
                (0, 1) => swatch_bronze,
                _ => swatch_cyan_blue,
            });
        }
        // Vertical 6px-wide tan band next to lime green (crunchedCompression: 1 must be ignored under ASTC).
        let swatch_tan = [232u8, 174, 112, 255];
        let swatch_lime = [159u8, 186, 54, 255];
        let mut stripe_img = image::RgbaImage::new(64, 64);
        for (x, _y, p) in stripe_img.enumerate_pixels_mut() {
            *p = image::Rgba(if (x / 6) % 2 == 0 {
                swatch_tan
            } else {
                swatch_lime
            });
        }

        let hq_path = root.join("Assets/PaletteHQ.png");
        let cr_path = root.join("Assets/PaletteCrunched.png");
        palette_img.save(&hq_path).unwrap();
        stripe_img.save(&cr_path).unwrap();

        let hq_guid = "40404040404040404040404040404001";
        let cr_guid = "40404040404040404040404040404002";
        fs::write(
            root.join("Assets/PaletteHQ.png.meta"),
            format!(
                "fileFormatVersion: 2\nguid: {hq_guid}\nTextureImporter:\n  textureType: 0\n  mipmaps:\n    enableMipMap: 0\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 2\n"
            ),
        )
        .unwrap();
        fs::write(
            root.join("Assets/PaletteCrunched.png.meta"),
            format!(
                "fileFormatVersion: 2\nguid: {cr_guid}\nTextureImporter:\n  textureType: 0\n  mipmaps:\n    enableMipMap: 0\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n    crunchedCompression: 1\n"
            ),
        )
        .unwrap();

        let mut packed_assets = Vec::new();
        let mut sources = BTreeMap::new();
        let mut asset_index = Vec::new();
        for (guid, unity_path, disk_path) in [
            (hq_guid, "Assets/PaletteHQ.png", &hq_path),
            (cr_guid, "Assets/PaletteCrunched.png", &cr_path),
        ] {
            let pack_path = format!("assets/{unity_path}");
            packed_assets.push(pack_path.clone());
            sources.insert(pack_path.clone(), disk_path.clone());
            asset_index.push(PackedAssetEntry {
                guid: guid.into(),
                unity_path: unity_path.into(),
                pack_path,
                kind: "texture".into(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            });
        }

        let project = Project::open_with_options(
            &root,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();
        compress_android_textures_incremental(
            &project,
            &mut packed_assets,
            &mut asset_index,
            &mut sources,
            AndroidTextureCompression::Auto,
        )
        .unwrap();

        // Both textures must compress to ASTC (4x4 for HQ, 6x6 for Normal+Crunch), never ETC2.
        let hq_dec =
            unbound_bundle::utex::decode(&fs::read(&sources[&asset_index[0].pack_path]).unwrap())
                .unwrap();
        let cr_dec =
            unbound_bundle::utex::decode(&fs::read(&sources[&asset_index[1].pack_path]).unwrap())
                .unwrap();
        assert_eq!(hq_dec.format, UtexFormat::Astc4x4);
        assert_eq!(cr_dec.format, UtexFormat::Astc6x6);

        // Decode ASTC 4x4 payload and confirm localized swatch fidelity on the 2x2 palette.
        // 2D `.utex` payloads store rows bottom-up (Unity convention), so source row `sy = 63 - y`.
        let hq_rgba = unbound_bundle::utex::decode_to_rgba8(
            hq_dec.format,
            hq_dec.width,
            hq_dec.height,
            hq_dec.blocks(),
        )
        .unwrap();
        let mut max_blue_err = 0i32;
        let mut max_bronze_err = 0i32;
        for y in 0..64usize {
            let sy = 63 - y;
            for x in 0..64usize {
                let px = &hq_rgba[(y * 64 + x) * 4..][..4];
                match ((x / 2) % 2, (sy / 2) % 2) {
                    (0, 0) => {
                        for c in 0..3 {
                            max_blue_err =
                                max_blue_err.max((px[c] as i32 - swatch_blue[c] as i32).abs());
                        }
                    }
                    (0, 1) => {
                        for c in 0..3 {
                            max_bronze_err =
                                max_bronze_err.max((px[c] as i32 - swatch_bronze[c] as i32).abs());
                        }
                    }
                    _ => {}
                }
            }
        }
        assert!(
            max_blue_err <= 20 && max_bronze_err <= 20,
            "ASTC 4x4 .utex must preserve 2x2 swatches without ETC2 bleed: blue_err={max_blue_err}, bronze_err={max_bronze_err}"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn android_astc_review_controls_single_channel_hdr_npot_and_cache() {
        use unbound_assets::texture::TextureType;
        use unbound_bundle::utex::UtexFormat;

        // 1. Unit selector controls:
        //    - Fixed CLI ASTC modes must honor `textureCompression: 0` (Uncompressed) and
        //      `TextureType::Cookie` when no explicit `.meta` override is authored.
        //    - Automatic ETC2 must keep `SingleChannel` and `Cookie` uncompressed (None).
        //    - Automatic ASTC must keep `Cookie` uncompressed (None).
        for cli_mode in [
            AndroidTextureCompression::Astc4x4,
            AndroidTextureCompression::Astc5x5,
            AndroidTextureCompression::Astc6x6,
            AndroidTextureCompression::Astc8x8,
            AndroidTextureCompression::Astc10x10,
            AndroidTextureCompression::Astc12x12,
        ] {
            assert_eq!(
                select_android_block_format(cli_mode, 64, 64, true, None, 0, TextureType::Default),
                None,
                "fixed CLI {cli_mode:?} must honor textureCompression: 0"
            );
            assert_eq!(
                select_android_block_format(cli_mode, 64, 64, false, None, 1, TextureType::Cookie),
                None,
                "fixed CLI {cli_mode:?} must keep TextureType::Cookie uncompressed"
            );
        }
        assert_eq!(
            select_android_block_format(
                AndroidTextureCompression::Etc2,
                64,
                64,
                true,
                None,
                1,
                TextureType::SingleChannel
            ),
            None,
            "automatic ETC2 must keep SingleChannel lossless uncompressed"
        );
        assert_eq!(
            select_android_block_format(
                AndroidTextureCompression::Etc2,
                64,
                64,
                false,
                None,
                1,
                TextureType::Cookie
            ),
            None,
            "automatic ETC2 must keep Cookie uncompressed"
        );
        assert_eq!(
            select_android_block_format(
                AndroidTextureCompression::AstcAuto,
                64,
                64,
                false,
                None,
                1,
                TextureType::Cookie
            ),
            None,
            "automatic ASTC must keep Cookie uncompressed"
        );

        // 2. End-to-end project setup on Unity 6000.0.71f1 with ASTC default (`03000000`).
        let root = std::env::temp_dir().join(format!(
            "unbound_android_astc_review_controls_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        let write_project_settings = |formats_hex: &str| {
            fs::write(
                root.join("ProjectSettings/ProjectSettings.asset"),
                format!(
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  m_ActiveColorSpace: 1\n  m_BuildTargetDefaultTextureCompressionFormat:\n  - serializedVersion: 3\n    m_BuildTarget: Android\n    m_Formats: {formats_hex}\n"
                ),
            )
            .unwrap();
        };
        write_project_settings("03000000"); // ASTC
        fs::write(root.join("Packages/manifest.json"), "{}\n").unwrap();

        let write_png = |rel: &str, w: u32, h: u32, px: [u8; 4]| {
            let p = root.join(rel);
            let mut img = image::RgbaImage::new(w, h);
            for (x, y, out) in img.enumerate_pixels_mut() {
                // Add slight spatial variation so PNG stays larger than block compression where applicable.
                let dx = ((x * 3 + y * 5) % 17) as u8;
                *out = image::Rgba([
                    px[0].saturating_sub(dx),
                    px[1].saturating_sub(dx / 2),
                    px[2].saturating_sub(dx / 3),
                    px[3],
                ]);
            }
            img.save(&p).unwrap();
            p
        };
        let write_flat_png = |rel: &str, w: u32, h: u32, px: [u8; 4]| {
            let p = root.join(rel);
            let img = image::RgbaImage::from_pixel(w, h, image::Rgba(px));
            img.save(&p).unwrap();
            p
        };
        let write_exr = |rel: &str, w: u32, h: u32, px: [f32; 4]| {
            let p = root.join(rel);
            let pixels: Vec<f32> = px.repeat((w * h) as usize);
            let bytes = unbound_assets::image_io::encode_rgba_f32(w, h, &pixels, false).unwrap();
            fs::write(&p, bytes).unwrap();
            p
        };

        let mut fixture_specs: Vec<(&str, &str, PathBuf, String)> = Vec::new();
        let mut add = |guid: &'static str, rel: &'static str, p: PathBuf, meta: String| {
            fs::write(format!("{}.meta", p.display()), &meta).unwrap();
            fixture_specs.push((guid, rel, p, meta));
        };

        // (0..=5) Explicit ASTC_HDR_4x4..12x12 (codes 66..=71) EXR round-trip.
        let hdr_cases: &[(i64, &str, &str, UtexFormat)] = &[
            (
                66,
                "40404040404040404040404040404001",
                "Assets/Hdr4x4.exr",
                UtexFormat::AstcHdr4x4,
            ),
            (
                67,
                "40404040404040404040404040404002",
                "Assets/Hdr5x5.exr",
                UtexFormat::AstcHdr5x5,
            ),
            (
                68,
                "40404040404040404040404040404003",
                "Assets/Hdr6x6.exr",
                UtexFormat::AstcHdr6x6,
            ),
            (
                69,
                "40404040404040404040404040404004",
                "Assets/Hdr8x8.exr",
                UtexFormat::AstcHdr8x8,
            ),
            (
                70,
                "40404040404040404040404040404005",
                "Assets/Hdr10x10.exr",
                UtexFormat::AstcHdr10x10,
            ),
            (
                71,
                "40404040404040404040404040404006",
                "Assets/Hdr12x12.exr",
                UtexFormat::AstcHdr12x12,
            ),
        ];
        for &(code, guid, rel, _) in hdr_cases {
            let p = write_exr(rel, 32, 32, [3.25, 0.5, 5.5, 1.0]);
            add(
                guid,
                rel,
                p,
                format!(
                    "fileFormatVersion: 2\nguid: {guid}\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureFormat: {code}\n    textureCompression: 1\n"
                ),
            );
        }

        // (6) Disabled Android override (`overridden: 0`, textureFormat: 53) must fall back to
        //     DefaultTexturePlatform (`textureCompression: 2` -> Astc4x4).
        let p = write_png("Assets/DisabledOverride.png", 64, 64, [200, 140, 80, 255]);
        add(
            "40404040404040404040404040404007",
            "Assets/DisabledOverride.png",
            p,
            "fileFormatVersion: 2\nguid: 40404040404040404040404040404007\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 2\n  - buildTarget: Android\n    overridden: 0\n    maxTextureSize: 2048\n    textureFormat: 53\n    textureCompression: 3\n"
                .into(),
        );

        // (7) `isReadable: 1` with `textureCompression: 1` compresses under `Auto` (matching Unity,
        //     which keeps compressed blocks for CPU-readable textures and decodes on readback).
        let p = write_flat_png("Assets/ReadableTex.png", 64, 64, [180, 120, 60, 255]);
        add(
            "40404040404040404040404040404008",
            "Assets/ReadableTex.png",
            p,
            "fileFormatVersion: 2\nguid: 40404040404040404040404040404008\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  isReadable: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
                .into(),
        );

        // (8) SingleChannel Red (`singleChannelComponent: 1` -> RRR1 under ASTC, Rgba8 under ETC2).
        let p = write_flat_png("Assets/SingleRed.png", 64, 64, [210, 40, 20, 90]);
        add(
            "40404040404040404040404040404009",
            "Assets/SingleRed.png",
            p,
            "fileFormatVersion: 2\nguid: 40404040404040404040404040404009\nTextureImporter:\n  serializedVersion: 12\n  textureType: 10\n  singleChannelComponent: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
                .into(),
        );

        // (9) SingleChannel Alpha (`singleChannelComponent: 0` -> 000A under ASTC, Rgba8 under ETC2).
        let p = write_flat_png("Assets/SingleAlpha.png", 64, 64, [200, 150, 100, 175]);
        add(
            "40404040404040404040404040404010",
            "Assets/SingleAlpha.png",
            p,
            "fileFormatVersion: 2\nguid: 40404040404040404040404040404010\nTextureImporter:\n  serializedVersion: 12\n  textureType: 10\n  singleChannelComponent: 0\n  alphaUsage: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
                .into(),
        );

        // (10) Mipmapped NPOT LDR (`enableMipMap: 1`, `nPOTScale: 0`, 93x71) -> stays uncompressed!
        let p = write_png("Assets/NpotMipLdr.png", 93, 71, [220, 130, 90, 255]);
        add(
            "40404040404040404040404040404011",
            "Assets/NpotMipLdr.png",
            p,
            "fileFormatVersion: 2\nguid: 40404040404040404040404040404011\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  nPOTScale: 0\n  mipmaps:\n    enableMipMap: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
                .into(),
        );

        // (11) Mipless NPOT LDR (`enableMipMap: 0`, `nPOTScale: 0`, 93x71) -> compresses to Astc6x6!
        let p = write_png("Assets/NpotNoMipLdr.png", 93, 71, [220, 130, 90, 255]);
        add(
            "40404040404040404040404040404012",
            "Assets/NpotNoMipLdr.png",
            p,
            "fileFormatVersion: 2\nguid: 40404040404040404040404040404012\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  nPOTScale: 0\n  mipmaps:\n    enableMipMap: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
                .into(),
        );

        // (12) Mipmapped NPOT HDR EXR (`enableMipMap: 1`, `nPOTScale: 0`, 37x29, textureFormat: 68)
        //      -> stays Rgba16F (uncompressed)!
        let p = write_exr("Assets/NpotMipHdr.exr", 37, 29, [2.75, 1.25, 0.5, 1.0]);
        add(
            "40404040404040404040404040404013",
            "Assets/NpotMipHdr.exr",
            p,
            "fileFormatVersion: 2\nguid: 40404040404040404040404040404013\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  nPOTScale: 0\n  mipmaps:\n    enableMipMap: 1\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureFormat: 68\n    textureCompression: 1\n"
                .into(),
        );

        // (13) Mipless NPOT HDR EXR (`enableMipMap: 0`, `nPOTScale: 0`, 37x29, textureFormat: 68)
        //      -> compresses to AstcHdr6x6!
        let p = write_exr("Assets/NpotNoMipHdr.exr", 37, 29, [2.75, 1.25, 0.5, 1.0]);
        add(
            "40404040404040404040404040404014",
            "Assets/NpotNoMipHdr.exr",
            p,
            "fileFormatVersion: 2\nguid: 40404040404040404040404040404014\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  nPOTScale: 0\n  mipmaps:\n    enableMipMap: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureFormat: 68\n    textureCompression: 1\n"
                .into(),
        );

        // (14) Unsupported explicit Android override (`textureFormat: 41` EAC_R) -> stays lossless!
        let p = write_png("Assets/ExplicitEacR.png", 64, 64, [200, 100, 50, 255]);
        add(
            "40404040404040404040404040404015",
            "Assets/ExplicitEacR.png",
            p,
            "fileFormatVersion: 2\nguid: 40404040404040404040404040404015\nTextureImporter:\n  serializedVersion: 12\n  textureType: 10\n  singleChannelComponent: 1\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureFormat: 41\n    textureCompression: 1\n"
                .into(),
        );

        // (15) TextureType::Cookie (`textureType: 4`) -> stays lossless uncompressed!
        let p = write_png("Assets/SpotCookie.png", 64, 64, [255, 255, 255, 180]);
        add(
            "40404040404040404040404040404016",
            "Assets/SpotCookie.png",
            p,
            "fileFormatVersion: 2\nguid: 40404040404040404040404040404016\nTextureImporter:\n  serializedVersion: 12\n  textureType: 4\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
                .into(),
        );

        // (16) Unversioned legacy `.meta` (no `serializedVersion` under TextureImporter) on
        //      measured 6000.0.71f1 must stay uncompressed via `read_measured(..., true)`.
        let p = write_png("Assets/LegacyUnversioned.png", 64, 64, [170, 120, 90, 255]);
        add(
            "40404040404040404040404040404017",
            "Assets/LegacyUnversioned.png",
            p,
            "fileFormatVersion: 2\nguid: 40404040404040404040404040404017\nTextureImporter:\n  textureType: 0\n"
                .into(),
        );

        // (17) Plain default albedo for ProjectSettings.asset cache invalidation check.
        let p = write_png("Assets/CacheSwitchAlbedo.png", 64, 64, [160, 190, 210, 255]);
        add(
            "40404040404040404040404040404018",
            "Assets/CacheSwitchAlbedo.png",
            p,
            "fileFormatVersion: 2\nguid: 40404040404040404040404040404018\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
                .into(),
        );

        // (18) Control: `isReadable: 1` with explicit `textureCompression: 0` stays uncompressed.
        let p = write_flat_png(
            "Assets/ReadableUncompressed.png",
            64,
            64,
            [180, 120, 60, 255],
        );
        add(
            "40404040404040404040404040404019",
            "Assets/ReadableUncompressed.png",
            p,
            "fileFormatVersion: 2\nguid: 40404040404040404040404040404019\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  isReadable: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 0\n"
                .into(),
        );

        let run_pass = || {
            let mut packed_assets = Vec::new();
            let mut asset_index = Vec::new();
            let mut sources = BTreeMap::new();
            for (guid, rel, p, _) in &fixture_specs {
                let ppath = format!("assets/{rel}");
                packed_assets.push(ppath.clone());
                sources.insert(ppath.clone(), p.clone());
                asset_index.push(PackedAssetEntry {
                    guid: (*guid).into(),
                    unity_path: (*rel).into(),
                    pack_path: ppath,
                    kind: "texture".into(),
                    main_file_id: 0,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                });
            }
            let project = Project::open_with_options(
                &root,
                &unbound_project::OpenOptions {
                    allow_unreplaced_unity: true,
                    ..Default::default()
                },
            )
            .unwrap();
            compress_android_textures_incremental(
                &project,
                &mut packed_assets,
                &mut asset_index,
                &mut sources,
                AndroidTextureCompression::Auto,
            )
            .unwrap();
            (asset_index, sources)
        };

        // Pass A: ProjectSettings selects ASTC (`03000000`).
        let (idx_astc, src_astc) = run_pass();
        let read_utex = |idx: &[PackedAssetEntry], src: &BTreeMap<String, PathBuf>, i: usize| {
            let entry = &idx[i];
            assert!(
                entry.pack_path.ends_with(".utex"),
                "case {i} ({}) expected .utex, got {}",
                entry.unity_path,
                entry.pack_path
            );
            unbound_bundle::utex::decode(&fs::read(&src[&entry.pack_path]).unwrap()).unwrap()
        };
        let assert_uncompressed = |idx: &[PackedAssetEntry],
                                   src: &BTreeMap<String, PathBuf>,
                                   i: usize| {
            let entry = &idx[i];
            if entry.pack_path.ends_with(".utex") {
                let dec = unbound_bundle::utex::decode(&fs::read(&src[&entry.pack_path]).unwrap())
                    .unwrap();
                assert_eq!(
                    dec.format,
                    UtexFormat::Rgba8,
                    "case {i} ({}) must stay lossless Rgba8, got {:?}",
                    entry.unity_path,
                    dec.format
                );
            }
        };

        // Verify all 6 HDR ASTC footprints preserve unclamped radiance > 1.0.
        for (i, &(_, _, _, exp_fmt)) in hdr_cases.iter().enumerate() {
            let dec = read_utex(&idx_astc, &src_astc, i);
            assert_eq!(dec.format, exp_fmt);
            assert!(!dec.srgb);
            let f32_bytes = unbound_bundle::utex::decode_to_rgba32f(
                dec.format,
                dec.width,
                dec.height,
                dec.blocks(),
            )
            .unwrap();
            let r = f32::from_le_bytes(f32_bytes[0..4].try_into().unwrap());
            let b = f32::from_le_bytes(f32_bytes[8..12].try_into().unwrap());
            assert!(
                (r - 3.25).abs() < 0.25 && (b - 5.5).abs() < 0.35,
                "{exp_fmt:?} HDR radiance mismatch: r={r}, b={b}"
            );
        }

        // Disabled Android override -> falls back to DefaultTexturePlatform High (Astc4x4).
        assert_eq!(
            read_utex(&idx_astc, &src_astc, 6).format,
            UtexFormat::Astc4x4
        );
        // isReadable: 1 + textureCompression: 1 compresses to Astc6x6 and decodes accurately.
        let readable_astc = read_utex(&idx_astc, &src_astc, 7);
        assert_eq!(readable_astc.format, UtexFormat::Astc6x6);
        let readable_astc_px = unbound_bundle::utex::decode_to_rgba8(
            readable_astc.format,
            readable_astc.width,
            readable_astc.height,
            readable_astc.blocks(),
        )
        .unwrap();
        assert!(
            (i32::from(readable_astc_px[0]) - 180).abs() <= 8
                && (i32::from(readable_astc_px[1]) - 120).abs() <= 8
                && (i32::from(readable_astc_px[2]) - 60).abs() <= 8
                && readable_astc_px[3] >= 250,
            "compressed isReadable ASTC texture must decode cleanly, got {:?}",
            &readable_astc_px[0..4]
        );

        // SingleChannel Red under ASTC -> Astc6x6 with RRR1 swizzle!
        let sc_red = read_utex(&idx_astc, &src_astc, 8);
        assert_eq!(sc_red.format, UtexFormat::Astc6x6);
        let sc_red_px = unbound_bundle::utex::decode_to_rgba8(
            sc_red.format,
            sc_red.width,
            sc_red.height,
            sc_red.blocks(),
        )
        .unwrap();
        assert!(
            (i32::from(sc_red_px[0]) - 210).abs() <= 4
                && (i32::from(sc_red_px[1]) - 210).abs() <= 4
                && (i32::from(sc_red_px[2]) - 210).abs() <= 4
                && sc_red_px[3] >= 250,
            "SingleChannel Red ASTC must encode RRR1 swizzle, got {:?}",
            &sc_red_px[0..4]
        );

        // SingleChannel Alpha under ASTC -> Astc6x6 with 000A swizzle!
        let sc_alpha = read_utex(&idx_astc, &src_astc, 9);
        assert_eq!(sc_alpha.format, UtexFormat::Astc6x6);
        let sc_alpha_px = unbound_bundle::utex::decode_to_rgba8(
            sc_alpha.format,
            sc_alpha.width,
            sc_alpha.height,
            sc_alpha.blocks(),
        )
        .unwrap();
        assert!(
            sc_alpha_px[0] <= 4
                && sc_alpha_px[1] <= 4
                && sc_alpha_px[2] <= 4
                && (i32::from(sc_alpha_px[3]) - 175).abs() <= 4,
            "SingleChannel Alpha ASTC must encode 000A swizzle, got {:?}",
            &sc_alpha_px[0..4]
        );

        // Mipmapped NPOT LDR -> uncompressed; Mipless NPOT LDR -> Astc6x6.
        assert_uncompressed(&idx_astc, &src_astc, 10);
        assert_eq!(
            read_utex(&idx_astc, &src_astc, 11).format,
            UtexFormat::Astc6x6
        );

        // Mipmapped NPOT HDR -> Rgba16F; Mipless NPOT HDR -> AstcHdr6x6.
        assert_eq!(
            read_utex(&idx_astc, &src_astc, 12).format,
            UtexFormat::Rgba16F
        );
        assert_eq!(
            read_utex(&idx_astc, &src_astc, 13).format,
            UtexFormat::AstcHdr6x6
        );

        // Unsupported explicit EAC_R (41), Cookie, and unversioned legacy .meta -> uncompressed!
        let eac_r_astc = read_utex(&idx_astc, &src_astc, 14);
        assert_eq!(eac_r_astc.format, UtexFormat::Rgba8);
        assert!(
            eac_r_astc
                .blocks()
                .chunks_exact(4)
                .all(|px| (184..=200).contains(&px[0]) && px[1] == 0 && px[2] == 0 && px[3] == 255),
            "ExplicitEacR (ASTC pass) must emit [R, 0, 0, 255] Rgba8 pixels, got {:?}",
            &eac_r_astc.blocks()[0..4]
        );
        assert_uncompressed(&idx_astc, &src_astc, 15);
        assert_uncompressed(&idx_astc, &src_astc, 16);
        assert_eq!(
            read_utex(&idx_astc, &src_astc, 17).format,
            UtexFormat::Astc6x6
        );
        assert_uncompressed(&idx_astc, &src_astc, 18);

        // Pass B: Switch `ProjectSettings/ProjectSettings.asset` to ETC2 (`02000000`) in-place
        //         and re-run against the SAME incremental cache dir!
        write_project_settings("02000000"); // ETC2
        let (idx_etc2, src_etc2) = run_pass();
        // Cache must invalidate cleanly: default albedo switches from Astc6x6 to Etc2Rgb8!
        assert_eq!(
            read_utex(&idx_etc2, &src_etc2, 17).format,
            UtexFormat::Etc2Rgb8,
            "ProjectSettings.asset switch 03000000 -> 02000000 must invalidate android-tex-cache"
        );
        // isReadable: 1 + textureCompression: 1 compresses to Etc2Rgb8 under ETC2 project too.
        let readable_etc2 = read_utex(&idx_etc2, &src_etc2, 7);
        assert_eq!(readable_etc2.format, UtexFormat::Etc2Rgb8);
        let readable_etc2_px = unbound_bundle::utex::decode_to_rgba8(
            readable_etc2.format,
            readable_etc2.width,
            readable_etc2.height,
            readable_etc2.blocks(),
        )
        .unwrap();
        assert!(
            (i32::from(readable_etc2_px[0]) - 180).abs() <= 8
                && (i32::from(readable_etc2_px[1]) - 120).abs() <= 8
                && (i32::from(readable_etc2_px[2]) - 60).abs() <= 8
                && readable_etc2_px[3] >= 250,
            "compressed isReadable ETC2 texture must decode cleanly, got {:?}",
            &readable_etc2_px[0..4]
        );
        // SingleChannel Red & Alpha must stay lossless uncompressed Rgba8 under ETC2 (never ETC2)
        // with Unity's single-channel swizzle applied (`[R, 0, 0, 255]` and `[0, 0, 0, A]`).
        let sc_red_etc2 = read_utex(&idx_etc2, &src_etc2, 8);
        assert_eq!(sc_red_etc2.format, UtexFormat::Rgba8);
        assert!(
            sc_red_etc2
                .blocks()
                .chunks_exact(4)
                .all(|px| px == [210, 0, 0, 255]),
            "SingleChannel Red (ETC2 fallback) must emit [210, 0, 0, 255], got {:?}",
            &sc_red_etc2.blocks()[0..4]
        );
        let sc_alpha_etc2 = read_utex(&idx_etc2, &src_etc2, 9);
        assert_eq!(sc_alpha_etc2.format, UtexFormat::Rgba8);
        assert!(
            sc_alpha_etc2
                .blocks()
                .chunks_exact(4)
                .all(|px| px == [0, 0, 0, 175]),
            "SingleChannel Alpha (ETC2 fallback) must emit [0, 0, 0, 175], got {:?}",
            &sc_alpha_etc2.blocks()[0..4]
        );
        // Cookie, unsupported EAC_R, mipmapped NPOT, and legacy unversioned stay uncompressed.
        assert_uncompressed(&idx_etc2, &src_etc2, 10);
        let eac_r_etc2 = read_utex(&idx_etc2, &src_etc2, 14);
        assert_eq!(eac_r_etc2.format, UtexFormat::Rgba8);
        assert!(
            eac_r_etc2
                .blocks()
                .chunks_exact(4)
                .all(|px| (184..=200).contains(&px[0]) && px[1] == 0 && px[2] == 0 && px[3] == 255),
            "ExplicitEacR (ETC2 pass) must emit [R, 0, 0, 255] Rgba8 pixels, got {:?}",
            &eac_r_etc2.blocks()[0..4]
        );
        assert_uncompressed(&idx_etc2, &src_etc2, 15);
        assert_uncompressed(&idx_etc2, &src_etc2, 16);
        assert_uncompressed(&idx_etc2, &src_etc2, 18);

        // Pass C: Switch back to ASTC (`03000000`) -> cache restores Astc6x6 cleanly!
        write_project_settings("03000000");
        let (idx_back, src_back) = run_pass();
        assert_eq!(
            read_utex(&idx_back, &src_back, 17).format,
            UtexFormat::Astc6x6
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn discover_and_prune_android_assets_drops_redundant_shaders_and_duplicate_project_settings() {
        let root = std::env::temp_dir().join(format!(
            "unbound_android_prune_other_test_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets/Scenes")).unwrap();
        fs::create_dir_all(root.join("Assets/Materials")).unwrap();
        fs::create_dir_all(root.join("Assets/Shaders")).unwrap();
        fs::create_dir_all(root.join("Assets/Resources")).unwrap();
        fs::create_dir_all(root.join("Assets/StreamingAssets")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(root.join("Packages/manifest.json"), "{}\n").unwrap();
        fs::write(
            root.join("ProjectSettings/EditorSettings.asset"),
            "%YAML 1.1\n--- !u!159 &1\nEditorSettings:\n",
        )
        .unwrap();
        fs::write(
            root.join("ProjectSettings/GraphicsSettings.asset"),
            "%YAML 1.1\n--- !u!30 &1\nGraphicsSettings:\n",
        )
        .unwrap();

        let write_asset = |rel: &str, guid: &str, body: &str| {
            let p = root.join(rel);
            fs::write(&p, body).unwrap();
            fs::write(
                PathBuf::from(format!("{}.meta", p.display())),
                format!("fileFormatVersion: 2\nguid: {guid}\n"),
            )
            .unwrap();
        };

        let scene_guid = "30303030303030303030303030303001";
        let mat_guid = "30303030303030303030303030303002";
        let shader_guid = "30303030303030303030303030303003";
        let cginc_guid = "30303030303030303030303030303004";
        let subg_guid = "30303030303030303030303030303005";
        let compute_guid = "30303030303030303030303030303006";
        let txt_guid = "30303030303030303030303030303007";
        let sa_shader_guid = "30303030303030303030303030303008";

        write_asset(
            "Assets/Scenes/Main.unity",
            scene_guid,
            &format!(
                "%YAML 1.1\n--- !u!23 &1\nMeshRenderer:\n  m_Materials:\n  - {{fileID: 2100000, guid: {mat_guid}, type: 2}}\n"
            ),
        );
        write_asset(
            "Assets/Materials/Lit.mat",
            mat_guid,
            &format!(
                "%YAML 1.1\n--- !u!21 &2100000\nMaterial:\n  m_Shader: {{fileID: 4800000, guid: {shader_guid}, type: 3}}\n  m_RefA: {{fileID: 0, guid: {cginc_guid}, type: 3}}\n  m_RefB: {{fileID: 0, guid: {subg_guid}, type: 3}}\n"
            ),
        );
        write_asset(
            "Assets/Shaders/Custom.shader",
            shader_guid,
            "Shader \"Custom/Test\" {\n  SubShader {\n    Pass {\n      CGPROGRAM\n      void vert() {}\n      ENDCG\n    }\n  }\n}\n",
        );
        write_asset(
            "Assets/Shaders/Common.cginc",
            cginc_guid,
            "float helper() { return 1.0; }\n",
        );
        write_asset("Assets/Shaders/Node.shadersubgraph", subg_guid, "{}\n");
        write_asset(
            "Assets/Resources/Sim.compute",
            compute_guid,
            "#pragma kernel CSMain\nvoid CSMain() {}\n",
        );
        write_asset("Assets/Resources/Data.txt", txt_guid, "hello\n");
        write_asset(
            "Assets/StreamingAssets/Raw.shader",
            sa_shader_guid,
            "Shader \"Streaming/Raw\" {}\n",
        );
        fs::write(root.join("Assets/StreamingAssets/Include.hlsl"), "// raw\n").unwrap();
        fs::write(
            root.join("ProjectSettings/EditorBuildSettings.asset"),
            format!(
                "%YAML 1.1\n--- !u!1045 &1\nEditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n    guid: {scene_guid}\n"
            ),
        )
        .unwrap();

        let project = Project::open_with_options(
            &root,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();
        let db = project.asset_db();
        let (_, mut packed_assets, mut asset_index, _, shader_headers, mut staged_sources) =
            discover_android_scenes_and_assets(&project, &db, &[]).unwrap();

        // Duplicate ProjectSettings/*.asset files must never be staged under assets/ProjectSettings/.
        assert!(
            !packed_assets
                .iter()
                .any(|p| p.starts_with("assets/ProjectSettings/")),
            "assets/ProjectSettings/* must not duplicate ProjectSettings/*: {packed_assets:?}"
        );
        assert!(
            !staged_sources
                .keys()
                .any(|p| p.starts_with("assets/ProjectSettings/")),
            "staged_sources must not contain assets/ProjectSettings/*"
        );

        prune_android_redundant_staged_assets(
            &mut packed_assets,
            &mut asset_index,
            &mut staged_sources,
            &shader_headers,
        );

        // Raw .shader and .compute payloads are dropped while preserving asset_index + shader_headers
        // and clearing `pack_path` so runtime extraction skips the omitted payload.
        assert!(!staged_sources.contains_key("assets/Assets/Shaders/Custom.shader"));
        assert!(!packed_assets.contains(&"assets/Assets/Shaders/Custom.shader".to_string()));
        let shader_entry = asset_index.iter().find(|e| e.guid == shader_guid).expect(
            "shader asset_index metadata must remain intact for Shader.Find / material refs",
        );
        assert_eq!(shader_entry.shader_name.as_deref(), Some("Custom/Test"));
        assert!(
            shader_entry.pack_path.is_empty(),
            "pruned shader entry must clear pack_path, got {:?}",
            shader_entry.pack_path
        );
        assert!(shader_headers.contains_key("Custom/Test"));

        assert!(!staged_sources.contains_key("assets/Assets/Resources/Sim.compute"));
        let compute_entry = asset_index
            .iter()
            .find(|e| e.guid == compute_guid)
            .expect("compute asset_index entry must remain intact");
        assert!(
            compute_entry.pack_path.is_empty(),
            "pruned compute entry must clear pack_path, got {:?}",
            compute_entry.pack_path
        );
        assert!(shader_headers.contains_key("Assets/Resources/Sim.compute"));

        // Compile-time shader includes and subgraphs are pruned completely.
        assert!(!staged_sources.contains_key("assets/Assets/Shaders/Common.cginc"));
        assert!(!staged_sources.contains_key("assets/Assets/Shaders/Node.shadersubgraph"));
        assert!(
            !asset_index
                .iter()
                .any(|e| e.guid == cginc_guid || e.guid == subg_guid)
        );

        // Controls: Material, Resources TextAsset, and StreamingAssets payloads remain staged.
        assert!(staged_sources.contains_key("assets/Assets/Materials/Lit.mat"));
        assert!(staged_sources.contains_key("assets/Assets/Resources/Data.txt"));
        assert!(staged_sources.contains_key("assets/Assets/StreamingAssets/Raw.shader"));
        assert!(staged_sources.contains_key("assets/Assets/StreamingAssets/Include.hlsl"));

        // Control: when ANY non-StreamingAssets shader lacks `shader_name`, raw `.shader` payloads
        // must stay staged so Android `Shader.Find` fallback scan still works, and baked `yaml`
        // `.hlsl` outputs from `ScriptedImporter` must not be pruned.
        let mut fallback_packed = vec![
            "assets/Assets/Shaders/Named.shader".to_string(),
            "assets/Assets/Shaders/Unnamed.shader".to_string(),
            "assets/Assets/Custom/Baked.hlsl".to_string(),
        ];
        let mut fallback_index = vec![
            PackedAssetEntry {
                guid: "40404040404040404040404040404001".into(),
                unity_path: "Assets/Shaders/Named.shader".into(),
                pack_path: "assets/Assets/Shaders/Named.shader".into(),
                kind: "shader".into(),
                main_file_id: 4800000,
                main_name: None,
                shader_name: Some("Custom/Named".into()),
                texture: None,
                audio: None,
            },
            PackedAssetEntry {
                guid: "40404040404040404040404040404002".into(),
                unity_path: "Assets/Shaders/Unnamed.shader".into(),
                pack_path: "assets/Assets/Shaders/Unnamed.shader".into(),
                kind: "shader".into(),
                main_file_id: 4800000,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            },
            PackedAssetEntry {
                guid: "40404040404040404040404040404003".into(),
                unity_path: "Assets/Custom/Baked.hlsl".into(),
                pack_path: "assets/Assets/Custom/Baked.hlsl".into(),
                kind: "yaml".into(),
                main_file_id: 11400000,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            },
        ];
        let mut fallback_sources = BTreeMap::new();
        for p in &fallback_packed {
            fallback_sources.insert(p.clone(), root.join(p));
        }
        prune_android_redundant_staged_assets(
            &mut fallback_packed,
            &mut fallback_index,
            &mut fallback_sources,
            &BTreeMap::new(),
        );
        assert!(fallback_sources.contains_key("assets/Assets/Shaders/Named.shader"));
        assert!(fallback_sources.contains_key("assets/Assets/Shaders/Unnamed.shader"));
        assert_eq!(
            fallback_index[0].pack_path,
            "assets/Assets/Shaders/Named.shader"
        );
        assert!(
            fallback_sources.contains_key("assets/Assets/Custom/Baked.hlsl"),
            "baked ScriptedImporter yaml output must not be pruned"
        );
        assert!(
            fallback_index
                .iter()
                .any(|e| e.unity_path == "Assets/Custom/Baked.hlsl")
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn android_packed_udoc_and_umesh_avoid_double_compression_and_shrink_zip_deflate() {
        use std::io::Write as _;
        use unbound_assets::Importer as _;

        fn zip_deflate_size(name: &str, payload: &[u8]) -> usize {
            let mut cursor = std::io::Cursor::new(Vec::new());
            {
                let mut zw = zip::ZipWriter::new(&mut cursor);
                let opts = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated);
                zw.start_file(name, opts).unwrap();
                zw.write_all(payload).unwrap();
                zw.finish().unwrap();
            }
            cursor.into_inner().len()
        }

        let root = std::env::temp_dir().join(format!(
            "unbound_android_zip_udoc_umesh_no_double_compress_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::create_dir_all(root.join("Assets/Scenes")).unwrap();
        fs::create_dir_all(root.join("Assets/Data")).unwrap();
        fs::create_dir_all(root.join("Assets/Models")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            root.join("Packages/manifest.json"),
            "{\"dependencies\": {}}\n",
        )
        .unwrap();

        let mut scene_yaml = String::from("%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n");
        for i in 0..48 {
            let go_id = 1000 + i * 2;
            let tr_id = 1001 + i * 2;
            scene_yaml.push_str(&format!(
                "--- !u!1 &{go_id}\n\
                 GameObject:\n\
                   m_Component:\n\
                   - component: {{fileID: {tr_id}}}\n\
                   m_Layer: 0\n\
                   m_Name: PropInstance_{i:02}\n\
                   m_TagString: Untagged\n\
                   m_IsActive: 1\n\
                 --- !u!4 &{tr_id}\n\
                 Transform:\n\
                   m_GameObject: {{fileID: {go_id}}}\n\
                   m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}\n\
                   m_LocalPosition: {{x: {x:.2}, y: 0, z: {z:.2}}}\n\
                   m_LocalScale: {{x: 1, y: 1, z: 1}}\n\
                   m_Children: []\n\
                   m_Father: {{fileID: 0}}\n",
                x = (i % 8) as f32 * 2.5,
                z = (i / 8) as f32 * 2.5,
            ));
        }
        let scene_path = root.join("Assets/Scenes/Main.unity");
        fs::write(&scene_path, &scene_yaml).unwrap();
        fs::write(
            root.join("Assets/Scenes/Main.unity.meta"),
            "fileFormatVersion: 2\nguid: 10101010101010101010101010101010\n",
        )
        .unwrap();

        let mut asset_yaml = String::from(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: CatalogData\n  m_Entries:\n",
        );
        let categories = [
            "Weapon",
            "Armor",
            "Consumable",
            "Material",
            "Quest",
            "Relic",
        ];
        let rarities = ["Common", "Uncommon", "Rare", "Epic", "Legendary"];
        for i in 0..96 {
            let cat = categories[i % categories.len()];
            let rar = rarities[(i * 3) % rarities.len()];
            asset_yaml.push_str(&format!(
                "  - id: item_{cat}_{i:03}\n\
                     displayName: \"{rar} {cat} #{i} of the Northern Citadel\"\n\
                     prefab: {{fileID: {}, guid: {:08x}a1b2c3d4e5f60718293a4b5c, type: 3}}\n\
                     stats: {{attack: {:.2}, defense: {:.2}, weight: {:.3}, tier: {}}}\n\
                     cost: {}\n",
                100000 + i * 17,
                0x1000_0000u32 + (i as u32 * 2654435761u32.wrapping_rem(997)),
                12.5 + (i as f32) * 1.37,
                4.25 + ((i * 7) % 23) as f32 * 0.85,
                0.75 + ((i * 5) % 19) as f32 * 0.125,
                1 + (i % 5),
                100 + i * 35
            ));
        }
        let asset_path = root.join("Assets/Data/Catalog.asset");
        fs::write(&asset_path, &asset_yaml).unwrap();
        fs::write(
            root.join("Assets/Data/Catalog.asset.meta"),
            "fileFormatVersion: 2\nguid: 20202020202020202020202020202020\n",
        )
        .unwrap();

        // Build a 16x16 smooth OBJ grid (256 verts, 450 triangles) with normals and UVs so
        // UMB3 + CHUNK_CODEC_RAW exercises real geometry compression inside ZIP DEFLATE.
        let mut obj = String::new();
        let grid = 16usize;
        for z in 0..grid {
            for x in 0..grid {
                let fx = x as f32 * 0.25;
                let fz = z as f32 * 0.25;
                let fy = ((fx * 0.7).sin() * (fz * 0.7).cos()) * 0.5;
                obj.push_str(&format!("v {fx:.5} {fy:.5} {fz:.5}\n"));
            }
        }
        for z in 0..grid {
            for x in 0..grid {
                obj.push_str(&format!(
                    "vt {:.5} {:.5}\n",
                    x as f32 / (grid - 1) as f32,
                    z as f32 / (grid - 1) as f32
                ));
            }
        }
        for _ in 0..(grid * grid) {
            obj.push_str("vn 0.00000 1.00000 0.00000\n");
        }
        for z in 0..(grid - 1) {
            for x in 0..(grid - 1) {
                let v00 = z * grid + x + 1;
                let v10 = v00 + 1;
                let v01 = v00 + grid;
                let v11 = v01 + 1;
                obj.push_str(&format!(
                    "f {v00}/{v00}/{v00} {v01}/{v01}/{v01} {v10}/{v10}/{v10}\n\
                     f {v10}/{v10}/{v10} {v01}/{v01}/{v01} {v11}/{v11}/{v11}\n"
                ));
            }
        }
        let obj_path = root.join("Assets/Models/Grid.obj");
        fs::write(&obj_path, &obj).unwrap();
        fs::write(
            root.join("Assets/Models/Grid.obj.meta"),
            "fileFormatVersion: 2\nguid: 30303030303030303030303030303030\n",
        )
        .unwrap();

        let project = Project::open_with_options(
            &root,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();
        let db = project.asset_db();

        let mut packed_scenes = vec![PackedScene {
            build_index: 0,
            unity_path: "Assets/Scenes/Main.unity".into(),
            pack_path: "scenes/0.unity".into(),
        }];
        let mut packed_assets = vec![
            "assets/Assets/Data/Catalog.asset".to_string(),
            "assets/Assets/Models/Grid.obj".to_string(),
        ];
        let mut asset_index = vec![
            PackedAssetEntry {
                guid: "20202020202020202020202020202020".into(),
                unity_path: "Assets/Data/Catalog.asset".into(),
                pack_path: "assets/Assets/Data/Catalog.asset".into(),
                kind: "yaml".into(),
                main_file_id: 11400000,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            },
            PackedAssetEntry {
                guid: "30303030303030303030303030303030".into(),
                unity_path: "Assets/Models/Grid.obj".into(),
                pack_path: "assets/Assets/Models/Grid.obj".into(),
                kind: "model".into(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            },
        ];
        let mut staged_sources = BTreeMap::new();
        staged_sources.insert("scenes/0.unity".into(), scene_path.clone());
        staged_sources.insert(
            "assets/Assets/Data/Catalog.asset".into(),
            asset_path.clone(),
        );
        staged_sources.insert("assets/Assets/Models/Grid.obj".into(), obj_path.clone());

        // 1. Bake models -> Android `.umesh` (UMSH v5 + CHUNK_CODEC_RAW + UMB3)
        bake_android_models_incremental(
            &project,
            &db,
            &mut packed_assets,
            &mut asset_index,
            &mut staged_sources,
        )
        .unwrap();

        // 2. Bake YAML scenes & assets -> Android `.udoc` (raw UYB2 passthrough, no UDZ1)
        let cache_dir = project.unbound_dir().join("android-build/cache");
        bake_android_yaml_documents_incremental(
            &db,
            &cache_dir,
            &mut packed_scenes,
            &mut packed_assets,
            &mut asset_index,
            &mut staged_sources,
        )
        .unwrap();

        // Verify both Android-baked `.udoc` payloads emit raw UYB2 (not UDZ1), round-trip
        // zero-copy through `udoc::decode_owned`, and shrink ZIP_DEFLATE vs legacy `udoc::encode`.
        for (label, pack_key, expected_src) in [
            ("scene", "scenes/0.unity.udoc", &scene_path),
            (
                "asset",
                "assets/Assets/Data/Catalog.asset.udoc",
                &asset_path,
            ),
        ] {
            let udoc_path = staged_sources
                .get(pack_key)
                .unwrap_or_else(|| panic!("expected baked {label} .udoc at {pack_key}"));
            let baked_bytes = fs::read(udoc_path).unwrap();
            assert_eq!(
                &baked_bytes[..4],
                unbound_bundle::udoc::UDOC_RAW_MAGIC,
                "Android {label} .udoc must store raw UYB2 (no UDZ1 LZ4 double-compression)"
            );
            assert_ne!(&baked_bytes[..4], unbound_bundle::udoc::UDOC_LZ4_MAGIC);

            let expected_unstripped = unbound_scene::read_documents(expected_src).unwrap();
            let legacy_uyb2 = unbound_scene::encode_documents_v2(&expected_unstripped);
            let legacy_udz1 = unbound_bundle::udoc::encode(&legacy_uyb2).unwrap();
            assert_eq!(
                &legacy_udz1[..4],
                unbound_bundle::udoc::UDOC_LZ4_MAGIC,
                "control: legacy udoc::encode must emit UDZ1 on legacy UYB2 {label} payload"
            );

            let new_zip_len = zip_deflate_size(pack_key, &baked_bytes);
            let legacy_zip_len = zip_deflate_size(pack_key, &legacy_udz1);
            assert!(
                baked_bytes.len() < legacy_uyb2.len(),
                "Android raw UYB3 {label} .udoc must shrink raw payload vs legacy UYB2: {} vs {}",
                baked_bytes.len(),
                legacy_uyb2.len()
            );
            assert!(
                new_zip_len < legacy_zip_len,
                "Android raw UYB3 {label} .udoc must shrink ZIP_DEFLATE vs legacy DEFLATE(UDZ1(UYB2)): {new_zip_len} vs {legacy_zip_len}"
            );

            let orig_ptr = baked_bytes.as_ptr();
            let decoded = unbound_bundle::udoc::decode_owned(baked_bytes).unwrap();
            assert_eq!(
                decoded.as_ptr(),
                orig_ptr,
                "udoc::decode_owned must be zero-copy for raw UYB3 {label} .udoc"
            );
            let roundtrip_docs = unbound_scene::decode_documents(&decoded).unwrap();
            let mut expected_docs = expected_unstripped;
            unbound_scene::strip_standalone_editor_fields(&mut expected_docs);
            assert_eq!(roundtrip_docs.len(), expected_docs.len());
            assert_eq!(
                unbound_scene::encode_documents(&roundtrip_docs),
                unbound_scene::encode_documents(&expected_docs)
            );
        }

        // Verify packing baked `.udoc` entries into cached `docs.udocpack` works, hits cache on
        // second call, and round-trips every entry losslessly.
        let udoc_inputs: Vec<(String, PathBuf)> = staged_sources
            .iter()
            .filter(|(k, _)| k.ends_with(".udoc"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let (pack_path, stats, cached1) =
            pack_android_udoc_archive_cached(&cache_dir, &udoc_inputs).unwrap();
        assert!(!cached1);
        assert_eq!(stats.entry_count, 2);
        let (_, stats2, cached2) =
            pack_android_udoc_archive_cached(&cache_dir, &udoc_inputs).unwrap();
        assert!(cached2);
        assert_eq!(stats2.total_archive_bytes, stats.total_archive_bytes);
        let reader = unbound_bundle::udocpack::UdocPackReader::open_file(&pack_path).unwrap();
        for (pack_rel, src_path) in &udoc_inputs {
            assert_eq!(
                reader.read_entry(pack_rel).unwrap().as_deref(),
                Some(fs::read(src_path).unwrap().as_slice())
            );
        }

        // Verify Android-baked `.umesh` uses UMSH v6 + CHUNK_CODEC_RAW + UMB3, round-trips
        // losslessly, and shrinks ZIP_DEFLATE vs legacy `encode_imported_model_umesh`.
        let umesh_path = staged_sources
            .get("assets/Assets/Models/Grid.obj.umesh")
            .expect("expected baked Grid.obj.umesh");
        let android_umesh = fs::read(umesh_path).unwrap();
        assert_eq!(&android_umesh[..4], unbound_bundle::umesh::UMESH_MAGIC);
        let version = u16::from_le_bytes([android_umesh[4], android_umesh[5]]);
        assert_eq!(version, unbound_bundle::umesh::UMESH_FORMAT_VERSION);
        let flags = u16::from_le_bytes([android_umesh[6], android_umesh[7]]);
        assert_ne!(flags & unbound_bundle::umesh::HEADER_FLAG_CODEC_TAGGED, 0);
        let docs_len = u32::from_le_bytes(android_umesh[16..20].try_into().unwrap()) as usize;
        let mesh_count = u32::from_le_bytes(android_umesh[20..24].try_into().unwrap()) as usize;
        assert!(
            mesh_count >= 1,
            "expected at least 1 mesh in Grid.obj.umesh"
        );
        // Docs chunk starts at offset 24: `[u32 uncompressed_len][u8 codec][payload]`
        assert_eq!(
            android_umesh[24 + 4],
            unbound_bundle::umesh::CHUNK_CODEC_RAW,
            "Android .umesh docs chunk must use CHUNK_CODEC_RAW"
        );
        // Mesh directory starts at `24 + docs_len`, 8 bytes per mesh (`off: u32, len: u32`).
        let dir_offset = 24 + docs_len;
        for i in 0..mesh_count {
            let entry = &android_umesh[dir_offset + i * 8..dir_offset + (i + 1) * 8];
            let off = u32::from_le_bytes(entry[0..4].try_into().unwrap()) as usize;
            let len = u32::from_le_bytes(entry[4..8].try_into().unwrap()) as usize;
            let chunk = &android_umesh[off..off + len];
            assert_eq!(
                chunk[4],
                unbound_bundle::umesh::CHUNK_CODEC_RAW,
                "Android .umesh mesh[{i}] chunk must use CHUNK_CODEC_RAW"
            );
            assert_eq!(
                &chunk[5..9],
                unbound_bundle::umesh::UMB3_MAGIC,
                "Android .umesh mesh[{i}] payload must use UMB3 codec"
            );
        }

        // Control: encode the same imported model with legacy standalone `encode_imported_model_umesh`
        // and verify identical lossless decode + smaller ZIP_DEFLATE size.
        let importer = unbound_assets::ModelImporter::for_release(&project.version);
        let imported = importer
            .import(&obj_path, obj.as_bytes(), &unbound_yaml::Value::Null)
            .unwrap();
        let guid = Guid::parse("30303030303030303030303030303030").unwrap();
        let legacy_umesh = crate::pack::models::encode_imported_model_umesh(
            guid,
            "Assets/Models/Grid.obj",
            &imported,
            &db,
            false,
        )
        .unwrap()
        .unwrap();

        assert_eq!(
            unbound_bundle::umesh::read_main_file_id(&android_umesh).unwrap(),
            legacy_umesh.main_file_id
        );
        assert_eq!(
            unbound_bundle::umesh::read_docs_blob(&android_umesh).unwrap(),
            unbound_bundle::umesh::read_docs_blob(&legacy_umesh.bytes).unwrap()
        );
        for i in 0..mesh_count {
            let got_payload = unbound_bundle::umesh::read_mesh_payload(&android_umesh, i).unwrap();
            let exp_payload =
                unbound_bundle::umesh::read_mesh_payload(&legacy_umesh.bytes, i).unwrap();
            assert_eq!(got_payload, exp_payload);
            let got_mesh = unbound_bundle::umesh::decode_binary_mesh(&got_payload).unwrap();
            let exp_mesh = unbound_bundle::umesh::decode_binary_mesh(&exp_payload).unwrap();
            assert_eq!(got_mesh.positions, exp_mesh.positions);
            assert_eq!(got_mesh.normals, exp_mesh.normals);
            assert_eq!(got_mesh.uvs, exp_mesh.uvs);
            assert_eq!(got_mesh.submeshes, exp_mesh.submeshes);
            assert_eq!(got_mesh.meta_json, exp_mesh.meta_json);
        }

        let new_umesh_zip_len =
            zip_deflate_size("assets/Assets/Models/Grid.obj.umesh", &android_umesh);
        let legacy_umesh_zip_len =
            zip_deflate_size("assets/Assets/Models/Grid.obj.umesh", &legacy_umesh.bytes);
        assert!(
            new_umesh_zip_len < legacy_umesh_zip_len,
            "Android CHUNK_CODEC_RAW UMB3 .umesh must shrink ZIP_DEFLATE vs legacy double-compressed .umesh: {new_umesh_zip_len} vs {legacy_umesh_zip_len}"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn compress_android_textures_strips_bloated_png_metadata_and_preserves_streaming_assets() {
        let root = std::env::temp_dir().join(format!(
            "unbound_android_png_strip_test_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets/StreamingAssets")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - m_BuildTarget: Android\n    m_EncodingQuality: 1\n",
        )
        .unwrap();
        fs::write(
            root.join("Packages/manifest.json"),
            r#"{"dependencies":{}}"#,
        )
        .unwrap();

        let make_bloated_png = |w: u32, h: u32, xmp_len: usize| -> Vec<u8> {
            use image::codecs::png::PngEncoder;
            use image::{ColorType, ImageEncoder};

            let mut rgba = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h {
                for x in 0..w {
                    rgba.extend_from_slice(&[
                        ((x * 7 + y * 5) & 0xff) as u8,
                        ((255u32.saturating_sub(y * 3)) & 0xff) as u8,
                        ((40 + x * 3 + y * 2) & 0xff) as u8,
                        200,
                    ]);
                }
            }
            let mut clean = Vec::new();
            PngEncoder::new(&mut clean)
                .write_image(&rgba, w, h, ColorType::Rgba8.into())
                .unwrap();

            // Inject an `iTXt` XMP chunk immediately after `IHDR`.
            let ihdr_len = u32::from_be_bytes(clean[8..12].try_into().unwrap()) as usize;
            let ihdr_end = 8 + 8 + ihdr_len + 4;
            let mut xmp = b"XML:com.adobe.xmp\0\0\0\0\0".to_vec();
            xmp.resize(xmp_len, b'A');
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

            let mut out = Vec::with_capacity(clean.len() + 12 + xmp.len());
            out.extend_from_slice(&clean[..ihdr_end]);
            out.extend_from_slice(&(xmp.len() as u32).to_be_bytes());
            out.extend_from_slice(b"iTXt");
            out.extend_from_slice(&xmp);
            out.extend_from_slice(&crc.to_be_bytes());
            out.extend_from_slice(&clean[ihdr_end..]);
            out
        };

        // 1) Non-block-compressible 1x37 UI gradient strip with 1.1 MB XMP metadata.
        let strip_bytes = make_bloated_png(1, 37, 1_135_000);
        assert!(strip_bytes.len() > 1_100_000);
        let strip_path = root.join("Assets/GradientStrip.png");
        fs::write(&strip_path, &strip_bytes).unwrap();
        fs::write(
            root.join("Assets/GradientStrip.png.meta"),
            "fileFormatVersion: 2\nguid: 41414141414141414141414141414101\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  sRGBTexture: 1\n",
        )
        .unwrap();

        // 2) 64x64 uncompressed (`textureCompression: 0`) isReadable PNG with 1.1 MB XMP metadata:
        //    stripping brings it well below the 256 KiB large-raw threshold so it stays a tiny
        //    clean PNG instead of inflating.
        let readable_bytes = make_bloated_png(64, 64, 1_135_000);
        let readable_path = root.join("Assets/ReadableIcon.png");
        fs::write(&readable_path, &readable_bytes).unwrap();
        fs::write(
            root.join("Assets/ReadableIcon.png.meta"),
            "fileFormatVersion: 2\nguid: 41414141414141414141414141414102\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  isReadable: 1\n  sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    textureCompression: 0\n",
        )
        .unwrap();

        // 3) Control: StreamingAssets PNG with 1.1 MB XMP metadata MUST NOT be stripped.
        let sa_path = root.join("Assets/StreamingAssets/RawStrip.png");
        fs::write(&sa_path, &strip_bytes).unwrap();

        // 4) Unindexed (meta-less) PNG outside StreamingAssets MUST also be stripped.
        let unindexed_path = root.join("Assets/UnindexedStrip.png");
        fs::write(&unindexed_path, &strip_bytes).unwrap();

        // 5) Malformed/truncated PNG MUST stay untouched without error or panic.
        let malformed_path = root.join("Assets/Truncated.png");
        fs::write(&malformed_path, &strip_bytes[..strip_bytes.len() - 20]).unwrap();
        fs::write(
            root.join("Assets/Truncated.png.meta"),
            "fileFormatVersion: 2\nguid: 41414141414141414141414141414105\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  sRGBTexture: 1\n",
        )
        .unwrap();

        let project = Project::open_with_options(
            &root,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();

        let make_tex_entry = |guid: &str, unity_path: &str, readable: bool| PackedAssetEntry {
            guid: guid.into(),
            unity_path: unity_path.into(),
            pack_path: format!("assets/{unity_path}"),
            kind: "texture".into(),
            main_file_id: 0,
            main_name: None,
            shader_name: None,
            texture: Some(PackedTextureMeta {
                srgb: true,
                filter_mode: 1,
                wrap_u: 0,
                wrap_v: 0,
                wrap_w: 0,
                aniso_level: 1,
                readable,
                alpha_is_transparency: false,
                is_cubemap: false,
                mipmaps: false,
                usage_mode: 0,
                ignore_mipmap_limit: false,
                sprites: Vec::new(),
                secondary_textures: Vec::new(),
            }),
            audio: None,
        };

        let run_once = || -> (Vec<PackedAssetEntry>, BTreeMap<String, PathBuf>) {
            let mut packed_assets = vec![
                "assets/Assets/GradientStrip.png".to_string(),
                "assets/Assets/ReadableIcon.png".to_string(),
                "assets/Assets/StreamingAssets/RawStrip.png".to_string(),
                "assets/Assets/UnindexedStrip.png".to_string(),
                "assets/Assets/Truncated.png".to_string(),
            ];
            let mut asset_index = vec![
                make_tex_entry(
                    "41414141414141414141414141414101",
                    "Assets/GradientStrip.png",
                    false,
                ),
                make_tex_entry(
                    "41414141414141414141414141414102",
                    "Assets/ReadableIcon.png",
                    true,
                ),
                make_tex_entry(
                    "41414141414141414141414141414103",
                    "Assets/StreamingAssets/RawStrip.png",
                    false,
                ),
                make_tex_entry(
                    "41414141414141414141414141414105",
                    "Assets/Truncated.png",
                    false,
                ),
            ];
            let mut sources = BTreeMap::new();
            sources.insert("assets/Assets/GradientStrip.png".into(), strip_path.clone());
            sources.insert(
                "assets/Assets/ReadableIcon.png".into(),
                readable_path.clone(),
            );
            sources.insert(
                "assets/Assets/StreamingAssets/RawStrip.png".into(),
                sa_path.clone(),
            );
            sources.insert(
                "assets/Assets/UnindexedStrip.png".into(),
                unindexed_path.clone(),
            );
            sources.insert("assets/Assets/Truncated.png".into(), malformed_path.clone());

            compress_android_textures_incremental(
                &project,
                &mut packed_assets,
                &mut asset_index,
                &mut sources,
                AndroidTextureCompression::Etc2,
            )
            .unwrap();
            (asset_index, sources)
        };

        let (index_1, sources_1) = run_once();

        // 1) 1x37 GradientStrip.png stays .png, shrinks from >1.1 MB to < 1 KB, and decodes bit-exact.
        assert_eq!(index_1[0].pack_path, "assets/Assets/GradientStrip.png");
        let stripped_1_path = &sources_1["assets/Assets/GradientStrip.png"];
        assert_ne!(stripped_1_path, &strip_path);
        let stripped_1_bytes = fs::read(stripped_1_path).unwrap();
        assert!(
            stripped_1_bytes.len() < 1024,
            "stripped 1x37 gradient must be < 1 KB, got {} bytes",
            stripped_1_bytes.len()
        );
        assert_eq!(
            strip_bytes.len() - stripped_1_bytes.len(),
            12 + 1_135_000,
            "must strip exactly the 1,135,000-byte iTXt chunk + 12-byte framing"
        );
        assert_eq!(
            image::load_from_memory(&strip_bytes)
                .unwrap()
                .to_rgba8()
                .as_raw(),
            image::load_from_memory(&stripped_1_bytes)
                .unwrap()
                .to_rgba8()
                .as_raw()
        );

        // 2) 64x64 isReadable PNG stays .png and strips the full 1.1 MB XMP chunk (bit-exact).
        assert_eq!(index_1[1].pack_path, "assets/Assets/ReadableIcon.png");
        let stripped_2_bytes = fs::read(&sources_1["assets/Assets/ReadableIcon.png"]).unwrap();
        assert!(
            stripped_2_bytes.len() < 16 * 1024,
            "stripped 64x64 isReadable PNG must be < 16 KB, got {} bytes",
            stripped_2_bytes.len()
        );
        assert_eq!(
            readable_bytes.len() - stripped_2_bytes.len(),
            12 + 1_135_000,
            "must strip exactly the 1,135,000-byte iTXt chunk + 12-byte framing"
        );
        assert_eq!(
            image::load_from_memory(&readable_bytes)
                .unwrap()
                .to_rgba8()
                .as_raw(),
            image::load_from_memory(&stripped_2_bytes)
                .unwrap()
                .to_rgba8()
                .as_raw()
        );

        // 3) Control: StreamingAssets PNG stays completely untouched.
        assert_eq!(
            sources_1["assets/Assets/StreamingAssets/RawStrip.png"],
            sa_path
        );
        assert_eq!(fs::read(&sa_path).unwrap().len(), strip_bytes.len());

        // 4) Unindexed PNG outside StreamingAssets was stripped too.
        let stripped_unindexed = fs::read(&sources_1["assets/Assets/UnindexedStrip.png"]).unwrap();
        assert!(stripped_unindexed.len() < 1024);
        assert_eq!(stripped_unindexed, stripped_1_bytes);

        // 5) Malformed/truncated PNG stayed untouched.
        assert_eq!(sources_1["assets/Assets/Truncated.png"], malformed_path);

        // Repeat run hits cached stripped PNG without rewriting it.
        let mtime_1 = android_incremental::mtime_nanos(&fs::metadata(stripped_1_path).unwrap());
        let (_index_2, sources_2) = run_once();
        assert_eq!(
            &sources_2["assets/Assets/GradientStrip.png"],
            stripped_1_path
        );
        assert_eq!(
            android_incremental::mtime_nanos(&fs::metadata(stripped_1_path).unwrap()),
            mtime_1
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn compress_android_textures_npot_sprites_splash_and_explicit_overrides() {
        use unbound_assets::texture::TextureType;
        use unbound_bundle::utex::UtexFormat;

        // Unit-check selector contracts for aligned thin strips, explicit Android `.meta`
        // overrides, and NPOT compression formats.
        assert_eq!(
            select_android_block_format(
                AndroidTextureCompression::Etc2,
                4,
                256,
                true,
                None,
                1,
                TextureType::Sprite
            ),
            Some(UtexFormat::Etc2Rgb8),
            "4x256 GPU-aligned thin strip (area 1024 >= 256) must select native Etc2Rgb8"
        );
        assert_eq!(
            select_android_block_format(
                AndroidTextureCompression::Etc2,
                8,
                8,
                true,
                None,
                1,
                TextureType::Sprite
            ),
            None,
            "tiny 8x8 icon (area 64 < 256) must stay outside block compression"
        );
        assert_eq!(
            select_android_block_format(
                AndroidTextureCompression::Etc2,
                64,
                64,
                false,
                Some(51), // explicit Android ASTC_8x8
                1,
                TextureType::Sprite
            ),
            Some(UtexFormat::Astc8x8),
            "explicit Android ASTC_8x8 override must be honored in Etc2 mode when 8-aligned"
        );
        assert_eq!(
            select_android_block_format(
                AndroidTextureCompression::Etc2,
                1337,
                1789,
                true,
                None,
                1,
                TextureType::Sprite
            ),
            None,
            "select_android_block_format must remain strictly GPU-block-aligned"
        );
        assert_eq!(
            select_android_npot_block_format(
                AndroidTextureCompression::Etc2,
                1337,
                1789,
                true,
                None,
                1,
                TextureType::Sprite
            ),
            Some(UtexFormat::Etc2Rgb8)
        );
        assert_eq!(
            select_android_npot_block_format(
                AndroidTextureCompression::Etc2,
                301,
                151,
                false,
                None,
                1,
                TextureType::Sprite
            ),
            Some(UtexFormat::Etc2Rgba8)
        );
        assert_eq!(
            select_android_npot_block_format(
                AndroidTextureCompression::Etc2,
                301,
                151,
                false,
                Some(50), // explicit Android ASTC_6x6
                1,
                TextureType::Sprite
            ),
            Some(UtexFormat::Astc6x6)
        );
        assert_eq!(
            select_android_npot_block_format(
                AndroidTextureCompression::AstcAuto,
                301,
                151,
                false,
                None,
                1,
                TextureType::Sprite
            ),
            Some(UtexFormat::Astc6x6)
        );
        assert_eq!(
            select_android_npot_block_format(
                AndroidTextureCompression::AstcAuto,
                301,
                151,
                false,
                None,
                3, // Low quality
                TextureType::Sprite
            ),
            Some(UtexFormat::Astc8x8)
        );
        // Explicit CLI ASTC modes override `.meta` `explicit_format`, matching
        // `select_android_block_format` precedence.
        assert_eq!(
            select_android_npot_block_format(
                AndroidTextureCompression::Astc4x4,
                301,
                151,
                true,
                Some(45), // ETC2_RGB4 in .meta
                1,
                TextureType::Sprite
            ),
            Some(UtexFormat::Astc4x4)
        );
        assert_eq!(
            select_android_npot_block_format(
                AndroidTextureCompression::Astc6x6,
                301,
                151,
                true,
                Some(45),
                1,
                TextureType::Sprite
            ),
            Some(UtexFormat::Astc6x6)
        );
        assert_eq!(
            select_android_npot_block_format(
                AndroidTextureCompression::Astc8x8,
                301,
                151,
                true,
                Some(45),
                1,
                TextureType::Sprite
            ),
            Some(UtexFormat::Astc8x8)
        );
        // Zero-dimension guard on `compress_android_block_slice`.
        assert!(compress_android_block_slice(UtexFormat::Etc2Rgb8, &[], 0, 16, 50).is_none());
        assert!(compress_android_block_slice(UtexFormat::Etc2Rgb8, &[], 16, 0, 50).is_none());

        let root = std::env::temp_dir().join(format!(
            "unbound_android_npot_sprite_test_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets/UI")).unwrap();
        fs::create_dir_all(root.join("Assets/StreamingAssets")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - m_BuildTarget: Android\n    m_EncodingQuality: 1\n",
        )
        .unwrap();
        fs::write(root.join("Packages/manifest.json"), "{}\n").unwrap();

        fn write_png(path: &Path, w: u32, h: u32, mut f: impl FnMut(u32, u32) -> [u8; 4]) {
            let mut img = image::RgbaImage::new(w, h);
            for y in 0..h {
                for x in 0..w {
                    img.put_pixel(x, y, image::Rgba(f(x, y)));
                }
            }
            img.save(path).unwrap();
        }
        let hash_px = |x: u32, y: u32, alpha: u8| -> [u8; 4] {
            let mut h = x
                .wrapping_mul(0x9e37_79b1)
                .wrapping_add(y.wrapping_mul(0x85eb_ca77));
            h ^= h >> 15;
            h = h.wrapping_mul(0x2c1b_3c6d);
            h ^= h >> 12;
            [
                ((x.wrapping_mul(3) + (h & 0x3f)) & 0xff) as u8,
                ((y.wrapping_mul(5) + ((h >> 8) & 0x3f)) & 0xff) as u8,
                (((x ^ y) + ((h >> 16) & 0x3f)) & 0xff) as u8,
                alpha,
            ]
        };

        // 1) Oversized (> 512 KiB) NPOT SplashScreen Sprite (`755x1013`, textureType=8,
        //    nPOTScale=0, textureCompression=1, isReadable=0) -> Etc2Rgb8 `.utex`, strictly smaller
        //    than BOTH raw PNG and lossless UTZ1(Rgba8)!
        let splash_path = root.join("Assets/UI/SplashScreen.png");
        write_png(&splash_path, 755, 1013, |x, y| hash_px(x, y, 255));
        let splash_png_len = fs::metadata(&splash_path).unwrap().len() as usize;
        assert!(
            splash_png_len > 512 * 1024,
            "SplashScreen fixture must exceed 512 KiB, got {splash_png_len} B"
        );
        fs::write(
            root.join("Assets/UI/SplashScreen.png.meta"),
            "fileFormatVersion: 2\nguid: 71000000000000000000000000000001\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  spriteMode: 1\n  spritePixelsToUnits: 100\n  nPOTScale: 0\n  isReadable: 0\n  mipmaps:\n    enableMipMap: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
        )
        .unwrap();

        // 2) Detailed NPOT alpha UI Sprite (`301x151`, 9-slice border [12, 14, 16, 18], red left
        //    column and pure blue right column) -> Etc2Rgba8 `.utex`, strictly smaller than PNG,
        //    preserving exact dimensions, Sprite rect/PPU/border, and zero opposite-edge wrap bleed!
        let ui_panel_path = root.join("Assets/UI/DetailPanel.png");
        write_png(&ui_panel_path, 301, 151, |x, y| {
            if x < 4 {
                [250, 10, 10, 220]
            } else if x == 300 {
                [10, 10, 250, 200]
            } else {
                let a = if (x + y) % 7 == 0 { 160 } else { 245 };
                hash_px(x, y, a)
            }
        });
        let ui_panel_png_len = fs::metadata(&ui_panel_path).unwrap().len() as usize;
        fs::write(
            root.join("Assets/UI/DetailPanel.png.meta"),
            "fileFormatVersion: 2\nguid: 71000000000000000000000000000002\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  spriteMode: 1\n  spritePixelsToUnits: 100\n  spriteBorder: {x: 12, y: 14, z: 16, w: 18}\n  nPOTScale: 0\n  alphaIsTransparency: 1\n  isReadable: 0\n  mipmaps:\n    enableMipMap: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
        )
        .unwrap();

        // 3) NPOT Sprite with explicit Android `ASTC_6x6` (50) override -> honors Astc6x6 even
        //    under default `AndroidTextureCompression::Etc2` mode!
        let astc_override_path = root.join("Assets/UI/OverrideAstc6x6.png");
        write_png(&astc_override_path, 251, 181, |x, y| hash_px(x, y, 210));
        let astc_png_len = fs::metadata(&astc_override_path).unwrap().len() as usize;
        fs::write(
            root.join("Assets/UI/OverrideAstc6x6.png.meta"),
            "fileFormatVersion: 2\nguid: 71000000000000000000000000000003\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  nPOTScale: 0\n  mipmaps:\n    enableMipMap: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureFormat: 50\n    textureCompression: 1\n",
        )
        .unwrap();

        // 4) GPU-aligned thin strip (`4x256`) -> native GPU Etc2Rgb8 `.utex`.
        let strip_path = root.join("Assets/UI/ThinBar.png");
        write_png(&strip_path, 4, 256, |x, y| {
            [(y & 0xff) as u8, (x * 60) as u8, 200, 255]
        });
        fs::write(
            root.join("Assets/UI/ThinBar.png.meta"),
            "fileFormatVersion: 2\nguid: 71000000000000000000000000000004\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  nPOTScale: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
        )
        .unwrap();

        // 5) Control: well-compressed smooth-gradient NPOT Sprite (`63x63`, Paeth + Best PNG < 1 KB)
        //    where PNG strictly beats `UTZ1(Etc2Rgba8)` must stay compact PNG (never bloats APK).
        let compact_grad_path = root.join("Assets/UI/CompactGradientBadge.png");
        {
            use image::codecs::png::{CompressionType, FilterType, PngEncoder};
            use image::{ColorType, ImageEncoder};
            let mut raw = Vec::with_capacity(63 * 63 * 4);
            for y in 0..63u32 {
                for x in 0..63u32 {
                    raw.extend_from_slice(&[
                        (x * 4) as u8,
                        (y * 4) as u8,
                        ((x + y) * 2) as u8,
                        (128 + x * 2) as u8,
                    ]);
                }
            }
            let mut png_bytes = Vec::new();
            PngEncoder::new_with_quality(&mut png_bytes, CompressionType::Best, FilterType::Paeth)
                .write_image(&raw, 63, 63, ColorType::Rgba8.into())
                .unwrap();
            assert!(
                png_bytes.len() < 1024,
                "Paeth+Best smooth gradient control PNG must be < 1 KB, got {} B",
                png_bytes.len()
            );
            fs::write(&compact_grad_path, &png_bytes).unwrap();
        }
        fs::write(
            root.join("Assets/UI/CompactGradientBadge.png.meta"),
            "fileFormatVersion: 2\nguid: 71000000000000000000000000000005\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  nPOTScale: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n",
        )
        .unwrap();

        // 6) Oversized (> 512 KiB) truly uncompressed (`textureCompression: 0`) RGBA8 Preview PNG:
        //    must NEVER ship as >= 512 KiB raw PNG outside StreamingAssets!
        let preview_uncomp_path = root.join("Assets/UI/PreviewWindow.png");
        write_png(&preview_uncomp_path, 620, 410, |x, y| {
            let mut px = hash_px(
                x,
                y,
                ((x.wrapping_mul(17) ^ y.wrapping_mul(31)) & 0xff) as u8,
            );
            px[0] ^= ((x * 13) & 0xff) as u8;
            px[1] ^= ((y * 29) & 0xff) as u8;
            px[2] ^= (((x + y) * 7) & 0xff) as u8;
            px
        });
        let preview_png_len = fs::metadata(&preview_uncomp_path).unwrap().len() as usize;
        assert!(
            preview_png_len > 512 * 1024,
            "PreviewWindow uncompressed fixture must exceed 512 KiB, got {preview_png_len} B"
        );
        fs::write(
            root.join("Assets/UI/PreviewWindow.png.meta"),
            "fileFormatVersion: 2\nguid: 71000000000000000000000000000006\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  nPOTScale: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureCompression: 0\n",
        )
        .unwrap();

        // 7) Control: oversized PNG inside StreamingAssets stays completely untouched.
        let sa_splash_path = root.join("Assets/StreamingAssets/RawSplash.png");
        fs::copy(&splash_path, &sa_splash_path).unwrap();

        // 8) Oversized (>= 512 KiB) uncompressed opaque PNG WITHOUT vs WITH an `iCCP` chunk:
        //    Fast-encoded RGBA8 PNG of an opaque image shrinks cleanly < 512 KiB when re-encoded
        //    as optimal RGB8 PNG (item 8a), whereas the identical PNG carrying an `iCCP` profile
        //    must NOT be losslessly re-encoded (item 8b falls back to lossless `Rgba8` `.utex`
        //    instead of silently dropping the ICC profile).
        let opaque_reencode_path = root.join("Assets/UI/UncompOpaqueClean.png");
        let opaque_iccp_path = root.join("Assets/UI/UncompOpaqueIccp.png");
        {
            use image::codecs::png::{CompressionType, FilterType, PngEncoder};
            use image::{ColorType, ImageEncoder};
            let (ow, oh) = (560u32, 340u32);
            let mut raw = Vec::with_capacity((ow * oh * 4) as usize);
            for y in 0..oh {
                for x in 0..ow {
                    let px = hash_px(x, y, 255);
                    raw.extend_from_slice(&[px[0] & 0xFC, px[1] & 0xFC, px[2] & 0xFC, 255]);
                }
            }
            let mut fast_png = Vec::new();
            PngEncoder::new_with_quality(
                &mut fast_png,
                CompressionType::Fast,
                FilterType::NoFilter,
            )
            .write_image(&raw, ow, oh, ColorType::Rgba8.into())
            .unwrap();
            assert!(
                fast_png.len() > 512 * 1024,
                "Fast-encoded opaque uncompressed fixture must exceed 512 KiB, got {} B",
                fast_png.len()
            );
            fs::write(&opaque_reencode_path, &fast_png).unwrap();

            // Inject a valid `iCCP` chunk right after `IHDR` (offset 8 + 25 = 33).
            let iccp_data = b"TestICC\0\0\x78\x9c\x03\x00\x00\x00\x00\x01";
            let mut iccp_chunk = Vec::with_capacity(12 + iccp_data.len());
            iccp_chunk.extend_from_slice(&(iccp_data.len() as u32).to_be_bytes());
            iccp_chunk.extend_from_slice(b"iCCP");
            iccp_chunk.extend_from_slice(iccp_data);
            let mut crc: u32 = 0xFFFF_FFFF;
            for &b in &iccp_chunk[4..] {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    crc = if (crc & 1) != 0 {
                        (crc >> 1) ^ 0xEDB8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            iccp_chunk.extend_from_slice(&(!crc).to_be_bytes());
            let mut with_iccp = Vec::with_capacity(fast_png.len() + iccp_chunk.len());
            with_iccp.extend_from_slice(&fast_png[..33]);
            with_iccp.extend_from_slice(&iccp_chunk);
            with_iccp.extend_from_slice(&fast_png[33..]);
            assert!(crate::png_strip::has_color_profile_or_apng_chunk(
                &with_iccp
            ));
            fs::write(&opaque_iccp_path, &with_iccp).unwrap();
        }
        let uncomp_meta = |guid: &str| {
            format!(
                "fileFormatVersion: 2\nguid: {guid}\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  nPOTScale: 0\n  platformSettings:\n  - buildTarget: Android\n    overridden: 1\n    maxTextureSize: 2048\n    textureCompression: 0\n"
            )
        };
        fs::write(
            root.join("Assets/UI/UncompOpaqueClean.png.meta"),
            uncomp_meta("71000000000000000000000000000008"),
        )
        .unwrap();
        fs::write(
            root.join("Assets/UI/UncompOpaqueIccp.png.meta"),
            uncomp_meta("71000000000000000000000000000009"),
        )
        .unwrap();

        let project = Project::open_with_options(
            &root,
            &unbound_project::OpenOptions {
                allow_unreplaced_unity: true,
                ..Default::default()
            },
        )
        .unwrap();
        let lighting = project.settings.lighting_encodings("Android");

        let fixtures = [
            (
                "71000000000000000000000000000001",
                "Assets/UI/SplashScreen.png",
                &splash_path,
            ),
            (
                "71000000000000000000000000000002",
                "Assets/UI/DetailPanel.png",
                &ui_panel_path,
            ),
            (
                "71000000000000000000000000000003",
                "Assets/UI/OverrideAstc6x6.png",
                &astc_override_path,
            ),
            (
                "71000000000000000000000000000004",
                "Assets/UI/ThinBar.png",
                &strip_path,
            ),
            (
                "71000000000000000000000000000005",
                "Assets/UI/CompactGradientBadge.png",
                &compact_grad_path,
            ),
            (
                "71000000000000000000000000000006",
                "Assets/UI/PreviewWindow.png",
                &preview_uncomp_path,
            ),
            (
                "71000000000000000000000000000007",
                "Assets/StreamingAssets/RawSplash.png",
                &sa_splash_path,
            ),
            (
                "71000000000000000000000000000008",
                "Assets/UI/UncompOpaqueClean.png",
                &opaque_reencode_path,
            ),
            (
                "71000000000000000000000000000009",
                "Assets/UI/UncompOpaqueIccp.png",
                &opaque_iccp_path,
            ),
        ];
        let mut packed_assets = Vec::new();
        let mut asset_index = Vec::new();
        let mut sources = BTreeMap::new();
        for (guid, upath, src) in fixtures {
            let ppath = format!("assets/{upath}");
            packed_assets.push(ppath.clone());
            sources.insert(ppath.clone(), src.clone());
            asset_index.push(PackedAssetEntry {
                guid: guid.into(),
                unity_path: upath.into(),
                pack_path: ppath,
                kind: "texture".into(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: parse_packed_texture_meta(src, lighting),
                audio: None,
            });
        }

        compress_android_textures_incremental(
            &project,
            &mut packed_assets,
            &mut asset_index,
            &mut sources,
            AndroidTextureCompression::Etc2,
        )
        .unwrap();

        // 1) SplashScreen -> NPOT Etc2Rgb8 `.utex` at exact 755x1013, dramatically smaller than PNG.
        assert_eq!(
            asset_index[0].pack_path,
            "assets/Assets/UI/SplashScreen.png.utex"
        );
        let splash_utex = fs::read(&sources["assets/Assets/UI/SplashScreen.png.utex"]).unwrap();
        let splash_dec = unbound_bundle::utex::decode(&splash_utex).unwrap();
        assert_eq!((splash_dec.width, splash_dec.height), (755, 1013));
        assert_eq!(splash_dec.format, UtexFormat::Etc2Rgb8);
        let splash_deflated = deflate_size_for_apk(&splash_utex);
        assert!(
            splash_deflated * 100 < splash_png_len * 45,
            "NPOT Etc2Rgb8 SplashScreen must shrink PNG by >55% in APK ({splash_deflated} vs {splash_png_len})"
        );
        // Verify Sprite metadata matches exact logical dimensions (no UV/PPU drift).
        let splash_sprite = &asset_index[0].texture.as_ref().unwrap().sprites[0];
        assert_eq!(splash_sprite.rect, [0.0, 0.0, 755.0, 1013.0]);
        assert!((splash_sprite.pixels_per_unit - 100.0).abs() < 1e-3);

        // 2) DetailPanel -> NPOT Etc2Rgba8 `.utex` at exact 301x151, preserving 9-slice border,
        //    shrinking PNG, and clamping rightmost edge to pure blue (zero red wrap bleed).
        assert_eq!(
            asset_index[1].pack_path,
            "assets/Assets/UI/DetailPanel.png.utex"
        );
        let panel_utex = fs::read(&sources["assets/Assets/UI/DetailPanel.png.utex"]).unwrap();
        let panel_dec = unbound_bundle::utex::decode(&panel_utex).unwrap();
        assert_eq!((panel_dec.width, panel_dec.height), (301, 151));
        assert_eq!(panel_dec.format, UtexFormat::Etc2Rgba8);
        let panel_deflated = deflate_size_for_apk(&panel_utex);
        assert!(
            panel_deflated < ui_panel_png_len,
            "NPOT Etc2Rgba8 DetailPanel must shrink PNG in APK ({panel_deflated} vs {ui_panel_png_len})"
        );
        let panel_rgba = unbound_bundle::utex::decode_to_rgba8(
            panel_dec.format,
            panel_dec.width,
            panel_dec.height,
            panel_dec.blocks(),
        )
        .unwrap();
        let right_edge_px = &panel_rgba[(75 * 301 + 300) * 4..][..4];
        assert!(
            right_edge_px[0] < 20
                && right_edge_px[2] > 230
                && (right_edge_px[3] as i32 - 200).abs() <= 10,
            "NPOT DetailPanel right edge must stay pure blue (no opposite-edge red bleed): {right_edge_px:?}"
        );
        let panel_sprite = &asset_index[1].texture.as_ref().unwrap().sprites[0];
        assert_eq!(panel_sprite.rect, [0.0, 0.0, 301.0, 151.0]);
        assert_eq!(panel_sprite.border, [12.0, 14.0, 16.0, 18.0]);
        assert!((panel_sprite.pixels_per_unit - 100.0).abs() < 1e-3);

        // 3) OverrideAstc6x6 -> NPOT Astc6x6 `.utex`, honoring explicit Android `.meta` override.
        assert_eq!(
            asset_index[2].pack_path,
            "assets/Assets/UI/OverrideAstc6x6.png.utex"
        );
        let astc_utex = fs::read(&sources["assets/Assets/UI/OverrideAstc6x6.png.utex"]).unwrap();
        let astc_dec = unbound_bundle::utex::decode(&astc_utex).unwrap();
        assert_eq!((astc_dec.width, astc_dec.height), (251, 181));
        assert_eq!(astc_dec.format, UtexFormat::Astc6x6);
        let astc_deflated = deflate_size_for_apk(&astc_utex);
        assert!(
            astc_deflated * 100 < astc_png_len * 35,
            "NPOT Astc6x6 override must shrink PNG by >65% in APK ({astc_deflated} vs {astc_png_len})"
        );

        // 4) ThinBar (4x256) -> GPU-aligned Etc2Rgb8 `.utex`.
        assert_eq!(
            asset_index[3].pack_path,
            "assets/Assets/UI/ThinBar.png.utex"
        );
        let strip_dec = unbound_bundle::utex::decode(
            &fs::read(&sources["assets/Assets/UI/ThinBar.png.utex"]).unwrap(),
        )
        .unwrap();
        assert_eq!((strip_dec.width, strip_dec.height), (4, 256));
        assert_eq!(strip_dec.format, UtexFormat::Etc2Rgb8);

        // 5) CompactGradientBadge (63x63 smooth gradient where PNG < `.utex`) stays compact PNG (never bloats APK).
        assert_eq!(
            asset_index[4].pack_path,
            "assets/Assets/UI/CompactGradientBadge.png"
        );

        // 6) Oversized uncompressed PreviewWindow (> 512 KiB) -> lossless Rgba8 `.utex` (never >512 KiB raw PNG).
        assert_eq!(
            asset_index[5].pack_path,
            "assets/Assets/UI/PreviewWindow.png.utex"
        );
        let preview_dec = unbound_bundle::utex::decode(
            &fs::read(&sources["assets/Assets/UI/PreviewWindow.png.utex"]).unwrap(),
        )
        .unwrap();
        assert_eq!((preview_dec.width, preview_dec.height), (620, 410));
        assert_eq!(preview_dec.format, UtexFormat::Rgba8);

        // 7) Control: StreamingAssets raw PNG untouched.
        assert_eq!(
            sources["assets/Assets/StreamingAssets/RawSplash.png"],
            sa_splash_path
        );

        // 8a) Oversized opaque uncompressed PNG without ICC profile re-encodes losslessly < 512 KiB.
        assert_eq!(
            asset_index[7].pack_path,
            "assets/Assets/UI/UncompOpaqueClean.png"
        );
        let clean_opt = fs::read(&sources["assets/Assets/UI/UncompOpaqueClean.png"]).unwrap();
        assert!(
            clean_opt.len() < 512 * 1024,
            "clean opaque uncompressed PNG must re-encode strictly < 512 KiB, got {} B",
            clean_opt.len()
        );
        let clean_before = image::open(&opaque_reencode_path).unwrap().to_rgba8();
        let clean_after = image::load_from_memory(&clean_opt).unwrap().to_rgba8();
        assert_eq!(clean_before.as_raw(), clean_after.as_raw());

        // 8b) Identical PNG carrying an `iCCP` chunk must NOT be losslessly re-encoded (falls back
        //     to lossless Rgba8 `.utex` rather than silently stripping the ICC profile).
        assert_eq!(
            asset_index[8].pack_path,
            "assets/Assets/UI/UncompOpaqueIccp.png.utex"
        );
        let iccp_dec = unbound_bundle::utex::decode(
            &fs::read(&sources["assets/Assets/UI/UncompOpaqueIccp.png.utex"]).unwrap(),
        )
        .unwrap();
        assert_eq!((iccp_dec.width, iccp_dec.height), (560, 340));
        assert_eq!(iccp_dec.format, UtexFormat::Rgba8);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn bake_android_yaml_documents_compacts_binary_and_yaml_lighting_data_to_ulgd_and_caches() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_android_ulgd_test_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Assets/Scenes/RoomTurned")).unwrap();
        fs::create_dir_all(dir.join("Assets/Scenes/YamlScene")).unwrap();
        fs::create_dir_all(dir.join("Assets/StreamingAssets")).unwrap();
        fs::create_dir_all(dir.join("ProjectSettings")).unwrap();
        fs::create_dir_all(dir.join("Packages")).unwrap();
        fs::write(
            dir.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(dir.join("Packages/manifest.json"), r#"{"dependencies":{}}"#).unwrap();

        let rt_fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/realtimegi/Assets/Scenes/RoomTurned/LightingData.asset");
        let rt_raw = fs::read(&rt_fixture).unwrap();
        let bin_path = dir.join("Assets/Scenes/RoomTurned/LightingData.asset");
        let sa_path = dir.join("Assets/StreamingAssets/LightingData.asset");
        fs::write(&bin_path, &rt_raw).unwrap();
        fs::write(&sa_path, &rt_raw).unwrap();

        let mut sh_lines = String::new();
        for k in 0..27 {
            sh_lines.push_str(&format!("    sh[{k:2}]: {}\n", (k as f32) * 0.05));
        }
        let yaml_lighting = format!(
            "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!1120 &112000000\n\
LightingDataAsset:\n\
{ind}m_Name: YamlBaked\n\
{ind}m_LightmapsMode: 1\n\
{ind}m_BakedAmbientProbeInLinear:\n\
{sh_lines}\
{ind}m_EnlightenData: {}\n",
            "cd".repeat(16 * 1024),
            ind = "  "
        );
        let yaml_path = dir.join("Assets/Scenes/YamlScene/LightingData.asset");
        fs::write(&yaml_path, &yaml_lighting).unwrap();

        let project = Project::open(&dir).unwrap();
        let asset_db = project.asset_db();
        let cache_dir = project.unbound_dir().join("android-build/cache");

        let run_once = || {
            let mut packed_scenes = Vec::new();
            let mut packed_assets = vec![
                "assets/Assets/Scenes/RoomTurned/LightingData.asset".to_string(),
                "assets/Assets/Scenes/YamlScene/LightingData.asset".to_string(),
                "assets/Assets/StreamingAssets/LightingData.asset".to_string(),
            ];
            let mut asset_index = vec![
                PackedAssetEntry {
                    guid: "11111111111111111111111111111111".into(),
                    unity_path: "Assets/Scenes/RoomTurned/LightingData.asset".into(),
                    pack_path: "assets/Assets/Scenes/RoomTurned/LightingData.asset".into(),
                    kind: "yaml".into(),
                    main_file_id: 0,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
                PackedAssetEntry {
                    guid: "22222222222222222222222222222222".into(),
                    unity_path: "Assets/Scenes/YamlScene/LightingData.asset".into(),
                    pack_path: "assets/Assets/Scenes/YamlScene/LightingData.asset".into(),
                    kind: "yaml".into(),
                    main_file_id: 112_000_000,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
                PackedAssetEntry {
                    guid: "33333333333333333333333333333333".into(),
                    unity_path: "Assets/StreamingAssets/LightingData.asset".into(),
                    pack_path: "assets/Assets/StreamingAssets/LightingData.asset".into(),
                    kind: "yaml".into(),
                    main_file_id: 0,
                    main_name: None,
                    shader_name: None,
                    texture: None,
                    audio: None,
                },
            ];
            let mut staged = BTreeMap::new();
            staged.insert(
                "assets/Assets/Scenes/RoomTurned/LightingData.asset".into(),
                bin_path.clone(),
            );
            staged.insert(
                "assets/Assets/Scenes/YamlScene/LightingData.asset".into(),
                yaml_path.clone(),
            );
            staged.insert(
                "assets/Assets/StreamingAssets/LightingData.asset".into(),
                sa_path.clone(),
            );
            let class_ids = bake_android_yaml_documents_incremental(
                &asset_db,
                &cache_dir,
                &mut packed_scenes,
                &mut packed_assets,
                &mut asset_index,
                &mut staged,
            )
            .unwrap();
            (asset_index, staged, class_ids)
        };

        // Run 1: clean build compacts both binary and YAML LightingData.asset while keeping
        // identical pack_paths, and leaves StreamingAssets untouched.
        let (index_1, staged_1, class_ids_1) = run_once();
        assert_eq!(
            index_1[0].pack_path,
            "assets/Assets/Scenes/RoomTurned/LightingData.asset"
        );
        assert_eq!(
            index_1[1].pack_path,
            "assets/Assets/Scenes/YamlScene/LightingData.asset"
        );
        assert!(class_ids_1.contains(&unbound_bundle::lighting::LIGHTING_DATA_ASSET_CLASS_ID));
        assert!(class_ids_1.contains(&unbound_bundle::lighting::LIGHT_PROBES_CLASS_ID));

        let compacted_bin_path = &staged_1["assets/Assets/Scenes/RoomTurned/LightingData.asset"];
        assert_ne!(compacted_bin_path, &bin_path);
        let compacted_bin = fs::read(compacted_bin_path).unwrap();
        assert!(unbound_bundle::lighting::is_ulgd_bytes(&compacted_bin));
        assert!(
            compacted_bin.len() * 20 < rt_raw.len(),
            "expected >95% reduction ({} -> {})",
            rt_raw.len(),
            compacted_bin.len()
        );
        let raw_json = unbound_bundle::lighting::lighting_data_to_json(
            &unbound_bundle::lighting::try_read_lighting_data_bytes(&rt_raw, 112_000_000)
                .unwrap()
                .unwrap(),
            "11111111111111111111111111111111",
            None,
        )
        .to_string();
        let ulgd_json = unbound_bundle::lighting::lighting_data_to_json(
            &unbound_bundle::lighting::try_read_lighting_data_bytes(&compacted_bin, 112_000_000)
                .unwrap()
                .unwrap(),
            "11111111111111111111111111111111",
            None,
        )
        .to_string();
        assert_eq!(raw_json, ulgd_json);

        let compacted_yaml_path = &staged_1["assets/Assets/Scenes/YamlScene/LightingData.asset"];
        assert_ne!(compacted_yaml_path, &yaml_path);
        let compacted_yaml = fs::read(compacted_yaml_path).unwrap();
        assert!(unbound_bundle::lighting::is_ulgd_bytes(&compacted_yaml));
        assert!(compacted_yaml.len() < yaml_lighting.len() / 10);

        // Control: StreamingAssets copy stays untouched.
        assert_eq!(
            &staged_1["assets/Assets/StreamingAssets/LightingData.asset"],
            &sa_path
        );

        // Run 2: incremental cache hit returns the exact same cached ULGD paths without rewriting.
        let mtime_bin =
            android_incremental::mtime_nanos(&fs::metadata(compacted_bin_path).unwrap());
        let (_index_2, staged_2, class_ids_2) = run_once();
        assert_eq!(
            &staged_2["assets/Assets/Scenes/RoomTurned/LightingData.asset"],
            compacted_bin_path
        );
        assert_eq!(
            &staged_2["assets/Assets/Scenes/YamlScene/LightingData.asset"],
            compacted_yaml_path
        );
        assert_eq!(
            android_incremental::mtime_nanos(&fs::metadata(compacted_bin_path).unwrap()),
            mtime_bin
        );
        assert_eq!(class_ids_1, class_ids_2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn android_udocpack_and_ulgd_lighting_data_coexist_and_decode_identically() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_android_udocpack_ulgd_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Assets/Scenes/RoomTurned")).unwrap();
        fs::create_dir_all(dir.join("Assets/Prefabs")).unwrap();
        fs::create_dir_all(dir.join("ProjectSettings")).unwrap();
        fs::create_dir_all(dir.join("Packages")).unwrap();
        fs::write(
            dir.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(dir.join("Packages/manifest.json"), r#"{"dependencies":{}}"#).unwrap();

        let rt_fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/projects/realtimegi/Assets/Scenes/RoomTurned/LightingData.asset");
        let rt_raw = fs::read(&rt_fixture).unwrap();
        let lighting_path = dir.join("Assets/Scenes/RoomTurned/LightingData.asset");
        fs::write(&lighting_path, &rt_raw).unwrap();

        let scene_path = dir.join("Assets/Scenes/Main.unity");
        fs::write(
            &scene_path,
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &100\nGameObject:\n  m_Name: LitRoom\n  m_IsActive: 1\n",
        )
        .unwrap();
        let prefab_path = dir.join("Assets/Prefabs/Hero.prefab");
        fs::write(
            &prefab_path,
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &200\nGameObject:\n  m_Name: Hero\n  m_IsActive: 1\n",
        )
        .unwrap();

        let project = Project::open(&dir).unwrap();
        let asset_db = project.asset_db();
        let cache_dir = project.unbound_dir().join("android-build/cache");

        let mut packed_scenes = vec![PackedScene {
            build_index: 0,
            unity_path: "Assets/Scenes/Main.unity".into(),
            pack_path: "scenes/0.unity".into(),
        }];
        let mut packed_assets = vec![
            "assets/Assets/Prefabs/Hero.prefab".to_string(),
            "assets/Assets/Scenes/RoomTurned/LightingData.asset".to_string(),
        ];
        let mut asset_index = vec![
            PackedAssetEntry {
                guid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                unity_path: "Assets/Prefabs/Hero.prefab".into(),
                pack_path: "assets/Assets/Prefabs/Hero.prefab".into(),
                kind: "prefab".into(),
                main_file_id: 200,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            },
            PackedAssetEntry {
                guid: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
                unity_path: "Assets/Scenes/RoomTurned/LightingData.asset".into(),
                pack_path: "assets/Assets/Scenes/RoomTurned/LightingData.asset".into(),
                kind: "yaml".into(),
                main_file_id: 0,
                main_name: None,
                shader_name: None,
                texture: None,
                audio: None,
            },
        ];
        let mut staged = BTreeMap::new();
        staged.insert("scenes/0.unity".into(), scene_path);
        staged.insert("assets/Assets/Prefabs/Hero.prefab".into(), prefab_path);
        staged.insert(
            "assets/Assets/Scenes/RoomTurned/LightingData.asset".into(),
            lighting_path,
        );

        bake_android_yaml_documents_incremental(
            &asset_db,
            &cache_dir,
            &mut packed_scenes,
            &mut packed_assets,
            &mut asset_index,
            &mut staged,
        )
        .unwrap();

        // Partition exactly as `build_android` stages into `docs.udocpack` vs raw staged files.
        let mut udoc_sources: Vec<(String, PathBuf)> = Vec::new();
        let mut loose_sources: BTreeMap<String, PathBuf> = BTreeMap::new();
        for (pack_rel, src_path) in &staged {
            if pack_rel.ends_with(".udoc") {
                udoc_sources.push((pack_rel.clone(), src_path.clone()));
            } else {
                loose_sources.insert(pack_rel.clone(), src_path.clone());
            }
        }
        assert_eq!(udoc_sources.len(), 2, "scene + prefab must bake to .udoc");
        assert!(
            loose_sources.contains_key("assets/Assets/Scenes/RoomTurned/LightingData.asset"),
            "ULGD LightingData.asset must remain directly addressable alongside docs.udocpack"
        );

        let (pack_path, stats, _) =
            pack_android_udoc_archive_cached(&cache_dir, &udoc_sources).unwrap();
        assert_eq!(stats.entry_count, 2);
        let pack_reader = unbound_bundle::udocpack::UdocPackReader::open_file(&pack_path).unwrap();
        assert!(
            pack_reader.chunk_count() > 0,
            "mobile docs.udocpack should contain at least one chunk"
        );
        for chunk_idx in 0..pack_reader.chunk_count() {
            let codec = pack_reader.chunk_codec(chunk_idx).unwrap();
            assert!(
                matches!(
                    codec,
                    unbound_bundle::udocpack::ChunkCodec::Zstd
                        | unbound_bundle::udocpack::ChunkCodec::Raw
                ),
                "mobile docs.udocpack chunk {chunk_idx} must use Zstd (or Raw for tiny chunks), got {codec:?}"
            );
        }
        let scene_bytes = pack_reader
            .read_entry("scenes/0.unity.udoc")
            .unwrap()
            .expect("scene in docs.udocpack");
        assert_eq!(
            unbound_scene::decode_documents(&scene_bytes).unwrap()[0].file_id,
            100
        );
        let prefab_bytes = pack_reader
            .read_entry("assets/Assets/Prefabs/Hero.prefab.udoc")
            .unwrap()
            .expect("prefab in docs.udocpack");
        assert_eq!(
            unbound_scene::decode_documents(&prefab_bytes).unwrap()[0].file_id,
            200
        );
        let counters = pack_reader.counters();
        assert_eq!(counters.reads, 2);
        assert!(counters.bytes_decompressed > 0);

        let ulgd_bytes =
            fs::read(&loose_sources["assets/Assets/Scenes/RoomTurned/LightingData.asset"]).unwrap();
        assert!(unbound_bundle::lighting::is_ulgd_bytes(&ulgd_bytes));

        // Negative control: `UdocPackBuilder` strictly validates `.udoc` magic and rejects raw
        // `ULGD` payloads, confirming why `LightingData.asset` stays outside `docs.udocpack`.
        let mut rejected_pack = unbound_bundle::udocpack::UdocPackBuilder::new(
            unbound_bundle::udocpack::UdocPackConfig::default(),
        );
        assert!(
            rejected_pack
                .add_entry(
                    "assets/Assets/Scenes/RoomTurned/LightingData.asset",
                    ulgd_bytes.clone(),
                )
                .is_err(),
            "UdocPackBuilder must reject non-.udoc ULGD payloads"
        );

        // Positive control: ULGD bytes decode identically both directly from the staged file and
        // when transported inside a UnityFS AssetBundle.
        let bundle_bytes = unbound_bundle::bundle::Bundle {
            unity_version: "6000.0.71f1".into(),
            files: vec![unbound_bundle::bundle::BundleFile {
                path: "CAB-ulgd-lighting".into(),
                flags: 0,
                data: ulgd_bytes.clone(),
            }],
        }
        .write();
        let opened = unbound_bundle::bundle::Bundle::parse(&bundle_bytes).unwrap();
        let bundled_ulgd = &opened.files[0].data;
        assert_eq!(bundled_ulgd.as_slice(), ulgd_bytes.as_slice());

        let raw_json = unbound_bundle::lighting::lighting_data_to_json(
            &unbound_bundle::lighting::try_read_lighting_data_bytes(&rt_raw, 112_000_000)
                .unwrap()
                .unwrap(),
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            None,
        )
        .to_string();
        let staged_json = unbound_bundle::lighting::lighting_data_to_json(
            &unbound_bundle::lighting::try_read_lighting_data_bytes(&ulgd_bytes, 112_000_000)
                .unwrap()
                .unwrap(),
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            None,
        )
        .to_string();
        let bundled_json = unbound_bundle::lighting::lighting_data_to_json(
            &unbound_bundle::lighting::try_read_lighting_data_bytes(bundled_ulgd, 112_000_000)
                .unwrap()
                .unwrap(),
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            None,
        )
        .to_string();
        assert_eq!(raw_json, staged_json);
        assert_eq!(raw_json, bundled_json);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn android_2d_textures_emit_full_mip_chains_for_etc2_astc_rgba8_and_respect_controls() {
        use unbound_bundle::utex::{UTEX_FORMAT_VERSION, UtexDimension, UtexFormat};

        let root = std::env::temp_dir().join(format!(
            "unbound_android_2d_mipmaps_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets/Textures")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(root.join("Packages/manifest.json"), "{}\n").unwrap();

        let write_project_settings = |android_fmt_hex: &str| {
            fs::write(
                root.join("ProjectSettings/ProjectSettings.asset"),
                format!(
                    "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  productName: MipmapParity\n  m_BuildTargetDefaultTextureCompressionFormat:\n  - serializedVersion: 3\n    m_BuildTarget: Android\n    m_Formats: {android_fmt_hex}\n"
                ),
            )
            .unwrap();
        };

        let write_rgba_png =
            |rel: &str, w: u32, h: u32, mut pixel_fn: Box<dyn FnMut(u32, u32) -> [u8; 4]>| {
                let mut img = image::RgbaImage::new(w, h);
                for y in 0..h {
                    for x in 0..w {
                        img.put_pixel(x, y, image::Rgba(pixel_fn(x, y)));
                    }
                }
                let path = root.join(rel);
                img.save(&path).unwrap();
                path
            };

        let mut fixtures: Vec<(&str, &str, PathBuf, String)> = Vec::new();
        let mut add = |guid: &'static str, rel: &'static str, path: PathBuf, meta: String| {
            fs::write(format!("{}.meta", path.display()), &meta).unwrap();
            fixtures.push((guid, rel, path, meta));
        };

        // (0) Rectangular POT 64x32 opaque albedo with enableMipMap: 1 -> 7 mips (64x32..1x1).
        let p = write_rgba_png(
            "Assets/Textures/TerrainSplat.png",
            64,
            32,
            Box::new(|x, y| {
                if ((x / 4) + (y / 4)) % 2 == 0 {
                    [220, 180, 90, 255]
                } else {
                    [60, 110, 40, 255]
                }
            }),
        );
        add(
            "50505050505050505050505050505001",
            "Assets/Textures/TerrainSplat.png",
            p,
            "fileFormatVersion: 2\nguid: 50505050505050505050505050505001\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  mipmaps:\n    enableMipMap: 1\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
                .into(),
        );

        // (1) Alpha 32x32 texture with enableMipMap: 1 -> 6 mips (32x32..1x1) under ETC2 RGBA8 / ASTC.
        let p = write_rgba_png(
            "Assets/Textures/FoliageAlpha.png",
            32,
            32,
            Box::new(|x, y| {
                let a = if (x + y) % 2 == 0 { 255 } else { 96 };
                [40, 180, 70, a]
            }),
        );
        add(
            "50505050505050505050505050505002",
            "Assets/Textures/FoliageAlpha.png",
            p,
            "fileFormatVersion: 2\nguid: 50505050505050505050505050505002\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  alphaIsTransparency: 1\n  mipmaps:\n    enableMipMap: 1\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
                .into(),
        );

        // (2) Uncompressed baked normal map (64x64, enableMipMap: 1, textureCompression: 0) -> Rgba8 .utex with 7 mips.
        let p = write_rgba_png(
            "Assets/Textures/TerrainNormalRaw.png",
            64,
            64,
            Box::new(|x, y| [((x * 4) & 255) as u8, ((y * 4) & 255) as u8, 255, 255]),
        );
        add(
            "50505050505050505050505050505003",
            "Assets/Textures/TerrainNormalRaw.png",
            p,
            "fileFormatVersion: 2\nguid: 50505050505050505050505050505003\nTextureImporter:\n  serializedVersion: 12\n  textureType: 1\n  mipmaps:\n    enableMipMap: 1\n    sRGBTexture: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 0\n"
                .into(),
        );

        // (3) Importer-routed 2D normal map with `bumpmap.flipGreenChannel: 1` (32x32,
        //     enableMipMap: 1) -> must enter `encode_via_importer`, invert green (~215), and emit
        //     the full 6-level mip chain.
        let p = write_rgba_png(
            "Assets/Textures/FlipGreenNormal.png",
            32,
            32,
            Box::new(|_, _| [128, 40, 255, 255]),
        );
        add(
            "50505050505050505050505050505004",
            "Assets/Textures/FlipGreenNormal.png",
            p,
            "fileFormatVersion: 2\nguid: 50505050505050505050505050505004\nTextureImporter:\n  serializedVersion: 12\n  textureType: 1\n  bumpmap:\n    flipGreenChannel: 1\n  mipmaps:\n    enableMipMap: 1\n    sRGBTexture: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
                .into(),
        );

        // (4) sRGB checkerboard (16x16, uncompressed normal-like baked / oversized or ETC2 -> check linear-light mip 1 ~188).
        let p = write_rgba_png(
            "Assets/Textures/CheckerSrgb.png",
            16,
            16,
            Box::new(|x, y| {
                let c = if (x + y) % 2 == 0 { 0 } else { 255 };
                [c, c, c, 255]
            }),
        );
        add(
            "50505050505050505050505050505005",
            "Assets/Textures/CheckerSrgb.png",
            p,
            "fileFormatVersion: 2\nguid: 50505050505050505050505050505005\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  mipmaps:\n    enableMipMap: 1\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
                .into(),
        );

        // (5) Linear checkerboard (16x16, sRGBTexture: 0) -> mip 1 ~128.
        let p = write_rgba_png(
            "Assets/Textures/CheckerLinear.png",
            16,
            16,
            Box::new(|x, y| {
                let c = if (x + y) % 2 == 0 { 0 } else { 255 };
                [c, c, c, 255]
            }),
        );
        add(
            "50505050505050505050505050505006",
            "Assets/Textures/CheckerLinear.png",
            p,
            "fileFormatVersion: 2\nguid: 50505050505050505050505050505006\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  mipmaps:\n    enableMipMap: 1\n    sRGBTexture: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
                .into(),
        );

        // (6) Control: UI Sprite with enableMipMap: 0 (64x64) -> MUST remain mip_count == 1.
        let p = write_rgba_png(
            "Assets/Textures/UiSprite.png",
            64,
            64,
            Box::new(|x, y| [((x * 3) & 255) as u8, ((y * 5) & 255) as u8, 200, 255]),
        );
        add(
            "50505050505050505050505050505007",
            "Assets/Textures/UiSprite.png",
            p,
            "fileFormatVersion: 2\nguid: 50505050505050505050505050505007\nTextureImporter:\n  serializedVersion: 12\n  textureType: 8\n  spriteMode: 1\n  nPOTScale: 0\n  mipmaps:\n    enableMipMap: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
                .into(),
        );

        // (7) Mipmapped NPOT baked normal (48x30, nPOTScale: 0, enableMipMap: 1,
        //     textureCompression: 1) -> `android_npot_mipmap_blocks_compression` keeps it
        //     uncompressed `Rgba8` `.utex` with the full 6-level NPOT mip chain (48x30..1x1).
        let p = write_rgba_png(
            "Assets/Textures/NpotMipNormal.png",
            48,
            30,
            Box::new(|x, y| [((x * 5) & 255) as u8, ((y * 7) & 255) as u8, 255, 255]),
        );
        add(
            "50505050505050505050505050505008",
            "Assets/Textures/NpotMipNormal.png",
            p,
            "fileFormatVersion: 2\nguid: 50505050505050505050505050505008\nTextureImporter:\n  serializedVersion: 12\n  textureType: 1\n  nPOTScale: 0\n  mipmaps:\n    enableMipMap: 1\n    sRGBTexture: 0\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
                .into(),
        );

        // (8) Mipmapped NPOT regular PNG (48x30, nPOTScale: 0, enableMipMap: 1,
        //     textureCompression: 1) -> never block-compressed under ETC2 or ASTC; stays
        //     uncompressed PNG with `mipmaps: true` for runtime mip chain generation.
        let p = write_rgba_png(
            "Assets/Textures/NpotMipColor.png",
            48,
            30,
            Box::new(|x, y| [((x * 4) & 255) as u8, ((y * 8) & 255) as u8, 120, 255]),
        );
        add(
            "50505050505050505050505050505009",
            "Assets/Textures/NpotMipColor.png",
            p,
            "fileFormatVersion: 2\nguid: 50505050505050505050505050505009\nTextureImporter:\n  serializedVersion: 12\n  textureType: 0\n  nPOTScale: 0\n  mipmaps:\n    enableMipMap: 1\n    sRGBTexture: 1\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureCompression: 1\n"
                .into(),
        );

        let verify_full_chain = |utex: &unbound_bundle::utex::UtexImage, label: &str| {
            assert_eq!(utex.dimension, UtexDimension::Tex2D, "{label}");
            assert_eq!(utex.layer_count, 1, "{label}");
            let expected_mips = (32 - utex.width.max(utex.height).leading_zeros()) as u16;
            assert_eq!(
                utex.mip_count, expected_mips,
                "{label}: expected full mip chain {expected_mips} for {}x{}, got {}",
                utex.width, utex.height, utex.mip_count
            );
            assert_eq!(utex.mips.len(), usize::from(expected_mips), "{label}");
            let (mut ew, mut eh) = (utex.width, utex.height);
            for (lvl, mip) in utex.mips.iter().enumerate() {
                assert_eq!((mip.width, mip.height), (ew, eh), "{label} mip {lvl}");
                assert_eq!(
                    mip.data.len(),
                    utex.format.expected_byte_len(ew, eh),
                    "{label} mip {lvl} ({ew}x{eh}) byte len"
                );
                ew = (ew / 2).max(1);
                eh = (eh / 2).max(1);
            }
        };

        let run_pass = |android_fmt_hex: &str| {
            write_project_settings(android_fmt_hex);
            let project = Project::open_with_options(
                &root,
                &unbound_project::OpenOptions {
                    allow_unreplaced_unity: true,
                    ..Default::default()
                },
            )
            .unwrap();
            let lighting = project.settings.lighting_encodings("Android");
            let mut packed_assets = Vec::new();
            let mut asset_index = Vec::new();
            let mut sources = BTreeMap::new();
            for (guid, rel, path, _) in &fixtures {
                let ppath = format!("assets/{rel}");
                packed_assets.push(ppath.clone());
                sources.insert(ppath.clone(), path.clone());
                asset_index.push(PackedAssetEntry {
                    guid: (*guid).into(),
                    unity_path: (*rel).into(),
                    pack_path: ppath,
                    kind: "texture".into(),
                    main_file_id: 0,
                    main_name: None,
                    shader_name: None,
                    texture: parse_packed_texture_meta(path, lighting),
                    audio: None,
                });
            }
            compress_android_textures_incremental(
                &project,
                &mut packed_assets,
                &mut asset_index,
                &mut sources,
                AndroidTextureCompression::Auto,
            )
            .unwrap();
            (asset_index, sources)
        };

        // Pass 1: ETC2 project default (`02000000`).
        let (idx_etc2, src_etc2) = run_pass("02000000");
        assert!(idx_etc2[0].texture.as_ref().unwrap().mipmaps);
        assert!(!idx_etc2[6].texture.as_ref().unwrap().mipmaps);

        let decode_at = |idx: &[PackedAssetEntry], src: &BTreeMap<String, PathBuf>, i: usize| {
            let entry = &idx[i];
            assert!(
                entry.pack_path.ends_with(".utex"),
                "case {i} ({}) expected .utex, got {}",
                entry.unity_path,
                entry.pack_path
            );
            unbound_bundle::utex::decode(&fs::read(&src[&entry.pack_path]).unwrap()).unwrap()
        };

        let etc2_splat = decode_at(&idx_etc2, &src_etc2, 0);
        assert_eq!(etc2_splat.format, UtexFormat::Etc2Rgb8);
        verify_full_chain(&etc2_splat, "ETC2 RGB8 TerrainSplat");

        let etc2_alpha = decode_at(&idx_etc2, &src_etc2, 1);
        assert_eq!(etc2_alpha.format, UtexFormat::Etc2Rgba8);
        verify_full_chain(&etc2_alpha, "ETC2 RGBA8 FoliageAlpha");

        let rgba8_normal = decode_at(&idx_etc2, &src_etc2, 2);
        assert_eq!(rgba8_normal.format, UtexFormat::Rgba8);
        verify_full_chain(&rgba8_normal, "RGBA8 TerrainNormalRaw");

        let flip_normal_etc2 = decode_at(&idx_etc2, &src_etc2, 3);
        assert_eq!(flip_normal_etc2.format, UtexFormat::Etc2Rgb8);
        verify_full_chain(&flip_normal_etc2, "Importer-routed ETC2 FlipGreenNormal");
        for lvl in 0..=1usize {
            let rgba = unbound_bundle::utex::decode_to_rgba8(
                flip_normal_etc2.format,
                flip_normal_etc2.mips[lvl].width,
                flip_normal_etc2.mips[lvl].height,
                &flip_normal_etc2.mips[lvl].data,
            )
            .unwrap();
            assert!(
                rgba[1] >= 180,
                "FlipGreenNormal ETC2 mip {lvl} green channel must be flipped from 40 -> ~215 via encode_via_importer, got {}",
                rgba[1]
            );
        }

        // Verify sRGB vs linear mip 1 downsampling difference (linear-light ~188 vs linear ~128).
        let checker_srgb = decode_at(&idx_etc2, &src_etc2, 4);
        verify_full_chain(&checker_srgb, "ETC2 CheckerSrgb");
        let srgb_mip1 = unbound_bundle::utex::decode_to_rgba8(
            checker_srgb.format,
            checker_srgb.mips[1].width,
            checker_srgb.mips[1].height,
            &checker_srgb.mips[1].data,
        )
        .unwrap();
        let checker_lin = decode_at(&idx_etc2, &src_etc2, 5);
        verify_full_chain(&checker_lin, "ETC2 CheckerLinear");
        let lin_mip1 = unbound_bundle::utex::decode_to_rgba8(
            checker_lin.format,
            checker_lin.mips[1].width,
            checker_lin.mips[1].height,
            &checker_lin.mips[1].data,
        )
        .unwrap();
        assert!(
            (180..=196).contains(&srgb_mip1[0]),
            "sRGB checkerboard mip1 should average in linear light (~188), got {}",
            srgb_mip1[0]
        );
        assert!(
            (120..=136).contains(&lin_mip1[0]),
            "linear checkerboard mip1 should average in linear bytes (~128), got {}",
            lin_mip1[0]
        );

        // Control: UI Sprite with enableMipMap: 0 stays single-mip.
        let ui_sprite_etc2 = decode_at(&idx_etc2, &src_etc2, 6);
        assert_eq!(ui_sprite_etc2.format, UtexFormat::Etc2Rgb8);
        assert_eq!(ui_sprite_etc2.mip_count, 1);
        assert_eq!(ui_sprite_etc2.mips.len(), 1);

        // Mipmapped NPOT (48x30, nPOTScale: 0, enableMipMap: 1) MUST NOT be block-compressed.
        let npot_normal_etc2 = decode_at(&idx_etc2, &src_etc2, 7);
        assert_eq!(npot_normal_etc2.format, UtexFormat::Rgba8);
        verify_full_chain(&npot_normal_etc2, "ETC2-pass NPOT Rgba8 NpotMipNormal");
        assert!(
            !idx_etc2[8].pack_path.ends_with(".utex"),
            "NPOT mipmapped PNG must stay uncompressed under ETC2, got {}",
            idx_etc2[8].pack_path
        );
        assert!(idx_etc2[8].texture.as_ref().unwrap().mipmaps);

        // Pass 2: ASTC project default (`03000000`).
        let (idx_astc, src_astc) = run_pass("03000000");
        let astc_splat = decode_at(&idx_astc, &src_astc, 0);
        assert_eq!(astc_splat.format, UtexFormat::Astc6x6);
        verify_full_chain(&astc_splat, "ASTC 6x6 TerrainSplat");

        let astc_alpha = decode_at(&idx_astc, &src_astc, 1);
        assert_eq!(astc_alpha.format, UtexFormat::Astc6x6);
        verify_full_chain(&astc_alpha, "ASTC 6x6 FoliageAlpha");

        let astc_flip_normal = decode_at(&idx_astc, &src_astc, 3);
        assert_eq!(astc_flip_normal.format, UtexFormat::Astc6x6);
        verify_full_chain(&astc_flip_normal, "Importer-routed ASTC FlipGreenNormal");
        for lvl in 0..=1usize {
            let rgba = unbound_bundle::utex::decode_to_rgba8(
                astc_flip_normal.format,
                astc_flip_normal.mips[lvl].width,
                astc_flip_normal.mips[lvl].height,
                &astc_flip_normal.mips[lvl].data,
            )
            .unwrap();
            assert!(
                rgba[1] >= 180,
                "FlipGreenNormal ASTC mip {lvl} green channel must be flipped from 40 -> ~215 via encode_via_importer, got {}",
                rgba[1]
            );
        }

        let ui_sprite_astc = decode_at(&idx_astc, &src_astc, 6);
        assert_eq!(ui_sprite_astc.format, UtexFormat::Astc6x6);
        assert_eq!(ui_sprite_astc.mip_count, 1);

        let npot_normal_astc = decode_at(&idx_astc, &src_astc, 7);
        assert_eq!(npot_normal_astc.format, UtexFormat::Rgba8);
        verify_full_chain(&npot_normal_astc, "ASTC-pass NPOT Rgba8 NpotMipNormal");
        assert!(
            !idx_astc[8].pack_path.ends_with(".utex"),
            "NPOT mipmapped PNG must stay uncompressed under ASTC, got {}",
            idx_astc[8].pack_path
        );
        assert!(idx_astc[8].texture.as_ref().unwrap().mipmaps);

        // Cache invalidation check: v25 key differs from v26 key so stale single-mip entries
        // cannot be reused.
        let key_v25 = android_tex_cache_key(
            25,
            u32::from(UTEX_FORMAT_VERSION),
            unbound_assets::TextureImporter::VERSION,
            unbound_runtime::shader_declarations::ASSET_IMPORTERS_IDENTITY,
            "etc2",
            "png",
            &[1, 0, 0, 0, 0, 0, 1, 1, 1],
            2048,
            "deadbeef",
            fixtures[0].3.as_bytes(),
        );
        let key_v26 = android_tex_cache_key(
            26,
            u32::from(UTEX_FORMAT_VERSION),
            unbound_assets::TextureImporter::VERSION,
            unbound_runtime::shader_declarations::ASSET_IMPORTERS_IDENTITY,
            "etc2",
            "png",
            &[1, 0, 0, 0, 0, 0, 1, 1, 1],
            2048,
            "deadbeef",
            fixtures[0].3.as_bytes(),
        );
        assert_ne!(
            key_v25, key_v26,
            "cache version bump 25 -> 26 must invalidate prior single-mip .utex entries"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stage_project_settings_parses_android_fixed_dpi_and_defaults() {
        let root = std::env::temp_dir().join(format!(
            "unbound_android_fixed_dpi_settings_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let ps = root.join("ProjectSettings");
        fs::create_dir_all(&ps).unwrap();

        // 1) FixedDPI enabled with Android-specific default quality tier factor.
        fs::write(
            ps.join("ProjectSettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  m_ActiveColorSpace: 0\n  resolutionScalingMode: 1\n  targetPixelDensity: 320\n",
        )
        .unwrap();
        fs::write(
            ps.join("QualitySettings.asset"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!47 &1\nQualitySettings:\n  m_CurrentQuality: 0\n  m_QualitySettings:\n  - name: Low\n    resolutionScalingFixedDPIFactor: 0.5\n  - name: Medium\n    resolutionScalingFixedDPIFactor: 0.75\n  - name: High\n    resolutionScalingFixedDPIFactor: 1\n  m_PerPlatformDefaultQuality:\n    Android: 1\n",
        )
        .unwrap();

        let stage_dir = root.join("stage");
        let mut sync = SurgicalSync::open(&stage_dir, ".stage.json").unwrap();
        let mut packed = Vec::new();
        let parsed = stage_project_settings_into_sync(&root, &mut sync, &mut packed).unwrap();
        assert_eq!(parsed.resolution_scaling_mode, 1);
        assert_eq!(parsed.target_pixel_density, 320.0);
        assert_eq!(parsed.resolution_scaling_fixed_dpi_factor, 0.75);

        // 2) Control: missing fields fall back to Unity defaults (Disabled, 30 DPI, 1.0 factor).
        let empty_root = root.join("empty");
        fs::create_dir_all(&empty_root).unwrap();
        let mut sync_empty = SurgicalSync::open(&root.join("stage_empty"), ".stage.json").unwrap();
        let mut packed_empty = Vec::new();
        let defaults =
            stage_project_settings_into_sync(&empty_root, &mut sync_empty, &mut packed_empty)
                .unwrap();
        assert_eq!(defaults.resolution_scaling_mode, 0);
        assert_eq!(defaults.target_pixel_density, 30.0);
        assert_eq!(defaults.resolution_scaling_fixed_dpi_factor, 1.0);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn compress_android_textures_honors_uncompressed_sprite_atlas_and_controls() {
        let root = std::env::temp_dir().join(format!(
            "unbound_android_atlas_uncompressed_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Assets/Sprites/UI")).unwrap();
        fs::create_dir_all(root.join("Assets/Sprites/Late")).unwrap();
        fs::create_dir_all(root.join("Assets/Sprites/Override")).unwrap();
        fs::create_dir_all(root.join("Assets/Sprites/Other")).unwrap();
        fs::create_dir_all(root.join("ProjectSettings")).unwrap();
        fs::create_dir_all(root.join("Packages")).unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.0.71f1\n",
        )
        .unwrap();
        fs::write(
            root.join("ProjectSettings/ProjectSettings.asset"),
            "%YAML 1.1\n--- !u!129 &1\nPlayerSettings:\n  m_BuildTargetGroupLightmapEncodingQuality:\n  - m_BuildTarget: Android\n    m_EncodingQuality: 1\n",
        )
        .unwrap();
        fs::write(
            root.join("Packages/manifest.json"),
            r#"{"dependencies":{}}"#,
        )
        .unwrap();

        let write_folder_meta = |rel: &str, guid: &str| {
            fs::write(
                root.join(format!("{rel}.meta")),
                format!(
                    "fileFormatVersion: 2\nguid: {guid}\nfolderAsset: yes\nDefaultImporter:\n  externalObjects: {{}}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"
                ),
            )
            .unwrap();
        };
        write_folder_meta("Assets/Sprites", "10000000000000000000000000000001");
        write_folder_meta("Assets/Sprites/UI", "20000000000000000000000000000002");
        write_folder_meta("Assets/Sprites/Late", "30000000000000000000000000000003");
        write_folder_meta(
            "Assets/Sprites/Override",
            "40000000000000000000000000000004",
        );
        write_folder_meta("Assets/Sprites/Other", "50000000000000000000000000000005");

        let make_tex = |rel: &str, guid: &str, texture_type: u32| {
            let mut img = image::RgbaImage::new(64, 64);
            for (x, y, p) in img.enumerate_pixels_mut() {
                *p = if ((x as i32 - 32).pow(2) + (y as i32 - 32).pow(2)) < 400 {
                    image::Rgba([255, 210, 40, 255])
                } else {
                    image::Rgba([0, 0, 0, 0])
                };
            }
            img.save(root.join(rel)).unwrap();
            fs::write(
                root.join(format!("{rel}.meta")),
                format!(
                    "fileFormatVersion: 2\nguid: {guid}\nTextureImporter:\n  serializedVersion: 12\n  textureType: {texture_type}\n  mipmaps:\n    sRGBTexture: 1\n    enableMipMap: 0\n  platformSettings:\n  - serializedVersion: 3\n    buildTarget: DefaultTexturePlatform\n    maxTextureSize: 2048\n    textureFormat: -1\n    textureCompression: 1\n    compressionQuality: 50\n    overridden: 0\n"
                ),
            )
            .unwrap();
        };

        make_tex(
            "Assets/Sprites/UI/icon.png",
            "a1000000000000000000000000000001",
            8,
        );
        make_tex(
            "Assets/Sprites/Late/late.png",
            "a2000000000000000000000000000002",
            8,
        );
        make_tex(
            "Assets/Sprites/Override/over.png",
            "a3000000000000000000000000000003",
            8,
        );
        make_tex(
            "Assets/Sprites/Other/other.png",
            "a4000000000000000000000000000004",
            8,
        );
        make_tex(
            "Assets/Sprites/Other/direct.png",
            "a5000000000000000000000000000005",
            8,
        );
        // Non-Sprite (Default, textureType: 0) texture inside the folder-packed UI directory:
        // SpriteAtlas never packs non-Sprite textures, so it must still compress to ETC2 .utex.
        make_tex(
            "Assets/Sprites/UI/albedo_3d.png",
            "a6000000000000000000000000000006",
            0,
        );
        // Sprite packed via a compressed Master atlas + an uncompressed Variant atlas.
        make_tex(
            "Assets/Sprites/Other/variant_sprite.png",
            "a7000000000000000000000000000007",
            8,
        );

        // V1 Master (compressed) + Variant (uncompressed) pair.
        fs::write(
            root.join("Assets/Sprites/Master_Atlas.spriteatlas"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!687078895 &4343727234628468602\nSpriteAtlas:\n  m_Name: Master_Atlas\n  m_EditorData:\n    textureSettings:\n      sRGB: 1\n      textureCompression: 1\n    platformSettings: []\n    bindAsDefault: 1\n    isAtlasV2: 0\n    packables:\n    - {fileID: 2800000, guid: a7000000000000000000000000000007, type: 3}\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Sprites/Master_Atlas.spriteatlas.meta"),
            "fileFormatVersion: 2\nguid: b5000000000000000000000000000005\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Sprites/Variant_Atlas.spriteatlas"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!687078895 &4343727234628468602\nSpriteAtlas:\n  m_Name: Variant_Atlas\n  m_IsVariant: 1\n  m_MasterAtlas: {fileID: 4343727234628468602, guid: b5000000000000000000000000000005, type: 2}\n  m_EditorData:\n    textureSettings:\n      sRGB: 1\n      textureCompression: 0\n    platformSettings: []\n    bindAsDefault: 1\n    isAtlasV2: 0\n    packables: []\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Sprites/Variant_Atlas.spriteatlas.meta"),
            "fileFormatVersion: 2\nguid: b6000000000000000000000000000006\n",
        )
        .unwrap();

        // V1 build-included uncompressed atlas packing folder UI + direct texture direct.png.
        fs::write(
            root.join("Assets/Sprites/UI_Atlas.spriteatlas"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!687078895 &4343727234628468602\nSpriteAtlas:\n  m_Name: UI_Atlas\n  m_EditorData:\n    textureSettings:\n      sRGB: 1\n      textureCompression: 0\n    platformSettings: []\n    bindAsDefault: 1\n    isAtlasV2: 0\n    packables:\n    - {fileID: 102900000, guid: 20000000000000000000000000000002, type: 3}\n    - {fileID: 2800000, guid: a5000000000000000000000000000005, type: 3}\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Sprites/UI_Atlas.spriteatlas.meta"),
            "fileFormatVersion: 2\nguid: b1000000000000000000000000000001\n",
        )
        .unwrap();

        // Control 1: bindAsDefault: 0 (not included in build) -> Late/late.png still compresses.
        fs::write(
            root.join("Assets/Sprites/Late_Atlas.spriteatlas"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!687078895 &4343727234628468602\nSpriteAtlas:\n  m_Name: Late_Atlas\n  m_EditorData:\n    textureSettings:\n      sRGB: 1\n      textureCompression: 0\n    platformSettings: []\n    bindAsDefault: 0\n    isAtlasV2: 0\n    packables:\n    - {fileID: 102900000, guid: 30000000000000000000000000000003, type: 3}\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Sprites/Late_Atlas.spriteatlas.meta"),
            "fileFormatVersion: 2\nguid: b2000000000000000000000000000002\n",
        )
        .unwrap();

        // Control 2: default uncompressed, but explicit Android override enables compression -> compresses.
        fs::write(
            root.join("Assets/Sprites/Override_Atlas.spriteatlas"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!687078895 &4343727234628468602\nSpriteAtlas:\n  m_Name: Override_Atlas\n  m_EditorData:\n    textureSettings:\n      sRGB: 1\n      textureCompression: 0\n    platformSettings:\n    - m_BuildTarget: Android\n      m_MaxTextureSize: 2048\n      m_TextureFormat: -1\n      m_TextureCompression: 1\n      m_CompressionQuality: 50\n      m_Overridden: 1\n    bindAsDefault: 1\n    isAtlasV2: 0\n    packables:\n    - {fileID: 102900000, guid: 40000000000000000000000000000004, type: 3}\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Sprites/Override_Atlas.spriteatlas.meta"),
            "fileFormatVersion: 2\nguid: b3000000000000000000000000000003\n",
        )
        .unwrap();

        let run_with_packer_mode = |packer_mode: i64| -> Vec<PackedAssetEntry> {
            fs::write(
                root.join("ProjectSettings/EditorSettings.asset"),
                format!(
                    "%YAML 1.1\n--- !u!159 &1\nEditorSettings:\n  m_SpritePackerMode: {packer_mode}\n"
                ),
            )
            .unwrap();
            let project = Project::open_with_options(
                &root,
                &unbound_project::OpenOptions {
                    allow_unreplaced_unity: true,
                    ..Default::default()
                },
            )
            .unwrap();
            let items = [
                (
                    "a1000000000000000000000000000001",
                    "Assets/Sprites/UI/icon.png",
                ),
                (
                    "a2000000000000000000000000000002",
                    "Assets/Sprites/Late/late.png",
                ),
                (
                    "a3000000000000000000000000000003",
                    "Assets/Sprites/Override/over.png",
                ),
                (
                    "a4000000000000000000000000000004",
                    "Assets/Sprites/Other/other.png",
                ),
                (
                    "a5000000000000000000000000000005",
                    "Assets/Sprites/Other/direct.png",
                ),
                (
                    "a6000000000000000000000000000006",
                    "Assets/Sprites/UI/albedo_3d.png",
                ),
                (
                    "a7000000000000000000000000000007",
                    "Assets/Sprites/Other/variant_sprite.png",
                ),
            ];
            let mut packed_assets: Vec<String> =
                items.iter().map(|(_, p)| format!("assets/{p}")).collect();
            let mut asset_index: Vec<PackedAssetEntry> = items
                .iter()
                .map(|(g, p)| PackedAssetEntry {
                    guid: (*g).into(),
                    unity_path: (*p).into(),
                    pack_path: format!("assets/{p}"),
                    kind: "texture".into(),
                    main_file_id: 2800000,
                    main_name: None,
                    shader_name: None,
                    texture: Some(PackedTextureMeta {
                        srgb: true,
                        filter_mode: 1,
                        wrap_u: 1,
                        wrap_v: 1,
                        wrap_w: 1,
                        aniso_level: 1,
                        readable: false,
                        alpha_is_transparency: true,
                        is_cubemap: false,
                        mipmaps: false,
                        usage_mode: 0,
                        ignore_mipmap_limit: false,
                        sprites: Vec::new(),
                        secondary_textures: Vec::new(),
                    }),
                    audio: None,
                })
                .collect();
            let mut staged = BTreeMap::new();
            compress_android_textures_incremental(
                &project,
                &mut packed_assets,
                &mut asset_index,
                &mut staged,
                AndroidTextureCompression::Etc2,
            )
            .unwrap();
            asset_index
        };

        // Mode 3 (BuildTimeOnlyAtlas): UI/icon.png & Other/direct.png stay uncompressed (no .utex);
        // Late/late.png (bindAsDefault=0), Override/over.png (Android override=1), and Other/other.png compress to ETC2 .utex.
        let v1_index = run_with_packer_mode(3);
        assert!(
            !v1_index[0].pack_path.ends_with(".utex"),
            "folder-packed uncompressed UI sprite must not be ETC2-compressed: {}",
            v1_index[0].pack_path
        );
        assert!(
            !v1_index[4].pack_path.ends_with(".utex"),
            "directly packed uncompressed sprite must not be ETC2-compressed: {}",
            v1_index[4].pack_path
        );
        assert!(
            v1_index[1].pack_path.ends_with(".utex"),
            "bindAsDefault: 0 atlas must not disable ETC2 compression"
        );
        assert!(
            v1_index[2].pack_path.ends_with(".utex"),
            "Android platform override with textureCompression: 1 must still compress"
        );
        assert!(
            v1_index[3].pack_path.ends_with(".utex"),
            "unpacked sprite must still compress to ETC2 .utex"
        );
        assert!(
            v1_index[5].pack_path.ends_with(".utex"),
            "non-Sprite (textureType: 0) texture inside folder-packed UI atlas directory must still compress to ETC2 .utex: {}",
            v1_index[5].pack_path
        );
        assert!(
            !v1_index[6].pack_path.ends_with(".utex"),
            "Sprite packed via uncompressed Variant -> Master atlas must stay uncompressed: {}",
            v1_index[6].pack_path
        );

        // Control 3: Mode 0 (Disabled) ignores all atlases -> UI/icon.png compresses to ETC2 .utex.
        let disabled_index = run_with_packer_mode(0);
        assert!(
            disabled_index[0].pack_path.ends_with(".utex"),
            "disabled sprite packer mode must ignore SpriteAtlas uncompressed setting"
        );

        // Control 4: Sprite Atlas V2 (.spriteatlasv2 + .meta) under mode 6 (SpriteAtlasV2Build).
        fs::write(
            root.join("Assets/Sprites/Other_V2.spriteatlasv2"),
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!612988286 &1\nSpriteAtlasAsset:\n  m_IsVariant: 0\n  m_ImporterData:\n    packables:\n    - {fileID: 2800000, guid: a4000000000000000000000000000004, type: 3}\n",
        )
        .unwrap();
        fs::write(
            root.join("Assets/Sprites/Other_V2.spriteatlasv2.meta"),
            "fileFormatVersion: 2\nguid: b4000000000000000000000000000004\nSpriteAtlasImporter:\n  textureSettings:\n    sRGB: 1\n    textureCompression: 0\n  platformSettings: []\n  bindAsDefault: 1\n",
        )
        .unwrap();
        let v2_index = run_with_packer_mode(6);
        assert!(
            !v2_index[3].pack_path.ends_with(".utex"),
            "V2 build-included uncompressed atlas must keep packed sprite uncompressed: {}",
            v2_index[3].pack_path
        );

        let _ = fs::remove_dir_all(&root);
    }
}
