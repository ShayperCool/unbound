//! Project library and templates shared by the standalone Hub and the Editor.
//! This layer must be usable before the graphics device, Unity files or .NET are available.

mod desktop;
mod status;
pub use desktop::{pick_folder_native, show_startup_error};
pub use status::{HUB_PROTOCOL, attach_status, launched_from_hub, report_ready, report_status};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use unbound_compat::UnityVersion;

/// Download page for the .NET 10 Runtime shown when preflight detects .NET 10 is missing.
pub const DOTNET_DOWNLOAD_URL: &str = "https://dotnet.microsoft.com/en-us/download/dotnet/10.0";

/// Strips surrounding whitespace and matching quotes (such as from Windows Explorer "Copy as path")
/// and removes Windows verbatim prefixes (`\\?\C:\...` -> `C:\...`, `\\?\UNC\host\share` -> `\\host\share`).
pub fn sanitize_user_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    let unquoted = trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| {
            trimmed
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
        })
        .unwrap_or(trimmed)
        .trim();
    strip_windows_verbatim(Path::new(unquoted))
}

/// Removes Windows verbatim UNC prefixes (`\\?\C:\...` -> `C:\...`,
/// `\\?\UNC\host\share` -> `\\host\share`) so stored and spawned paths work cleanly across
/// Rust, CoreCLR, Roslyn, and Unity APIs.
pub fn strip_windows_verbatim(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{unc}"));
    }
    if let Some(plain) = text.strip_prefix(r"\\?\")
        && plain.as_bytes().get(1) == Some(&b':')
    {
        return PathBuf::from(plain);
    }
    path.to_path_buf()
}

pub fn canonical_clean(path: &Path) -> PathBuf {
    crate::canonical(path)
        .map(|p| strip_windows_verbatim(&p))
        .unwrap_or_else(|_| strip_windows_verbatim(path))
}

/// Built-in templates offered in the `New Project` screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProjectTemplate {
    #[default]
    ThreeDBuiltIn,
    ThreeDUrp,
    TwoDBuiltIn,
    TwoDUrp,
    Empty,
}

impl ProjectTemplate {
    pub const ALL: [Self; 5] = [
        Self::ThreeDBuiltIn,
        Self::TwoDBuiltIn,
        Self::ThreeDUrp,
        Self::TwoDUrp,
        Self::Empty,
    ];

    pub const fn title(self) -> &'static str {
        match self {
            Self::ThreeDBuiltIn => "3D (Built-in)",
            Self::TwoDBuiltIn => "2D (Built-in)",
            Self::ThreeDUrp => "3D (URP)",
            Self::TwoDUrp => "2D (URP)",
            Self::Empty => "Empty",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::ThreeDBuiltIn => {
                "3D scene with perspective Main Camera and Directional Light on Built-in RP."
            }
            Self::TwoDBuiltIn => {
                "2D orthographic camera setup with Sprite workflow on Built-in RP."
            }
            Self::ThreeDUrp => {
                "3D Universal Render Pipeline project with URP packages and SampleScene."
            }
            Self::TwoDUrp => {
                "2D Universal Render Pipeline project with 2D Sprite and URP packages."
            }
            Self::Empty => {
                "Minimal Unity 6000.0 project with an empty SampleScene and default settings."
            }
        }
    }
}

/// A single entry in `projects.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectEntry {
    pub name: String,
    pub path: PathBuf,
    pub unity_version: String,
    pub render_pipeline: String,
    pub last_opened_unix: u64,
    #[serde(default)]
    pub pinned: bool,
}

impl ProjectEntry {
    pub fn exists_on_disk(&self) -> bool {
        is_valid_unity_project(&self.path)
    }
}

/// Detected Unity Editor or cached Unbound reference installation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledEditor {
    pub version: String,
    pub path: PathBuf,
    pub source: &'static str,
}

/// Persisted list of recent Unbound projects (`projects.json`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProjectsStore {
    #[serde(default)]
    pub projects: Vec<ProjectEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_unity_path: Option<PathBuf>,
}

impl ProjectsStore {
    /// Standard per-OS location for `projects.json`:
    /// - macOS: `~/Library/Application Support/unbound/projects.json`
    /// - Linux: `$XDG_CONFIG_HOME/unbound/projects.json` or `~/.config/unbound/projects.json`
    /// - Windows: `%APPDATA%\unbound\projects.json`
    pub fn default_path() -> PathBuf {
        #[cfg(target_os = "macos")]
        {
            if let Ok(home) = std::env::var("HOME")
                && !home.is_empty()
            {
                return PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("unbound")
                    .join("projects.json");
            }
        }
        #[cfg(target_os = "windows")]
        {
            if let Ok(appdata) = std::env::var("APPDATA")
                && !appdata.is_empty()
            {
                return PathBuf::from(appdata).join("unbound").join("projects.json");
            }
        }
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
            && !xdg.is_empty()
        {
            return PathBuf::from(xdg).join("unbound").join("projects.json");
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.is_empty()
        {
            return PathBuf::from(home)
                .join(".config")
                .join("unbound")
                .join("projects.json");
        }
        std::env::temp_dir().join("unbound").join("projects.json")
    }

    pub fn load_from(path: &Path) -> Self {
        let mut store = std::fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_default();
        for proj in &mut store.projects {
            proj.path = strip_windows_verbatim(&proj.path);
        }
        if let Some(custom) = &mut store.custom_unity_path {
            *custom = strip_windows_verbatim(custom);
        }
        store
    }

    pub fn load_default() -> Self {
        Self::load_from(&Self::default_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_string_pretty(self)?;
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        std::fs::write(&tmp, body)?;
        std::fs::rename(&tmp, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })?;
        Ok(())
    }

    pub fn save_default(&self) -> Result<()> {
        self.save_to(&Self::default_path())
    }

    /// Inspects `project_dir` and updates or inserts its entry in memory with the current timestamp.
    pub fn record_opened(&mut self, project_dir: &Path) -> Result<ProjectEntry, String> {
        let canonical = canonical_clean(project_dir);
        let mut entry = inspect_unity_project(&canonical)?;
        if let Some(existing) = self.projects.iter_mut().find(|p| p.path == canonical) {
            entry.pinned = existing.pinned;
            *existing = entry.clone();
        } else {
            self.projects.push(entry.clone());
        }
        self.sort_by_recent();
        Ok(entry)
    }

    pub fn remove_path(&mut self, project_dir: &Path) {
        let canonical = canonical_clean(project_dir);
        self.projects
            .retain(|p| p.path != project_dir && p.path != canonical);
    }

    pub fn toggle_pin(&mut self, project_dir: &Path) {
        let canonical = canonical_clean(project_dir);
        if let Some(entry) = self
            .projects
            .iter_mut()
            .find(|p| p.path == project_dir || p.path == canonical)
        {
            entry.pinned = !entry.pinned;
        }
    }

    pub fn sort_by_recent(&mut self) {
        self.projects.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.last_opened_unix.cmp(&a.last_opened_unix))
                .then_with(|| {
                    a.name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase())
                })
        });
    }

    pub fn sort_by_name(&mut self) {
        self.projects.sort_by(|a, b| {
            b.pinned.cmp(&a.pinned).then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
        });
    }
}

