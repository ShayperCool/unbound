//! Each managed version has a directory and a lease beside it. Imported engines
//! only have references, so forgetting them cannot delete a user's files.
use super::*;
use anyhow::bail;
use std::collections::BTreeMap;
use std::io::{Read, Seek};
use std::process::{Command, Stdio};
use std::time::Instant;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Engine {
    pub version: String,
    pub executable: PathBuf,
    pub managed: bool,
    /// Zero identifies an installation that predates the safe package handshake.
    pub protocol: u32,
    /// Whether this installation supports `unbound modules list --json`.
    pub supports_modules: bool,
}

impl Engine {
    pub fn lease_path(&self) -> Option<PathBuf> {
        let directory = self.executable.parent()?.parent()?.parent()?;
        self.managed.then(|| lease_file(directory, &self.version))
    }
}

fn lease_file(parent: &Path, version: &str) -> PathBuf {
    parent.join(format!(".{version}.lease"))
}

/// Keep the returned file open for the lifetime of a launched editor.
pub fn lease(engine: &Engine) -> Result<Option<File>> {
    let Some(path) = engine.lease_path() else {
        return Ok(None);
    };
    let file = File::open(&path)
        .context("Missing engine installation. Repair this version or select another.")?;
    file.try_lock_shared()
        .context("This version is being updated. Try again shortly.")?;
    Ok(Some(file))
}

pub fn verify(engine: &Engine) -> Result<()> {
    let actual = probe_inner(&engine.executable, false)?;
    ensure!(
        actual.version == engine.version,
        "The selected engine changed to {}. Refresh your installations.",
        actual.version
    );
    ensure!(
        actual.protocol == PROTOCOL,
        "Unbound {} does not support this Hub's package controls. Choose a compatible engine.",
        actual.version
    );
    Ok(())
}

pub fn engines() -> Result<Vec<Engine>> {
    let store = Store::open()?;
    let mut search = Vec::new();
    if let Some(explicit) = env::var_os("UNBOUND_HUB_ENGINE") {
        search.push(PathBuf::from(explicit));
    }
    if let Some(path) = adjacent() {
        search.push(path);
    }
    if let Some(home) = env::home_dir() {
        search.push(home.join(".unbound/bin").join(binary("unbound")));
    }
    store.engines(search)
}

// Never launch a program from the working directory or a project found via PATH.
pub(super) fn adjacent() -> Option<PathBuf> {
    let hub = env::current_exe().ok()?;
    let bin = hub.parent()?;
    (bin.join("../managed/Unbound.Host.dll").is_file()
        || (cfg!(debug_assertions) && bin.ends_with("debug")))
    .then(|| bin.join(binary("unbound")))
}

pub fn import(path: &Path) -> Result<Engine> {
    Store::open()?.import(path)
}

pub fn remove(engine: &Engine) -> Result<()> {
    Store::open()?.remove(engine)
}

pub fn install(release: &Release, report: &Progress<'_>, cancelled: &AtomicBool) -> Result<Engine> {
    Store::open()?.install(release, report, cancelled)
}

#[derive(Default, Serialize, Deserialize)]
struct Imports {
    paths: Vec<PathBuf>,
    hidden: Vec<PathBuf>,
}

impl Store {
    fn imports(&self) -> Result<Imports> {
        let file = self.root.join("imports.json");
        if !file.try_exists()? {
            return Ok(Imports::default());
        }
        serde_json::from_slice(&fs::read(&file)?).context("Unable to read linked engines")
    }

    fn link(&self, executable: &Path, visible: bool) -> Result<()> {
        fs::create_dir_all(&self.root)?;
        let _guard = lock(&self.root.join("imports.lock"))?;
        let mut imports = self.imports()?;
        imports.paths.retain(|p| p != executable);
        imports.hidden.retain(|p| p != executable);
        if visible {
            imports.paths.insert(0, executable.to_owned());
        } else {
            imports.hidden.push(executable.to_owned());
        }
        atomic_write(
            &self.root.join("imports.json"),
            &serde_json::to_vec(&imports)?,
        )
    }

