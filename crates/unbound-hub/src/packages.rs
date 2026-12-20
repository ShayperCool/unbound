//! Resolve the exact dependency graph before starting the Editor. An unreachable package
//! catalog is an update error, never evidence that a Unity replacement is missing.
use crate::distribution::{self, Artifact};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
};
use unbound_compat::{PackageResolutionRules, UnityVersion};
use unbound_project::{
    PackagePolicy, PackageProvider, UnboundCompat, UnityInstall,
    packages::{ENV_UNBOUND_PACKAGES, hub, is_replaceable_unity_package},
    semver::matches_range,
};

pub use hub::Notice;

type Progress<'a> = dyn Fn(&str, u64, u64) + 'a;

#[derive(Deserialize)]
struct Index {
    schema: u32,
    packages: Vec<Entry>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    name: String,
    version: String,
    engine: String,
    replaces: String,
    compat_version: String,
    supported_versions: String,
    dependencies: BTreeMap<String, String>,
    license: String,
    #[serde(flatten)]
    artifact: Artifact,
}

impl Index {
    fn validate(self) -> Result<Self> {
        ensure!(
            self.schema == 1,
            "Unsupported Unbound package index. Update Hub."
        );
        let mut names = BTreeSet::new();
        let mut hashes = BTreeSet::new();
        for entry in &self.packages {
            entry
                .artifact
                .validate_package(&entry.name, &entry.version)?;
            ensure!(
                entry.name.starts_with("com.unbound.")
                    && is_replaceable_unity_package(&entry.replaces)
                    && !entry.engine.is_empty()
                    && !entry.license.trim().is_empty()
                    && matches_range(&entry.supported_versions, &entry.compat_version),
                "Invalid package catalog entry for {}",
                entry.name
            );
            ensure!(
                names.insert((&entry.name, &entry.version))
                    && hashes.insert(&entry.artifact.sha256),
                "Duplicate package catalog entry for {}",
                entry.name
            );
        }
        Ok(self)
    }
}

pub fn refresh_index() -> Result<()> {
    distribution::package_index(true, Index::validate).map(|_| ())
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub mode: PackageProvider,
    pub unity: Vec<Notice>,
    pub fingerprint: String,
    preview: hub::Preview,
    packages: Vec<(PathBuf, Entry)>,
    pins: PathBuf,
}

fn check(cancelled: &AtomicBool) -> Result<()> {
    ensure!(!cancelled.load(Ordering::Relaxed), "Cancelled");
    Ok(())
}

pub fn plan(
    project: &Path,
    engine_version: &str,
    install: &UnityInstall,
    mode: PackageProvider,
    report: &Progress<'_>,
    cancelled: &AtomicBool,
) -> Result<Plan> {
    check(cancelled)?;
    let project = unbound_project::canonical(project)?;
    let version = UnityVersion::from_project_version_txt(&fs::read_to_string(
        project.join("ProjectSettings/ProjectVersion.txt"),
    )?)?;
    let rules = PackageResolutionRules::for_version(version);
    let mut dirs: Vec<_> = env::var_os(ENV_UNBOUND_PACKAGES)
        .map(|list| {
            env::split_paths(&list)
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        })
        .unwrap_or_default();
    dirs.extend(PackagePolicy::default_unbound_package_dirs());
    let cache = unbound_project::cache_root().join("hub/packages-v1");
    let mut key = blake3::Hasher::new();
    key.update(project.as_os_str().as_encoded_bytes());
    key.update(&[0]);
    key.update(engine_version.as_bytes());
    let pins = cache.join("pins").join(key.finalize().to_hex().as_str());
    let pinned: BTreeSet<String> = match fs::read(&pins) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).context("Cannot read saved package versions")?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeSet::new(),
        Err(e) => return Err(e.into()),
    };
    let inspect = |name: &str| {
        check(cancelled)?;
        report(&format!("Checking {name}"), 0, 0);
        Ok(())
    };
    let resolve = |provider, candidates: &[hub::Candidate]| {
        let policy = PackagePolicy {
            provider,
            unbound_package_dirs: dirs.clone(),
            ..Default::default()
        };
        hub::preview(&project, install, rules, &policy, candidates, &inspect)
    };
    // An installed local package graph remains usable before the first catalog download.
    // Hybrid must consult the same catalog as strict mode before offering any fallback.
    let mut index = distribution::package_index(false, Index::validate).ok();
    if index.is_none() {
        let first = resolve(
            if mode == PackageProvider::Hybrid {
                PackageProvider::Unbound
            } else {
                mode
            },
            &[],
        )?;
        if !first.unavailable.is_empty()
            || (mode != PackageProvider::Unity && (!first.unity.is_empty() || !pinned.is_empty()))
        {
            check(cancelled)?;
            report("Checking Unbound package catalog", 0, 0);
            index = Some(distribution::package_index(true, Index::validate).context(
                "Could not verify the Unbound package catalog. Check your connection and retry.",
            )?);
        } else {
            let preview = if mode == PackageProvider::Hybrid {
                resolve(mode, &[])?
            } else {
                first
            };
            return Ok(Plan::new(mode, preview, vec![], pins));
        }
    }
    let mut available = BTreeMap::new();
    let mut candidates = Vec::new();
    for entry in index.context("Missing Unbound package catalog")?.packages {
        if !matches_range(&entry.engine, engine_version) {
            continue;
        }
        let root = cache.join(&entry.artifact.sha256).join("package");
        candidates.push(hub::Candidate {
            pinned: pinned.contains(&entry.artifact.sha256),
            name: entry.name.clone(),
            version: entry.version.clone(),
            root: root.clone(),
            compat: UnboundCompat {
                schema_version: 1,
                replaces: entry.replaces.clone(),
                compat_version: entry.compat_version.clone(),
                supported_versions: entry.supported_versions.clone(),
                virtual_path_alias: false,
                asmdef_guid_map: BTreeMap::new(),
                guid_map: BTreeMap::new(),
            },
            dependencies: entry.dependencies.clone(),
        });
        available.insert(root, entry);
    }
    let preview = resolve(mode, &candidates)?;
    if let Some((name, version)) = preview.unavailable.first() {
        anyhow::bail!(
            "No compatible Unbound package for {name}@{version} and engine {engine_version}. Check for updates."
        );
    }
    available.retain(|root, _| preview.selected.contains(root));
    Ok(Plan::new(
        mode,
        preview,
        available.into_iter().collect(),
        pins,
    ))
}

