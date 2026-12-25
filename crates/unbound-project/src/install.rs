//! A Unity Editor release's files: reference assemblies, class libraries, `CGIncludes`, built-in
//! resources and packages. They come from an installation of the release when there is one, else
//! from the release's Editor archive (see [`crate::editor_archive`]); the Editor is never run.
use anyhow::{Result, bail};
use std::path::{Path, PathBuf};
use unbound_compat::UnityVersion;

#[derive(Debug, Clone)]
pub struct UnityInstall {
    /// `.../Editor/Data`
    pub data: PathBuf,
    pub version: UnityVersion,
}

impl UnityInstall {
    /// Checks for an already-available Unity installation or complete cached archive for a project
    /// on `project` whose compatibility profile targets `release`, without touching the network or
    /// prompting on stdin. Returns `Ok(None)` when files would need to be downloaded.
    pub fn find_existing(project: UnityVersion, release: UnityVersion) -> Result<Option<Self>> {
        if let Ok(explicit) = std::env::var("UNBOUND_UNITY")
            && !explicit.is_empty()
        {
            return Self::at(Path::new(&explicit), project).map(Some);
        }
        for version in [project, release] {
            if let Some(data) = installed_data(&version.to_string()) {
                return Self::at(&data, version).map(Some);
            }
        }
        if let Some(data) = crate::editor_archive::cached_ready(release) {
            return Ok(Some(Self {
                data,
                version: release,
            }));
        }
        Ok(None)
    }

    /// The files for a project on `project` whose compatibility profile was captured from
    /// `release`: `UNBOUND_UNITY` (an installation, its `Editor`, `Editor/Data`, `Unity.app` or
    /// `Unity.app/Contents` directory, or the `Unity` binary), else the Hub's installation of the
    /// project's own release, else of the profile's release, else the profile's release unpacked
    /// from its downloads (once).
    pub fn find(project: UnityVersion, release: UnityVersion) -> Result<Self> {
        if let Some(existing) = Self::find_existing(project, release)? {
            return Ok(existing);
        }
        let data = crate::editor_archive::fetch(release)?;
        Ok(Self {
            data,
            version: release,
        })
    }