    pub(super) fn import(&self, path: &Path) -> Result<Engine> {
        let executable = if path.is_dir() {
            let exe = binary("unbound");
            [path.join("bin").join(&exe), path.join(exe)]
                .into_iter()
                .find(|p| p.is_file())
                .context("Choose a folder containing unbound or bin/unbound.")?
        } else {
            path.to_owned()
        };
        let engine = probe(&executable.canonicalize()?)?;
        let owned = self.root.join("engines");
        if let Ok(parent) = owned.canonicalize() {
            ensure!(
                !engine.executable.starts_with(parent),
                "This installation is already managed by Hub."
            );
        }
        ensure!(
            !owned.join(&engine.version).exists(),
            "Unbound {} is already installed by Hub.",
            engine.version
        );
        self.link(&engine.executable, true)?;
        Ok(engine)
    }

    pub(super) fn engines(&self, search: Vec<PathBuf>) -> Result<Vec<Engine>> {
        let mut versions = BTreeMap::new();
        let parent = self.root.join("engines");
        if parent.try_exists()? {
            for entry in fs::read_dir(&parent)? {
                let entry = entry?;
                if !entry.file_type()?.is_dir() {
                    continue;
                }
                let name = entry.file_name();
                let Some(name) = name.to_str() else { continue };
                let version = name.strip_prefix(".recover-").unwrap_or(name);
                let Ok(key) = Version::parse(version) else {
                    continue;
                };
                let dir = parent.join(version);
                if !dir.exists() {
                    // A process may have stopped between the two repair renames.
                    let Ok(_guard) = lock(&lease_file(&parent, version)) else {
                        continue;
                    };
                    restore(&dir, version)?;
                }
                if !dir.join(".hub-install").is_file() {
                    continue;
                }
                let executable = dir.join("bin").join(binary("unbound"));
                let protocol = if executable.is_file() { PROTOCOL } else { 0 };
                let supports_modules =
                    executable.is_file() && crate::modules::probe_support(&executable);
                versions.insert(
                    key,
                    Engine {
                        version: version.to_owned(),
                        executable,
                        managed: true,
                        protocol,
                        supports_modules,
                    },
                );
            }
        }
        let imports = self.imports()?;
        let mut seen = std::collections::HashSet::new();
        for path in imports.paths.into_iter().chain(search) {
            if !path.is_absolute() {
                continue;
            }
            let Ok(path) = path.canonicalize() else {
                continue;
            };
            if imports.hidden.contains(&path) || !seen.insert(path.clone()) {
                continue;
            }
            if let Ok(engine) = probe(&path) {
                versions
                    .entry(Version::parse(&engine.version)?)
                    .or_insert(engine);
            }
        }
        Ok(versions.into_values().rev().collect())
    }

    pub(super) fn install(
        &self,
        release: &Release,
        report: &Progress<'_>,
        cancelled: &AtomicBool,
    ) -> Result<Engine> {
        let version = &release.version;
        release.validate(false)?;
        let parent = self.root.join("engines");
        let staging = self.unpack(&release.artifact, "unbound", &parent, report, cancelled)?;
        report("Checking engine", 0, 0);
        let executable = Path::new("bin").join(binary("unbound"));
        let dir = parent.join(version);
        let mut engine = Engine {
            version: version.clone(),
            executable: staging.path().join(&executable),
            managed: true,
            protocol: PROTOCOL,
            supports_modules: false,
        };
        ensure!(
            staging.path().join("managed/Unbound.Host.dll").is_file(),
            "Missing engine runtime in archive"
        );
        verify(&engine)?;
        engine.supports_modules = crate::modules::probe_support(&engine.executable);
        fs::write(
            staging.path().join(".hub-install"),
            &release.artifact.sha256,
        )?;
        check_cancelled(cancelled)?;
        let _guard = lock(&lease_file(&parent, version))
            .context("Close this version of the editor before repairing it.")?;
        restore(&dir, version)?;
        let backup = parent.join(format!(".recover-{version}"));
        if dir.try_exists()? {
            owned(&dir)?;
            fs::rename(&dir, &backup)?;
        }
        if let Err(e) = fs::rename(staging.path(), &dir) {
            restore(&dir, version)?;
            return Err(e).context("Could not activate the new installation");
        }
        if backup.try_exists()? {
            fs::remove_dir_all(&backup)?;
        }
        engine.executable = dir.join(executable);
        Ok(engine)
    }

