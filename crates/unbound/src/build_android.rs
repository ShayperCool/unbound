//! `unbound build android`: standalone Android `.apk` / `.aab` build pipeline.
//!
//! Discovers Android SDK/NDK/JDK (environment variables, default SDK path, or Unity Hub's
//! `PlaybackEngines/AndroidPlayer/`), compiles the project's Android player scripts, packs
//! reachable scenes and assets (skipping `.meta` and `Editor/` files), merges
//! `Assets/Plugins/Android/` (`.so`, `.jar`, `.aar`, `.java`, `AndroidManifest.xml`, Gradle
//! templates), cross-compiles `crates/unbound-android` into `lib/<abi>/libunbound.so`, compiles
//! the `com.unity3d.player.{UnityPlayer,UnityPlayerActivity}` compatibility shim into
//! `classes.dex`, and packages, aligns, signs, and verifies the resulting `.apk`.
use anyhow::{Context, Result, anyhow, bail};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;
use unbound_compat::CompileMode;
use unbound_project::Project;
use unbound_yaml::{Guid, Value};
use walkdir::WalkDir;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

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
    pub keystore: Option<PathBuf>,
    pub keystore_pass: Option<String>,
    pub key_alias: Option<String>,
    pub key_pass: Option<String>,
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
            Self::Arm64V8a => "linux-bionic-arm64",
            Self::X86_64 => "linux-bionic-x64",
            Self::ArmeabiV7a => "linux-bionic-arm",
        }
    }
}

/// Discovered Android SDK, NDK, Build-Tools, Platform, and JDK paths.
#[derive(Debug, Clone)]
pub struct AndroidToolchain {
    pub sdk_root: PathBuf,
    pub ndk_root: PathBuf,
    pub ndk_llvm_bin: PathBuf,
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
    pub bundletool_jar: Option<PathBuf>,
    #[allow(dead_code)]
    pub gradle: Option<PathBuf>,
}