    pub fn at(path: &Path, fallback_version: UnityVersion) -> Result<Self> {
        let mut path = path.to_path_buf();
        if path.file_name().is_some_and(|n| {
            n == "Unity"
                || n.to_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case("Unity.exe"))
        }) && path.is_file()
        {
            path.pop();
        }
        let Some(data) = data_dir(&path) else {
            bail!(
                "{} is not a Unity installation (no Editor/Data or Unity.app/Contents)",
                path.display()
            );
        };
        let version = detect_install_version(&data).unwrap_or(fallback_version);
        Ok(Self { data, version })
    }

    /// The installation's directory (`.../Hub/Editor/<version>`), holding `modules.json`.
    pub fn root(&self) -> Option<&Path> {
        self.data
            .parent()?
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
    }

    /// The Hub's record of the installation's build revision from `modules.json`,
    /// checking both the raw path and canonicalized `data` root (for relative/symlinked paths).
    pub(crate) fn modules_json_revision(&self) -> Option<String> {
        if let Some(root) = self.root()
            && let Some(rev) = modules_json_revision(&root.join("modules.json"))
        {
            return Some(rev);
        }
        let canonical = std::fs::canonicalize(&self.data).ok()?;
        let root = canonical.parent()?.parent()?;
        modules_json_revision(&root.join("modules.json"))
    }

    /// The `Unity` executable: `Editor/Unity` on Linux, `Editor/Unity.exe` on Windows,
    /// `Unity.app/Contents/MacOS/Unity` on macOS (or `<data>/../Contents/MacOS/Unity` when running
    /// on macOS from an unpacked archive, where `EditorApplication.applicationPath` is `<data>/..`
    /// and packages append `Contents/MacOS/Unity`).
    pub fn editor_executable(&self) -> PathBuf {
        let mac = self.data.join("MacOS/Unity");
        if mac.is_file() {
            mac
        } else if cfg!(target_os = "macos") {
            self.data.join("../Contents/MacOS/Unity")
        } else if cfg!(windows) {
            self.data.join("../Unity.exe")
        } else {
            self.data.join("../Unity")
        }
    }

    /// The directories of the installed platform modules (`AndroidPlayer`, ...).
    pub fn playback_engines_dirs(&self) -> Vec<PathBuf> {
        playback_engines(&self.data)
    }

    pub fn managed_engine_dir(&self) -> PathBuf {
        self.data.join("Managed/UnityEngine")
    }

    /// The newest C# version the installation's own compiler (`DotNetSdkRoslyn`) knows, from its
    /// Roslyn version: what `-langversion:latest` means in the Editor. None when the installation
    /// has no compiler to read.
    pub fn compiler_language_max(&self) -> Option<String> {
        let deps = std::fs::read_to_string(self.data.join("DotNetSdkRoslyn/csc.deps.json")).ok()?;
        let key = "\"Microsoft.CodeAnalysis.CSharp/";
        let start = deps.find(key)? + key.len();
        let mut parts = deps[start..].split(['.', '-', '"']);
        let major: u32 = parts.next()?.parse().ok()?;
        let minor: u32 = parts.next()?.parse().ok()?;
        roslyn_language_max(major, minor).map(str::to_string)
    }

    /// The names of the engine assemblies the installation ships (`UnityEngine.CoreModule`, ...):
    /// which modules exist depends on the installed patch, not only on the release family.
    pub fn engine_module_names(&self) -> std::collections::BTreeSet<String> {
        crate::compile::glob_dlls(&self.managed_engine_dir(), "UnityEngine")
            .iter()
            .filter_map(|p| Some(p.file_stem()?.to_str()?.to_string()))
            .collect()
    }

    /// The editor's modules outside `Managed/UnityEngine`: `Managed/UnityEditor.Graphs.dll` and
    /// each platform's `PlaybackEngines/*/UnityEditor.*.dll` and `Unity.Android.*.dll`. Editor
    /// play mode compiles game code against them (`Project::engine_references`), and the runtime's
    /// facades and stubs cover them, from this one list so the two cannot drift.
    pub fn platform_modules(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let graphs = self.data.join("Managed/UnityEditor.Graphs.dll");
        if graphs.exists() {
            out.push(graphs);
        }
        let mut platforms: Vec<PathBuf> = self
            .playback_engines_dirs()
            .iter()
            .flat_map(|engines| std::fs::read_dir(engines).into_iter().flatten().flatten())
            .map(|e| e.path())
            .collect();
        platforms.sort();
        for platform in platforms {
            out.extend(crate::compile::glob_dlls(&platform, "UnityEditor."));
            out.extend(crate::compile::glob_dlls(&platform, "Unity.Android."));
        }
        out
    }

    /// The release's API reference: the files `gen-stubs`, `api-check`, and release builds read
    /// Unity's declarations from. Canonical stubs and declaration checks must not depend on the
    /// machine running them, while Editor builds for different OSes list the same members and
    /// attributes in different metadata orders and ship different players (`LinuxStandaloneSupport`,
    /// `MacStandaloneSupport`), and an installation has whichever modules its owner chose. The
    /// reference is therefore always the release's Linux Editor with the default modules (android,
    /// ios): this installation when it is one with those modules, else the release's downloads
    /// ([`crate::editor_archive`]).
    pub fn api_reference(&self) -> Result<ApiReference> {
        let data = if cfg!(target_os = "linux") && has_api_reference_platforms(&self.data) {
            self.data.clone()
        } else {
            tracing::info!(
                "{} is not a Linux Editor with the {API_REFERENCE_PLATFORMS:?} modules: reading \
                 Unity {}'s API from its Linux Editor downloads",
                self.data.display(),
                self.version
            );
            let data = crate::editor_archive::fetch_api_reference(self.version)?;
            if !has_api_reference_platforms(&data) {
                bail!(
                    "Unity {}'s Linux Editor files in {} lack one of {API_REFERENCE_PLATFORMS:?}",
                    self.version,
                    data.display()
                );
            }
            data
        };
        let install = UnityInstall {
            data,
            version: self.version,
        };
        let platform_modules = install
            .platform_modules()
            .into_iter()
            .filter(|module| is_api_reference_module(&install.data, module))
            .collect();
        Ok(ApiReference {
            managed_engine_dir: install.managed_engine_dir(),
            platform_modules,
        })
    }

    pub fn builtin_packages_dir(&self) -> PathBuf {
        self.data.join("Resources/PackageManager/BuiltInPackages")
    }
}

