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
mod il_cache;
mod textures;

pub use textures::{
    AndroidTextureCompression, compress_android_textures_incremental, parse_packed_texture_meta,
};

use il_cache::ensure_cached_android_il_dotnet_dlls;
pub use il_cache::{AndroidIlDotnetCachePlan, plan_android_il_dotnet_cache_entries};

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
}