impl AndroidToolchain {
    pub fn discover(requested_target_sdk: Option<u32>, min_sdk: u32) -> Result<Self> {
        let sdk_root = find_android_sdk().ok_or_else(|| {
            anyhow!(
                "Android SDK not found. Set ANDROID_HOME or install Android SDK in \
                 ~/Library/Android/sdk (macOS), ~/Android/Sdk (Linux), or Unity Hub Android Build Support."
            )
        })?;
        let ndk_root = find_android_ndk(&sdk_root).ok_or_else(|| {
            anyhow!(
                "Android NDK not found. Set ANDROID_NDK_HOME or install NDK under {}/ndk or Unity Hub Android Build Support.",
                sdk_root.display()
            )
        })?;
        let ndk_llvm_bin = find_ndk_llvm_bin(&ndk_root).ok_or_else(|| {
            anyhow!(
                "Android NDK LLVM prebuilt toolchain not found under {}",
                ndk_root.display()
            )
        })?;
        let build_tools = find_latest_build_tools(&sdk_root).ok_or_else(|| {
            anyhow!(
                "Android SDK build-tools (aapt2/d8/zipalign/apksigner) not found under {}/build-tools",
                sdk_root.display()
            )
        })?;
        let (target_sdk, android_jar) =
            find_android_platform(&sdk_root, requested_target_sdk, min_sdk)?;
        let (java_home, java, javac, keytool) = find_jdk()?;
        let bundletool_jar = find_bundletool();
        let gradle = find_gradle();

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

    pub fn clang_for(&self, abi: AndroidAbi, min_sdk: u32) -> Result<PathBuf> {
        // NDK r27+/r28+ ships API wrappers from 21..35; pick requested min_sdk or nearest higher.
        for api in min_sdk..=36 {
            let candidate = self
                .ndk_llvm_bin
                .join(format!("{}{}-clang", abi.clang_prefix(), api));
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
        bail!(
            "NDK clang for {} (API >= {}) not found in {}",
            abi.android_name(),
            min_sdk,
            self.ndk_llvm_bin.display()
        )
    }

    pub fn clangxx_for(&self, abi: AndroidAbi, min_sdk: u32) -> Result<PathBuf> {
        let clang = self.clang_for(abi, min_sdk)?;
        Ok(PathBuf::from(format!("{}++", clang.display())))
    }

    pub fn ar(&self) -> PathBuf {
        self.ndk_llvm_bin.join(exe("llvm-ar"))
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

fn unity_android_player_roots() -> Vec<PathBuf> {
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
            let player = ver.join("PlaybackEngines/AndroidPlayer");
            if player.is_dir() {
                roots.push(player);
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

fn find_android_sdk() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    for var in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(p) = std::env::var_os(var) {
            candidates.push(PathBuf::from(p));
        }
    }
    if let Some(home) = home_dir() {
        candidates.push(home.join("Library/Android/sdk"));
        candidates.push(home.join("Android/Sdk"));
    }
    for player in unity_android_player_roots() {
        candidates.push(player.join("SDK"));
    }
    candidates
        .into_iter()
        .find(|p| p.join("platforms").is_dir() && p.join("build-tools").is_dir())
}

fn find_android_ndk(sdk_root: &Path) -> Option<PathBuf> {
    for var in ["ANDROID_NDK_HOME", "ANDROID_NDK_ROOT", "NDK_HOME"] {
        if let Some(p) = std::env::var_os(var) {
            let path = PathBuf::from(p);
            if path.join("toolchains/llvm/prebuilt").is_dir() {
                return Some(path);
            }
        }
    }
    // Check `<sdk>/ndk/<highest>`
    let ndk_dir = sdk_root.join("ndk");
    if let Ok(entries) = fs::read_dir(&ndk_dir) {
        let mut versions: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.join("toolchains/llvm/prebuilt").is_dir())
            .collect();
        versions.sort_by(|a, b| compare_version_dir_names(a, b));
        if let Some(latest) = versions.pop() {
            return Some(latest);
        }
    }
    for player in unity_android_player_roots() {
        let ndk = player.join("NDK");
        if ndk.join("toolchains/llvm/prebuilt").is_dir() {
            return Some(ndk);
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

fn find_jdk() -> Result<(Option<PathBuf>, PathBuf, PathBuf, PathBuf)> {
    let mut homes = Vec::new();
    if let Some(h) = std::env::var_os("JAVA_HOME") {
        homes.push(PathBuf::from(h));
    }
    for player in unity_android_player_roots() {
        homes.push(player.join("OpenJDK"));
    }
    for home in homes {
        let java = home.join("bin").join(exe("java"));
        let javac = home.join("bin").join(exe("javac"));
        let keytool = home.join("bin").join(exe("keytool"));
        if java.is_file() && javac.is_file() && keytool.is_file() {
            return Ok((Some(home), java, javac, keytool));
        }
    }
    let java = which_in_path(&exe("java"))
        .ok_or_else(|| anyhow!("JDK not found (set JAVA_HOME or install OpenJDK 17+)"))?;
    let javac = which_in_path(&exe("javac"))
        .ok_or_else(|| anyhow!("javac not found (install a full JDK, not only a JRE)"))?;
    let keytool = which_in_path(&exe("keytool"))
        .ok_or_else(|| anyhow!("keytool not found (install a full JDK)"))?;
    Ok((None, java, javac, keytool))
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
    if let Some(h) = std::env::var_os("GRADLE_HOME") {
        let g = PathBuf::from(h).join("bin").join(bat_or_plain("gradle"));
        if g.is_file() {
            return Some(g);
        }
    }
    if let Some(g) = which_in_path(&bat_or_plain("gradle")) {
        return Some(g);
    }
    for player in unity_android_player_roots() {
        let g = player.join("Tools/gradle/bin").join(bat_or_plain("gradle"));
        if g.is_file() {
            return Some(g);
        }
    }
    None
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
    package_name: String,
    version_name: String,
    version_code: i32,
    unity_version: String,
    graphics_apis: Vec<String>,
    clear_color: [f32; 4],
    scenes: Vec<PackedScene>,
    managed_assemblies: Vec<String>,
    managed_facades: Vec<String>,
    game_assemblies: Vec<PackedAssembly>,
    native_plugins: Vec<String>,
    assets: Vec<String>,
}

#[derive(Debug, Serialize)]
struct PackedScene {
    build_index: usize,
    unity_path: String,
    pack_path: String,
}

#[derive(Debug, Serialize)]
struct PackedAssembly {
    name: String,
    pack_path: String,
    scripts: Vec<PackedScript>,
}

#[derive(Debug, Serialize)]
struct PackedScript {
    file_name: String,
    class_name: Option<String>,
    guid: String,
    namespace: Option<String>,
}

/// Collected Android plugin artifacts from `Assets/Plugins/Android/` and compatible `.meta` files.
#[derive(Debug, Default)]
struct AndroidPlugins {
    /// ABI name -> list of native `.so` files.
    native_libs: BTreeMap<String, Vec<PathBuf>>,
    /// `.jar` files (direct and extracted from `.aar`).
    jars: Vec<PathBuf>,
    /// `.java` sources to compile alongside the `UnityPlayer` shim.
    java_sources: Vec<PathBuf>,
    /// Extracted `.aar` resource directories to compile with `aapt2`.
    res_dirs: Vec<PathBuf>,
    /// Extracted `.aar` asset directories to merge into APK `assets/`.
    asset_dirs: Vec<PathBuf>,
    /// Custom `AndroidManifest.xml` files (project override + `.aar` manifests).
    manifests: Vec<PathBuf>,
    /// Optional Gradle templates (`mainTemplate.gradle`, `gradleTemplate.properties`, `proguard-user.txt`).
    main_template_gradle: Option<PathBuf>,
    gradle_template_properties: Option<PathBuf>,
    proguard_user: Option<PathBuf>,
}

/// Entry point for `unbound build android`.
pub fn build_android(args: &AndroidBuildArgs) -> Result<()> {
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

    let is_aab = args
        .out
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("aab"));

    let project = Project::open(&args.project)
        .with_context(|| format!("opening Unity project at {}", args.project.display()))?;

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
        "Android toolchain:\n  SDK:         {}\n  NDK:         {}\n  Build-Tools: {}\n  Platform:    android-{}\n  JDK:         {}",
        toolchain.sdk_root.display(),
        toolchain.ndk_root.display(),
        toolchain.build_tools.display(),
        toolchain.target_sdk,
        toolchain.javac.display(),
    );

    // Stage all build intermediates under LibraryUnbound/android-build/ (never touching Assets/).
    let stage = project.unbound_dir().join("android-build");
    if stage.exists() {
        fs::remove_dir_all(&stage)?;
    }
    fs::create_dir_all(&stage)?;
    let assets_stage = stage.join("assets");
    let unbound_assets = assets_stage.join("unbound");
    let lib_stage = stage.join("lib");
    fs::create_dir_all(&unbound_assets)?;
    fs::create_dir_all(&lib_stage)?;

    // 1. Cross-compile libunbound.so and publish trimmed .NET 10 Android runtime for each ABI.
    let workspace_root = find_workspace_root()?;
    let mut native_sizes: BTreeMap<String, u64> = BTreeMap::new();
    let mut managed_runtime_dlls: Vec<String> = Vec::new();
    for (idx, &abi) in abis.iter().enumerate() {
        let so_path =
            build_unbound_android_so(&workspace_root, &toolchain, abi, min_sdk, args.release)?;
        let abi_dir = lib_stage.join(abi.android_name());
        fs::create_dir_all(&abi_dir)?;
        let dest = abi_dir.join("libunbound.so");
        fs::copy(&so_path, &dest)
            .with_context(|| format!("copying {} -> {}", so_path.display(), dest.display()))?;
        let raw_bytes = fs::metadata(&dest)?.len();
        native_sizes.insert(abi.android_name().to_string(), raw_bytes);

        let dlls = publish_android_managed_runtime(
            &workspace_root,
            abi,
            &abi_dir,
            &unbound_assets.join("managed"),
            idx == 0,
        )?;
        if idx == 0 {
            managed_runtime_dlls = dlls;
        }
    }

    // 2. Compile managed game scripts for Android (Player mode, UNITY_ANDROID, !UNITY_EDITOR)
    //    and pack UnityEngine module facades.
    let (game_assemblies, managed_facades) = if args.skip_scripts {
        (Vec::new(), Vec::new())
    } else {
        compile_android_scripts_and_facades(
            &project,
            &unbound_assets.join("game"),
            &unbound_assets.join("facades"),
        )?
    };

    // 3. Collect Assets/Plugins/Android/ (.so, .jar, .aar, .java, AndroidManifest.xml, templates).
    let aar_extract_root = stage.join("aar-extracted");
    let plugins = collect_android_plugins(&project, &abis, &aar_extract_root)?;
    let mut plugin_so_names = BTreeSet::new();
    for (abi_name, libs) in &plugins.native_libs {
        let abi_dir = lib_stage.join(abi_name);
        fs::create_dir_all(&abi_dir)?;
        for lib in libs {
            if let Some(fname) = lib.file_name() {
                fs::copy(lib, abi_dir.join(fname))?;
                plugin_so_names.insert(fname.to_string_lossy().into_owned());
            }
        }
    }
    for asset_dir in &plugins.asset_dirs {
        copy_dir_recursive(asset_dir, &assets_stage)?;
    }

    // 4. Pack reachable build scenes + assets (never copying .meta or Editor/).
    let (packed_scenes, packed_assets, clear_color) =
        pack_reachable_scenes_and_assets(&project, &unbound_assets)?;

    let graphics_apis = resolve_android_graphics_apis(settings);
    let build_id = format!(
        "{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    );
    let manifest = PackManifest {
        format_version: 2,
        build_id,
        product_name: product_name.clone(),
        company_name: company_name.clone(),
        package_name: package_name.clone(),
        version_name: version_name.clone(),
        version_code,
        unity_version: project.version.to_string(),
        graphics_apis,
        clear_color,
        scenes: packed_scenes,
        managed_assemblies: managed_runtime_dlls,
        managed_facades,
        game_assemblies,
        native_plugins: plugin_so_names.into_iter().collect(),
        assets: packed_assets,
    };
    fs::write(
        unbound_assets.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;

    // 5. Generate & merge AndroidManifest.xml + resources.
    let screen_orientation = android_screen_orientation(settings.default_orientation);
    let merged_manifest = generate_merged_manifest(
        &package_name,
        &version_name,
        version_code,
        min_sdk,
        toolchain.target_sdk,
        screen_orientation,
        settings.android_is_game,
        &plugins.manifests,
    )?;
    let manifest_path = stage.join("AndroidManifest.xml");
    fs::write(&manifest_path, &merged_manifest)?;

    let res_stage = stage.join("res");
    fs::create_dir_all(res_stage.join("values"))?;
    fs::write(
        res_stage.join("values/strings.xml"),
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<resources>\n    <string name=\"app_name\">{}</string>\n</resources>\n",
            xml_escape(&product_name)
        ),
    )?;

    // 6. Compile UnityPlayer / UnityPlayerActivity Java shim + plugin .java/.jar/.aar -> classes.dex.
    let java_stage = stage.join("java");
    write_unity_player_java_shim(&java_stage)?;
    for src in &plugins.java_sources {
        let rel = src
            .file_name()
            .ok_or_else(|| anyhow!("invalid java plugin path {}", src.display()))?;
        fs::copy(src, java_stage.join(rel))?;
    }
    let dex_dir = stage.join("dex");
    compile_java_and_dex(&toolchain, &java_stage, &plugins.jars, min_sdk, &dex_dir)?;

    // Optional Gradle project export (`--export-gradle`).
    if let Some(gradle_out) = &args.export_gradle {
        export_gradle_project(
            gradle_out,
            &package_name,
            &product_name,
            &version_name,
            version_code,
            min_sdk,
            toolchain.target_sdk,
            &manifest_path,
            &res_stage,
            &java_stage,
            &lib_stage,
            &assets_stage,
            &plugins,
        )?;
        println!("Exported Gradle project to {}", gradle_out.display());
    }

    if is_aab {
        build_aab_guidance(&toolchain, &args.out)?;
    }

    // 7. Compile resources with aapt2, assemble APK, zipalign, sign, and verify.
    let base_apk = stage.join("base.apk");
    compile_and_link_resources(
        &toolchain,
        &manifest_path,
        &res_stage,
        &plugins.res_dirs,
        &stage.join("compiled-res"),
        &base_apk,
    )?;

    let unaligned_apk = stage.join("unaligned.apk");
    package_apk(
        &base_apk,
        &dex_dir,
        &lib_stage,
        &assets_stage,
        &unaligned_apk,
    )?;

    let aligned_apk = stage.join("aligned.apk");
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

    let (keystore, ks_pass, key_alias, key_pass) = resolve_signing_config(&toolchain, args)?;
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

    print_size_report(&args.out, &native_sizes, started.elapsed())?;
    Ok(())
}

fn build_aab_guidance(toolchain: &AndroidToolchain, out: &Path) -> Result<()> {
    let bt = toolchain
        .bundletool_jar
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "not found".into());
    bail!(
        "direct .aab output ({}) requires Gradle or bundletool proto packaging (bundletool: {bt}). \
         Pass `--export-gradle <dir>` and run `gradle bundleRelease`, or output an `.apk` directly.",
        out.display()
    );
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

fn build_unbound_android_so(
    workspace_root: &Path,
    toolchain: &AndroidToolchain,
    abi: AndroidAbi,
    min_sdk: u32,
    release: bool,
) -> Result<PathBuf> {
    let clang = toolchain.clang_for(abi, min_sdk)?;
    let clangxx = toolchain.clangxx_for(abi, min_sdk)?;
    let ar = toolchain.ar();
    let profile = if release { "android-release" } else { "dev" };
    let profile_dir = if release { "android-release" } else { "debug" };

    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let cache = std::env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .or_else(|| home_dir().map(|h| h.join(".cache")))
                .unwrap_or_else(|| workspace_root.join("target"));
            cache.join("unbound/builds/android-target")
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

/// Native libraries from the .NET 10 `linux-bionic-*` runtime pack that are NOT needed when
/// `libunbound.so` hosts `libcoreclr.so` directly via `coreclr_initialize` (omitting them saves
/// ~615 KB compressed in every APK).
const SKIPPED_DOTNET_NATIVE_LIBS: &[&str] = &["libhostfxr.so", "libhostpolicy.so"];

/// Publishes `managed/Unbound.AndroidHost` for `abi`'s .NET `linux-bionic-*` RID with ILLink
/// trimming, copies the native runtime `.so`s into `abi_lib_dir`, and (when `copy_managed_dlls`
/// is true) copies the trimmed BCL + `UnityEngine.CoreModule.dll` + `Unbound.AndroidHost.dll`
/// into `managed_out_dir`.
fn publish_android_managed_runtime(
    workspace_root: &Path,
    abi: AndroidAbi,
    abi_lib_dir: &Path,
    managed_out_dir: &Path,
    copy_managed_dlls: bool,
) -> Result<Vec<String>> {
    let csproj = workspace_root.join("managed/Unbound.AndroidHost/Unbound.AndroidHost.csproj");
    if !csproj.is_file() {
        bail!(
            "Unbound.AndroidHost project not found at {}",
            csproj.display()
        );
    }

    let rid = abi.dotnet_rid();
    let cache_root = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".cache")))
        .unwrap_or_else(|| workspace_root.join("target"));
    let publish_dir = cache_root.join("unbound/android-runtime").join(rid);
    if publish_dir.exists() {
        fs::remove_dir_all(&publish_dir)?;
    }
    fs::create_dir_all(&publish_dir)?;

    let dotnet = unbound_host::dotnet_sdk_root()
        .map(|root| root.join(exe("dotnet")))
        .unwrap_or_else(|_| PathBuf::from(exe("dotnet")));

    println!("Publishing trimmed .NET 10 Android runtime ({rid})...");
    let mut cmd = Command::new(&dotnet);
    cmd.current_dir(workspace_root).args([
        "publish",
        &csproj.to_string_lossy(),
        "-c",
        "Release",
        "-r",
        rid,
        "--self-contained",
        "true",
        "-p:UnboundNoStubs=true",
        "-o",
        &publish_dir.to_string_lossy(),
        "--nologo",
        "-v",
        "minimal",
    ]);
    run_checked(&mut cmd, "dotnet publish Unbound.AndroidHost")?;

    let mut packed_dlls = Vec::new();
    if copy_managed_dlls {
        fs::create_dir_all(managed_out_dir)?;
    }

    for entry in fs::read_dir(&publish_dir)? {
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
            fs::copy(&path, abi_lib_dir.join(name))?;
        } else if copy_managed_dlls && name.ends_with(".dll") {
            fs::copy(&path, managed_out_dir.join(name))?;
            packed_dlls.push(format!("managed/{name}"));
        }
    }

    if !abi_lib_dir.join("libcoreclr.so").is_file() {
        bail!(
            "dotnet publish for {rid} did not produce libcoreclr.so in {}",
            publish_dir.display()
        );
    }

    packed_dlls.sort();
    Ok(packed_dlls)
}

fn compile_android_scripts_and_facades(
    project: &Project,
    game_out_dir: &Path,
    facades_out_dir: &Path,
) -> Result<(Vec<PackedAssembly>, Vec<String>)> {
    let plugins = unbound_runtime::prepare_plugins(project);
    let graph = project.script_graph_with_plugins(CompileMode::Player, "Android", &plugins)?;
    let runtime = unbound_host::ManagedRuntime::start()?;

    // Ensure UnityEngine module facades exist and pack all non-Editor UnityEngine*.dll facades.
    let mut packed_facades = Vec::new();
    if let Ok(facades) = unbound_runtime::config::ensure_facades(project, &runtime) {
        fs::create_dir_all(facades_out_dir)?;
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
                fs::copy(&p, facades_out_dir.join(name))?;
                packed_facades.push(format!("facades/{name}"));
            }
        }
        packed_facades.sort();
    }