/// Convenience helper for `unbound edit -p <dir>` to automatically record an opened project.
pub fn record_recent_project(project_dir: &Path) {
    let mut store = ProjectsStore::load_default();
    if store.record_opened(project_dir).is_ok() {
        let _ = store.save_default();
    }
}

/// Returns `true` if `dir` looks like a Unity project (`Assets/` and `ProjectSettings/`).
pub fn is_valid_unity_project(dir: &Path) -> bool {
    dir.join("Assets").is_dir() && dir.join("ProjectSettings").is_dir()
}

/// Validates and extracts metadata from an existing Unity project directory.
pub fn inspect_unity_project(dir: &Path) -> Result<ProjectEntry, String> {
    if !dir.exists() {
        return Err(format!("Directory does not exist: {}", dir.display()));
    }
    if !is_valid_unity_project(dir) {
        return Err(format!(
            "Not a valid Unity project (missing Assets/ or ProjectSettings/): {}",
            dir.display()
        ));
    }
    let name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Unity Project")
        .to_string();
    let unity_version =
        read_project_version(dir).unwrap_or_else(|| unbound_compat::DEFAULT_RELEASE.into());
    let render_pipeline = detect_render_pipeline(dir);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Ok(ProjectEntry {
        name,
        path: dir.to_path_buf(),
        unity_version,
        render_pipeline,
        last_opened_unix: now,
        pinned: false,
    })
}