/// The `PlaybackEngines` folders of the API reference ([`UnityInstall::api_reference`]): the Linux
/// Editor's own player and the folders of the default modules (`editor_archive`'s android, ios).
pub const API_REFERENCE_PLATFORMS: &[&str] =
    &["AndroidPlayer", "LinuxStandaloneSupport", "iOSSupport"];

/// Unity's declarations as `gen-stubs` and `api-check` read them, the same on every machine.
#[derive(Debug, Clone)]
pub struct ApiReference {
    /// `Editor/Data/Managed/UnityEngine`
    pub managed_engine_dir: PathBuf,
    /// [`UnityInstall::platform_modules`] without other platforms than [`API_REFERENCE_PLATFORMS`]
    /// (`Managed/UnityEditor.Graphs.dll` and those platforms' assemblies).
    pub platform_modules: Vec<PathBuf>,
}

pub fn has_api_reference_platforms(data: &Path) -> bool {
    data.ends_with("Editor/Data")
        && API_REFERENCE_PLATFORMS
            .iter()
            .all(|platform| data.join("PlaybackEngines").join(platform).is_dir())
}

/// Whether a platform module of the installation in `data` is part of the API reference: outside
/// `PlaybackEngines` (`Managed/UnityEditor.Graphs.dll`) or in one of [`API_REFERENCE_PLATFORMS`].
fn is_api_reference_module(data: &Path, module: &Path) -> bool {
    match module.strip_prefix(data.join("PlaybackEngines")) {
        Ok(rel) => rel.components().next().is_some_and(|platform| {
            API_REFERENCE_PLATFORMS
                .iter()
                .any(|p| platform.as_os_str() == *p)
        }),
        Err(_) => true,
    }
}

/// Detects the installed Unity release from metadata or directory layout on disk:
/// 1. `modules.json` under the installation root (`.../Hub/Editor/<ver>/modules.json`),
/// 2. macOS `Info.plist` under `data` (`Unity.app/Contents/Info.plist`),
/// 3. the installation root directory's own name (`.../<ver>/Editor/Data` or `.../<ver>/Unity.app/Contents`).
fn detect_install_version(data: &Path) -> Option<UnityVersion> {
    let raw_root = data
        .parent()
        .and_then(Path::parent)
        .filter(|p| !p.as_os_str().is_empty());
    if let Some(root) = raw_root
        && let Some(version) = unity_version_from_modules_json(&root.join("modules.json"))
    {
        return Some(version);
    }
    if let Some(version) = unity_version_from_info_plist(data) {
        return Some(version);
    }
    if let Some(root) = raw_root
        && let Some(version) = unity_version_from_dir_name(root)
    {
        return Some(version);
    }
    // Fall back to canonicalizing `data` so relative paths (`Editor/Data`, `Data`) and
    // symlinks targeting `Editor` or `Editor/Data` still resolve the installation root.
    let canonical_data = std::fs::canonicalize(data).ok()?;
    let canonical_root = canonical_data.parent().and_then(Path::parent)?;
    if Some(canonical_root) != raw_root
        && let Some(version) = unity_version_from_modules_json(&canonical_root.join("modules.json"))
    {
        return Some(version);
    }
    unity_version_from_dir_name(canonical_root)
}

