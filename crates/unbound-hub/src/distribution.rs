//! Use fixed GitHub repositories for both static catalogs and their release assets.
//! No downloaded executable is used until both the catalog and the archive have been verified.
use std::{
    env,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use semver::Version;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

mod archive;
mod engines;
mod update;
pub(crate) use engines::spawn as spawn_command;
pub use engines::{Engine, engines, import, install, lease, remove, verify};
pub use update::{bootstrap, failed_version, ready, stage_hub, staged_version};

const PROTOCOL: u32 = 1;
type Progress<'a> = dyn Fn(&str, u64, u64) + 'a;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Artifact {
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Release {
    pub version: String,
    platform: String,
    pub protocol: u32,
    pub artifact: Artifact,
}

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    pub engines: Vec<Release>,
    pub hub: Option<Release>,
}

#[derive(Deserialize)]
struct Index {
    schema: u32,
    engines: Vec<Release>,
    hub: Vec<Release>,
}

impl Index {
    fn compatible(self) -> Result<Catalog> {
        ensure!(
            self.schema == 1,
            "Unsupported release index format. Update Unbound Hub."
        );
        fn available(items: Vec<Release>, hub: bool) -> Result<Vec<Release>> {
            let mut versions = std::collections::BTreeMap::new();
            for item in items {
                if item.platform != platform() || item.protocol != PROTOCOL {
                    continue;
                }
                let version = Version::parse(&item.version)?;
                if version.pre.is_empty() {
                    item.validate(hub)?;
                    ensure!(
                        versions.insert(version, item).is_none(),
                        "Duplicate release in catalog"
                    );
                }
            }
            Ok(versions.into_values().rev().collect())
        }
        let current = Version::parse(env!("CARGO_PKG_VERSION"))?;
        let engines = available(self.engines, false)?;
        let updates = available(self.hub, true)?;
        for release in &updates {
            let (tag, _) = release.artifact.asset(Product::Releases)?;
            if let Some(version) = tag.strip_prefix('v') {
                ensure!(
                    engines.iter().any(|item| item.version == version),
                    "Missing engine release for the bundled Hub"
                );
            }
        }
        let hub = updates
            .into_iter()
            .next()
            .filter(|r| Version::parse(&r.version).is_ok_and(|v| v > current));
        Ok(Catalog { engines, hub })
    }
}

fn platform() -> String {
    let arch = match env::consts::ARCH {
        "aarch64" => "arm64",
        other => other,
    };
    format!("{}-{arch}", env::consts::OS)
}

pub fn catalog(refresh: bool) -> Result<Catalog> {
    Store::open()?.index(Product::Releases, refresh, Index::compatible)
}

pub fn package_index<T: DeserializeOwned, U>(
    refresh: bool,
    validate: impl FnOnce(T) -> Result<U>,
) -> Result<U> {
    Store::open()?.index(Product::Packages, refresh, validate)
}

pub fn unpack_package(
    artifact: &Artifact,
    destination: &Path,
    report: &Progress<'_>,
    cancelled: &AtomicBool,
) -> Result<()> {
    let (tag, _) = artifact.asset(Product::Packages)?;
    let (name, version) = tag
        .split_once('@')
        .or_else(|| tag.split_once("%40"))
        .context("Invalid package release tag")?;
    artifact.validate_package(name, version)?;
    let store = Store::open()?;
    let parent = destination.parent().context("Choose a package directory")?;
    let staging = store.unpack(artifact, "package", parent, report, cancelled)?;
    ensure!(
        !destination.try_exists()?,
        "Package directory already exists"
    );
    fs::rename(staging.path(), destination)?;
    Ok(())
}

#[derive(Clone, Copy)]
enum Product {
    Releases,
    Packages,
}

impl Product {
    fn repo(self) -> &'static str {
        match self {
            Self::Releases => "unbound",
            Self::Packages => "unbound-packages",
        }
    }
}

struct Store {
    root: PathBuf,
    cache: PathBuf,
    fixtures: Option<PathBuf>,
}

