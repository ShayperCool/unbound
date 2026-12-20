//! The original executable remains the launcher and last-resort fallback. Updates
//! live beside it in user data. Only a child that rendered a frame can become active.
use super::*;
use anyhow::bail;
use std::process::{Child, Command};
use std::time::Instant;

const READY: &str = "UNBOUND_HUB_READY";
const WARNING: &str = "UNBOUND_HUB_ROLLBACK";
const START_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Default, Serialize, Deserialize)]
struct State {
    pending: Option<Build>,
    active: Option<Build>,
    failed: Option<String>,
}

impl State {
    fn check_candidate(&self, version: &Version) -> Result<()> {
        for build in self.active.iter().chain(&self.pending) {
            ensure!(
                version >= &Version::parse(&build.version)?,
                "A more recent Hub is already installed"
            );
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct Build {
    version: String,
    directory: String,
    digest: String,
}

pub fn stage_hub(release: &Release, report: &Progress<'_>, cancelled: &AtomicBool) -> Result<()> {
    Store::open()?.stage_hub(release, report, cancelled)
}

pub fn staged_version() -> Option<String> {
    Some(Store::open().ok()?.updates().ok()?.pending?.version)
}

/// Suppress automatic retries of a build that did not reach its first frame.
/// Users can still retry a failed version explicitly.
pub fn failed_version() -> Option<String> {
    Store::open().ok()?.updates().ok()?.failed
}

/// Returns true in the old process when it can exit. On error the caller should
/// carry on with its own GUI and show the recovery message there.
pub fn bootstrap() -> Result<bool> {
    let store = Store::open()?;
    if store.ready_marker().is_some() {
        if let Ok(error) = env::var(WARNING) {
            bail!("{error}");
        }
        return Ok(false);
    }
    store.bootstrap(START_TIMEOUT)
}

/// Called after the new GUI is visible. Ordinary launches require no marker.
pub fn ready() -> Result<()> {
    if let Some(marker) = Store::open()?.ready_marker() {
        mark_ready(&marker)?;
    }
    Ok(())
}

fn mark_ready(path: &Path) -> Result<()> {
    if !path.exists() {
        File::create_new(path)?;
    }
    Ok(())
}

impl Store {
    fn ready_marker(&self) -> Option<PathBuf> {
        let path = PathBuf::from(env::var_os(READY)?);
        let dir = path.parent()?;
        if path.file_name()? == "ready"
            && dir.parent()? == self.root.join("updates")
            && dir.file_name()?.to_str()?.starts_with("boot-")
            && dir.is_dir()
            && !dir.is_symlink()
        {
            Some(path)
        } else {
            None
        }
    }

    fn updates(&self) -> Result<State> {
        let file = self.root.join("updates/state.json");
        if !file.try_exists()? {
            return Ok(State::default());
        }
        serde_json::from_slice(&fs::read(file)?).context("Cannot read Hub update settings")
    }

    fn save_updates(&self, state: &State) -> Result<()> {
        atomic_write(
            &self.root.join("updates/state.json"),
            &serde_json::to_vec(state)?,
        )
    }

    pub(super) fn stage_hub(
        &self,
        release: &Release,
        report: &Progress<'_>,
        cancelled: &AtomicBool,
    ) -> Result<()> {
        release.validate(true)?;
        let version = Version::parse(&release.version)?;
        ensure!(
            version > Version::parse(env!("CARGO_PKG_VERSION"))?,
            "This Hub update is not compatible"
        );
        // Reject stale requests before downloading, then check again while
        // holding the lock in case another instance installed a newer build.
        self.updates()?.check_candidate(&version)?;
        let parent = self.root.join("updates");
        let staging = self.unpack(&release.artifact, "unbound-hub", &parent, report, cancelled)?;
        report("Checking Hub update", 0, 0);
        let exe = staging
            .path()
            .join("bin")
            .join(engines::binary("unbound-hub"));
        let actual = engines::output(&exe, "--version")?;
        ensure!(
            actual == format!("unbound-hub {version}"),
            "Unexpected Hub version in archive"
        );
        let digest = archive::digest(&mut File::open(&exe)?, cancelled)?;
        // A fast download can finish while the parent is still switching to
        // this version. Wait for it to commit its activation before staging.
        let _guard = lock_until(
            &parent.join("update.lock"),
            Some((Instant::now() + START_TIMEOUT, cancelled)),
        )?;
        let mut state = self.updates()?;
        state.check_candidate(&version)?;
        let directory = tempfile::Builder::new()
            .prefix("build-")
            .tempdir_in(&parent)?;
        fs::rename(staging.path(), directory.path().join("app"))?;
        check_cancelled(cancelled)?;
        let old = state.pending.replace(Build {
            version: version.to_string(),
            directory: directory
                .path()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            digest,
        });
        state.failed = None;
        self.save_updates(&state)?;
        let _ = directory.keep();
        if let Some(build) = old {
            build.cleanup(&parent);
        }
        Ok(())
    }

    pub(super) fn bootstrap(&self, timeout: Duration) -> Result<bool> {
        let parent = self.root.join("updates");
        if !parent.join("state.json").try_exists()? {
            return Ok(false);
        }
        let activation = lock(&parent.join("update.lock"))?;
        let mut state = self.updates()?;
        let installed = Version::parse(env!("CARGO_PKG_VERSION"))?;
        let wait = env::args_os().any(|arg| arg == "--screenshot" || arg == "--frames");
        let mut warning = None;
        if let Some(build) = state.pending.take() {
            let version = Version::parse(&build.version)?;
            if version > installed {
                // Consume the pending launch before starting it. A power loss or
                // parent crash during the trial must not create a boot loop.
                state.failed = Some(version.to_string());
                self.save_updates(&state)?;
                match build.start(&parent, timeout, None) {
                    Ok(child) => {
                        state.failed = None;
                        let previous = state.active.replace(build);
                        // The child is already visible. Even a delayed disk failure
                        // must not open a second copy of the Hub.
                        if let Err(error) = self.save_updates(&state) {
                            eprintln!("Could not save active Hub: {error:#}");
                        } else if let Some(previous) = previous {
                            previous.cleanup(&parent);
                        }
                        drop(activation);
                        return finish_handoff(child, wait);
                    }
                    Err(error) => {
                        build.cleanup(&parent);
                        warning = Some(format!(
                            "Hub {version} could not start. Restored the previous version.\n{error:#}"
                        ));
                    }
                }
            } else {
                self.save_updates(&state)?;
                build.cleanup(&parent);
            }
        }
        if let Some(build) = state.active.take()
            && Version::parse(&build.version)? > installed
        {
            match build.start(&parent, timeout, warning.as_deref()) {
                Ok(child) => {
                    drop(activation);
                    return finish_handoff(child, wait);
                }
                Err(error) => {
                    state.failed = Some(build.version.clone());
                    self.save_updates(&state)?;
                    build.cleanup(&parent);
                    bail!(
                        "Hub {} could not start. Using the original Hub.\n{error:#}",
                        build.version
                    );
                }
            }
        }
        if let Some(error) = warning {
            bail!("{error}");
        }
        Ok(false)
    }
}

/// The CLI promises a completed capture when a frame-limited run returns.
/// Keep the activation decision independent from later screenshot I/O errors.
fn finish_handoff(mut child: Child, wait: bool) -> Result<bool> {
    if wait {
        let status = child.wait()?;
        ensure!(
            status.success(),
            "Updated Hub exited with {status} while capturing a frame"
        );
    }
    Ok(true)
}

impl Build {
    fn directory(&self, parent: &Path) -> Result<PathBuf> {
        let name = &self.directory;
        ensure!(
            name.starts_with("build-")
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "Invalid update directory"
        );
        let path = parent.join(name);
        ensure!(!path.is_symlink(), "Invalid update path");
        Ok(path)
    }

    fn cleanup(&self, parent: &Path) {
        if let Ok(dir) = self.directory(parent) {
            // An older running instance may still hold open files on Windows.
            let _ = fs::remove_dir_all(dir);
        }
    }

    fn start(&self, parent: &Path, timeout: Duration, warning: Option<&str>) -> Result<Child> {
        let executable = self
            .directory(parent)?
            .join("app/bin")
            .join(engines::binary("unbound-hub"));
        let digest = archive::digest(&mut File::open(&executable)?, &AtomicBool::new(false))?;
        ensure!(
            self.digest == digest,
            "The staged Hub executable has changed."
        );
        let handoff = tempfile::Builder::new()
            .prefix("boot-")
            .tempdir_in(parent)?;
        let marker = handoff.path().join("ready");
        let mut cmd = Command::new(executable);
        cmd.args(env::args_os().skip(1))
            .env(READY, &marker)
            .env_remove(WARNING);
        // The updated Hub now lives in user data instead of beside the engine.
        if env::var_os("UNBOUND_HUB_ENGINE").is_none()
            && let Some(path) = engines::adjacent()
        {
            cmd.env("UNBOUND_HUB_ENGINE", path);
        }
        if let Some(message) = warning {
            cmd.env(WARNING, message);
        }
        let mut child = engines::spawn(&mut cmd)?;
        let start = Instant::now();
        loop {
            let exited = child.try_wait()?;
            if marker.is_file() {
                return Ok(child);
            }
            if let Some(status) = exited {
                bail!("Exited before the first window appeared ({status}).");
            }
            if start.elapsed() >= timeout {
                let _ = child.kill();
                let _ = child.wait();
                bail!("Timed out waiting for the first window.");
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }
}

#[cfg(all(test, unix))]
#[test]
fn automated_handoff_waits_for_the_file_after_the_first_frame() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("capture");
    let child = Command::new("sh")
        .args(["-c", r#"sleep 0.05; echo complete > "$1""#, "sh"])
        .arg(&output)
        .spawn()
        .unwrap();
    assert!(finish_handoff(child, true).unwrap());
    assert_eq!(fs::read_to_string(&output).unwrap(), "complete\n");
    let failed = Command::new("sh").args(["-c", "exit 2"]).spawn().unwrap();
    assert!(finish_handoff(failed, true).is_err());
}
