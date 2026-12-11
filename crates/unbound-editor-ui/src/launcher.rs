//! Unbound Hub — Unity Hub–style Project Launcher when `unbound edit` starts without a project
//! (or when invoked from `File -> Open Project...` / `File -> New Project...`).

use crate::{
    theme::{Theme, ThemePreset, ThemeSpec},
    widgets::{self, IconKind},
};
use anyhow::{Context, Result};
use egui::{Color32, Margin, RichText, Stroke, Ui, vec2};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Window, WindowId},
};

/// Outcome returned when the Unbound Hub window exits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LauncherOutcome {
    OpenProject(PathBuf),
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
        Self::ThreeDUrp,
        Self::TwoDBuiltIn,
        Self::TwoDUrp,
        Self::Empty,
    ];

    pub const fn title(self) -> &'static str {
        match self {
            Self::ThreeDBuiltIn => "3D (Built-in)",
            Self::ThreeDUrp => "3D (URP)",
            Self::TwoDBuiltIn => "2D (Built-in)",
            Self::TwoDUrp => "2D (URP)",
            Self::Empty => "Empty",
        }
    }

    pub const fn badge(self) -> &'static str {
        match self {
            Self::ThreeDBuiltIn => "Built-in · 3D",
            Self::ThreeDUrp => "URP · 3D",
            Self::TwoDBuiltIn => "Built-in · 2D",
            Self::TwoDUrp => "URP · 2D",
            Self::Empty => "Minimal",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::ThreeDBuiltIn => {
                "Standard 3D scene with perspective Main Camera and Directional Light on Built-in Render Pipeline."
            }
            Self::ThreeDUrp => {
                "3D Universal Render Pipeline project configured with URP packages and SampleScene."
            }
            Self::TwoDBuiltIn => {
                "2D orthographic camera setup with Sprite workflow on Built-in Render Pipeline."
            }
            Self::TwoDUrp => {
                "2D Universal Render Pipeline project configured with 2D Sprite and URP packages."
            }
            Self::Empty => {
                "Clean minimal Unity project with an empty SampleScene and default settings."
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
        std::fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_default()
    }

    pub fn load_default() -> Self {
        Self::load_from(&Self::default_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_string_pretty(self)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, body)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn save_default(&self) -> Result<()> {
        self.save_to(&Self::default_path())
    }

    /// Inspects `project_dir`, updates or inserts its entry with the current timestamp, and saves.
    pub fn record_opened(&mut self, project_dir: &Path) -> Result<ProjectEntry, String> {
        let canonical =
            std::fs::canonicalize(project_dir).unwrap_or_else(|_| project_dir.to_path_buf());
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
        let canonical =
            std::fs::canonicalize(project_dir).unwrap_or_else(|_| project_dir.to_path_buf());
        self.projects
            .retain(|p| p.path != project_dir && p.path != canonical);
    }

    pub fn toggle_pin(&mut self, project_dir: &Path) {
        let canonical =
            std::fs::canonicalize(project_dir).unwrap_or_else(|_| project_dir.to_path_buf());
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
    let unity_version = read_project_version(dir).unwrap_or_else(|| "6000.0.71f1".into());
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

fn read_project_version(dir: &Path) -> Option<String> {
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

/// Scans standard Unity Hub locations and `~/.cache/unbound/editors` for available editor versions.
pub fn detect_installed_editors() -> Vec<InstalledEditor> {
    let mut found = Vec::new();
    let mut scan_root = |root: PathBuf, source: &'static str| {
        let Ok(entries) = std::fs::read_dir(&root) else {
            return;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir()
                && let Some(ver) = p.file_name().and_then(|s| s.to_str())
                && !ver.starts_with('.')
            {
                found.push(InstalledEditor {
                    version: ver.to_string(),
                    path: p,
                    source,
                });
            }
        }
    };

    #[cfg(target_os = "macos")]
    scan_root(PathBuf::from("/Applications/Unity/Hub/Editor"), "Unity Hub");

    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        let h = PathBuf::from(&home);
        scan_root(h.join("Unity/Hub/Editor"), "Unity Hub");
        let cache_base = std::env::var("XDG_CACHE_HOME")
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| h.join(".cache"));
        scan_root(cache_base.join("unbound/editors"), "Unbound Cache");
    }

    found.sort_by(|a, b| b.version.cmp(&a.version));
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
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed == "." || trimmed == ".." {
        anyhow::bail!("Project name contains invalid path characters.");
    }
    let project_dir = parent_dir.join(trimmed);
    if project_dir.exists() {
        anyhow::bail!("Target directory already exists: {}", project_dir.display());
    }

    let version = if unity_version.trim().is_empty() {
        "6000.0.0f1"
    } else {
        unity_version.trim()
    };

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
        ProjectTemplate::ThreeDBuiltIn => r#"    "com.unity.ugui": "2.0.0""#,
        ProjectTemplate::ThreeDUrp => {
            r#"    "com.unity.render-pipelines.universal": "17.0.3",
    "com.unity.ugui": "2.0.0""#
        }
        ProjectTemplate::TwoDBuiltIn => {
            r#"    "com.unity.2d.sprite": "1.0.0",
    "com.unity.ugui": "2.0.0""#
        }
        ProjectTemplate::TwoDUrp => {
            r#"    "com.unity.render-pipelines.universal": "17.0.3",
    "com.unity.2d.sprite": "1.0.0",
    "com.unity.ugui": "2.0.0""#
        }
        ProjectTemplate::Empty => r#"    "com.unity.modules.jsonserialize": "1.0.0""#,
    };
    std::fs::write(
        packages_dir.join("manifest.json"),
        format!("{{\n  \"dependencies\": {{\n{manifest_deps}\n  }}\n}}\n"),
    )?;

    // 3. ProjectSettings/ProjectSettings.asset
    let safe_name = trimmed.replace('"', "");
    std::fs::write(
        settings_dir.join("ProjectSettings.asset"),
        format!(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!129 &1\nPlayerSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 26\n  companyName: DefaultCompany\n  productName: {safe_name}\n  defaultScreenWidth: 1280\n  defaultScreenHeight: 720\n  m_ActiveColorSpace: 1\n"
        ),
    )?;

    // 4. TagManager.asset
    std::fs::write(
        settings_dir.join("TagManager.asset"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!78 &1\nTagManager:\n  serializedVersion: 3\n  tags: []\n  layers:\n  - Default\n  - TransparentFX\n  - Ignore Raycast\n  - \n  - Water\n  - UI\n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  - \n  m_SortingLayers:\n  - name: Default\n    uniqueID: 0\n    locked: 0\n",
    )?;

    // 5. EditorBuildSettings.asset
    let scene_guid = "a1b2c3d4e5f647890123456789abcdef";
    std::fs::write(
        settings_dir.join("EditorBuildSettings.asset"),
        format!(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1045 &1\nEditorBuildSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 2\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/SampleScene.unity\n    guid: {scene_guid}\n"
        ),
    )?;

    // 6. QualitySettings.asset & GraphicsSettings.asset
    std::fs::write(
        settings_dir.join("QualitySettings.asset"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!47 &1\nQualitySettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 5\n  m_CurrentQuality: 0\n  m_QualitySettings:\n  - serializedVersion: 4\n    name: High\n    pixelLightCount: 4\n    shadows: 2\n    shadowResolution: 2\n    shadowDistance: 150\n    vSyncCount: 1\n    antiAliasing: 0\n",
    )?;
    std::fs::write(
        settings_dir.join("GraphicsSettings.asset"),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!30 &1\nGraphicsSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 16\n  m_CustomRenderPipeline: {fileID: 0}\n",
    )?;

    // 7. Assets/Scenes.meta + SampleScene.unity + SampleScene.unity.meta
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

fn build_sample_scene_yaml(template: ProjectTemplate) -> String {
    let mut out = String::from(
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n\
--- !u!29 &1\nOcclusionCullingSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 2\n\
--- !u!104 &2\nRenderSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 10\n  m_Fog: 0\n  m_AmbientSkyColor: {r: 0.212, g: 0.227, b: 0.259, a: 1}\n  m_AmbientIntensity: 1\n\
--- !u!157 &3\nLightmapSettings:\n  m_ObjectHideFlags: 0\n  serializedVersion: 13\n\
--- !u!196 &4\nNavMeshSettings:\n  serializedVersion: 2\n  m_ObjectHideFlags: 0\n",
    );

    let is_2d = matches!(
        template,
        ProjectTemplate::TwoDBuiltIn | ProjectTemplate::TwoDUrp
    );
    let ortho_flag = if is_2d { 1 } else { 0 };
    let cam_y = if is_2d { 0.0 } else { 1.0 };

    if !matches!(template, ProjectTemplate::Empty) {
        out.push_str(&format!(
            "--- !u!1 &1000\nGameObject:\n  m_ObjectHideFlags: 0\n  serializedVersion: 6\n  m_Component:\n  - component: {{fileID: 1001}}\n  - component: {{fileID: 1002}}\n  - component: {{fileID: 1003}}\n  m_Layer: 0\n  m_Name: Main Camera\n  m_TagString: MainCamera\n  m_IsActive: 1\n\
--- !u!4 &1001\nTransform:\n  m_ObjectHideFlags: 0\n  m_GameObject: {{fileID: 1000}}\n  serializedVersion: 2\n  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}\n  m_LocalPosition: {{x: 0, y: {cam_y}, z: -10}}\n  m_LocalScale: {{x: 1, y: 1, z: 1}}\n  m_Children: []\n  m_Father: {{fileID: 0}}\n\
--- !u!20 &1002\nCamera:\n  m_ObjectHideFlags: 0\n  m_GameObject: {{fileID: 1000}}\n  m_Enabled: 1\n  serializedVersion: 2\n  m_ClearFlags: 1\n  m_BackGroundColor: {{r: 0.19215687, g: 0.3019608, b: 0.4745098, a: 0}}\n  orthographic: {ortho_flag}\n  orthographic size: 5\n  field of view: 60\n  near clip plane: 0.3\n  far clip plane: 1000\n\
--- !u!81 &1003\nAudioListener:\n  m_ObjectHideFlags: 0\n  m_GameObject: {{fileID: 1000}}\n  m_Enabled: 1\n"
        ));
    }

    if matches!(
        template,
        ProjectTemplate::ThreeDBuiltIn | ProjectTemplate::ThreeDUrp
    ) {
        out.push_str(
            "--- !u!1 &2000\nGameObject:\n  m_ObjectHideFlags: 0\n  serializedVersion: 6\n  m_Component:\n  - component: {fileID: 2001}\n  - component: {fileID: 2002}\n  m_Layer: 0\n  m_Name: Directional Light\n  m_TagString: Untagged\n  m_IsActive: 1\n\
--- !u!4 &2001\nTransform:\n  m_ObjectHideFlags: 0\n  m_GameObject: {fileID: 2000}\n  serializedVersion: 2\n  m_LocalRotation: {x: 0.40821788, y: -0.23456968, z: 0.10938163, w: 0.8754261}\n  m_LocalPosition: {x: 0, y: 3, z: 0}\n  m_LocalScale: {x: 1, y: 1, z: 1}\n  m_Children: []\n  m_Father: {fileID: 0}\n\
--- !u!108 &2002\nLight:\n  m_ObjectHideFlags: 0\n  m_GameObject: {fileID: 2000}\n  m_Enabled: 1\n  serializedVersion: 11\n  m_Type: 1\n  m_Color: {r: 1, g: 0.95686275, b: 0.8392157, a: 1}\n  m_Intensity: 1\n",
        );
    }

    out
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum HubSection {
    #[default]
    Projects,
    NewProject,
    Installs,
    Appearance,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SortMode {
    #[default]
    LastOpened,
    Name,
}

/// Interactive state for the Unbound Hub launcher window.
pub struct LauncherState {
    pub theme: Theme,
    pub theme_dirty: bool,
    pub store: ProjectsStore,
    pub installs: Vec<InstalledEditor>,
    exists_cache: HashMap<PathBuf, bool>,
    section: HubSection,
    sort_mode: SortMode,
    search_query: String,
    // Add existing dialog
    add_modal_open: bool,
    add_path_input: String,
    add_error: Option<String>,
    // New project form
    new_template: ProjectTemplate,
    new_name: String,
    new_location: String,
    new_version: String,
    new_error: Option<String>,
    // Theme JSON path
    custom_theme_path: String,
    status_banner: Option<String>,
    pub outcome: Option<LauncherOutcome>,
}

impl LauncherState {
    pub fn new(initial_theme: ThemePreset) -> Self {
        let mut store = ProjectsStore::load_default();
        store.sort_by_recent();
        let exists_cache = store
            .projects
            .iter()
            .map(|p| (p.path.clone(), p.exists_on_disk()))
            .collect();
        let default_loc = std::env::var("HOME")
            .ok()
            .filter(|s| !s.is_empty())
            .map(|h| PathBuf::from(h).join("UnityProjects"))
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        Self {
            theme: Theme::from_preset(initial_theme),
            theme_dirty: true,
            store,
            installs: detect_installed_editors(),
            exists_cache,
            section: HubSection::Projects,
            sort_mode: SortMode::LastOpened,
            search_query: String::new(),
            add_modal_open: false,
            add_path_input: String::new(),
            add_error: None,
            new_template: ProjectTemplate::ThreeDBuiltIn,
            new_name: "NewUnboundProject".into(),
            new_location: default_loc.display().to_string(),
            new_version: "6000.0.0f1".into(),
            new_error: None,
            custom_theme_path: ThemeSpec::default_config_dir()
                .join("custom-theme.json")
                .display()
                .to_string(),
            status_banner: None,
            outcome: None,
        }
    }

    pub fn refresh_exists_cache(&mut self) {
        self.exists_cache.clear();
        for p in &self.store.projects {
            self.exists_cache.insert(p.path.clone(), p.exists_on_disk());
        }
    }

    pub fn ui(&mut self, root_ui: &mut egui::Ui) {
        let ctx = root_ui.ctx().clone();
        if self.theme_dirty {
            self.theme.apply_to_egui(&ctx);
            self.theme_dirty = false;
        }
        let theme = self.theme.clone();

        // Top Header Bar
        egui::Panel::top("hub_header")
            .exact_size(44.0)
            .frame(
                egui::Frame::NONE
                    .fill(theme.chrome)
                    .stroke(Stroke::new(1.0, theme.border))
                    .inner_margin(Margin::symmetric(14, 0)),
            )
            .show(root_ui, |ui| {
                ui.horizontal_centered(|ui| {
                    widgets::icon_widget(ui, 16.0, IconKind::Cube, theme.text);
                    ui.label(
                        RichText::new("Unbound Hub")
                            .size(13.5)
                            .strong()
                            .color(theme.text),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("+ New Project")
                                        .size(11.5)
                                        .strong()
                                        .color(theme.bg),
                                )
                                .fill(theme.text)
                                .stroke(Stroke::NONE)
                                .corner_radius(theme.small_radius()),
                            )
                            .clicked()
                        {
                            self.section = HubSection::NewProject;
                            self.new_error = None;
                        }
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Add from Disk").size(11.5).color(theme.text),
                                )
                                .fill(theme.elevated)
                                .stroke(Stroke::new(1.0, theme.border_strong))
                                .corner_radius(theme.small_radius()),
                            )
                            .clicked()
                        {
                            self.add_modal_open = true;
                            self.add_error = None;
                        }
                    });
                });
            });

        // Left Sidebar
        egui::Panel::left("hub_sidebar")
            .exact_size(188.0)
            .resizable(false)
            .frame(
                egui::Frame::NONE
                    .fill(theme.panel_alt)
                    .stroke(Stroke::new(1.0, theme.border))
                    .inner_margin(Margin::same(10)),
            )
            .show(root_ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                for (sec, label, icon) in [
                    (HubSection::Projects, "Projects", IconKind::Folder),
                    (HubSection::NewProject, "New Project", IconKind::Plus),
                    (HubSection::Installs, "Installs", IconKind::Cube),
                    (HubSection::Appearance, "Appearance", IconKind::Settings),
                ] {
                    let active = self.section == sec;
                    let fill = if active {
                        theme.selected_strong
                    } else {
                        Color32::TRANSPARENT
                    };
                    let fg = if active { theme.text } else { theme.text_2 };
                    let resp = egui::Frame::NONE
                        .fill(fill)
                        .corner_radius(theme.small_radius())
                        .inner_margin(Margin::symmetric(10, 7))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                widgets::icon_widget(ui, 13.0, icon, fg);
                                ui.label(RichText::new(label).size(12.0).color(fg));
                            });
                        })
                        .response
                        .interact(egui::Sense::click());
                    if resp.clicked() {
                        self.section = sec;
                    }
                }
            });

        // Main Body
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(theme.panel)
                    .inner_margin(Margin::same(18)),
            )
            .show(root_ui, |ui| {
                if let Some(msg) = self.status_banner.clone() {
                    egui::Frame::NONE
                        .fill(theme.panel_alt)
                        .stroke(Stroke::new(1.0, theme.border))
                        .corner_radius(theme.small_radius())
                        .inner_margin(Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&msg).size(11.0).color(theme.text_2));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("Dismiss").clicked() {
                                            self.status_banner = None;
                                        }
                                    },
                                );
                            });
                        });
                    ui.add_space(8.0);
                }

                match self.section {
                    HubSection::Projects => self.show_projects(ui, &theme),
                    HubSection::NewProject => self.show_new_project(ui, &theme),
                    HubSection::Installs => self.show_installs(ui, &theme),
                    HubSection::Appearance => self.show_appearance(ui, &theme),
                }
            });

        // Add Existing Project modal
        if self.add_modal_open {
            self.show_add_modal(&ctx, &theme);
        }
    }

    fn show_projects(&mut self, ui: &mut Ui, theme: &Theme) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Projects")
                    .size(16.0)
                    .strong()
                    .color(theme.text),
            );
            ui.add_space(12.0);
            ui.allocate_ui(vec2(260.0, 24.0), |ui| {
                widgets::search_field(ui, theme, &mut self.search_query, "Search projects...");
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                egui::ComboBox::from_id_salt("hub_sort")
                    .selected_text(match self.sort_mode {
                        SortMode::LastOpened => "Sort: Last Opened",
                        SortMode::Name => "Sort: Name",
                    })
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_value(
                                &mut self.sort_mode,
                                SortMode::LastOpened,
                                "Last Opened",
                            )
                            .clicked()
                        {
                            self.store.sort_by_recent();
                        }
                        if ui
                            .selectable_value(&mut self.sort_mode, SortMode::Name, "Name")
                            .clicked()
                        {
                            self.store.sort_by_name();
                        }
                    });
            });
        });
        ui.add_space(10.0);

        let needle = self.search_query.trim().to_ascii_lowercase();
        let entries: Vec<ProjectEntry> = self
            .store
            .projects
            .iter()
            .filter(|p| {
                needle.is_empty()
                    || p.name.to_ascii_lowercase().contains(&needle)
                    || p.path
                        .to_string_lossy()
                        .to_ascii_lowercase()
                        .contains(&needle)
            })
            .cloned()
            .collect();

        if entries.is_empty() {
            egui::Frame::NONE
                .fill(theme.panel_alt)
                .stroke(Stroke::new(1.0, theme.border))
                .corner_radius(theme.corner_radius())
                .inner_margin(Margin::same(28))
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("No recent projects yet")
                                .size(14.0)
                                .strong()
                                .color(theme.text),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(
                                "Create a new project from a template or add an existing Unity project from disk.",
                            )
                            .size(11.5)
                            .color(theme.text_2),
                        );
                    });
                });
            return;
        }

        let mut open_target = None;
        let mut pin_target = None;
        let mut remove_target = None;
        let mut reveal_target = None;

        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            for proj in &entries {
                let exists = *self
                    .exists_cache
                    .entry(proj.path.clone())
                    .or_insert_with(|| proj.exists_on_disk());
                let card = egui::Frame::NONE
                    .fill(theme.panel_alt)
                    .stroke(Stroke::new(1.0, theme.border))
                    .corner_radius(theme.corner_radius())
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            // Pin toggle
                            let pin_lbl = if proj.pinned { "*" } else { "o" };
                            let pin_col = if proj.pinned {
                                theme.sem_warn
                            } else {
                                theme.text_3
                            };
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(pin_lbl).size(13.0).color(pin_col),
                                    )
                                    .frame(false),
                                )
                                .on_hover_text("Pin project")
                                .clicked()
                            {
                                pin_target = Some(proj.path.clone());
                            }

                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    let title_resp = ui.add(
                                        egui::Label::new(
                                            RichText::new(&proj.name).size(13.0).strong().color(
                                                if exists { theme.text } else { theme.text_3 },
                                            ),
                                        )
                                        .sense(egui::Sense::click()),
                                    );
                                    if title_resp.clicked() && exists {
                                        open_target = Some(proj.path.clone());
                                    }
                                    widgets::pill_badge(
                                        ui,
                                        theme.elevated,
                                        theme.text_2,
                                        theme.border,
                                        &proj.render_pipeline,
                                        true,
                                    );
                                    widgets::pill_badge(
                                        ui,
                                        theme.input,
                                        theme.text_2,
                                        theme.border,
                                        &proj.unity_version,
                                        true,
                                    );
                                    if !exists {
                                        widgets::pill_badge(
                                            ui,
                                            theme.sem_err_bg,
                                            theme.sem_err,
                                            theme.sem_err,
                                            "Missing",
                                            true,
                                        );
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(proj.path.display().to_string())
                                            .size(10.5)
                                            .monospace()
                                            .color(theme.text_3),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "· {}",
                                            format_relative_time(proj.last_opened_unix)
                                        ))
                                        .size(10.5)
                                        .color(theme.text_3),
                                    );
                                });
                            });

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add_enabled(
                                            exists,
                                            egui::Button::new(
                                                RichText::new("Open").size(11.5).color(theme.text),
                                            )
                                            .fill(theme.elevated)
                                            .stroke(Stroke::new(1.0, theme.border_strong)),
                                        )
                                        .clicked()
                                    {
                                        open_target = Some(proj.path.clone());
                                    }
                                    if ui.small_button("Reveal").clicked() {
                                        reveal_target = Some(proj.path.clone());
                                    }
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("Remove")
                                                    .size(11.0)
                                                    .color(theme.text_3),
                                            )
                                            .frame(false),
                                        )
                                        .clicked()
                                    {
                                        remove_target = Some(proj.path.clone());
                                    }
                                },
                            );
                        });
                    });
                if card.response.double_clicked() && exists {
                    open_target = Some(proj.path.clone());
                }
            }
        });

        if let Some(p) = pin_target {
            self.store.toggle_pin(&p);
            let _ = self.store.save_default();
        }
        if let Some(p) = remove_target {
            self.store.remove_path(&p);
            self.exists_cache.remove(&p);
            let _ = self.store.save_default();
        }
        if let Some(p) = reveal_target {
            reveal_in_file_manager(&p);
        }
        if let Some(p) = open_target {
            let _ = self.store.record_opened(&p);
            let _ = self.store.save_default();
            self.outcome = Some(LauncherOutcome::OpenProject(p));
        }
    }

    fn show_new_project(&mut self, ui: &mut Ui, theme: &Theme) {
        ui.label(
            RichText::new("Create New Project")
                .size(16.0)
                .strong()
                .color(theme.text),
        );
        ui.add_space(10.0);

        // Template cards grid
        ui.label(
            RichText::new("TEMPLATE")
                .size(10.5)
                .strong()
                .color(theme.text_3),
        );
        ui.add_space(4.0);
        egui::Grid::new("hub_templates")
            .num_columns(3)
            .spacing(vec2(10.0, 10.0))
            .show(ui, |ui| {
                for (idx, tpl) in ProjectTemplate::ALL.iter().copied().enumerate() {
                    let selected = self.new_template == tpl;
                    let fill = if selected {
                        theme.selected_strong
                    } else {
                        theme.panel_alt
                    };
                    let stroke = Stroke::new(
                        if selected { 1.5 } else { 1.0 },
                        if selected {
                            theme.sem_prefab
                        } else {
                            theme.border
                        },
                    );
                    let resp = egui::Frame::NONE
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(theme.corner_radius())
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(210.0);
                            ui.set_min_height(88.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(tpl.title())
                                        .size(12.5)
                                        .strong()
                                        .color(theme.text),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(tpl.badge())
                                                .size(9.5)
                                                .monospace()
                                                .color(theme.text_3),
                                        );
                                    },
                                );
                            });
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(tpl.description())
                                    .size(10.5)
                                    .color(theme.text_2),
                            );
                        })
                        .response
                        .interact(egui::Sense::click());
                    if resp.clicked() {
                        self.new_template = tpl;
                    }
                    if (idx + 1) % 3 == 0 {
                        ui.end_row();
                    }
                }
            });

        ui.add_space(14.0);
        egui::Frame::NONE
            .fill(theme.panel_alt)
            .stroke(Stroke::new(1.0, theme.border))
            .corner_radius(theme.corner_radius())
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                widgets::property_row(ui, theme, "Project Name", false, |ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.new_name).desired_width(320.0));
                });
                ui.add_space(6.0);
                widgets::property_row(ui, theme, "Location", false, |ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.new_location).desired_width(320.0));
                    if ui.button("Browse...").clicked()
                        && let Some(picked) = pick_folder_native("Select Project Parent Folder")
                    {
                        self.new_location = picked.display().to_string();
                    }
                });
                ui.add_space(6.0);
                widgets::property_row(ui, theme, "Engine", false, |ui| {
                    ui.label(
                        RichText::new(format!("Unbound v{}", env!("CARGO_PKG_VERSION")))
                            .size(11.5)
                            .monospace()
                            .color(theme.text),
                    );
                });
                ui.add_space(6.0);
                let preview_path =
                    PathBuf::from(self.new_location.trim()).join(self.new_name.trim());
                widgets::property_row(ui, theme, "Target Folder", false, |ui| {
                    ui.label(
                        RichText::new(preview_path.display().to_string())
                            .size(10.5)
                            .monospace()
                            .color(theme.text_3),
                    );
                });
            });

        if let Some(err) = &self.new_error {
            ui.add_space(8.0);
            ui.colored_label(theme.sem_err, err);
        }

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui
                .add(
                    egui::Button::new(
                        RichText::new("Create Project & Open")
                            .size(12.0)
                            .strong()
                            .color(theme.bg),
                    )
                    .fill(theme.text)
                    .stroke(Stroke::NONE)
                    .corner_radius(theme.small_radius()),
                )
                .clicked()
            {
                let parent = PathBuf::from(self.new_location.trim());
                match scaffold_project(
                    &parent,
                    &self.new_name,
                    &self.new_version,
                    self.new_template,
                ) {
                    Ok(created) => {
                        let _ = self.store.record_opened(&created);
                        let _ = self.store.save_default();
                        self.outcome = Some(LauncherOutcome::OpenProject(created));
                    }
                    Err(e) => {
                        self.new_error = Some(e.to_string());
                    }
                }
            }
            if ui.button("Cancel").clicked() {
                self.section = HubSection::Projects;
            }
        });
    }

    fn show_installs(&mut self, ui: &mut Ui, theme: &Theme) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Detected Installs & Cached Releases")
                    .size(16.0)
                    .strong()
                    .color(theme.text),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Refresh").clicked() {
                    self.installs = detect_installed_editors();
                }
            });
        });
        ui.add_space(10.0);
        if self.installs.is_empty() {
            ui.label(
                RichText::new(
                    "No local Unity Hub installs or cached Unbound reference releases detected.",
                )
                .color(theme.text_2),
            );
            return;
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            for inst in &self.installs {
                egui::Frame::NONE
                    .fill(theme.panel_alt)
                    .stroke(Stroke::new(1.0, theme.border))
                    .corner_radius(theme.corner_radius())
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(&inst.version)
                                    .size(13.0)
                                    .strong()
                                    .color(theme.text),
                            );
                            widgets::pill_badge(
                                ui,
                                theme.elevated,
                                theme.text_2,
                                theme.border,
                                inst.source,
                                true,
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new(inst.path.display().to_string())
                                            .size(10.5)
                                            .monospace()
                                            .color(theme.text_3),
                                    );
                                },
                            );
                        });
                    });
                ui.add_space(6.0);
            }
        });
    }

    fn show_appearance(&mut self, ui: &mut Ui, theme: &Theme) {
        ui.label(
            RichText::new("Appearance & Themes")
                .size(16.0)
                .strong()
                .color(theme.text),
        );
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            for preset in ThemePreset::ALL {
                let active = self.theme.preset == Some(preset);
                let btn = egui::Button::new(
                    RichText::new(preset.display_name())
                        .size(12.0)
                        .color(if active { theme.bg } else { theme.text }),
                )
                .fill(if active { theme.text } else { theme.elevated })
                .stroke(Stroke::new(1.0, theme.border_strong))
                .corner_radius(theme.small_radius());
                if ui.add(btn).clicked() {
                    self.theme = Theme::from_preset(preset);
                    self.theme_dirty = true;
                }
            }
        });

        ui.add_space(14.0);
        ui.label(
            RichText::new("Custom JSON Theme")
                .size(12.0)
                .strong()
                .color(theme.text),
        );
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.custom_theme_path).desired_width(360.0));
            if ui.button("Load JSON").clicked() {
                match ThemeSpec::load_from_file(Path::new(&self.custom_theme_path)) {
                    Ok(spec) => {
                        self.theme = Theme::from_spec(spec);
                        self.theme_dirty = true;
                        self.status_banner = Some("Loaded custom JSON theme.".into());
                    }
                    Err(e) => {
                        self.status_banner = Some(format!("Failed to load theme: {e}"));
                    }
                }
            }
            if ui.button("Export Current").clicked() {
                match self
                    .theme
                    .spec
                    .save_to_file(Path::new(&self.custom_theme_path))
                {
                    Ok(()) => {
                        self.status_banner =
                            Some(format!("Exported theme to {}", self.custom_theme_path));
                    }
                    Err(e) => {
                        self.status_banner = Some(format!("Failed to export theme: {e}"));
                    }
                }
            }
        });
    }

    fn show_add_modal(&mut self, ctx: &egui::Context, theme: &Theme) {
        let mut open = self.add_modal_open;
        egui::Window::new("Add Project from Disk")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.set_min_width(440.0);
                ui.label(
                    RichText::new("Select a folder containing Assets/ and ProjectSettings/:")
                        .size(11.5)
                        .color(theme.text_2),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.add_path_input).desired_width(340.0),
                    );
                    if ui.button("Browse...").clicked()
                        && let Some(picked) = pick_folder_native("Add Existing Unity Project")
                    {
                        self.add_path_input = picked.display().to_string();
                    }
                });
                if let Some(err) = &self.add_error {
                    ui.add_space(6.0);
                    ui.colored_label(theme.sem_err, err);
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Add Project").clicked() {
                        let p = PathBuf::from(self.add_path_input.trim());
                        match self.store.record_opened(&p) {
                            Ok(_) => {
                                let _ = self.store.save_default();
                                self.add_modal_open = false;
                                self.add_error = None;
                            }
                            Err(e) => {
                                self.add_error = Some(e);
                            }
                        }
                    }
                    if ui.button("Add & Open").clicked() {
                        let p = PathBuf::from(self.add_path_input.trim());
                        match self.store.record_opened(&p) {
                            Ok(entry) => {
                                let _ = self.store.save_default();
                                self.add_modal_open = false;
                                self.outcome = Some(LauncherOutcome::OpenProject(entry.path));
                            }
                            Err(e) => {
                                self.add_error = Some(e);
                            }
                        }
                    }
                });
            });
        self.add_modal_open = open;
    }
}