    let mut packed_assemblies = Vec::new();
    if !graph.assemblies.is_empty() {
        let request = project.compile_request(
            &graph,
            CompileMode::Player,
            false,
            unbound_project::CodeOptimization::Release,
        );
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

            fs::create_dir_all(game_out_dir)?;
            for asm in &response.assemblies {
                if let Some(dll) = &asm.dll
                    && dll.is_file()
                {
                    let file_name = if asm.name.ends_with(".dll") {
                        asm.name.clone()
                    } else {
                        format!("{}.dll", asm.name)
                    };
                    fs::copy(dll, game_out_dir.join(&file_name))?;
                    let mut scripts = Vec::new();
                    if let Some(graph_asm) = graph.assemblies.iter().find(|a| a.name == asm.name) {
                        for src in &graph_asm.sources {
                            let Some(stem) = src.file.file_stem().and_then(|s| s.to_str()) else {
                                continue;
                            };
                            let meta_path = PathBuf::from(format!("{}.meta", src.file.display()));
                            let Some(guid) = fs::read_to_string(&meta_path)
                                .ok()
                                .and_then(|t| parse_meta_guid(&t))
                            else {
                                continue;
                            };
                            let class = fs::read_to_string(&src.file).ok().and_then(|text| {
                                unbound_project::script_class::script_class(&text, stem)
                            });
                            let (namespace, class_name) = match class {
                                Some((ns, name)) => (Some(ns), name),
                                None => (None, stem.to_string()),
                            };
                            scripts.push(PackedScript {
                                file_name: stem.to_string(),
                                class_name: Some(class_name),
                                guid: guid.to_string(),
                                namespace,
                            });
                        }
                    }
                    packed_assemblies.push(PackedAssembly {
                        name: asm.name.clone(),
                        pack_path: format!("game/{file_name}"),
                        scripts,
                    });
                }
            }
        }
    }

    // Also copy Android-compatible precompiled managed plugin DLLs.
    for plugin in &plugins {
        if plugin.compatible_with("Android")
            && plugin
                .file
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("dll"))
            && let Some(name) = plugin.file.file_name()
        {
            fs::create_dir_all(game_out_dir)?;
            let name_str = name.to_string_lossy().into_owned();
            fs::copy(&plugin.file, game_out_dir.join(&name_str))?;
            let asm_name = name_str.trim_end_matches(".dll").to_string();
            if !packed_assemblies.iter().any(|a| a.name == asm_name) {
                packed_assemblies.push(PackedAssembly {
                    name: asm_name,
                    pack_path: format!("game/{name_str}"),
                    scripts: Vec::new(),
                });
            }
        }
    }

    Ok((packed_assemblies, packed_facades))
}