pub fn read_project_version(dir: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(dir.join("ProjectSettings/ProjectVersion.txt")).ok()?;
    for line in raw.lines() {
        if let Some(rest) = line.trim().strip_prefix("m_EditorVersion:") {
            let v = rest.trim();
            if !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

fn detect_render_pipeline(dir: &Path) -> String {
    let manifest = std::fs::read_to_string(dir.join("Packages/manifest.json")).unwrap_or_default();
    let has_urp = manifest.contains("com.unity.render-pipelines.universal");
    let has_hdrp = manifest.contains("com.unity.render-pipelines.high-definition");
    let has_2d = manifest.contains("com.unity.2d.sprite")
        || manifest.contains("com.unity.feature.2d")
        || manifest.contains("com.unity.2d.tilemap");
    if has_hdrp {
        "HDRP".into()
    } else if has_urp && has_2d {
        "URP · 2D".into()
    } else if has_urp {
        "URP".into()
    } else if has_2d {
        "2D".into()
    } else {
        "Built-in".into()
    }
}

/// Scans standard Unity Hub locations and the Unbound editor cache for available editor versions.
pub fn detect_installed_editors() -> Vec<InstalledEditor> {
    scan_installed_editors_in(
        &crate::install::hub_dirs(),
        &crate::cache_root().join("editors"),
    )
}

fn scan_installed_editors_in(
    hub_dirs: &[PathBuf],
    cache_editors_dir: &Path,
) -> Vec<InstalledEditor> {
    let mut found = Vec::new();
    let mut seen_roots = std::collections::HashSet::new();
    for dir in hub_dirs {
        let key = canonical_clean(dir);
        if !seen_roots.insert(key) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir()
                && let Some(ver) = p.file_name().and_then(|s| s.to_str())
                && !ver.starts_with('.')
            {
                found.push(InstalledEditor {
                    version: ver.to_string(),
                    path: strip_windows_verbatim(&p),
                    source: "Unity Hub",
                });
            }
        }
    }

    for (ver, root_dir) in crate::editor_archive::cached_versions_in(cache_editors_dir) {
        found.push(InstalledEditor {
            version: ver.to_string(),
            path: strip_windows_verbatim(&root_dir),
            source: "Unbound Cache",
        });
    }

    found.sort_by(|a, b| b.version.cmp(&a.version).then_with(|| a.path.cmp(&b.path)));
    found
}

/// Scaffolds a clean, valid Unity `6000.0.0f1` project at `parent_dir/name` using `template`.
pub fn scaffold_project(
    parent_dir: &Path,
    name: &str,
    unity_version: &str,
    template: ProjectTemplate,
) -> Result<PathBuf> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        anyhow::bail!("Project name must not be empty.");
    }
    if trimmed.contains(['/', '\\', ':'])
        || trimmed.chars().any(char::is_control)
        || trimmed == "."
        || trimmed == ".."
    {
        anyhow::bail!("Project name contains invalid path characters.");
    }
    let project_dir = parent_dir.join(trimmed);
    if project_dir.exists() {
        anyhow::bail!("Target directory already exists: {}", project_dir.display());
    }

    let version = if unity_version.trim().is_empty() {
        unbound_compat::DEFAULT_RELEASE
    } else {
        unity_version.trim()
    };

    anyhow::ensure!(
        !version.chars().any(char::is_control),
        "Invalid Unity version"
    );
    version
        .parse::<UnityVersion>()
        .context("Invalid Unity version")?;
    std::fs::create_dir_all(parent_dir)?;
    // Claim the empty directory atomically, even if another launch raced our existence check.
    std::fs::create_dir(&project_dir)
        .with_context(|| format!("Creating project at {}", project_dir.display()))?;
    let assets_scenes = project_dir.join("Assets/Scenes");
    let packages_dir = project_dir.join("Packages");
    let settings_dir = project_dir.join("ProjectSettings");
    std::fs::create_dir_all(&assets_scenes)?;
    std::fs::create_dir_all(&packages_dir)?;
    std::fs::create_dir_all(&settings_dir)?;

    // 1. ProjectVersion.txt
    std::fs::write(
        settings_dir.join("ProjectVersion.txt"),
        format!(
            "m_EditorVersion: {version}\nm_EditorVersionWithRevision: {version} (000000000000)\n"
        ),
    )?;

    // 2. Packages/manifest.json
    let manifest_deps = match template {
        ProjectTemplate::ThreeDBuiltIn => {
            r#"    "com.unity.ugui": "2.0.0",
    "com.unity.modules.animation": "1.0.0",
    "com.unity.modules.audio": "1.0.0",
    "com.unity.modules.imageconversion": "1.0.0",
    "com.unity.modules.imgui": "1.0.0",
    "com.unity.modules.jsonserialize": "1.0.0",
    "com.unity.modules.particlesystem": "1.0.0",
    "com.unity.modules.physics": "1.0.0",
    "com.unity.modules.physics2d": "1.0.0",
    "com.unity.modules.ui": "1.0.0",
    "com.unity.modules.uielements": "1.0.0""#
        }
        ProjectTemplate::TwoDBuiltIn => {
            r#"    "com.unity.2d.sprite": "1.0.0",
    "com.unity.ugui": "2.0.0",
    "com.unity.modules.animation": "1.0.0",
    "com.unity.modules.audio": "1.0.0",
    "com.unity.modules.imageconversion": "1.0.0",
    "com.unity.modules.imgui": "1.0.0",
    "com.unity.modules.jsonserialize": "1.0.0",
    "com.unity.modules.particlesystem": "1.0.0",
    "com.unity.modules.physics2d": "1.0.0",
    "com.unity.modules.ui": "1.0.0",
    "com.unity.modules.uielements": "1.0.0""#
        }
        ProjectTemplate::ThreeDUrp => {
            r#"    "com.unity.render-pipelines.universal": "17.0.4",
    "com.unity.ugui": "2.0.0",
    "com.unity.modules.animation": "1.0.0",
    "com.unity.modules.audio": "1.0.0",
    "com.unity.modules.imageconversion": "1.0.0",
    "com.unity.modules.imgui": "1.0.0",
    "com.unity.modules.jsonserialize": "1.0.0",
    "com.unity.modules.particlesystem": "1.0.0",
    "com.unity.modules.physics": "1.0.0",
    "com.unity.modules.ui": "1.0.0",
    "com.unity.modules.uielements": "1.0.0""#
        }
        ProjectTemplate::TwoDUrp => {
            r#"    "com.unity.render-pipelines.universal": "17.0.4",
    "com.unity.2d.sprite": "1.0.0",
    "com.unity.ugui": "2.0.0",
    "com.unity.modules.animation": "1.0.0",
    "com.unity.modules.audio": "1.0.0",
    "com.unity.modules.imageconversion": "1.0.0",
    "com.unity.modules.imgui": "1.0.0",
    "com.unity.modules.jsonserialize": "1.0.0",
    "com.unity.modules.particlesystem": "1.0.0",
    "com.unity.modules.physics2d": "1.0.0",
    "com.unity.modules.ui": "1.0.0",
    "com.unity.modules.uielements": "1.0.0""#
        }
        ProjectTemplate::Empty => {
            r#"    "com.unity.modules.audio": "1.0.0",
    "com.unity.modules.imageconversion": "1.0.0",
    "com.unity.modules.jsonserialize": "1.0.0""#
        }
    };
    std::fs::write(
        packages_dir.join("manifest.json"),
        format!("{{\n  \"dependencies\": {{\n{manifest_deps}\n  }}\n}}\n"),
    )?;

    // 3. ProjectSettings/ProjectSettings.asset
    let safe_name = trimmed.replace(['"', '\n', '\r', ':'], "");
    let product_guid = deterministic_hex_guid(&safe_name);
    let default_behavior_mode = if matches!(
        template,
        ProjectTemplate::TwoDBuiltIn | ProjectTemplate::TwoDUrp
    ) {
        1
    } else {
        0
    };
    std::fs::write(
        settings_dir.join("ProjectSettings.asset"),
        format!(
            "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!129 &1\n\
PlayerSettings:\n\
  m_ObjectHideFlags: 0\n\
  serializedVersion: 28\n\
  productGUID: {product_guid}\n\
  defaultScreenOrientation: 4\n\
  companyName: DefaultCompany\n\
  productName: {safe_name}\n\
  bundleVersion: 0.1.0\n\
  defaultScreenWidth: 1280\n\
  defaultScreenHeight: 720\n\
  defaultScreenWidthWeb: 960\n\
  defaultScreenHeightWeb: 600\n\
  m_ActiveColorSpace: 1\n\
  allowedAutorotateToPortrait: 1\n\
  allowedAutorotateToPortraitUpsideDown: 1\n\
  allowedAutorotateToLandscapeRight: 1\n\
  allowedAutorotateToLandscapeLeft: 1\n\
  apiCompatibilityLevel: 6\n\
  activeInputHandler: 0\n\
  allowUnsafeCode: 0\n"
        ),
    )?;

    // 4. EditorSettings.asset
    std::fs::write(
        settings_dir.join("EditorSettings.asset"),
        format!(
            "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!159 &1\n\
EditorSettings:\n\
  m_ObjectHideFlags: 0\n\
  serializedVersion: 15\n\
  m_SerializationMode: 2\n\
  m_LineEndingsForNewScripts: 1\n\
  m_DefaultBehaviorMode: {default_behavior_mode}\n\
  m_SpritePackerMode: 0\n\
  m_EnterPlayModeOptionsEnabled: 0\n\
  m_EnterPlayModeOptions: 0\n"
        ),
    )?;

    // 5. TagManager.asset
    std::fs::write(
        settings_dir.join("TagManager.asset"),
        "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!78 &1\n\
TagManager:\n\
  serializedVersion: 3\n\
  tags: []\n\
  layers:\n\
  - Default\n\
  - TransparentFX\n\
  - Ignore Raycast\n\
  - \n\
  - Water\n\
  - UI\n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  - \n\
  m_SortingLayers:\n\
  - name: Default\n\
    uniqueID: 0\n\
    locked: 0\n\
  m_RenderingLayers:\n\
  - Default\n",
    )?;

    // 6. EditorBuildSettings.asset
    let scene_guid = "a1b2c3d4e5f647890123456789abcdef";
    std::fs::write(
        settings_dir.join("EditorBuildSettings.asset"),
        format!(
            "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!1045 &1\n\
EditorBuildSettings:\n\
  m_ObjectHideFlags: 0\n\
  serializedVersion: 2\n\
  m_Scenes:\n\
  - enabled: 1\n\
    path: Assets/Scenes/SampleScene.unity\n\
    guid: {scene_guid}\n\
  m_configObjects: {{}}\n\
  m_UseUCBPForAssetBundles: 0\n"
        ),
    )?;

    // 7. QualitySettings.asset & GraphicsSettings.asset
    std::fs::write(
        settings_dir.join("QualitySettings.asset"),
        "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!47 &1\n\
QualitySettings:\n\
  m_ObjectHideFlags: 0\n\
  serializedVersion: 5\n\
  m_CurrentQuality: 0\n\
  m_QualitySettings:\n\
  - serializedVersion: 4\n\
    name: High\n\
    pixelLightCount: 4\n\
    shadows: 2\n\
    shadowResolution: 2\n\
    shadowProjection: 1\n\
    shadowCascades: 4\n\
    shadowDistance: 150\n\
    shadowNearPlaneOffset: 3\n\
    shadowCascade2Split: 0.33333334\n\
    shadowCascade4Split: {x: 0.06666667, y: 0.2, z: 0.46666667}\n\
    shadowmaskMode: 0\n\
    skinWeights: 4\n\
    globalTextureMipmapLimit: 0\n\
    textureMipmapLimitSettings: []\n\
    anisotropicTextures: 1\n\
    antiAliasing: 0\n\
    softParticles: 1\n\
    softVegetation: 1\n\
    realtimeReflectionProbes: 1\n\
    billboardsFaceCameraPosition: 1\n\
    vSyncCount: 1\n\
    realtimeGICPUUsage: 25\n\
    lodBias: 1.5\n\
    maximumLODLevel: 0\n\
    enableLODCrossFade: 1\n\
    customRenderPipeline: {fileID: 0}\n\
    excludedTargetPlatforms: []\n",
    )?;
    std::fs::write(
        settings_dir.join("GraphicsSettings.asset"),
        "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!30 &1\n\
GraphicsSettings:\n\
  m_ObjectHideFlags: 0\n\
  serializedVersion: 16\n\
  m_Deferred:\n\
    m_Mode: 1\n\
    m_Shader: {fileID: 69, guid: 0000000000000000f000000000000000, type: 0}\n\
  m_DeferredReflections:\n\
    m_Mode: 1\n\
    m_Shader: {fileID: 74, guid: 0000000000000000f000000000000000, type: 0}\n\
  m_ScreenSpaceShadows:\n\
    m_Mode: 1\n\
    m_Shader: {fileID: 64, guid: 0000000000000000f000000000000000, type: 0}\n\
  m_DepthNormals:\n\
    m_Mode: 1\n\
    m_Shader: {fileID: 62, guid: 0000000000000000f000000000000000, type: 0}\n\
  m_MotionVectors:\n\
    m_Mode: 1\n\
    m_Shader: {fileID: 75, guid: 0000000000000000f000000000000000, type: 0}\n\
  m_LightHalo:\n\
    m_Mode: 1\n\
    m_Shader: {fileID: 105, guid: 0000000000000000f000000000000000, type: 0}\n\
  m_LensFlare:\n\
    m_Mode: 1\n\
    m_Shader: {fileID: 102, guid: 0000000000000000f000000000000000, type: 0}\n\
  m_VideoShadersIncludeMode: 2\n\
  m_AlwaysIncludedShaders:\n\
  - {fileID: 7, guid: 0000000000000000f000000000000000, type: 0}\n\
  - {fileID: 15104, guid: 0000000000000000f000000000000000, type: 0}\n\
  - {fileID: 15105, guid: 0000000000000000f000000000000000, type: 0}\n\
  - {fileID: 15106, guid: 0000000000000000f000000000000000, type: 0}\n\
  - {fileID: 10753, guid: 0000000000000000f000000000000000, type: 0}\n\
  - {fileID: 10770, guid: 0000000000000000f000000000000000, type: 0}\n\
  - {fileID: 10783, guid: 0000000000000000f000000000000000, type: 0}\n\
  m_PreloadedShaders: []\n\
  m_PreloadShadersBatchTimeLimit: -1\n\
  m_SpritesDefaultMaterial: {fileID: 10754, guid: 0000000000000000f000000000000000, type: 0}\n\
  m_CustomRenderPipeline: {fileID: 0}\n\
  m_TransparencySortMode: 0\n\
  m_TransparencySortAxis: {x: 0, y: 0, z: 1}\n\
  m_DefaultRenderingPath: 1\n\
  m_DefaultMobileRenderingPath: 1\n\
  m_TierSettings: []\n\
  m_LightmapStripping: 0\n\
  m_FogStripping: 0\n\
  m_InstancingStripping: 0\n\
  m_BrgStripping: 0\n\
  m_LightmapKeepPlain: 1\n\
  m_LightmapKeepDirCombined: 1\n\
  m_LightmapKeepDynamicPlain: 1\n\
  m_LightmapKeepDynamicDirCombined: 1\n\
  m_LightmapKeepShadowMask: 1\n\
  m_LightmapKeepSubtractive: 1\n\
  m_FogKeepLinear: 1\n\
  m_FogKeepExp: 1\n\
  m_FogKeepExp2: 1\n\
  m_AlbedoSwatchInfos: []\n\
  m_RenderPipelineGlobalSettingsMap: {}\n\
  m_LightsUseLinearIntensity: 0\n\
  m_LightsUseColorTemperature: 0\n\
  m_LogWhenShaderIsCompiled: 0\n\
  m_LightProbeOutsideHullStrategy: 1\n\
  m_CameraRelativeLightCulling: 0\n\
  m_CameraRelativeShadowCulling: 0\n",
    )?;

    // 8. InputManager.asset, DynamicsManager.asset, Physics2DSettings.asset, TimeManager.asset, AudioManager.asset
    std::fs::write(
        settings_dir.join("InputManager.asset"),
        build_default_input_manager_yaml(),
    )?;
    std::fs::write(
        settings_dir.join("DynamicsManager.asset"),
        DEFAULT_DYNAMICS_MANAGER_YAML,
    )?;
    std::fs::write(
        settings_dir.join("Physics2DSettings.asset"),
        DEFAULT_PHYSICS_2D_SETTINGS_YAML,
    )?;
    std::fs::write(
        settings_dir.join("TimeManager.asset"),
        DEFAULT_TIME_MANAGER_YAML,
    )?;
    std::fs::write(
        settings_dir.join("AudioManager.asset"),
        DEFAULT_AUDIO_MANAGER_YAML,
    )?;

    // 9. Assets/Scenes.meta + SampleScene.unity + SampleScene.unity.meta
    std::fs::write(
        project_dir.join("Assets/Scenes.meta"),
        "fileFormatVersion: 2\nguid: 11223344556677889900aabbccddeeff\nfolderAsset: yes\nDefaultImporter:\n  userData: \n",
    )?;
    let scene_yaml = build_sample_scene_yaml(template);
    std::fs::write(assets_scenes.join("SampleScene.unity"), scene_yaml)?;
    std::fs::write(
        assets_scenes.join("SampleScene.unity.meta"),
        format!("fileFormatVersion: 2\nguid: {scene_guid}\nDefaultImporter:\n  userData: \n"),
    )?;

    Ok(project_dir)
}