fn pick_folder_native(prompt: &str) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "POSIX path of (choose folder with prompt \"{}\")",
            prompt.replace('"', "")
        );
        let out = std::process::Command::new("osascript")
            .args(["-e", &script])
            .output()
            .ok()?;
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
        None
    }
    #[cfg(target_os = "linux")]
    {
        let out = std::process::Command::new("zenity")
            .args(["--file-selection", "--directory", "--title", prompt])
            .output()
            .ok()?;
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
        None
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = prompt;
        None
    }
}

fn format_relative_time(unix_secs: u64) -> String {
    if unix_secs == 0 {
        return "Never".into();
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(unix_secs);
    let diff = now.saturating_sub(unix_secs);
    if diff < 60 {
        "Just now".into()
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86400 {
        format!("{}h ago", diff / 3600)
    } else {
        format!("{}d ago", diff / 86400)
    }
}

fn reveal_in_file_manager(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer").arg(path).spawn();
    }
}

/// Options for running the standalone Unbound Hub launcher window.
#[derive(Clone, Debug, Default)]
pub struct LauncherOptions {
    pub initial_theme: ThemePreset,
    pub screenshot: Option<PathBuf>,
    pub frames: Option<u32>,
}

/// Runs the standalone native GPU Unbound Hub window and returns the chosen project (if any).
pub fn run_launcher(options: LauncherOptions) -> Result<Option<LauncherOutcome>> {
    let event_loop = EventLoop::new().context("creating Unbound Hub event loop")?;
    let initial_theme = options.initial_theme;
    let mut app = LauncherWindowApp {
        options,
        state: LauncherState::new(initial_theme),
        ctx: egui::Context::default(),
        window: None,
        winit_state: None,
        gpu: None,
        frame_count: 0,
        screenshot_saved: false,
        next_repaint: Some(Instant::now()),
        error: None,
    };
    event_loop
        .run_app(&mut app)
        .context("running Unbound Hub event loop")?;
    if let Some(err) = app.error.take() {
        return Err(err);
    }
    Ok(app.state.outcome)
}

struct LauncherGpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    format: wgpu::TextureFormat,
    renderer: egui_wgpu::Renderer,
}