fn collect_android_plugins(
    project: &Project,
    abis: &[AndroidAbi],
    aar_extract_root: &Path,
) -> Result<AndroidPlugins> {
    let mut out = AndroidPlugins::default();
    let wanted_abis: BTreeSet<&str> = abis.iter().map(|a| a.android_name()).collect();
    let android_dir = project.root.join("Assets/Plugins/Android");
    if !android_dir.is_dir() {
        return Ok(out);
    }

    let mut aar_index = 0usize;
    for entry in WalkDir::new(&android_dir)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if file_name.ends_with(".meta") || file_name.starts_with('.') {
            continue;
        }
        let rel = path
            .strip_prefix(&project.root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        if let Some(plugin) = unbound_project::plugins::native_plugin(path, &rel)
            && !plugin.compatible_with("Android")
        {
            continue;
        }

        match file_name {
            "AndroidManifest.xml" => out.manifests.push(path.to_path_buf()),
            "mainTemplate.gradle" => out.main_template_gradle = Some(path.to_path_buf()),
            "gradleTemplate.properties" => {
                out.gradle_template_properties = Some(path.to_path_buf());
            }
            "proguard-user.txt" => out.proguard_user = Some(path.to_path_buf()),
            _ => match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
                "so" => {
                    let abi = detect_so_abi(path).unwrap_or("arm64-v8a");
                    if wanted_abis.contains(abi) {
                        out.native_libs
                            .entry(abi.to_string())
                            .or_default()
                            .push(path.to_path_buf());
                    }
                }
                "jar" => out.jars.push(path.to_path_buf()),
                "java" => out.java_sources.push(path.to_path_buf()),
                "aar" => {
                    let dir = aar_extract_root.join(format!("aar_{aar_index}"));
                    aar_index += 1;
                    extract_aar(path, &dir, &wanted_abis, &mut out)?;
                }
                _ => {}
            },
        }
    }
    Ok(out)
}

fn detect_so_abi(path: &Path) -> Option<&'static str> {
    for component in path.components() {
        let s = component.as_os_str().to_str()?;
        match s {
            "arm64-v8a" | "ARM64" => return Some("arm64-v8a"),
            "armeabi-v7a" | "ARMv7" => return Some("armeabi-v7a"),
            "x86_64" => return Some("x86_64"),
            _ => {}
        }
    }
    None
}

fn extract_aar(
    aar_path: &Path,
    dest: &Path,
    wanted_abis: &BTreeSet<&str>,
    out: &mut AndroidPlugins,
) -> Result<()> {
    fs::create_dir_all(dest)?;
    let file = File::open(aar_path).with_context(|| format!("opening {}", aar_path.display()))?;
    let mut archive = ZipArchive::new(file)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let Some(rel) = entry.enclosed_name() else {
            continue;
        };
        let target = dest.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out_file = File::create(&target)?;
        std::io::copy(&mut entry, &mut out_file)?;
    }

    let classes_jar = dest.join("classes.jar");
    if classes_jar.is_file() {
        out.jars.push(classes_jar);
    }
    let libs_dir = dest.join("libs");
    if libs_dir.is_dir() {
        for entry in WalkDir::new(&libs_dir).into_iter().filter_map(|e| e.ok()) {
            if entry.file_type().is_file()
                && entry.path().extension().and_then(|e| e.to_str()) == Some("jar")
            {
                out.jars.push(entry.path().to_path_buf());
            }
        }
    }
    let jni_dir = dest.join("jni");
    if jni_dir.is_dir() {
        for &abi in wanted_abis {
            let abi_dir = jni_dir.join(abi);
            if abi_dir.is_dir() {
                for entry in WalkDir::new(&abi_dir).into_iter().filter_map(|e| e.ok()) {
                    if entry.file_type().is_file()
                        && entry.path().extension().and_then(|e| e.to_str()) == Some("so")
                    {
                        out.native_libs
                            .entry(abi.to_string())
                            .or_default()
                            .push(entry.path().to_path_buf());
                    }
                }
            }
        }
    }
    if dest.join("res").is_dir() {
        out.res_dirs.push(dest.join("res"));
    }
    if dest.join("assets").is_dir() {
        out.asset_dirs.push(dest.join("assets"));
    }
    if dest.join("AndroidManifest.xml").is_file() {
        out.manifests.push(dest.join("AndroidManifest.xml"));
    }
    Ok(())
}