const DEFAULT_DYNAMICS_MANAGER_YAML: &str = "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!55 &1\n\
PhysicsManager:\n\
  m_ObjectHideFlags: 0\n\
  serializedVersion: 23\n\
  m_Gravity: {x: 0, y: -9.81, z: 0}\n\
  m_DefaultMaterial: {fileID: 0}\n\
  m_BounceThreshold: 2\n\
  m_DefaultMaxDepenetrationVelocity: 10\n\
  m_SleepThreshold: 0.005\n\
  m_DefaultContactOffset: 0.01\n\
  m_DefaultSolverIterations: 6\n\
  m_DefaultSolverVelocityIterations: 1\n\
  m_QueriesHitBackfaces: 0\n\
  m_QueriesHitTriggers: 1\n\
  m_EnableAdaptiveForce: 0\n\
  m_ClothInterCollisionDistance: 0.1\n\
  m_ClothInterCollisionStiffness: 0.2\n\
  m_LayerCollisionMatrix: ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff\n\
  m_SimulationMode: 0\n\
  m_AutoSyncTransforms: 0\n\
  m_ReuseCollisionCallbacks: 0\n\
  m_InvokeCollisionCallbacks: 1\n\
  m_ClothInterCollisionSettingsToggle: 0\n\
  m_ClothGravity: {x: 0, y: -9.81, z: 0}\n\
  m_ContactPairsMode: 0\n\
  m_BroadphaseType: 0\n\
  m_WorldBounds:\n\
    m_Center: {x: 0, y: 0, z: 0}\n\
    m_Extent: {x: 256, y: 256, z: 256}\n\
  m_WorldSubdivisions: 8\n\
  m_FrictionType: 0\n\
  m_EnableEnhancedDeterminism: 0\n\
  m_ImprovedPatchFriction: 0\n\
  m_GenerateOnTriggerStayEvents: 1\n\
  m_SolverType: 0\n\
  m_DefaultMaxAngularSpeed: 50\n\
  m_ScratchBufferChunkCount: 4\n\
  m_CurrentBackendId: 4072204805\n\
  m_FastMotionThreshold: 3.4028235e+38\n\
  m_SceneBuffersReleaseInterval: 0\n\
  m_ReleaseSceneBuffers: 0\n\
  m_LogVerbosity: 3\n\
  m_IncrementalStaticBroadphase: 1\n";