struct LauncherWindowApp {
    options: LauncherOptions,
    state: LauncherState,
    ctx: egui::Context,
    window: Option<Arc<Window>>,
    winit_state: Option<egui_winit::State>,
    gpu: Option<LauncherGpu>,
    frame_count: u32,
    screenshot_saved: bool,
    next_repaint: Option<Instant>,
    error: Option<anyhow::Error>,
}

impl LauncherWindowApp {
    fn init_gpu(&mut self, window: Arc<Window>) -> Result<()> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let surface = instance
            .create_surface(window.clone())
            .context("creating Hub wgpu surface")?;
        let adapter = pollster_block(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .context("requesting GPU adapter for Unbound Hub")?;
        let (device, queue) = pollster_block(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("unbound hub device"),
            ..Default::default()
        }))
        .context("creating GPU device for Unbound Hub")?;
        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| {
                *f == wgpu::TextureFormat::Bgra8Unorm || *f == wgpu::TextureFormat::Rgba8Unorm
            })
            .or_else(|| caps.formats.first().copied())
            .context("no supported surface format for Unbound Hub")?;
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: Vec::new(),
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &config);
        let renderer = egui_wgpu::Renderer::new(
            &device,
            format,
            egui_wgpu::RendererOptions {
                msaa_samples: 1,
                depth_stencil_format: None,
                dithering: false,
                predictable_texture_filtering: false,
            },
        );
        self.gpu = Some(LauncherGpu {
            device,
            queue,
            surface,
            config,
            format,
            renderer,
        });
        Ok(())
    }

    fn render_frame(&mut self, event_loop: &ActiveEventLoop) {
        let (Some(window), Some(ws), Some(gpu)) = (
            self.window.clone(),
            self.winit_state.as_mut(),
            self.gpu.as_mut(),
        ) else {
            return;
        };

        let raw_input = ws.take_egui_input(&window);
        let full_output = self.ctx.run_ui(raw_input, |ui| {
            self.state.ui(ui);
        });
        ws.handle_platform_output(&window, full_output.platform_output);

        let ppp = full_output.pixels_per_point;
        let tris = self.ctx.tessellate(full_output.shapes, ppp);
        let screen_desc = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [gpu.config.width.max(1), gpu.config.height.max(1)],
            pixels_per_point: ppp,
        };

        for (id, deltas) in &full_output.textures_delta.set {
            for delta in deltas {
                gpu.renderer
                    .update_texture(&gpu.device, &gpu.queue, *id, delta);
            }
        }

        self.frame_count += 1;

        // Optional deterministic offscreen screenshot for Hub verification
        let want_shot = self.options.screenshot.is_some()
            && !self.screenshot_saved
            && self.frame_count >= self.options.frames.unwrap_or(3).max(2);

        if want_shot && let Some(shot_path) = self.options.screenshot.as_deref() {
            capture_hub_png(gpu, &tris, &screen_desc, self.state.theme.bg, shot_path);
            self.screenshot_saved = true;
        }

        let surface_tex = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f)
            | wgpu::CurrentSurfaceTexture::Suboptimal(f) => Some(f),
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                match gpu.surface.get_current_texture() {
                    wgpu::CurrentSurfaceTexture::Success(f)
                    | wgpu::CurrentSurfaceTexture::Suboptimal(f) => Some(f),
                    _ => None,
                }
            }
            _ => None,
        };
        if let Some(frame) = surface_tex {
            let view = frame
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            let mut encoder = gpu
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("unbound hub render"),
                });
            let mut submits = gpu.renderer.update_buffers(
                &gpu.device,
                &gpu.queue,
                &mut encoder,
                &tris,
                &screen_desc,
            );
            {
                let bg = self.state.theme.bg;
                let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("unbound hub pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: f64::from(bg.r()) / 255.0,
                                g: f64::from(bg.g()) / 255.0,
                                b: f64::from(bg.b()) / 255.0,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                gpu.renderer
                    .render(&mut pass.forget_lifetime(), &tris, &screen_desc);
            }
            submits.push(encoder.finish());
            gpu.queue.submit(submits);
            window.pre_present_notify();
            gpu.queue.present(frame);
        }

        for id in &full_output.textures_delta.free {
            gpu.renderer.free_texture(id);
        }

        let repaint_after = full_output
            .viewport_output
            .values()
            .map(|v| v.repaint_delay)
            .min()
            .unwrap_or(Duration::MAX);
        self.next_repaint = if self.options.frames.is_some() {
            Some(Instant::now())
        } else if repaint_after.is_zero() {
            Some(Instant::now())
        } else if repaint_after < Duration::from_secs(3600) {
            Some(Instant::now() + repaint_after)
        } else {
            None
        };

        let finished_frames = self
            .options
            .frames
            .is_some_and(|limit| self.frame_count >= limit)
            && (self.options.screenshot.is_none() || self.screenshot_saved);

        if self.state.outcome.is_some() || finished_frames {
            self.gpu = None;
            self.winit_state = None;
            self.window = None;
            event_loop.exit();
        }
    }
}

