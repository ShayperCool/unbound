//! One interactive writer per user. File > Open Project in an Editor brings the
//! existing window forward without starting a Hub with stale package grants.
use anyhow::{Context, Result};
use std::{
    fs::{self, File, TryLockError},
    path::{Path, PathBuf},
};

pub struct Instance {
    _guard: File,
    activate: PathBuf,
}

impl Instance {
    pub fn acquire(config: &Path) -> Result<Option<Self>> {
        fs::create_dir_all(config.parent().context("Missing Hub preferences folder")?)?;
        let guard = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(config.with_extension("lock"))?;
        let activate = config.with_extension("activate");
        match guard.try_lock() {
            Ok(()) => Ok(Some(Self {
                _guard: guard,
                activate,
            })),
            Err(TryLockError::WouldBlock) => {
                fs::write(&activate, [])?;
                Ok(None)
            }
            Err(TryLockError::Error(e)) => Err(e.into()),
        }
    }

    pub fn activation_requested(&self) -> bool {
        fs::remove_file(&self.activate).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    #[test]
    fn second_window_cannot_restore_revoked_project_permission() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hub.json");
        let project = dir.path().join("project");
        let first = Instance::acquire(&path).unwrap().unwrap();
        let mut settings = Settings::default();
        settings.project(&project).approval = Some("previous permission".into());
        settings.save(&path).unwrap();
        assert!(Instance::acquire(&path).unwrap().is_none());
        assert!(first.activation_requested());
        assert!(!first.activation_requested());
        settings.project(&project).approval = None;
        settings.save(&path).unwrap();
        drop(first);
        let _next = Instance::acquire(&path).unwrap().unwrap();
        assert_eq!(
            Settings::load(&path)
                .unwrap()
                .preferences(&project)
                .approval,
            None
        );
    }
}