const DEFAULT_PHYSICS_2D_SETTINGS_YAML: &str = "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!19 &1\n\
Physics2DSettings:\n\
  m_ObjectHideFlags: 0\n\
  serializedVersion: 6\n\
  m_Gravity: {x: 0, y: -9.81}\n\
  m_DefaultMaterial: {fileID: 0}\n\
  m_VelocityIterations: 8\n\
  m_PositionIterations: 3\n\
  m_BounceThreshold: 1\n\
  m_MaxLinearCorrection: 0.2\n\
  m_MaxAngularCorrection: 8\n\
  m_MaxTranslationSpeed: 100\n\
  m_MaxRotationSpeed: 360\n\
  m_BaumgarteScale: 0.2\n\
  m_BaumgarteTimeOfImpactScale: 0.75\n\
  m_TimeToSleep: 0.5\n\
  m_LinearSleepTolerance: 0.01\n\
  m_AngularSleepTolerance: 2\n\
  m_DefaultContactOffset: 0.01\n\
  m_ContactThreshold: 0\n\
  m_JobOptions:\n\
    serializedVersion: 2\n\
    useMultithreading: 0\n\
    useConsistencySorting: 0\n\
    m_InterpolationPosesPerJob: 100\n\
    m_NewContactsPerJob: 30\n\
    m_CollideContactsPerJob: 100\n\
    m_ClearFlagsPerJob: 200\n\
    m_ClearBodyForcesPerJob: 200\n\
    m_SyncDiscreteFixturesPerJob: 50\n\
    m_SyncContinuousFixturesPerJob: 50\n\
    m_FindNearestContactsPerJob: 100\n\
    m_UpdateTriggerContactsPerJob: 100\n\
    m_IslandSolverCostThreshold: 100\n\
    m_IslandSolverBodyCostScale: 1\n\
    m_IslandSolverContactCostScale: 10\n\
    m_IslandSolverJointCostScale: 10\n\
    m_IslandSolverBodiesPerJob: 50\n\
    m_IslandSolverContactsPerJob: 50\n\
  m_SimulationMode: 0\n\
  m_SimulationLayers:\n\
    serializedVersion: 2\n\
    m_Bits: 4294967295\n\
  m_MaxSubStepCount: 4\n\
  m_MinSubStepFPS: 30\n\
  m_UseSubStepping: 0\n\
  m_UseSubStepContacts: 0\n\
  m_QueriesHitTriggers: 1\n\
  m_QueriesStartInColliders: 1\n\
  m_CallbacksOnDisable: 1\n\
  m_ReuseCollisionCallbacks: 1\n\
  m_AutoSyncTransforms: 0\n\
  m_GizmoOptions: 10\n\
  m_LayerCollisionMatrix: ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff\n";

const DEFAULT_TIME_MANAGER_YAML: &str = "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!5 &1\n\
TimeManager:\n\
  m_ObjectHideFlags: 0\n\
  serializedVersion: 2\n\
  Fixed Timestep:\n\
    m_Count: 2822399\n\
    m_Rate:\n\
      m_Denominator: 1\n\
      m_Numerator: 141120000\n\
  Maximum Allowed Timestep: 0.33333334\n\
  m_TimeScale: 1\n\
  Maximum Particle Timestep: 0.03\n";

const DEFAULT_AUDIO_MANAGER_YAML: &str = "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!11 &1\n\
AudioManager:\n\
  m_ObjectHideFlags: 0\n\
  serializedVersion: 2\n\
  m_Volume: 1\n\
  Rolloff Scale: 1\n\
  Doppler Factor: 1\n\
  Default Speaker Mode: 2\n\
  m_SampleRate: 0\n\
  m_DSPBufferSize: 1024\n\
  m_VirtualVoiceCount: 512\n\
  m_RealVoiceCount: 32\n\
  m_EnableOutputSuspension: 1\n\
  m_SpatializerPlugin: \n\
  m_AmbisonicDecoderPlugin: \n\
  m_DisableAudio: 0\n\
  m_VirtualizeEffects: 1\n\
  m_RequestedDSPBufferSize: 0\n";

fn deterministic_hex_guid(seed: &str) -> String {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x9e37_79b9_7f4a_7c15;
    for b in seed.bytes() {
        h1 ^= u64::from(b);
        h1 = h1.wrapping_mul(0x0100_0000_01b3);
        h2 ^= u64::from(b).wrapping_mul(0x9e37);
        h2 = h2.rotate_left(7).wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h1:016x}{h2:016x}")
}

fn build_default_input_manager_yaml() -> String {
    use std::fmt::Write as _;
    // Standard 18 Unity 6000.0 default input axes.
    const AXES: &[(&str, &str, &str, &str, &str, f32, f32, f32, u8, u8, u8, u8)] = &[
        (
            "Horizontal",
            "left",
            "right",
            "a",
            "d",
            3.0,
            0.001,
            3.0,
            1,
            0,
            0,
            0,
        ),
        (
            "Vertical", "down", "up", "s", "w", 3.0, 0.001, 3.0, 1, 0, 0, 0,
        ),
        (
            "Fire1",
            "",
            "left ctrl",
            "",
            "mouse 0",
            1000.0,
            0.001,
            1000.0,
            0,
            0,
            0,
            0,
        ),
        (
            "Fire2", "", "left alt", "", "mouse 1", 1000.0, 0.001, 1000.0, 0, 0, 0, 0,
        ),
        (
            "Fire3",
            "",
            "left shift",
            "",
            "mouse 2",
            1000.0,
            0.001,
            1000.0,
            0,
            0,
            0,
            0,
        ),
        (
            "Jump", "", "space", "", "", 1000.0, 0.001, 1000.0, 0, 0, 0, 0,
        ),
        ("Mouse X", "", "", "", "", 0.0, 0.0, 0.1, 0, 0, 1, 0),
        ("Mouse Y", "", "", "", "", 0.0, 0.0, 0.1, 0, 0, 1, 1),
        (
            "Mouse ScrollWheel",
            "",
            "",
            "",
            "",
            0.0,
            0.0,
            0.1,
            0,
            0,
            1,
            2,
        ),
        ("Horizontal", "", "", "", "", 0.0, 0.19, 1.0, 0, 0, 2, 0),
        ("Vertical", "", "", "", "", 0.0, 0.19, 1.0, 0, 1, 2, 1),
        (
            "Fire1",
            "",
            "joystick button 0",
            "",
            "",
            1000.0,
            0.001,
            1000.0,
            0,
            0,
            0,
            0,
        ),
        (
            "Fire2",
            "",
            "joystick button 1",
            "",
            "",
            1000.0,
            0.001,
            1000.0,
            0,
            0,
            0,
            0,
        ),
        (
            "Fire3",
            "",
            "joystick button 2",
            "",
            "",
            1000.0,
            0.001,
            1000.0,
            0,
            0,
            0,
            0,
        ),
        (
            "Jump",
            "",
            "joystick button 3",
            "",
            "",
            1000.0,
            0.001,
            1000.0,
            0,
            0,
            0,
            0,
        ),
        (
            "Submit",
            "",
            "return",
            "",
            "joystick button 0",
            1000.0,
            0.001,
            1000.0,
            0,
            0,
            0,
            0,
        ),
        (
            "Submit", "", "enter", "", "space", 1000.0, 0.001, 1000.0, 0, 0, 0, 0,
        ),
        (
            "Cancel",
            "",
            "escape",
            "",
            "joystick button 1",
            1000.0,
            0.001,
            1000.0,
            0,
            0,
            0,
            0,
        ),
    ];
    let mut out = String::from(
        "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!13 &1\n\
InputManager:\n\
  m_ObjectHideFlags: 0\n\
  serializedVersion: 2\n\
  m_Axes:\n",
    );
    for &(name, neg, pos, alt_neg, alt_pos, grav, dead, sens, snap, inv, ty, axis) in AXES {
        let _ = writeln!(out, "  - serializedVersion: 3");
        let _ = writeln!(out, "    m_Name: {name}");
        let _ = writeln!(out, "    descriptiveName: ");
        let _ = writeln!(out, "    descriptiveNegativeName: ");
        let _ = writeln!(out, "    negativeButton: {neg}");
        let _ = writeln!(out, "    positiveButton: {pos}");
        let _ = writeln!(out, "    altNegativeButton: {alt_neg}");
        let _ = writeln!(out, "    altPositiveButton: {alt_pos}");
        let _ = writeln!(out, "    gravity: {grav}");
        let _ = writeln!(out, "    dead: {dead}");
        let _ = writeln!(out, "    sensitivity: {sens}");
        let _ = writeln!(out, "    snap: {snap}");
        let _ = writeln!(out, "    invert: {inv}");
        let _ = writeln!(out, "    type: {ty}");
        let _ = writeln!(out, "    axis: {axis}");
        let _ = writeln!(out, "    joyNum: 0");
    }
    out.push_str("  m_UsePhysicalKeys: 1\n");
    out
}

