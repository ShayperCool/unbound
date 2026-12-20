//! Preferences live beside projects.json. A project checkout can never grant permission.
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
use unbound_project::{PackageProvider as Mode, launcher::ProjectsStore};

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct ProjectSettings {
    pub version: Option<String>,
    pub provider: Option<Mode>,
    pub approval: Option<String>,
}

impl ProjectSettings {
    pub fn set_provider(&mut self, mode: Option<Mode>) {
        self.provider = mode;
        self.approval = None;
    }

    pub fn set_engine(&mut self, version: String) {
        if self.version.as_ref() != Some(&version) {
            self.version = Some(version);
            self.approval = None;
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    pub projects: BTreeMap<PathBuf, ProjectSettings>,
    pub default_engine: Option<String>,
    pub provider: Mode,
    pub auto_hub: bool,
    pub auto_engine: bool,
    pub light: bool,
    pub alphabetical: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            provider: Mode::Unbound,
            default_engine: None,
            auto_hub: true,
            auto_engine: false,
            light: false,
            alphabetical: false,
            projects: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub fn path() -> PathBuf {
        ProjectsStore::default_path().with_file_name("hub.json")
    }

    pub fn load(path: &Path) -> Result<Self> {
        match fs::read(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            bytes => serde_json::from_slice(&bytes?).context("Unable to read Hub settings"),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let dir = path.parent().context("Missing Hub settings directory")?;
        fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&mut file, self)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }

    pub fn preferences(&self, path: &Path) -> ProjectSettings {
        self.projects.get(path).cloned().unwrap_or_default()
    }

    pub fn project(&mut self, path: &Path) -> &mut ProjectSettings {
        self.projects.entry(path.to_owned()).or_default()
    }

    pub fn pin_unassigned(&mut self, store: &ProjectsStore, default: &str) -> bool {
        let mut changed = false;
        for p in &store.projects {
            let prefs = self.project(&p.path);
            if prefs.version.is_none() {
                prefs.set_engine(default.to_owned());
                changed = true;
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unbound_project::launcher::ProjectEntry;

    #[test]
    fn imported_projects_stay_on_first_engine_and_never_inherit_consent() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("settings.json");
        let path = root.path().join("example");
        let mut settings = Settings::load(&config).unwrap();
        assert_eq!(settings.provider, Mode::Unbound);
        let mut store = ProjectsStore::default();
        store.projects.push(ProjectEntry {
            name: "Example".into(),
            path: path.clone(),
            pinned: false,
            unity_version: String::new(),
            render_pipeline: String::new(),
            last_opened_unix: 0,
        });
        assert!(settings.pin_unassigned(&store, "1.0.0"));
        settings.project(&path).set_provider(Some(Mode::Hybrid));
        settings.project(&path).approval = Some("approved set".into());
        settings.save(&config).unwrap();
        let mut settings = Settings::load(&config).unwrap();
        assert!(!settings.pin_unassigned(&store, "2.0.0"));
        let project = settings.preferences(&path);
        assert_eq!(project.version.as_deref(), Some("1.0.0"));
        assert_eq!(project.approval.as_deref(), Some("approved set"));
        assert_eq!(
            settings
                .preferences(&root.path().join("different"))
                .approval,
            None
        );
        settings.project(&path).set_engine("2.0.0".into());
        assert!(settings.preferences(&path).approval.is_none());
        settings.project(&path).approval = Some("another set".into());
        settings.project(&path).set_provider(Some(Mode::Unity));
        assert!(settings.preferences(&path).approval.is_none());
        assert!(!path.exists());
    }
}