fn pack_reachable_scenes_and_assets(
    project: &Project,
    unbound_assets: &Path,
) -> Result<(Vec<PackedScene>, Vec<String>, [f32; 4])> {
    let mut scene_paths: Vec<String> = project
        .settings
        .build_scenes
        .iter()
        .filter(|s| s.enabled && !s.path.is_empty())
        .map(|s| s.path.clone())
        .collect();

    // If EditorBuildSettings has no enabled scenes, pick all .unity scenes under Assets/.
    if scene_paths.is_empty() {
        let assets_dir = project.root.join("Assets");
        if assets_dir.is_dir() {
            for entry in WalkDir::new(&assets_dir).into_iter().filter_map(|e| e.ok()) {
                if entry.file_type().is_file()
                    && entry.path().extension().and_then(|e| e.to_str()) == Some("unity")
                    && !is_editor_path(entry.path())
                    && let Ok(rel) = entry.path().strip_prefix(&project.root)
                {
                    scene_paths.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
            scene_paths.sort();
        }
    }

    let scenes_dir = unbound_assets.join("scenes");
    fs::create_dir_all(&scenes_dir)?;

    let mut packed_scenes = Vec::new();
    let mut referenced_guids: BTreeSet<Guid> = BTreeSet::new();
    for (guid, _) in &project.settings.preloaded_assets {
        referenced_guids.insert(*guid);
    }

    // Unity's default Camera background color.
    let mut clear_color = [0.19215687f32, 0.3019608, 0.4745098, 1.0];
    let mut found_camera_color = false;

    for (idx, unity_path) in scene_paths.iter().enumerate() {
        let src = project.root.join(unity_path);
        if !src.is_file() {
            continue;
        }
        let text =
            fs::read_to_string(&src).with_context(|| format!("reading scene {}", src.display()))?;
        if !found_camera_color && let Some(color) = extract_camera_clear_color(&text) {
            clear_color = color;
            found_camera_color = true;
        }
        collect_guids_from_yaml(&text, &mut referenced_guids);
        let pack_rel = format!("scenes/{idx}.unity");
        fs::write(unbound_assets.join(&pack_rel), text.as_bytes())?;
        packed_scenes.push(PackedScene {
            build_index: idx,
            unity_path: unity_path.clone(),
            pack_path: pack_rel,
        });
    }

    // Build GUID -> relative asset path map from Assets/ (skipping Editor/ and .meta).
    let mut guid_map: BTreeMap<Guid, PathBuf> = BTreeMap::new();
    let mut resources_files: Vec<PathBuf> = Vec::new();
    let assets_root = project.root.join("Assets");
    if assets_root.is_dir() {
        for entry in WalkDir::new(&assets_root)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let p = entry.path();
            if is_editor_path(p) {
                continue;
            }
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.ends_with(".meta") {
                if let Ok(meta_text) = fs::read_to_string(p)
                    && let Some(guid) = parse_meta_guid(&meta_text)
                {
                    let asset_path = PathBuf::from(p.to_string_lossy().trim_end_matches(".meta"));
                    if asset_path.is_file() && !is_excluded_runtime_asset(&asset_path) {
                        guid_map.insert(guid, asset_path);
                    }
                }
            } else if is_resources_path(p) && !is_excluded_runtime_asset(p) {
                resources_files.push(p.to_path_buf());
            }
        }
    }

    let mut queue: Vec<PathBuf> = referenced_guids
        .iter()
        .filter_map(|g| guid_map.get(g).cloned())
        .chain(resources_files)
        .collect();
    let mut packed_set: BTreeSet<PathBuf> = BTreeSet::new();
    let mut packed_assets = Vec::new();

    while let Some(asset_path) = queue.pop() {
        if !packed_set.insert(asset_path.clone()) {
            continue;
        }
        let Ok(rel) = asset_path.strip_prefix(&project.root) else {
            continue;
        };
        let pack_rel = format!("assets/{}", rel.to_string_lossy().replace('\\', "/"));
        let dest = unbound_assets.join(&pack_rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(&asset_path, &dest)?;
        packed_assets.push(pack_rel);

        // Follow transitive YAML references (prefabs, materials, scriptable objects).
        if matches!(
            asset_path.extension().and_then(|e| e.to_str()),
            Some("prefab" | "mat" | "asset" | "controller" | "anim" | "overrideController")
        ) && let Ok(text) = fs::read_to_string(&asset_path)
        {
            let mut sub_guids = BTreeSet::new();
            collect_guids_from_yaml(&text, &mut sub_guids);
            for g in sub_guids {
                if let Some(p) = guid_map.get(&g)
                    && !packed_set.contains(p)
                {
                    queue.push(p.clone());
                }
            }
        }
    }

    packed_assets.sort();
    Ok((packed_scenes, packed_assets, clear_color))
}

fn is_editor_path(path: &Path) -> bool {
    path.components().any(|c| {
        c.as_os_str()
            .to_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("Editor"))
    })
}

fn is_resources_path(path: &Path) -> bool {
    path.components().any(|c| {
        c.as_os_str()
            .to_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("Resources"))
    })
}

fn is_excluded_runtime_asset(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("cs" | "asmdef" | "asmref" | "rsp" | "meta" | "so" | "aar" | "jar" | "java" | "kt")
    )
}

fn parse_meta_guid(meta_text: &str) -> Option<Guid> {
    for line in meta_text.lines() {
        if let Some(rest) = line.trim().strip_prefix("guid:") {
            return Guid::parse(rest.trim());
        }
    }
    None
}

fn collect_guids_from_yaml(text: &str, out: &mut BTreeSet<Guid>) {
    let mut rest = text;
    while let Some(idx) = rest.find("guid:") {
        let after = &rest[idx + 5..];
        let trimmed = after.trim_start();
        if trimmed.len() >= 32
            && let Some(g) = Guid::parse(&trimmed[..32])
        {
            out.insert(g);
        }
        rest = after;
    }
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
        return sanitize_package_name(id);
    }
    if let Some(id) = settings_id.filter(|s| !s.trim().is_empty()) {
        return sanitize_package_name(id);
    }
    sanitize_package_name(&format!("com.{company}.{product}"))
}