fn build_sample_scene_yaml(template: ProjectTemplate) -> String {
    let is_2d = matches!(
        template,
        ProjectTemplate::TwoDBuiltIn | ProjectTemplate::TwoDUrp
    );
    let is_3d = matches!(
        template,
        ProjectTemplate::ThreeDBuiltIn | ProjectTemplate::ThreeDUrp
    );
    let has_camera = !matches!(template, ProjectTemplate::Empty);
    let ortho_flag = if is_2d { 1 } else { 0 };
    let clear_flags = if is_2d { 2 } else { 1 };
    let cam_y = if is_2d { 0.0 } else { 1.0 };
    let skybox_ref = if is_3d {
        "{fileID: 10304, guid: 0000000000000000f000000000000000, type: 0}"
    } else {
        "{fileID: 0}"
    };
    let sun_ref = if is_3d {
        "{fileID: 2002}"
    } else {
        "{fileID: 0}"
    };

    let mut out = format!(
        "%YAML 1.1\n\
%TAG !u! tag:unity3d.com,2011:\n\
--- !u!29 &1\n\
OcclusionCullingSettings:\n\
  m_ObjectHideFlags: 0\n\
  serializedVersion: 2\n\
  m_OcclusionBakeSettings:\n\
    smallestOccluder: 5\n\
    smallestHole: 0.25\n\
    backfaceThreshold: 100\n\
  m_SceneGUID: 00000000000000000000000000000000\n\
  m_OcclusionCullingData: {{fileID: 0}}\n\
--- !u!104 &2\n\
RenderSettings:\n\
  m_ObjectHideFlags: 0\n\
  serializedVersion: 10\n\
  m_Fog: 0\n\
  m_FogColor: {{r: 0.5, g: 0.5, b: 0.5, a: 1}}\n\
  m_FogMode: 3\n\
  m_FogDensity: 0.01\n\
  m_LinearFogStart: 0\n\
  m_LinearFogEnd: 300\n\
  m_AmbientSkyColor: {{r: 0.212, g: 0.227, b: 0.259, a: 1}}\n\
  m_AmbientEquatorColor: {{r: 0.114, g: 0.125, b: 0.133, a: 1}}\n\
  m_AmbientGroundColor: {{r: 0.047, g: 0.043, b: 0.035, a: 1}}\n\
  m_AmbientIntensity: 1\n\
  m_AmbientMode: 0\n\
  m_SubtractiveShadowColor: {{r: 0.42, g: 0.478, b: 0.627, a: 1}}\n\
  m_SkyboxMaterial: {skybox_ref}\n\
  m_HaloStrength: 0.5\n\
  m_FlareStrength: 1\n\
  m_FlareFadeSpeed: 3\n\
  m_HaloTexture: {{fileID: 0}}\n\
  m_SpotCookie: {{fileID: 10001, guid: 0000000000000000e000000000000000, type: 0}}\n\
  m_DefaultReflectionMode: 0\n\
  m_DefaultReflectionResolution: 128\n\
  m_ReflectionBounces: 1\n\
  m_ReflectionIntensity: 1\n\
  m_CustomReflection: {{fileID: 0}}\n\
  m_Sun: {sun_ref}\n\
  m_UseRadianceAmbientProbe: 0\n\
--- !u!157 &3\n\
LightmapSettings:\n\
  m_ObjectHideFlags: 0\n\
  serializedVersion: 13\n\
  m_BakeOnSceneLoad: 0\n\
  m_GISettings:\n\
    serializedVersion: 2\n\
    m_BounceScale: 1\n\
    m_IndirectOutputScale: 1\n\
    m_AlbedoBoost: 1\n\
    m_EnvironmentLightingMode: 0\n\
    m_EnableBakedLightmaps: 1\n\
    m_EnableRealtimeLightmaps: 0\n\
  m_LightingDataAsset: {{fileID: 20201, guid: 0000000000000000f000000000000000, type: 0}}\n\
  m_LightingSettings: {{fileID: 0}}\n\
--- !u!196 &4\n\
NavMeshSettings:\n\
  serializedVersion: 2\n\
  m_ObjectHideFlags: 0\n\
  m_BuildSettings:\n\
    serializedVersion: 3\n\
    agentTypeID: 0\n\
    agentRadius: 0.5\n\
    agentHeight: 2\n\
    agentSlope: 45\n\
    agentClimb: 0.4\n\
    ledgeDropHeight: 0\n\
    maxJumpAcrossDistance: 0\n\
    minRegionArea: 2\n\
    manualCellSize: 0\n\
    cellSize: 0.16666667\n\
    manualTileSize: 0\n\
    tileSize: 256\n\
    buildHeightMesh: 0\n\
    maxJobWorkers: 0\n\
    preserveTilesOutsideBounds: 0\n\
    debug:\n\
      m_Flags: 0\n\
  m_NavMeshData: {{fileID: 0}}\n"
    );

    if has_camera {
        out.push_str(&format!(
            "--- !u!1 &1000\n\
GameObject:\n\
  m_ObjectHideFlags: 0\n\
  m_CorrespondingSourceObject: {{fileID: 0}}\n\
  m_PrefabInstance: {{fileID: 0}}\n\
  m_PrefabAsset: {{fileID: 0}}\n\
  serializedVersion: 6\n\
  m_Component:\n\
  - component: {{fileID: 1001}}\n\
  - component: {{fileID: 1002}}\n\
  - component: {{fileID: 1003}}\n\
  m_Layer: 0\n\
  m_Name: Main Camera\n\
  m_TagString: MainCamera\n\
  m_Icon: {{fileID: 0}}\n\
  m_NavMeshLayer: 0\n\
  m_StaticEditorFlags: 0\n\
  m_IsActive: 1\n\
--- !u!4 &1001\n\
Transform:\n\
  m_ObjectHideFlags: 0\n\
  m_CorrespondingSourceObject: {{fileID: 0}}\n\
  m_PrefabInstance: {{fileID: 0}}\n\
  m_PrefabAsset: {{fileID: 0}}\n\
  m_GameObject: {{fileID: 1000}}\n\
  serializedVersion: 2\n\
  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}\n\
  m_LocalPosition: {{x: 0, y: {cam_y}, z: -10}}\n\
  m_LocalScale: {{x: 1, y: 1, z: 1}}\n\
  m_ConstrainProportionsScale: 0\n\
  m_Children: []\n\
  m_Father: {{fileID: 0}}\n\
  m_LocalEulerAnglesHint: {{x: 0, y: 0, z: 0}}\n\
--- !u!20 &1002\n\
Camera:\n\
  m_ObjectHideFlags: 0\n\
  m_CorrespondingSourceObject: {{fileID: 0}}\n\
  m_PrefabInstance: {{fileID: 0}}\n\
  m_PrefabAsset: {{fileID: 0}}\n\
  m_GameObject: {{fileID: 1000}}\n\
  m_Enabled: 1\n\
  serializedVersion: 2\n\
  m_ClearFlags: {clear_flags}\n\
  m_BackGroundColor: {{r: 0.19215687, g: 0.3019608, b: 0.4745098, a: 0}}\n\
  m_projectionMatrixMode: 1\n\
  m_GateFitMode: 2\n\
  m_FOVAxisMode: 0\n\
  m_SensorSize: {{x: 36, y: 24}}\n\
  m_LensShift: {{x: 0, y: 0}}\n\
  m_NormalizedViewPortRect:\n\
    serializedVersion: 2\n\
    x: 0\n\
    y: 0\n\
    width: 1\n\
    height: 1\n\
  near clip plane: 0.3\n\
  far clip plane: 1000\n\
  field of view: 60\n\
  orthographic: {ortho_flag}\n\
  orthographic size: 5\n\
  m_Depth: -1\n\
  m_CullingMask:\n\
    serializedVersion: 2\n\
    m_Bits: 4294967295\n\
  m_RenderingPath: -1\n\
  m_TargetTexture: {{fileID: 0}}\n\
  m_TargetDisplay: 0\n\
  m_TargetEye: 3\n\
  m_HDR: 1\n\
  m_AllowMSAA: 1\n\
  m_AllowDynamicResolution: 0\n\
  m_ForceIntoRT: 0\n\
  m_OcclusionCulling: 1\n\
  m_StereoConvergence: 10\n\
  m_StereoSeparation: 0.022\n\
--- !u!81 &1003\n\
AudioListener:\n\
  m_ObjectHideFlags: 0\n\
  m_CorrespondingSourceObject: {{fileID: 0}}\n\
  m_PrefabInstance: {{fileID: 0}}\n\
  m_PrefabAsset: {{fileID: 0}}\n\
  m_GameObject: {{fileID: 1000}}\n\
  m_Enabled: 1\n"
        ));
    }

    if is_3d {
        out.push_str(
            "--- !u!1 &2000\n\
GameObject:\n\
  m_ObjectHideFlags: 0\n\
  m_CorrespondingSourceObject: {fileID: 0}\n\
  m_PrefabInstance: {fileID: 0}\n\
  m_PrefabAsset: {fileID: 0}\n\
  serializedVersion: 6\n\
  m_Component:\n\
  - component: {fileID: 2001}\n\
  - component: {fileID: 2002}\n\
  m_Layer: 0\n\
  m_Name: Directional Light\n\
  m_TagString: Untagged\n\
  m_Icon: {fileID: 0}\n\
  m_NavMeshLayer: 0\n\
  m_StaticEditorFlags: 0\n\
  m_IsActive: 1\n\
--- !u!4 &2001\n\
Transform:\n\
  m_ObjectHideFlags: 0\n\
  m_CorrespondingSourceObject: {fileID: 0}\n\
  m_PrefabInstance: {fileID: 0}\n\
  m_PrefabAsset: {fileID: 0}\n\
  m_GameObject: {fileID: 2000}\n\
  serializedVersion: 2\n\
  m_LocalRotation: {x: 0.40821788, y: -0.23456968, z: 0.10938163, w: 0.8754261}\n\
  m_LocalPosition: {x: 0, y: 3, z: 0}\n\
  m_LocalScale: {x: 1, y: 1, z: 1}\n\
  m_ConstrainProportionsScale: 0\n\
  m_Children: []\n\
  m_Father: {fileID: 0}\n\
  m_LocalEulerAnglesHint: {x: 50, y: -30, z: 0}\n\
--- !u!108 &2002\n\
Light:\n\
  m_ObjectHideFlags: 0\n\
  m_CorrespondingSourceObject: {fileID: 0}\n\
  m_PrefabInstance: {fileID: 0}\n\
  m_PrefabAsset: {fileID: 0}\n\
  m_GameObject: {fileID: 2000}\n\
  m_Enabled: 1\n\
  serializedVersion: 11\n\
  m_Type: 1\n\
  m_Color: {r: 1, g: 0.95686275, b: 0.8392157, a: 1}\n\
  m_Intensity: 1\n\
  m_Range: 10\n\
  m_SpotAngle: 30\n\
  m_InnerSpotAngle: 21.80208\n\
  m_CookieSize: 10\n\
  m_Shadows:\n\
    m_Type: 2\n\
    m_Resolution: -1\n\
    m_CustomResolution: -1\n\
    m_Strength: 1\n\
    m_Bias: 0.05\n\
    m_NormalBias: 0.4\n\
    m_NearPlane: 0.2\n\
    m_UseCullingMatrixOverride: 0\n\
  m_Cookie: {fileID: 0}\n\
  m_DrawHalo: 0\n\
  m_Flare: {fileID: 0}\n\
  m_RenderMode: 0\n\
  m_CullingMask:\n\
    serializedVersion: 2\n\
    m_Bits: 4294967295\n\
  m_RenderingLayerMask: 1\n\
  m_Lightmapping: 4\n\
  m_LightShadowCasterMode: 0\n\
  m_BounceIntensity: 1\n\
  m_ColorTemperature: 6570\n\
  m_UseColorTemperature: 0\n\
  m_BoundingSphereOverride: {x: 0, y: 0, z: 0, w: 0}\n\
  m_UseBoundingSphereOverride: 0\n\
  m_UseViewFrustumForShadowCasterCull: 1\n\
  m_ShadowRadius: 0\n\
  m_ShadowAngle: 0\n",
        );
    }

    out.push_str("--- !u!1660057539 &9223372036854775807\nSceneRoots:\n  m_ObjectHideFlags: 0\n");
    if is_3d {
        out.push_str("  m_Roots:\n  - {fileID: 1001}\n  - {fileID: 2001}\n");
    } else if has_camera {
        out.push_str("  m_Roots:\n  - {fileID: 1001}\n");
    } else {
        out.push_str("  m_Roots: []\n");
    }

    out
}