impl Store {
    fn open() -> Result<Self> {
        let absolute = |name| {
            env::var_os(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        // A local fixture repository is available for development and integration tests only.
        #[cfg(any(debug_assertions, test))]
        let fixtures = absolute("UNBOUND_HUB_FIXTURES");
        #[cfg(not(any(debug_assertions, test)))]
        let fixtures: Option<PathBuf> = None;
        let custom =
            absolute("UNBOUND_HUB_HOME").or_else(|| fixtures.as_ref().map(|d| d.join(".hub")));
        if let Some(root) = custom {
            return Ok(Self {
                cache: root.join("cache"),
                root,
                fixtures,
            });
        }
        let home = env::home_dir().context("Cannot find your home directory")?;
        let data = if cfg!(windows) {
            absolute("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData/Local"))
        } else if cfg!(target_os = "macos") {
            home.join("Library/Application Support")
        } else {
            absolute("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"))
        };
        Ok(Self {
            root: data.join("unbound/hub"),
            cache: absolute("XDG_CACHE_HOME")
                .unwrap_or_else(|| home.join(".cache"))
                .join("unbound/hub"),
            fixtures,
        })
    }

    /// A failed refresh must be visible and must never become an empty catalog.
    fn index<T: DeserializeOwned, U>(
        &self,
        product: Product,
        refresh: bool,
        validate: impl FnOnce(T) -> Result<U>,
    ) -> Result<U> {
        let repo = product.repo();
        let file = self.cache.join(format!("{repo}-index-v1.json"));
        let data = if !refresh {
            fs::read(&file).with_context(|| {
                format!("No saved catalog for {repo}. Check for updates while online.")
            })?
        } else if let Some(dir) = &self.fixtures {
            fs::read(dir.join(repo).join("index.json"))?
        } else {
            online()?;
            let url =
                format!("https://raw.githubusercontent.com/ShayperCool/{repo}/catalog/index.json");
            let mut source = http()
                .get(&url)
                .call()
                .with_context(|| format!("Could not reach {repo} on GitHub"))?;
            ensure!(
                source.status().as_u16() == 200,
                "Unexpected response for the {repo} catalog"
            );
            source
                .body_mut()
                .with_config()
                .limit(16 * 1024 * 1024)
                .read_to_vec()?
        };
        let index = validate(serde_json::from_slice(&data).context("Invalid catalog data")?)?;
        if refresh {
            atomic_write(&file, &data)?;
        }
        Ok(index)
    }
}

fn online() -> Result<()> {
    ensure!(
        env::var_os("UNBOUND_OFFLINE").is_none(),
        "Downloads disabled by UNBOUND_OFFLINE"
    );
    Ok(())
}

fn http() -> ureq::Agent {
    let timeout = Some(Duration::from_secs(15));
    ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .timeout_resolve(timeout)
        .timeout_connect(timeout)
        .timeout_recv_response(timeout)
        .timeout_per_read(timeout)
        .build()
        .into()
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<()> {
    ensure!(!cancelled.load(Ordering::Relaxed), "Cancelled");
    Ok(())
}

fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    let parent = path.parent().context("Missing destination directory")?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(data)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}

struct ChangeLock(File);

impl Drop for ChangeLock {
    fn drop(&mut self) {
        // On Unix a concurrently starting process can hold a copy of the file
        // descriptor until exec. Drop the lock rather than waiting for it to close.
        let _ = self.0.unlock();
    }
}

fn lock(path: &Path) -> Result<ChangeLock> {
    lock_until(path, None)
}

fn lock_until(path: &Path, wait: Option<(std::time::Instant, &AtomicBool)>) -> Result<ChangeLock> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    loop {
        match (file.try_lock(), wait) {
            (Ok(()), _) => return Ok(ChangeLock(file)),
            (Err(std::fs::TryLockError::WouldBlock), Some((deadline, cancelled)))
                if std::time::Instant::now() < deadline =>
            {
                check_cancelled(cancelled)?;
                std::thread::sleep(Duration::from_millis(20));
            }
            (Err(error), _) => {
                return Err(error).context(
                    "Another Hub is already changing this installation. Try again shortly.",
                );
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