fn unity_version_from_dir_name(dir: &Path) -> Option<UnityVersion> {
    dir.file_name()
        .and_then(|n| n.to_str())
        .and_then(parse_exact_unity_version)
}

pub(crate) fn is_unity_revision(s: &str) -> bool {
    s.len() >= 8 && s.chars().all(|c| c.is_ascii_hexdigit())
}

fn read_modules_json_entries(path: &Path) -> Option<Vec<serde_json::Value>> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    match value {
        serde_json::Value::Array(items) => Some(items),
        obj @ serde_json::Value::Object(_) => Some(vec![obj]),
        _ => None,
    }
}

fn modules_json_revision(path: &Path) -> Option<String> {
    let entries = read_modules_json_entries(path)?;
    for entry in &entries {
        if let Some(url) = entry.get("downloadUrl").and_then(serde_json::Value::as_str)
            && let Some((rev, _)) = parse_unity_download_url(url)
        {
            return Some(rev.to_string());
        }
    }
    None
}

fn unity_version_from_modules_json(path: &Path) -> Option<UnityVersion> {
    let entries = read_modules_json_entries(path)?;
    for entry in &entries {
        if let Some(url) = entry.get("downloadUrl").and_then(serde_json::Value::as_str)
            && let Some((_, Some(version))) = parse_unity_download_url(url)
        {
            return Some(version);
        }
    }
    for entry in &entries {
        if let Some(ver) = entry.get("version").and_then(serde_json::Value::as_str)
            && let Some(version) = parse_exact_unity_version(ver)
        {
            return Some(version);
        }
    }
    None
}

fn parse_unity_download_url(url: &str) -> Option<(&str, Option<UnityVersion>)> {
    let (_, after) = url.split_once("/download_unity/")?;
    let (rev, rest) = after.split_once('/')?;
    if !is_unity_revision(rev) {
        return None;
    }
    let path = rest.split(['?', '#']).next()?;
    let filename = path.rsplit('/').next()?;
    let mut stem = filename;
    loop {
        let lower = stem.to_ascii_lowercase();
        let stripped = [
            ".tar.xz", ".tar.gz", ".tar.bz2", ".tar", ".pkg", ".exe", ".zip", ".dmg", ".msi",
            ".7z", ".xz", ".gz",
        ]
        .iter()
        .find_map(|ext| {
            lower
                .ends_with(ext)
                .then(|| &stem[..stem.len() - ext.len()])
        });
        match stripped {
            Some(next) => stem = next,
            None => break,
        }
    }
    let version = stem.rsplit(['-', '_']).find_map(parse_exact_unity_version);
    Some((rev, version))
}

fn unity_version_from_info_plist(data: &Path) -> Option<UnityVersion> {
    let text = std::fs::read_to_string(data.join("Info.plist")).ok()?;
    for key in ["CFBundleVersion", "CFBundleShortVersionString"] {
        if let Some(value) = plist_string_value(&text, key) {
            for token in value.split_whitespace() {
                if let Some(version) = parse_exact_unity_version(token) {
                    return Some(version);
                }
            }
        }
    }
    None
}

fn plist_string_value<'a>(plist: &'a str, key: &str) -> Option<&'a str> {
    let tag = format!("<key>{key}</key>");
    let (_, after_key) = plist.split_once(&tag)?;
    let after_string = after_key.trim_start().strip_prefix("<string>")?;
    let (value, _) = after_string.split_once("</string>")?;
    Some(value.trim())
}

