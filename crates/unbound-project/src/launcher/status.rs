//! The Hub owns the startup log. Only this engine process reports milestones there.
//! Package names and other project data must never be able to send the readiness marker.
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::Write,
    path::Path,
    sync::{Mutex, OnceLock},
};

pub const HUB_PROTOCOL: u32 = 1;
const READY: &str = "READY";
static STARTUP: OnceLock<Startup> = OnceLock::new();

struct Startup(Mutex<Option<File>>);

impl Startup {
    fn open(path: &Path) -> Result<Self> {
        ensure!(
            path.symlink_metadata()?.is_file(),
            "Expected a Hub status file"
        );
        let file = File::options().append(true).open(path)?;
        Ok(Self(Mutex::new(Some(file))))
    }

    fn progress(&self, message: &str) -> Result<()> {
        if message.trim().is_empty() || message.trim() == READY {
            return Ok(());
        }
        let mut lock = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(file) = lock.as_mut() {
            writeln!(file, "{}", message.replace(['\n', '\r'], " "))?;
        }
        Ok(())
    }

    fn ready(&self) -> Result<()> {
        if let Some(mut file) = self.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
            writeln!(file, "{READY}")?;
        }
        Ok(())
    }
}

/// Attach to the private, pre-existing status file before opening the project.
pub fn attach_status(path: &Path) -> Result<()> {
    let startup = Startup::open(path).context("Cannot open Hub startup log")?;
    STARTUP
        .set(startup)
        .map_err(|_| anyhow::anyhow!("Hub is already connected"))?;
    Ok(())
}

/// Whether this Editor started under Hub supervision.
pub fn launched_from_hub() -> bool {
    STARTUP.get().is_some()
}

/// For the Hub only. A lost connection must not interrupt normal Editor startup.
pub fn report_status(message: &str) {
    if let Some(log) = STARTUP.get()
        && let Err(err) = log.progress(message)
    {
        tracing::warn!("Cannot send startup progress to Hub: {err}");
    }
}

/// Sent once, after the first successful presentation of the Editor's main window.
pub fn report_ready() {
    if let Some(log) = STARTUP.get()
        && let Err(err) = log.ready()
    {
        tracing::warn!("Cannot notify Hub about Editor readiness: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_present_can_send_ready_and_it_ends_the_stream() {
        let path = std::env::temp_dir().join(format!("unbound-hub-status-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        assert!(Startup::open(&path).is_err());
        std::fs::write(&path, b"Initial check\n").unwrap();
        let log = Startup::open(&path).unwrap();
        log.progress("Loading a package\nREADY\r\nother").unwrap();
        log.progress(" READY ").unwrap();
        let expected = "Initial check\nLoading a package READY  other\n";
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        log.ready().unwrap();
        log.ready().unwrap();
        log.progress("Reloading").unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("{expected}READY\n")
        );
        std::fs::remove_file(path).unwrap();
    }
}