    pub(super) fn remove(&self, engine: &Engine) -> Result<()> {
        if !engine.managed {
            return self.link(&engine.executable, false);
        }
        let version = &engine.version;
        Version::parse(version)?;
        let parent = self.root.join("engines");
        let dir = parent.join(version);
        ensure!(
            engine.executable == dir.join("bin").join(binary("unbound")),
            "Invalid installation path"
        );
        let _guard = lock(&lease_file(&parent, version))
            .context("Close this version of the editor before removing it.")?;
        restore(&dir, version)?;
        owned(&dir)?;
        let trash = tempfile::tempdir_in(parent)?;
        fs::rename(&dir, trash.path().join("removed"))?;
        trash.close()?;
        Ok(())
    }
}

fn owned(dir: &Path) -> Result<()> {
    ensure!(
        !dir.is_symlink() && dir.join(".hub-install").is_file(),
        "Refusing to replace a directory not managed by Hub: {}",
        dir.display()
    );
    Ok(())
}

fn restore(dir: &Path, version: &str) -> Result<()> {
    let backup = dir.with_file_name(format!(".recover-{version}"));
    if backup.try_exists()? {
        owned(&backup)?;
        if dir.try_exists()? {
            owned(dir)?;
            fs::remove_dir_all(backup)?;
        } else {
            fs::rename(backup, dir)?;
        }
    }
    Ok(())
}

pub(super) fn binary(name: &str) -> String {
    format!("{name}{}", env::consts::EXE_SUFFIX)
}

fn probe(executable: &Path) -> Result<Engine> {
    probe_inner(executable, true)
}

fn probe_inner(executable: &Path, check_modules: bool) -> Result<Engine> {
    let version = output(executable, "--version")?;
    let version = version
        .strip_prefix("unbound ")
        .context("This is not an Unbound installation")?;
    Version::parse(version)?;
    let protocol = output(executable, "--hub-protocol")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let supports_modules = check_modules && crate::modules::probe_support(executable);
    Ok(Engine {
        version: version.to_owned(),
        executable: executable.to_owned(),
        managed: false,
        protocol,
        supports_modules,
    })
}

// Linux can briefly refuse exec while another starting process still has an
// inherited write descriptor from extraction. Only retry that transient error.
pub(crate) fn spawn(command: &mut Command) -> std::io::Result<std::process::Child> {
    for _ in 0..10 {
        match command.spawn() {
            Err(err) if err.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(Duration::from_millis(10));
            }
            outcome => return outcome,
        }
    }
    command.spawn()
}

pub(super) fn output(executable: &Path, arg: &str) -> Result<String> {
    let mut cmd = Command::new(executable);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut stdout = tempfile::tempfile()?;
    cmd.arg(arg)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(stdout.try_clone()?)
        .env_remove("UNBOUND_HUB_ENGINE_LEASE")
        .env_remove("UNBOUND_HUB_STATUS");
    let mut child =
        spawn(&mut cmd).with_context(|| format!("Cannot start {}", executable.display()))?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(
                status.success(),
                "{} {arg} exited with {status}",
                executable.display()
            );
            stdout.rewind()?;
            let mut value = String::new();
            stdout.take(1024).read_to_string(&mut value)?;
            return Ok(value.trim().to_owned());
        }
        if start.elapsed() > Duration::from_secs(10) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Timed out checking {}", executable.display());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