/// Parses a full Unity release string (`<major>.<minor>.<patch><stage><build>`, e.g.
/// `6000.0.71f1` or `2022.3.10f1c1`), rejecting partial versions (`6000.0`) and generic
/// numeric folder names (`1.2`, `3.22.1`) that `UnityVersion::from_str` accepts loosely.
fn parse_exact_unity_version(s: &str) -> Option<UnityVersion> {
    let s = s.trim();
    let mut parts = s.split('.');
    let major = parts.next()?;
    let minor = parts.next()?;
    let rest = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if major.is_empty()
        || !major.bytes().all(|b| b.is_ascii_digit())
        || minor.is_empty()
        || !minor.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let stage_pos = rest.find(|c: char| !c.is_ascii_digit())?;
    if stage_pos == 0 {
        return None;
    }
    let mut chars = rest[stage_pos..].chars();
    let stage = chars.next()?;
    if !matches!(stage, 'a' | 'b' | 'f' | 'c' | 'p' | 'x') {
        return None;
    }
    let tail = chars.as_str();
    let build_end = tail
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(tail.len());
    if build_end == 0 {
        return None;
    }
    let suffix = &tail[build_end..];
    if !suffix.is_empty() {
        let china = suffix.strip_prefix('c')?;
        if china.is_empty() || !china.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    s.parse::<UnityVersion>().ok()
}

/// The directory of an installation that holds `Managed`, `Resources`, `CGIncludes`, ...:
/// `Editor/Data` on Linux and Windows, `Unity.app/Contents` on macOS. `path` is that directory or
/// one above it.
pub fn data_dir(path: &Path) -> Option<PathBuf> {
    ["", "Data", "Editor/Data", "Contents", "Unity.app/Contents"]
        .iter()
        .map(|sub| {
            if sub.is_empty() {
                path.to_path_buf()
            } else {
                path.join(sub)
            }
        })
        .find(|dir| dir.join("Managed").is_dir() && dir.join("Resources").is_dir())
}

/// The directories of the platform modules of the installation whose data directory is `data`:
/// `Editor/Data/PlaybackEngines` on Linux and Windows; on macOS the Editor's own player in
/// `Unity.app/Contents/PlaybackEngines` and the installed modules beside `Unity.app`.
pub fn playback_engines(data: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![data.join("PlaybackEngines")];
    if data.ends_with("Contents") {
        dirs.push(data.join("../../PlaybackEngines"));
    }
    dirs.retain(|dir| dir.is_dir());
    dirs
}

/// Where Unity Hub installs editors: `~/Unity/Hub/Editor`, on macOS also
/// `/Applications/Unity/Hub/Editor`, on Windows `%ProgramFiles%\Unity\Hub\Editor` and
/// `%ProgramFiles(x86)%\Unity\Hub\Editor`, and the Hub's own install path setting.
pub fn hub_dirs() -> Vec<PathBuf> {
    hub_dirs_with(&home(), cfg!(target_os = "macos"), cfg!(windows), |key| {
        std::env::var_os(key)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    })
}

fn hub_dirs_with(
    home: &Path,
    is_macos: bool,
    is_windows: bool,
    mut env_path: impl FnMut(&str) -> Option<PathBuf>,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if is_windows {
        let program_files = env_path("ProgramFiles")
            .or_else(|| env_path("ProgramW6432"))
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
        dirs.push(program_files.join("Unity/Hub/Editor"));
        let program_files_x86 = env_path("ProgramFiles(x86)")
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"));
        dirs.push(program_files_x86.join("Unity/Hub/Editor"));
    }
    dirs.push(home.join("Unity/Hub/Editor"));
    if is_macos {
        dirs.push(PathBuf::from("/Applications/Unity/Hub/Editor"));
    }
    let config = if is_macos {
        home.join("Library/Application Support/UnityHub")
    } else if is_windows {
        env_path("APPDATA")
            .unwrap_or_else(|| home.join("AppData/Roaming"))
            .join("UnityHub")
    } else {
        home.join(".config/UnityHub")
    };
    // The Hub stores its "Installs location" as a JSON string.
    if let Ok(text) = std::fs::read_to_string(config.join("secondaryInstallPath.json"))
        && let Ok(path) = serde_json::from_str::<String>(&text)
        && !path.is_empty()
    {
        dirs.insert(0, PathBuf::from(path));
    }
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|d| seen.insert(d.clone()));
    dirs
}