impl Plan {
    fn new(
        mode: PackageProvider,
        preview: hub::Preview,
        packages: Vec<(PathBuf, Entry)>,
        pins: PathBuf,
    ) -> Self {
        Self {
            mode,
            unity: preview.unity.clone(),
            fingerprint: preview.fingerprint.clone(),
            preview,
            packages,
            pins,
        }
    }

    pub fn prepare(
        &self,
        command: &mut Command,
        approved: Option<&str>,
        report: &Progress<'_>,
        cancelled: &AtomicBool,
    ) -> Result<()> {
        check(cancelled)?;
        self.preview.apply(command, approved)?;
        if self.packages.is_empty() {
            return Ok(());
        }
        let mut pins = BTreeSet::new();
        for (path, entry) in &self.packages {
            let update = |stage: &str, bytes, total| {
                report(
                    &format!("{stage} · {} {}", entry.name, entry.version),
                    bytes,
                    total,
                );
            };
            check(cancelled)?;
            update("Checking package", 0, 0);
            entry
                .install(path, &update, cancelled)
                .with_context(|| format!("Preparing {}@{}", entry.name, entry.version))?;
            pins.insert(&entry.artifact.sha256);
        }
        check(cancelled)?;
        let dir = self
            .pins
            .parent()
            .context("Missing package cache directory")?;
        fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut file, &pins)?;
        file.flush()?;
        file.persist(&self.pins)?;
        Ok(())
    }
}

impl Entry {
    fn install(&self, path: &Path, report: &Progress<'_>, cancelled: &AtomicBool) -> Result<()> {
        let parent = path.parent().context("Package store path missing")?;
        fs::create_dir_all(parent)?;
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(parent.join("install.lock"))?;
        lock.try_lock()
            .context("Another Hub is installing this package. Retry shortly.")?;
        let stamp = parent.join("contents");
        if path.is_dir()
            && let Ok(expected) = fs::read_to_string(&stamp)
            && content_hash(path, cancelled)? == expected
            && self.verify(path).is_ok()
        {
            return Ok(());
        }
        // Keep the previous copy in place until the new archive has passed both integrity
        // checks and its manifests agree with the dependency graph shown in the dialog.
        let staging = tempfile::tempdir_in(parent)?;
        let next = staging.path().join("package");
        distribution::unpack_package(&self.artifact, &next, report, cancelled)?;
        self.verify(&next)?;
        let digest = content_hash(&next, cancelled)?;
        check(cancelled)?;
        let previous = staging.path().join("previous");
        if path.exists() {
            fs::rename(path, &previous)?;
        }
        if let Err(error) = fs::rename(next, path) {
            if previous.exists() {
                fs::rename(previous, path).context("Could not restore the previous package")?;
            }
            return Err(error.into());
        }
        fs::write(stamp, digest)?;
        Ok(())
    }

    fn verify(&self, path: &Path) -> Result<()> {
        #[derive(Deserialize)]
        struct Package {
            name: String,
            version: String,
            license: String,
            #[serde(default)]
            dependencies: BTreeMap<String, String>,
        }
        let pkg: Package = serde_json::from_slice(&fs::read(path.join("package.json"))?)?;
        let compat: UnboundCompat =
            serde_json::from_slice(&fs::read(path.join("unbound-compat.json"))?)?;
        ensure!(
            pkg.name == self.name
                && pkg.version == self.version
                && pkg.license == self.license
                && pkg.dependencies == self.dependencies
                && compat.schema_version == 1
                && compat.replaces == self.replaces
                && compat.compat_version == self.compat_version
                && compat.supported_versions == self.supported_versions,
            "The package manifests differ from the package catalog"
        );
        Ok(())
    }
}

/// A package store may survive a crash or an external edit. Verify its extracted files before
/// reusing them and recover from the verified archive in the download cache if needed.
fn content_hash(root: &Path, cancelled: &AtomicBool) -> Result<String> {
    let mut hash = blake3::Hasher::new();
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        let mut files: Vec<_> = fs::read_dir(&dir)?.collect::<std::io::Result<_>>()?;
        files.sort_by_key(|f| f.file_name());
        for file in files {
            check(cancelled)?;
            let path = file.path();
            let kind = file.file_type()?;
            if kind.is_dir() {
                dirs.push(path);
                continue;
            }
            ensure!(kind.is_file(), "Unexpected file in package store");
            let relative = path.strip_prefix(root)?.as_os_str().as_encoded_bytes();
            hash.update(&(relative.len() as u64).to_le_bytes());
            hash.update(relative);
            hash.update(&file.metadata()?.len().to_le_bytes());
            hash.update_reader(fs::File::open(path)?)?;
        }
    }
    Ok(hash.finalize().to_hex().to_string())
}

#[cfg(test)]
mod tests;