fn default_unity_version() -> UnityVersion {
    unbound_compat::DEFAULT_RELEASE
        .parse()
        .expect("DEFAULT_RELEASE is a valid UnityVersion")
}

pub fn resolve_project_versions(project_dir: &Path) -> (UnityVersion, UnityVersion) {
    let project_ver = read_project_version(project_dir)
        .and_then(|v| v.parse::<UnityVersion>().ok())
        .unwrap_or_else(default_unity_version);
    let profile_release = unbound_compat::Profile::for_version(project_ver)
        .map(|p| p.release())
        .unwrap_or_else(|_| default_unity_version());
    (project_ver, profile_release)
}

pub fn has_explicit_unity_env() -> bool {
    std::env::var_os("UNBOUND_UNITY").is_some_and(|v| !v.is_empty())
}

pub fn effective_custom_unity<'a>(
    custom_unity: Option<&'a Path>,
    explicit_unity_env: bool,
) -> Option<&'a Path> {
    if explicit_unity_env {
        None
    } else {
        custom_unity
    }
}

pub fn check_project_unity_ready(unity_version: &str, custom_unity: Option<&Path>) -> bool {
    let project_ver = unity_version
        .parse::<UnityVersion>()
        .unwrap_or_else(|_| default_unity_version());
    if let Some(custom) = effective_custom_unity(custom_unity, has_explicit_unity_env())
        && crate::UnityInstall::at(custom, project_ver).is_ok()
    {
        return true;
    }
    let profile_release = unbound_compat::Profile::for_version(project_ver)
        .map(|p| p.release())
        .unwrap_or_else(|_| default_unity_version());
    crate::UnityInstall::find_existing(project_ver, profile_release)
        .ok()
        .flatten()
        .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_json_roundtrip_and_pin_sort() {
        let dir =
            std::env::temp_dir().join(format!("unbound-hub-store-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p1 = scaffold_project(
            &dir,
            "AlphaGame",
            "6000.0.71f1",
            ProjectTemplate::ThreeDBuiltIn,
        )
        .unwrap();
        let p2 =
            scaffold_project(&dir, "BetaUrp", "6000.0.71f1", ProjectTemplate::ThreeDUrp).unwrap();

        let store_path = dir.join("projects.json");
        let mut store = ProjectsStore::default();
        store.record_opened(&p1).unwrap();
        store.record_opened(&p2).unwrap();
        store.toggle_pin(&p1);
        store.sort_by_recent();
        store.save_to(&store_path).unwrap();

        // Repeated save_to overwrites cleanly (including on Windows) and persists custom_unity_path.
        store.custom_unity_path = Some(PathBuf::from(r"\\?\C:\Unity\6000.0.71f1"));
        store.save_to(&store_path).unwrap();

        let loaded = ProjectsStore::load_from(&store_path);
        assert_eq!(loaded.projects.len(), 2);
        assert!(loaded.projects[0].pinned);
        assert_eq!(loaded.projects[0].name, "AlphaGame");
        assert_eq!(loaded.projects[1].render_pipeline, "URP");
        assert_eq!(
            loaded.custom_unity_path,
            Some(PathBuf::from(r"C:\Unity\6000.0.71f1"))
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize_user_path_strips_quotes_and_windows_verbatim_prefixes() {
        assert_eq!(
            sanitize_user_path(r#"  "C:\Users\Dev\My Project"  "#),
            PathBuf::from(r"C:\Users\Dev\My Project")
        );
        assert_eq!(
            sanitize_user_path(r"'/tmp/demo'"),
            PathBuf::from("/tmp/demo")
        );
        assert_eq!(
            sanitize_user_path(r"\\?\C:\Projects\Demo"),
            PathBuf::from(r"C:\Projects\Demo")
        );
        assert_eq!(
            sanitize_user_path(r"\\?\UNC\server\share\Demo"),
            PathBuf::from(r"\\server\share\Demo")
        );
    }

    #[test]
    fn all_templates_scaffold_valid_unity_projects() {
        let dir = std::env::temp_dir().join(format!("unbound-hub-tpl-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        for (i, tpl) in ProjectTemplate::ALL.iter().copied().enumerate() {
            let proj = scaffold_project(&dir, &format!("Proj_{i}"), "6000.0.0f1", tpl).unwrap();
            assert!(is_valid_unity_project(&proj));
            assert!(proj.join("Assets/Scenes/SampleScene.unity").is_file());
            assert!(proj.join("Assets/Scenes/SampleScene.unity.meta").is_file());
            assert!(proj.join("Packages/manifest.json").is_file());
            assert!(proj.join("ProjectSettings/ProjectVersion.txt").is_file());
            assert!(proj.join("ProjectSettings/ProjectSettings.asset").is_file());
            assert!(proj.join("ProjectSettings/EditorSettings.asset").is_file());
            assert!(proj.join("ProjectSettings/TagManager.asset").is_file());
            assert!(
                proj.join("ProjectSettings/EditorBuildSettings.asset")
                    .is_file()
            );
            assert!(
                proj.join("ProjectSettings/GraphicsSettings.asset")
                    .is_file()
            );
            assert!(proj.join("ProjectSettings/QualitySettings.asset").is_file());
            assert!(proj.join("ProjectSettings/InputManager.asset").is_file());
            assert!(proj.join("ProjectSettings/DynamicsManager.asset").is_file());
            assert!(
                proj.join("ProjectSettings/Physics2DSettings.asset")
                    .is_file()
            );
            assert!(proj.join("ProjectSettings/TimeManager.asset").is_file());
            assert!(proj.join("ProjectSettings/AudioManager.asset").is_file());
            let entry = inspect_unity_project(&proj).unwrap();
            assert_eq!(entry.unity_version, "6000.0.0f1");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_installed_editors_scans_hub_and_cache_roots_without_duplicates() {
        let dir =
            std::env::temp_dir().join(format!("unbound-hub-editors-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let hub_a = dir.join("hub-a");
        let hub_b = dir.join("hub-b");
        let cache = dir.join("cache-editors");
        std::fs::create_dir_all(hub_a.join("6000.0.71f1")).unwrap();
        std::fs::create_dir_all(hub_a.join(".hidden")).unwrap();
        std::fs::create_dir_all(hub_b.join("6000.1.0f1")).unwrap();
        // Real cache layout: `<cache>/editors/v3/<release>/.complete`.
        let cached_rel = cache.join("v3/6000.0.50f1");
        std::fs::create_dir_all(&cached_rel).unwrap();
        std::fs::write(cached_rel.join(".complete"), b"").unwrap();

        let editors =
            scan_installed_editors_in(&[hub_a.clone(), hub_a.clone(), hub_b.clone()], &cache);
        let versions: Vec<(&str, &str)> = editors
            .iter()
            .map(|e| (e.version.as_str(), e.source))
            .collect();
        assert_eq!(
            versions,
            vec![
                ("6000.1.0f1", "Unity Hub"),
                ("6000.0.71f1", "Unity Hub"),
                ("6000.0.50f1", "Unbound Cache"),
            ]
        );
        assert!(!editors.iter().any(|e| e.version == "v3"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn user_override_wins_over_the_saved_installation() {
        let saved = Some(Path::new("Unity"));
        assert_eq!(effective_custom_unity(saved, false), saved);
        assert_eq!(effective_custom_unity(saved, true), None);
    }

    #[test]
    fn scaffolding_validates_the_destination_before_writing_any_files() {
        let root = std::env::temp_dir().join(format!("unbound-create-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let create = |name, version| scaffold_project(&root, name, version, ProjectTemplate::Empty);
        for name in [
            "",
            "..",
            "/outside",
            "C:outside",
            "folder/file",
            r"folder\file",
            "end\nstart",
        ] {
            assert!(create(name, "").is_err(), "{name}");
        }
        assert!(create("Demo", "invalid version").is_err());
        assert!(create("Demo", "6000.0.71f1\nextra").is_err());
        assert!(!root.exists());
        let dir = root.join("Demo");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("keep"), "user content").unwrap();
        assert!(create("Demo", "").is_err());
        assert_eq!(
            std::fs::read_to_string(dir.join("keep")).unwrap(),
            "user content"
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }
}