impl ApplicationHandler for LauncherWindowApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("Unbound Hub")
            .with_inner_size(LogicalSize::new(980.0, 640.0))
            .with_min_inner_size(LogicalSize::new(720.0, 480.0));
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                self.error = Some(anyhow::anyhow!("creating Unbound Hub window: {e}"));
                event_loop.exit();
                return;
            }
        };
        let ws = egui_winit::State::new(
            self.ctx.clone(),
            self.ctx.viewport_id(),
            &window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );
        self.winit_state = Some(ws);
        if let Err(e) = self.init_gpu(window.clone()) {
            self.error = Some(e);
            event_loop.exit();
            return;
        }
        self.window = Some(window);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if let (Some(w), Some(ws)) = (self.window.as_ref(), self.winit_state.as_mut()) {
            let _ = ws.on_window_event(w, &event);
        }
        match event {
            WindowEvent::CloseRequested => {
                self.gpu = None;
                self.winit_state = None;
                self.window = None;
                event_loop.exit();
            }
            WindowEvent::Focused(true) => {
                self.state.refresh_exists_cache();
                self.next_repaint = Some(Instant::now());
            }
            WindowEvent::Resized(size) => {
                if size.width > 0
                    && size.height > 0
                    && let Some(gpu) = self.gpu.as_mut()
                {
                    gpu.config.width = size.width;
                    gpu.config.height = size.height;
                    gpu.surface.configure(&gpu.device, &gpu.config);
                }
                self.next_repaint = Some(Instant::now());
            }
            WindowEvent::RedrawRequested => {
                self.render_frame(event_loop);
            }
            _ => {
                self.next_repaint = Some(Instant::now());
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(deadline) = self.next_repaint {
            let now = Instant::now();
            if now >= deadline {
                self.next_repaint = None;
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
                event_loop.set_control_flow(ControlFlow::Wait);
            } else {
                event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
            }
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }
}

fn capture_hub_png(
    gpu: &mut LauncherGpu,
    tris: &[egui::ClippedPrimitive],
    screen_desc: &egui_wgpu::ScreenDescriptor,
    bg: Color32,
    path: &Path,
) {
    let w = screen_desc.size_in_pixels[0].max(1);
    let h = screen_desc.size_in_pixels[1].max(1);
    let extent = wgpu::Extent3d {
        width: w,
        height: h,
        depth_or_array_layers: 1,
    };
    let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("unbound hub capture"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: gpu.format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    let row_bytes = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("unbound hub capture buf"),
        size: u64::from(row_bytes) * u64::from(h),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("unbound hub capture enc"),
        });
    let mut submits =
        gpu.renderer
            .update_buffers(&gpu.device, &gpu.queue, &mut enc, tris, screen_desc);
    {
        let pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("unbound hub capture pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: f64::from(bg.r()) / 255.0,
                        g: f64::from(bg.g()) / 255.0,
                        b: f64::from(bg.b()) / 255.0,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        gpu.renderer
            .render(&mut pass.forget_lifetime(), tris, screen_desc);
    }
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row_bytes),
                rows_per_image: Some(h),
            },
        },
        extent,
    );
    submits.push(enc.finish());
    gpu.queue.submit(submits);
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    buf.slice(..).map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    if let Ok(Ok(())) = rx.recv() {
        if let Ok(mapped) = buf.slice(..).get_mapped_range() {
            let is_bgra = matches!(
                gpu.format,
                wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
            );
            let mut rgba = vec![0u8; (w * h * 4) as usize];
            for y in 0..h as usize {
                let src = &mapped[y * row_bytes as usize..y * row_bytes as usize + w as usize * 4];
                let dst = &mut rgba[y * w as usize * 4..(y + 1) * w as usize * 4];
                if is_bgra {
                    for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                        d[0] = s[2];
                        d[1] = s[1];
                        d[2] = s[0];
                        d[3] = 255;
                    }
                } else {
                    dst.copy_from_slice(src);
                    for px in dst.chunks_exact_mut(4) {
                        px[3] = 255;
                    }
                }
            }
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = image::save_buffer(path, &rgba, w, h, image::ExtendedColorType::Rgba8);
        }
        buf.unmap();
    }
}