fn sanitize_package_name(raw: &str) -> String {
    let mut segments: Vec<String> = raw
        .split('.')
        .map(|seg| {
            let clean: String = seg
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                .map(|c| c.to_ascii_lowercase())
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

fn android_screen_orientation(default_orientation: i64) -> &'static str {
    match default_orientation {
        0 => "portrait",
        1 => "reversePortrait",
        2 => "reverseLandscape",
        3 => "landscape",
        _ => "fullSensor",
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[allow(clippy::too_many_arguments)]
fn generate_merged_manifest(
    package_name: &str,
    version_name: &str,
    version_code: i32,
    min_sdk: u32,
    target_sdk: u32,
    screen_orientation: &str,
    is_game: bool,
    plugin_manifests: &[PathBuf],
) -> Result<String> {
    let mut permissions: BTreeSet<String> = BTreeSet::new();
    let mut extra_app_entries: Vec<String> = Vec::new();

    for manifest in plugin_manifests {
        let Ok(text) = fs::read_to_string(manifest) else {
            continue;
        };
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("<uses-permission") && trimmed.ends_with("/>") {
                permissions.insert(trimmed.to_string());
            } else if (trimmed.starts_with("<meta-data")
                || trimmed.starts_with("<service")
                || trimmed.starts_with("<receiver")
                || trimmed.starts_with("<provider"))
                && trimmed.ends_with("/>")
            {
                extra_app_entries.push(trimmed.to_string());
            }
        }
    }

    let perms_xml: String = permissions
        .into_iter()
        .map(|p| format!("    {p}\n"))
        .collect();
    let extra_xml: String = extra_app_entries
        .into_iter()
        .map(|e| format!("        {e}\n"))
        .collect();
    let app_category = if is_game {
        " android:appCategory=\"game\""
    } else {
        ""
    };

    Ok(format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="{pkg}"
    android:versionCode="{version_code}"
    android:versionName="{ver_name}">

    <uses-sdk
        android:minSdkVersion="{min_sdk}"
        android:targetSdkVersion="{target_sdk}" />
    <uses-feature android:glEsVersion="0x00030000" android:required="true" />
{perms_xml}
    <application
        android:label="@string/app_name"
        android:hasCode="true"
        android:extractNativeLibs="true"{app_category}>
        <activity
            android:name="com.unity3d.player.UnityPlayerActivity"
            android:exported="true"
            android:launchMode="singleTask"
            android:screenOrientation="{screen_orientation}"
            android:configChanges="mcc|mnc|locale|touchscreen|keyboard|keyboardHidden|navigation|orientation|screenLayout|uiMode|screenSize|smallestScreenSize|fontScale|layoutDirection|density">
            <meta-data android:name="android.app.lib_name" android:value="unbound" />
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity>
{extra_xml}    </application>
</manifest>
"#,
        pkg = xml_escape(package_name),
        ver_name = xml_escape(version_name),
    ))
}

fn write_unity_player_java_shim(java_root: &Path) -> Result<()> {
    let pkg_dir = java_root.join("com/unity3d/player");
    fs::create_dir_all(&pkg_dir)?;

    fs::write(
        pkg_dir.join("UnityPlayer.java"),
        r#"package com.unity3d.player;

import android.app.Activity;

/**
 * Compatibility shim matching Unity's Android Java bridge so third-party Android plugins and SDKs
 * accessing com.unity3d.player.UnityPlayer.currentActivity and UnitySendMessage work unmodified.
 */
public class UnityPlayer {
    public static volatile Activity currentActivity = null;

    public static void UnitySendMessage(String gameObject, String methodName, String message) {
        nativeSendMessage(
            gameObject != null ? gameObject : "",
            methodName != null ? methodName : "",
            message != null ? message : ""
        );
    }

    private static native void nativeSendMessage(
        String gameObject,
        String methodName,
        String message
    );
}
"#,
    )?;

    fs::write(
        pkg_dir.join("UnityPlayerActivity.java"),
        r#"package com.unity3d.player;

import android.app.Activity;
import android.app.NativeActivity;
import android.os.Bundle;

/**
 * Main Android launcher Activity hosting Unbound's native runtime (libunbound.so) while exposing
 * com.unity3d.player.UnityPlayer.currentActivity and registering the Activity ClassLoader via JNI.
 */
public class UnityPlayerActivity extends NativeActivity {
    static {
        System.loadLibrary("unbound");
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        UnityPlayer.currentActivity = this;
        nativeSetActivity(this, getClassLoader());
        super.onCreate(savedInstanceState);
    }

    @Override
    protected void onResume() {
        UnityPlayer.currentActivity = this;
        super.onResume();
    }

    @Override
    protected void onDestroy() {
        if (UnityPlayer.currentActivity == this) {
            UnityPlayer.currentActivity = null;
        }
        super.onDestroy();
    }

    private static native void nativeSetActivity(Activity activity, ClassLoader classLoader);
}
"#,
    )?;

    fs::write(
        pkg_dir.join("ReflectionHelper.java"),
        r#"package com.unity3d.player;

import java.lang.reflect.Array;
import java.lang.reflect.Constructor;
import java.lang.reflect.Field;
import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;
import java.lang.reflect.Proxy;
import java.util.ArrayList;
import java.util.List;

/**
 * Runtime Java reflection & dynamic proxy helper backing UnityEngine.AndroidJNIHelper and
 * UnityEngine.AndroidJavaProxy on Android.
 */
public final class ReflectionHelper {
    public static Constructor<?> getConstructorID(Class<?> clazz, String signature) {
        if (clazz == null) return null;
        Class<?>[] expected = parseParamTypes(clazz.getClassLoader(), signature);
        Constructor<?> best = null;
        float bestScore = 0f;
        for (Constructor<?> c : clazz.getConstructors()) {
            float score = matchParams(c.getParameterTypes(), expected);
            if (score > bestScore) {
                bestScore = score;
                best = c;
                if (score >= 1.0f) break;
            }
        }
        return best;
    }

    public static Method getMethodID(Class<?> clazz, String methodName, String signature, boolean isStatic) {
        if (clazz == null || methodName == null) return null;
        Class<?>[] expectedParams = parseParamTypes(clazz.getClassLoader(), signature);
        Class<?> expectedRet = parseReturnType(clazz.getClassLoader(), signature);
        Method best = null;
        float bestScore = 0f;
        for (Class<?> cur = clazz; cur != null; cur = cur.getSuperclass()) {
            for (Method m : cur.getDeclaredMethods()) {
                if (!m.getName().equals(methodName)) continue;
                if (Modifier.isStatic(m.getModifiers()) != isStatic) continue;
                float pScore = matchParams(m.getParameterTypes(), expectedParams);
                if (pScore <= 0f) continue;
                float rScore = expectedRet == null ? 1f : matchType(m.getReturnType(), expectedRet);
                if (rScore <= 0f) continue;
                float score = pScore * rScore;
                if (score > bestScore) {
                    bestScore = score;
                    best = m;
                    if (score >= 1.0f) return best;
                }
            }
        }
        for (Method m : clazz.getMethods()) {
            if (!m.getName().equals(methodName)) continue;
            if (Modifier.isStatic(m.getModifiers()) != isStatic) continue;
            float pScore = matchParams(m.getParameterTypes(), expectedParams);
            if (pScore <= 0f) continue;
            float rScore = expectedRet == null ? 1f : matchType(m.getReturnType(), expectedRet);
            if (rScore <= 0f) continue;
            float score = pScore * rScore;
            if (score > bestScore) {
                bestScore = score;
                best = m;
                if (score >= 1.0f) break;
            }
        }
        return best;
    }

    public static Field getFieldID(Class<?> clazz, String fieldName, String signature, boolean isStatic) {
        if (clazz == null || fieldName == null) return null;
        Class<?> expected = (signature != null && !signature.isEmpty())
            ? parseSingleType(clazz.getClassLoader(), signature, new int[] { 0 })
            : null;
        Field best = null;
        float bestScore = 0f;
        for (Class<?> cur = clazz; cur != null; cur = cur.getSuperclass()) {
            for (Field f : cur.getDeclaredFields()) {
                if (!f.getName().equals(fieldName)) continue;
                if (Modifier.isStatic(f.getModifiers()) != isStatic) continue;
                float score = expected == null ? 1f : matchType(f.getType(), expected);
                if (score > bestScore) {
                    bestScore = score;
                    best = f;
                    if (score >= 1.0f) return best;
                }
            }
        }
        for (Field f : clazz.getFields()) {
            if (!f.getName().equals(fieldName)) continue;
            if (Modifier.isStatic(f.getModifiers()) != isStatic) continue;
            float score = expected == null ? 1f : matchType(f.getType(), expected);
            if (score > bestScore) {
                bestScore = score;
                best = f;
                if (score >= 1.0f) break;
            }
        }
        return best;
    }

    public static String getFieldSignature(Field field) {
        return field == null ? "" : typeToSignature(field.getType());
    }

    public static Object newProxyInstance(final long delegateHandle, final Class<?> iface) {
        if (iface == null) return null;
        return Proxy.newProxyInstance(
            iface.getClassLoader(),
            new Class<?>[] { iface },
            new InvocationHandler() {
                @Override
                public Object invoke(Object proxy, Method method, Object[] args) {
                    return nativeProxyInvoke(delegateHandle, method.getName(), args != null ? args : new Object[0]);
                }
            }
        );
    }

    private static native Object nativeProxyInvoke(long delegateHandle, String methodName, Object[] args);

    private static String typeToSignature(Class<?> t) {
        if (t == void.class) return "V";
        if (t == boolean.class) return "Z";
        if (t == byte.class) return "B";
        if (t == char.class) return "C";
        if (t == short.class) return "S";
        if (t == int.class) return "I";
        if (t == long.class) return "J";
        if (t == float.class) return "F";
        if (t == double.class) return "D";
        if (t.isArray()) return "[" + typeToSignature(t.getComponentType());
        return "L" + t.getName().replace('.', '/') + ";";
    }

    private static Class<?>[] parseParamTypes(ClassLoader cl, String sig) {
        if (sig == null || sig.isEmpty()) return new Class<?>[0];
        int start = sig.indexOf('(');
        int end = sig.indexOf(')');
        if (start < 0 || end < 0 || end <= start + 1) return new Class<?>[0];
        String inside = sig.substring(start + 1, end);
        List<Class<?>> types = new ArrayList<>();
        int[] idx = new int[] { 0 };
        while (idx[0] < inside.length()) {
            Class<?> t = parseSingleType(cl, inside, idx);
            if (t == null) break;
            types.add(t);
        }
        return types.toArray(new Class<?>[0]);
    }

    private static Class<?> parseReturnType(ClassLoader cl, String sig) {
        if (sig == null || sig.isEmpty()) return null;
        int end = sig.indexOf(')');
        if (end < 0 || end + 1 >= sig.length()) return null;
        return parseSingleType(cl, sig.substring(end + 1), new int[] { 0 });
    }

    private static Class<?> parseSingleType(ClassLoader cl, String s, int[] idx) {
        if (idx[0] >= s.length()) return null;
        char c = s.charAt(idx[0]++);
        switch (c) {
            case 'V': return void.class;
            case 'Z': return boolean.class;
            case 'B': return byte.class;
            case 'C': return char.class;
            case 'S': return short.class;
            case 'I': return int.class;
            case 'J': return long.class;
            case 'F': return float.class;
            case 'D': return double.class;
            case '[': {
                Class<?> elem = parseSingleType(cl, s, idx);
                return elem == null ? null : Array.newInstance(elem, 0).getClass();
            }
            case 'L': {
                int semi = s.indexOf(';', idx[0]);
                if (semi < 0) return Object.class;
                String name = s.substring(idx[0], semi).replace('/', '.');
                idx[0] = semi + 1;
                try {
                    return Class.forName(name, false, cl != null ? cl : ReflectionHelper.class.getClassLoader());
                } catch (ClassNotFoundException e) {
                    return Object.class;
                }
            }
            default:
                return Object.class;
        }
    }

    private static float matchParams(Class<?>[] actual, Class<?>[] expected) {
        if (actual.length != expected.length) return 0f;
        float score = 1f;
        for (int i = 0; i < actual.length; i++) {
            float m = matchType(actual[i], expected[i]);
            if (m <= 0f) return 0f;
            score *= m;
        }
        return score;
    }

    private static float matchType(Class<?> actual, Class<?> expected) {
        if (actual == expected) return 1.0f;
        if (actual.isPrimitive() || expected.isPrimitive()) return 0f;
        if (expected.isAssignableFrom(actual)) return 0.75f;
        if (actual.isAssignableFrom(expected)) return 0.5f;
        return 0f;
    }
}
"#,
    )?;
    Ok(())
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
    fs::create_dir_all(compiled_dir)?;
    let mut flat_zips = Vec::new();

    for (idx, dir) in std::iter::once(res_dir)
        .chain(extra_res_dirs.iter().map(PathBuf::as_path))
        .enumerate()
    {
        if !dir.is_dir() {
            continue;
        }
        let zip_out = compiled_dir.join(format!("res_{idx}.zip"));
        run_checked(
            Command::new(&toolchain.aapt2)
                .args(["compile", "--dir"])
                .arg(dir)
                .arg("-o")
                .arg(&zip_out),
            "aapt2 compile",
        )?;
        flat_zips.push(zip_out);
    }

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

fn package_apk(
    base_apk: &Path,
    dex_dir: &Path,
    lib_stage: &Path,
    assets_stage: &Path,
    out_apk: &Path,
) -> Result<()> {
    let base_file = File::open(base_apk)?;
    let mut base_zip = ZipArchive::new(base_file)?;
    let out_file = File::create(out_apk)?;
    let mut writer = ZipWriter::new(out_file);

    // Copy compiled resources.arsc and binary AndroidManifest.xml from aapt2 link output.
    for i in 0..base_zip.len() {
        let mut entry = base_zip.by_index(i)?;
        let name = entry.name()?.into_owned();
        let method = if name == "resources.arsc" {
            CompressionMethod::Stored
        } else {
            entry.compression()
        };
        let options = SimpleFileOptions::default().compression_method(method);
        writer.start_file(&name, options)?;
        let mut buf = Vec::new();
        entry.read_to_end(&mut buf)?;
        writer.write_all(&buf)?;
    }

    let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    // Add classes*.dex
    let mut dex_files: Vec<PathBuf> = fs::read_dir(dex_dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("dex"))
        .collect();
    dex_files.sort();
    for dex in dex_files {
        let name = dex.file_name().unwrap().to_string_lossy().into_owned();
        write_zip_file(&mut writer, &name, &dex, deflated)?;
    }

    // Add lib/<abi>/*.so
    for entry in WalkDir::new(lib_stage).into_iter().filter_map(|e| e.ok()) {
        if entry.file_type().is_file() {
            let rel = entry.path().strip_prefix(lib_stage)?;
            let zip_path = format!("lib/{}", rel.to_string_lossy().replace('\\', "/"));
            write_zip_file(&mut writer, &zip_path, entry.path(), deflated)?;
        }
    }

    // Add assets/**
    for entry in WalkDir::new(assets_stage)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if entry.file_type().is_file() {
            let rel = entry.path().strip_prefix(assets_stage)?;
            let zip_path = format!("assets/{}", rel.to_string_lossy().replace('\\', "/"));
            write_zip_file(&mut writer, &zip_path, entry.path(), deflated)?;
        }
    }

    writer.finish()?;
    Ok(())
}

fn write_zip_file(
    writer: &mut ZipWriter<File>,
    zip_path: &str,
    src: &Path,
    options: SimpleFileOptions,
) -> Result<()> {
    writer.start_file(zip_path, options)?;
    let bytes = fs::read(src)?;
    writer.write_all(&bytes)?;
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

#[allow(clippy::too_many_arguments)]
fn export_gradle_project(
    out_dir: &Path,
    package_name: &str,
    product_name: &str,
    version_name: &str,
    version_code: i32,
    min_sdk: u32,
    target_sdk: u32,
    manifest_path: &Path,
    res_dir: &Path,
    java_dir: &Path,
    lib_dir: &Path,
    assets_dir: &Path,
    plugins: &AndroidPlugins,
) -> Result<()> {
    let app_main = out_dir.join("app/src/main");
    fs::create_dir_all(&app_main)?;
    fs::write(
        out_dir.join("settings.gradle"),
        format!("rootProject.name = \"{product_name}\"\ninclude ':app'\n"),
    )?;
    if let Some(props) = &plugins.gradle_template_properties {
        fs::copy(props, out_dir.join("gradle.properties"))?;
    } else {
        fs::write(
            out_dir.join("gradle.properties"),
            "android.useAndroidX=true\norg.gradle.jvmargs=-Xmx2048m\n",
        )?;
    }
    fs::write(
        out_dir.join("build.gradle"),
        "plugins {\n    id 'com.android.application' version '8.7.2' apply false\n}\n",
    )?;
    if let Some(tpl) = &plugins.main_template_gradle {
        fs::copy(tpl, out_dir.join("app/build.gradle"))?;
    } else {
        fs::write(
            out_dir.join("app/build.gradle"),
            format!(
                r#"plugins {{
    id 'com.android.application'
}}

android {{
    namespace "{package_name}"
    compileSdk {target_sdk}

    defaultConfig {{
        applicationId "{package_name}"
        minSdk {min_sdk}
        targetSdk {target_sdk}
        versionCode {version_code}
        versionName "{version_name}"
    }}
}}

dependencies {{
    implementation fileTree(dir: 'libs', include: ['*.jar', '*.aar'])
}}
"#
            ),
        )?;
    }
    if let Some(pg) = &plugins.proguard_user {
        fs::copy(pg, out_dir.join("app/proguard-user.txt"))?;
    }
    fs::copy(manifest_path, app_main.join("AndroidManifest.xml"))?;
    copy_dir_recursive(res_dir, &app_main.join("res"))?;
    copy_dir_recursive(java_dir, &app_main.join("java"))?;
    copy_dir_recursive(lib_dir, &app_main.join("jniLibs"))?;
    copy_dir_recursive(assets_dir, &app_main.join("assets"))?;
    if !plugins.jars.is_empty() {
        let libs_out = out_dir.join("app/libs");
        fs::create_dir_all(&libs_out)?;
        for jar in &plugins.jars {
            if let Some(name) = jar.file_name() {
                fs::copy(jar, libs_out.join(name))?;
            }
        }
    }
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    if !src.is_dir() {
        return Ok(());
    }
    for entry in WalkDir::new(src).into_iter().filter_map(|e| e.ok()) {
        let rel = entry.path().strip_prefix(src)?;
        let target = dst.join(rel);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(entry.path(), &target)?;
        }
    }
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
    apk_path: &Path,
    native_raw_sizes: &BTreeMap<String, u64>,
    elapsed: std::time::Duration,
) -> Result<()> {
    let total_apk = fs::metadata(apk_path)?.len();
    let file = File::open(apk_path)?;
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
        if name.ends_with(".dex") {
            dex_compressed += entry.compressed_size();
            dex_raw += entry.size();
        } else if name.starts_with("lib/") {
            let fname = Path::new(name.as_ref())
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");
            if fname == "libunbound.so" {
                unbound_so_compressed += entry.compressed_size();
            } else if fname == "libcoreclr.so" || fname.starts_with("libSystem.") {
                coreclr_so_compressed += entry.compressed_size();
                coreclr_so_raw += entry.size();
            } else {
                plugin_so_compressed += entry.compressed_size();
                plugin_so_raw += entry.size();
            }
        } else if name.starts_with("assets/unbound/managed/") {
            let fname = Path::new(name.as_ref())
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");
            if fname == "UnityEngine.CoreModule.dll" || fname == "Unbound.AndroidHost.dll" {
                ue_compressed += entry.compressed_size();
                ue_raw += entry.size();
            } else {
                bcl_compressed += entry.compressed_size();
                bcl_raw += entry.size();
            }
        } else if name.starts_with("assets/unbound/facades/") {
            facades_compressed += entry.compressed_size();
            facades_raw += entry.size();
        } else if name.starts_with("assets/unbound/game/") {
            game_compressed += entry.compressed_size();
            game_raw += entry.size();
        } else if name.starts_with("assets/") {
            assets_compressed += entry.compressed_size();
            assets_raw += entry.size();
        }
    }

    println!(
        "\nBuilt Android APK in {:.2?}: {}",
        elapsed,
        apk_path.display()
    );
    println!(
        "  Total APK size:            {:>10} bytes ({:.2} MB)",
        total_apk,
        total_apk as f64 / 1_048_576.0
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
    fn package_name_sanitizes_invalid_segments() {
        assert_eq!(
            resolve_package_name(None, None, "My Company!", "123 Game"),
            "com.mycompany.p123game"
        );
        assert_eq!(
            resolve_package_name(Some("com.Studio.App"), None, "X", "Y"),
            "com.studio.app"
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
}