/// The data directory of the Hub installation of exactly `version`, if there is one.
pub fn installed_data(version: &str) -> Option<PathBuf> {
    hub_dirs()
        .iter()
        .find_map(|hub| data_dir(&hub.join(version)))
}

/// The user's home directory: `HOME`, else (Windows) `USERPROFILE`.
pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|h| !h.is_empty()))
        .map(PathBuf::from)
        .unwrap_or_else(|| "/".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"").unwrap();
    }

    #[test]
    fn api_reference_modules_are_the_reference_platforms_only() {
        let root = std::env::temp_dir().join(format!("unbound-apiref-{}", std::process::id()));
        let data = root.join("Editor/Data");
        for rel in [
            "Managed/UnityEditor.Graphs.dll",
            "PlaybackEngines/AndroidPlayer/UnityEditor.Android.Extensions.dll",
            "PlaybackEngines/AndroidPlayer/Unity.Android.Gradle.dll",
            "PlaybackEngines/LinuxStandaloneSupport/UnityEditor.LinuxStandalone.Extensions.dll",
            "PlaybackEngines/iOSSupport/UnityEditor.iOS.Extensions.dll",
            "PlaybackEngines/WebGLSupport/UnityEditor.WebGL.Extensions.dll",
            "PlaybackEngines/MacStandaloneSupport/UnityEditor.OSXStandalone.Extensions.dll",
        ] {
            touch(&data.join(rel));
        }
        assert!(has_api_reference_platforms(&data));
        let install = UnityInstall {
            data: data.clone(),
            version: "6000.0.71f1".parse().unwrap(),
        };
        let kept: Vec<String> = install
            .platform_modules()
            .iter()
            .filter(|module| is_api_reference_module(&data, module))
            .map(|module| {
                module
                    .strip_prefix(&data)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(
            kept,
            [
                "Managed/UnityEditor.Graphs.dll",
                "PlaybackEngines/AndroidPlayer/UnityEditor.Android.Extensions.dll",
                "PlaybackEngines/AndroidPlayer/Unity.Android.Gradle.dll",
                "PlaybackEngines/LinuxStandaloneSupport/UnityEditor.LinuxStandalone.Extensions.dll",
                "PlaybackEngines/iOSSupport/UnityEditor.iOS.Extensions.dll",
            ]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_install_without_a_reference_platform_or_of_another_os_is_not_the_reference() {
        let root = std::env::temp_dir().join(format!("unbound-notref-{}", std::process::id()));
        let data = root.join("Editor/Data");
        for platform in ["AndroidPlayer", "LinuxStandaloneSupport"] {
            std::fs::create_dir_all(data.join("PlaybackEngines").join(platform)).unwrap();
        }
        assert!(!has_api_reference_platforms(&data));
        // A macOS installation's data directory, even with every reference platform folder.
        let mac = root.join("Unity.app/Contents");
        for platform in API_REFERENCE_PLATFORMS {
            std::fs::create_dir_all(mac.join("PlaybackEngines").join(platform)).unwrap();
        }
        assert!(!has_api_reference_platforms(&mac));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn editor_executable_matches_bundle_and_unpacked_layouts() {
        let root = std::env::temp_dir().join(format!("unbound-edexe-{}", std::process::id()));
        let bundle_data = root.join("Unity.app/Contents");
        let bundle_bin = bundle_data.join("MacOS/Unity");
        touch(&bundle_bin);
        let bundle_install = UnityInstall {
            data: bundle_data,
            version: "6000.0.71f1".parse().unwrap(),
        };
        assert_eq!(bundle_install.editor_executable(), bundle_bin);

        let unpacked_data = root.join("Editor/Data");
        std::fs::create_dir_all(&unpacked_data).unwrap();
        let unpacked_install = UnityInstall {
            data: unpacked_data.clone(),
            version: "6000.0.71f1".parse().unwrap(),
        };
        #[cfg(target_os = "macos")]
        assert_eq!(
            unpacked_install.editor_executable(),
            unpacked_data.join("../Contents/MacOS/Unity")
        );
        #[cfg(windows)]
        assert_eq!(
            unpacked_install.editor_executable(),
            unpacked_data.join("../Unity.exe")
        );
        #[cfg(not(any(target_os = "macos", windows)))]
        assert_eq!(
            unpacked_install.editor_executable(),
            unpacked_data.join("../Unity")
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn windows_hub_dirs_include_program_files_fallback_and_secondary_install_path() {
        let root = std::env::temp_dir().join(format!("unbound-winhub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let appdata = root.join("Roaming");
        std::fs::create_dir_all(appdata.join("UnityHub")).unwrap();
        let custom = root.join("CustomEditors");
        std::fs::write(
            appdata.join("UnityHub/secondaryInstallPath.json"),
            serde_json::to_string(&custom.to_string_lossy()).unwrap(),
        )
        .unwrap();

        let pf = root.join("Program Files");
        let pf86 = root.join("Program Files (x86)");
        let home = root.join("User");
        let dirs = hub_dirs_with(&home, false, true, |key| match key {
            "ProgramFiles" => Some(pf.clone()),
            "ProgramFiles(x86)" => Some(pf86.clone()),
            "APPDATA" => Some(appdata.clone()),
            _ => None,
        });
        assert_eq!(
            dirs,
            vec![
                custom,
                pf.join("Unity/Hub/Editor"),
                pf86.join("Unity/Hub/Editor"),
                home.join("Unity/Hub/Editor"),
            ]
        );

        // `UnityInstall::at` also accepts `Unity.exe`.
        let editor = root.join("6000.0.71f1/Editor");
        let data = editor.join("Data");
        std::fs::create_dir_all(data.join("Managed")).unwrap();
        std::fs::create_dir_all(data.join("Resources")).unwrap();
        let exe = editor.join("Unity.exe");
        std::fs::write(&exe, b"").unwrap();
        let install = UnityInstall::at(&exe, "6000.0.71f1".parse().unwrap()).unwrap();
        assert_eq!(install.data, data);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn at_detects_install_version_from_directory_name_and_falls_back_when_unversioned() {
        let root = std::env::temp_dir().join(format!(
            "unbound-install-ver-dir-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);

        let versioned_data = root.join("6000.0.71f1/Editor/Data");
        std::fs::create_dir_all(versioned_data.join("Managed")).unwrap();
        std::fs::create_dir_all(versioned_data.join("Resources")).unwrap();
        let fallback: UnityVersion = "6000.0.76f1".parse().unwrap();
        let install = UnityInstall::at(&versioned_data, fallback).unwrap();
        assert_eq!(install.version, "6000.0.71f1".parse().unwrap());

        let unversioned_data = root.join("custom-unity/Editor/Data");
        std::fs::create_dir_all(unversioned_data.join("Managed")).unwrap();
        std::fs::create_dir_all(unversioned_data.join("Resources")).unwrap();
        let fallback_install = UnityInstall::at(&unversioned_data, fallback).unwrap();
        assert_eq!(fallback_install.version, fallback);

        // Numeric non-Unity directory names (e.g. `1.2`, `3.22.1`) must not override fallback.
        for non_unity in ["1.2", "3.22.1", "6000.0"] {
            let data = root.join(non_unity).join("Editor/Data");
            std::fs::create_dir_all(data.join("Managed")).unwrap();
            std::fs::create_dir_all(data.join("Resources")).unwrap();
            let detected = UnityInstall::at(&data, fallback).unwrap();
            assert_eq!(detected.version, fallback, "folder {non_unity}");
        }

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn at_detects_install_version_from_modules_json_and_info_plist() {
        let root = std::env::temp_dir().join(format!(
            "unbound-install-ver-meta-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let fallback: UnityVersion = "6000.0.76f1".parse().unwrap();

        // Renamed installation directory with Hub `modules.json` (open-jdk listed before Unity module).
        let custom_root = root.join("renamed-editor");
        let custom_data = custom_root.join("Editor/Data");
        std::fs::create_dir_all(custom_data.join("Managed")).unwrap();
        std::fs::create_dir_all(custom_data.join("Resources")).unwrap();
        std::fs::write(
            custom_root.join("modules.json"),
            r#"[
              {
                "id": "android-open-jdk-17.0.9+9",
                "downloadUrl": "https://download.unity3d.com/download_unity/open-jdk/open-jdk-linux-x64/jdk17.0.9-9_abc.zip"
              },
              {
                "id": "ios",
                "downloadUrl": "https://download.unity3d.com/download_unity/907bc2d768b5/LinuxEditorTargetInstaller/UnitySetup-iOS-Support-for-Editor-6000.0.71f1.tar.xz"
              }
            ]"#,
        )
        .unwrap();
        let from_modules = UnityInstall::at(&custom_data, fallback).unwrap();
        assert_eq!(from_modules.version, "6000.0.71f1".parse().unwrap());

        // Renamed macOS bundle with `Unity.app/Contents/Info.plist`.
        let mac_data = root.join("renamed-mac/Unity.app/Contents");
        std::fs::create_dir_all(mac_data.join("Managed")).unwrap();
        std::fs::create_dir_all(mac_data.join("Resources")).unwrap();
        std::fs::write(
            mac_data.join("Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>CFBundleVersion</key>
    <string>6000.0.71f1</string>
</dict>
</plist>"#,
        )
        .unwrap();
        let from_plist = UnityInstall::at(&mac_data, fallback).unwrap();
        assert_eq!(from_plist.version, "6000.0.71f1".parse().unwrap());

        #[cfg(unix)]
        {
            // Symlink directly to `Editor/Data` must resolve through canonicalized `data`
            // for both `modules.json` (renamed dir) and versioned parent directory names.
            let link_to_modules = root.join("linked-custom-data");
            std::os::unix::fs::symlink(&custom_data, &link_to_modules).unwrap();
            let from_link_meta = UnityInstall::at(&link_to_modules, fallback).unwrap();
            assert_eq!(from_link_meta.version, "6000.0.71f1".parse().unwrap());
            assert_eq!(
                from_link_meta.modules_json_revision().as_deref(),
                Some("907bc2d768b5")
            );

            let versioned_data = root.join("6000.0.71f1/Editor/Data");
            std::fs::create_dir_all(versioned_data.join("Managed")).unwrap();
            std::fs::create_dir_all(versioned_data.join("Resources")).unwrap();
            let link_to_dir = root.join("linked-versioned-data");
            std::os::unix::fs::symlink(&versioned_data, &link_to_dir).unwrap();
            let from_link_dir = UnityInstall::at(&link_to_dir, fallback).unwrap();
            assert_eq!(from_link_dir.version, "6000.0.71f1".parse().unwrap());
        }

        std::fs::remove_dir_all(&root).unwrap();
    }
}

/// The newest C# version a Roslyn release compiles (its `latest`), from Roslyn's release notes:
/// 3.0-3.7 C# 8, 3.8-3.11 C# 9, 4.0-4.3 C# 10, 4.4-4.7 C# 11, 4.8-4.10 C# 12, 4.11-4.13 C# 13,
/// later C# 14.
pub fn roslyn_language_max(major: u32, minor: u32) -> Option<&'static str> {
    Some(match (major, minor) {
        (3, 0..=7) => "8.0",
        (3, _) => "9.0",
        (4, 0..=3) => "10.0",
        (4, 4..=7) => "11.0",
        (4, 8..=10) => "12.0",
        (4, 11..=13) => "13.0",
        (4, _) | (5, _) => "14.0",
        _ => return None,
    })
}