/// Minimal single-threaded future executor for synchronous wgpu adapter/device creation.
fn pollster_block<F: std::future::Future>(fut: F) -> F::Output {
    use std::task::{Context, Poll, Wake, Waker};
    struct NoopWake;
    impl Wake for NoopWake {
        fn wake(self: Arc<Self>) {}
    }
    let waker = Waker::from(Arc::new(NoopWake));
    let mut cx = Context::from_waker(&waker);
    let mut fut = std::pin::pin!(fut);
    loop {
        if let Poll::Ready(val) = fut.as_mut().poll(&mut cx) {
            return val;
        }
        std::thread::yield_now();
    }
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

        let loaded = ProjectsStore::load_from(&store_path);
        assert_eq!(loaded.projects.len(), 2);
        assert!(loaded.projects[0].pinned);
        assert_eq!(loaded.projects[0].name, "AlphaGame");
        assert_eq!(loaded.projects[1].render_pipeline, "URP");

        let _ = std::fs::remove_dir_all(&dir);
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
            assert!(proj.join("ProjectSettings/TagManager.asset").is_file());
            assert!(
                proj.join("ProjectSettings/EditorBuildSettings.asset")
                    .is_file()
            );
            assert!(proj.join("ProjectSettings/QualitySettings.asset").is_file());
            let entry = inspect_unity_project(&proj).unwrap();
            assert_eq!(entry.unity_version, "6000.0.0f1");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
