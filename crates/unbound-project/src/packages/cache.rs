use super::lockfile::{Manifest, read_package_json};
use super::registry::{
    download_package, local_path, read_tarball_package_json, unpack_bundled, unpack_local_tarball,
};
use super::types::PackageSource;
use crate::semver;
use anyhow::Context;
use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
};

/// The package directories the user named (`--packages`, `UNBOUND_PACKAGES`, and the older
/// `UNBOUND_PACKAGE_CACHES`): folders of `<name>` or `<name>@<version>` packages, searched first.
pub fn user_package_dirs() -> Vec<PathBuf> {
    ["UNBOUND_PACKAGES", "UNBOUND_PACKAGE_CACHES"]
        .iter()
        .filter_map(std::env::var_os)
        .flat_map(|list| std::env::split_paths(&list).collect::<Vec<_>>())
        .filter(|dir| !dir.as_os_str().is_empty())
        .collect()
}

/// The directories searched for registry and git packages, in order: the user's package
/// directories, the project's own `Library/PackageCache` and the Unbound package store.
pub fn package_caches(project: &Path) -> Vec<PathBuf> {
    let mut caches = user_package_dirs();
    caches.push(project.join("Library/PackageCache"));
    caches.push(crate::cache_root().join("packages"));
    caches
}

struct IndexedCacheEntry {
    cache_idx: usize,
    root: PathBuf,
    suffix: String,
}

/// One-pass directory index over package cache roots (`user_package_dirs`, `Library/PackageCache`,
/// and the Unbound package store) so resolving N packages does O(caches + N) instead of O(N * entries)
/// `read_dir` scans and redundant `package.json` reads.
pub(super) struct CacheDirIndex {
    store_cache_idx: usize,
    by_base: HashMap<String, Vec<IndexedCacheEntry>>,
    package_meta: HashMap<PathBuf, Option<(String, String)>>,
}

impl CacheDirIndex {
    pub(super) fn scan(caches: &[PathBuf]) -> Self {
        let mut by_base: HashMap<String, Vec<IndexedCacheEntry>> = HashMap::new();
        for (cache_idx, dir) in caches.iter().enumerate() {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            let mut entries: Vec<_> = entries.flatten().collect();
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                let file_name = entry.file_name();
                let Some(folder) = file_name.to_str() else {
                    continue;
                };
                let (base, suffix) = folder.split_once('@').unwrap_or((folder, ""));
                by_base
                    .entry(base.to_owned())
                    .or_default()
                    .push(IndexedCacheEntry {
                        cache_idx,
                        root: entry.path(),
                        suffix: suffix.to_owned(),
                    });
            }
        }
        Self {
            store_cache_idx: caches.len().saturating_sub(1),
            by_base,
            package_meta: HashMap::new(),
        }
    }

    fn read_meta(&mut self, root: &Path) -> Option<(String, String)> {
        if let Some(cached) = self.package_meta.get(root) {
            return cached.clone();
        }
        let parsed = read_package_json(root).map(|json| (json.name, json.version));
        self.package_meta.insert(root.to_path_buf(), parsed.clone());
        parsed
    }

    pub(super) fn record_store_entry(&mut self, name: &str, version: &str, root: PathBuf) {
        let suffix = root
            .file_name()
            .and_then(|f| f.to_str())
            .and_then(|f| f.split_once('@').map(|(_, s)| s.to_owned()))
            .unwrap_or_default();
        self.package_meta
            .insert(root.clone(), Some((name.to_owned(), version.to_owned())));
        let entries = self.by_base.entry(name.to_owned()).or_default();
        if !entries.iter().any(|e| e.root == root) {
            entries.push(IndexedCacheEntry {
                cache_idx: self.store_cache_idx,
                root,
                suffix,
            });
        }
    }

    /// `name` at exactly `version` in caches `0..max_cache_idx`.
    pub(super) fn find_exact(
        &mut self,
        max_cache_idx: usize,
        name: &str,
        version: &str,
    ) -> Option<(PathBuf, String)> {
        let candidates: Vec<PathBuf> = self
            .by_base
            .get(name)?
            .iter()
            .filter(|entry| entry.cache_idx < max_cache_idx)
            .map(|entry| entry.root.clone())
            .collect();
        for root in candidates {
            if let Some((pkg_name, pkg_version)) = self.read_meta(&root)
                && pkg_name == name
                && pkg_version == version
            {
                return Some((root, pkg_version));
            }
        }
        None
    }

    /// A git package's folder in caches `0..max_cache_idx` (the user's directories, then the
    /// project's cache): the first of the lock's commit `hash`, and the first of another or an
    /// unknown commit.
    pub(super) fn find_git(
        &mut self,
        max_cache_idx: usize,
        user: usize,
        name: &str,
        hash: Option<&str>,
    ) -> (Option<(PathBuf, String)>, Option<(PathBuf, String)>) {
        let Some(entries) = self.by_base.get(name) else {
            return (None, None);
        };
        let candidates: Vec<(usize, PathBuf, String)> = entries
            .iter()
            .filter(|entry| entry.cache_idx < max_cache_idx)
            .map(|entry| (entry.cache_idx, entry.root.clone(), entry.suffix.clone()))
            .collect();
        let mut other = None;
        for (index, root, suffix) in candidates {
            let Some((pkg_name, pkg_version)) = self.read_meta(&root) else {
                continue;
            };
            if pkg_name != name {
                continue;
            }
            let commit = (suffix.len() >= 7 && suffix.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| suffix.to_ascii_lowercase());
            let locked = match (hash, commit) {
                (None, _) => true,
                (Some(hash), Some(commit)) => hash.to_ascii_lowercase().starts_with(&commit),
                (Some(_), None) => index < user,
            };
            if locked {
                return (Some((root, pkg_version)), None);
            }
            other.get_or_insert((root, pkg_version));
        }
        (None, other)
    }

    pub(super) fn find_in_caches(
        &mut self,
        name: &str,
        version: Option<&str>,
    ) -> Option<(PathBuf, String)> {
        let candidates: Vec<PathBuf> = self
            .by_base
            .get(name)
            .map(|entries| entries.iter().map(|entry| entry.root.clone()).collect())
            .unwrap_or_default();
        let mut fallback = None;
        for root in candidates {
            let Some((pkg_name, pkg_version)) = self.read_meta(&root) else {
                continue;
            };
            if pkg_name != name {
                continue;
            }
            match version {
                Some(v) if pkg_version != v => {
                    fallback.get_or_insert((root, pkg_version));
                }
                _ => return Some((root, pkg_version)),
            }
        }
        if let Some((_, found)) = &fallback {
            tracing::warn!(
                "package {name}: wanted {}, using cached {found}",
                version.unwrap_or("?")
            );
        }
        fallback
    }
}

/// Shared paths and cache bounds used when locating or inspecting package sources during a
/// resolution pass.
pub(super) struct SourceContext<'a> {
    pub(super) packages_dir: &'a Path,
    pub(super) builtin: &'a Path,
    pub(super) bundled: &'a Path,
    pub(super) store: &'a Path,
    pub(super) manifest: &'a Manifest,
    pub(super) embedded_roots: &'a HashMap<String, PathBuf>,
    pub(super) project_caches_len: usize,
    pub(super) user_dirs: usize,
    pub(super) grants: Option<&'a BTreeSet<String>>,
    pub(super) offline: bool,
}

impl SourceContext<'_> {
    pub(super) fn match_version_of(
        &self,
        name: &str,
        source: &str,
        version: &str,
        hash: Option<&str>,
        tarball_versions: &mut HashMap<PathBuf, Option<String>>,
        cache_index: &mut CacheDirIndex,
    ) -> String {
        match source {
            // For `local` (`file:../dir`) dependencies, read `package.json` version so semver
            // matching sees the actual package version instead of the `file:` URL.
            "local" => {
                let root = local_path(self.packages_dir, version);
                read_package_json(&root)
                    .map(|json| json.version)
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| version.to_owned())
            }
            // For `local-tarball` (`file:../foo.tgz`), read `package/package.json` directly
            // from the archive (read-only, memoized per pass).
            "local-tarball" => {
                let tarball = local_path(self.packages_dir, version);
                tarball_versions
                    .entry(tarball.clone())
                    .or_insert_with(|| {
                        read_tarball_package_json(&tarball)
                            .map(|json| json.version)
                            .filter(|v| !v.is_empty())
                    })
                    .clone()
                    .unwrap_or_else(|| version.to_owned())
            }
            // For `git` URLs, prefer the resolved package.json version from an existing local
            // cache/store checkout, else a strict semver `#tag` (e.g. `#v1.5.2`), else the
            // redacted URL so diagnostics never leak credentials or panic.
            "git" => {
                let (locked, other) =
                    cache_index.find_git(self.project_caches_len, self.user_dirs, name, hash);
                if let Some((_, pkg_ver)) = locked.filter(|(_, v)| !v.is_empty()) {
                    return pkg_ver;
                }
                let spec = crate::git_packages::parse_spec(version);
                if let Some(h) = hash
                    && let Some(root) =
                        crate::git_packages::cached_checkout(self.store, name, &spec, h)
                    && let Some(pkg_ver) = read_package_json(&root)
                        .map(|json| json.version)
                        .filter(|v| !v.is_empty())
                {
                    return pkg_ver;
                }
                if let Some(tag_ver) = crate::git_packages::semver_tag(&spec) {
                    return tag_ver;
                }
                if self.grants.is_none()
                    && let Some((_, pkg_ver)) = other.filter(|(_, v)| !v.is_empty())
                {
                    return pkg_ver;
                }
                crate::git_packages::redacted(version)
            }
            // For `builtin` entries with a non-semver specifier (e.g. `"default"` in a
            // lockless manifest), read the built-in package's actual version from the install.
            "builtin" if semver::Version::parse(version).is_none() => {
                read_package_json(&self.builtin.join(name))
                    .map(|json| json.version)
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| version.to_owned())
            }
            _ => version.to_owned(),
        }
    }

    pub(super) fn inspect_unreplaced_unity_root(
        &self,
        name: &str,
        source: &str,
        version: &str,
        hash: Option<&str>,
        cache_index: &mut CacheDirIndex,
    ) -> Option<PathBuf> {
        match source {
            "embedded" => self.embedded_roots.get(name).cloned(),
            "local" => {
                let root = local_path(self.packages_dir, version);
                root.is_dir().then_some(root)
            }
            "git" => {
                let (locked, other) =
                    cache_index.find_git(self.project_caches_len, self.user_dirs, name, hash);
                locked
                    .map(|(root, _)| root)
                    .or_else(|| {
                        let spec = crate::git_packages::parse_spec(version);
                        hash.and_then(|h| {
                            crate::git_packages::cached_checkout(self.store, name, &spec, h)
                        })
                    })
                    .or_else(|| other.map(|(root, _)| root))
            }
            "builtin" => cache_index
                .find_exact(self.project_caches_len, name, version)
                .map(|(root, _)| root)
                .or_else(|| {
                    let root = self.builtin.join(name);
                    read_package_json(&root).map(|_| root)
                }),
            _ => cache_index
                .find_in_caches(name, Some(version))
                .map(|(root, _)| root),
        }
    }

    pub(super) fn locate_package(
        &self,
        name: &str,
        source: &str,
        version: &str,
        hash: Option<&str>,
        cache_index: &mut CacheDirIndex,
    ) -> (
        Option<(PathBuf, PackageSource, String)>,
        bool,
        Option<anyhow::Error>,
    ) {
        let mut source_error = None;
        let mut inexact = false;
        let found = match source {
            "embedded" => self
                .embedded_roots
                .get(name)
                .cloned()
                .map(|root| (root, PackageSource::Embedded, version.to_owned())),
            "local" => {
                let root = local_path(self.packages_dir, version);
                read_package_json(&root).map(|json| (root, PackageSource::Local, json.version))
            }
            "local-tarball" => {
                let tarball = local_path(self.packages_dir, version);
                match unpack_local_tarball(&tarball, self.store, name) {
                    Ok(root) => read_package_json(&root)
                        .map(|json| (root, PackageSource::LocalTarball, json.version)),
                    Err(e) => {
                        tracing::warn!("package {name} ({version}): {e:#}");
                        source_error = Some(e);
                        None
                    }
                }
            }
            // The user's directories and the project's cache when they hold the lock's commit,
            // else that commit in the store, fetched when it is not there; a cached folder of
            // another commit only when the commit cannot be fetched, with a warning.
            "git" => {
                let (locked, other) =
                    cache_index.find_git(self.project_caches_len, self.user_dirs, name, hash);
                let found = locked.or_else(|| {
                    let spec = crate::git_packages::parse_spec(version);
                    match crate::git_packages::fetch(
                        self.store,
                        name,
                        &spec,
                        hash,
                        self.offline,
                    ) {
                        Ok(root) => read_package_json(&root).map(|json| (root, json.version)),
                        Err(e) => match other.filter(|_| self.grants.is_none()) {
                            Some((root, found)) => {
                                tracing::warn!(
                                    "git package {name}: {e:#}; using {} (another commit than the lock's {})",
                                    root.display(),
                                    hash.unwrap_or("?")
                                );
                                Some((root, found))
                            }
                            None => {
                                tracing::warn!("git package {name}: {e:#}");
                                source_error = Some(e);
                                None
                            }
                        },
                    }
                });
                found.map(|(root, found_version)| (root, PackageSource::Git, found_version))
            }
            // The user's directories and the project's cache (the Editor copies built-in
            // packages there) when they hold this version, else the release's own.
            "builtin" => cache_index
                .find_exact(self.project_caches_len, name, version)
                .or_else(|| {
                    let root = self.builtin.join(name);
                    read_package_json(&root).map(|json| (root, json.version))
                })
                .map(|(root, version)| (root, PackageSource::BuiltIn, version)),
            _ => {
                let kind = PackageSource::Registry;
                let cached = cache_index.find_in_caches(name, Some(version));
                let exact = cached.as_ref().is_some_and(|(_, v)| v == version);
                if !exact {
                    let fetched = unpack_bundled(self.bundled, self.store, name, version)
                        .with_context(|| "unpacking the installation's tarball".to_string())
                        .and_then(|found| match found {
                            Some(root) => Ok(Some(root)),
                            None => download_package(
                                self.manifest.registry_for(name),
                                self.store,
                                name,
                                version,
                                self.offline,
                            ),
                        });
                    let mut fallback = |cached: Option<(PathBuf, String)>| {
                        cached.map(|(root, found_version)| {
                            if found_version != version {
                                inexact = true;
                            }
                            (root, kind, found_version)
                        })
                    };
                    match fetched {
                        Ok(Some(root)) => {
                            cache_index.record_store_entry(name, version, root.clone());
                            Some((root, kind, version.to_owned()))
                        }
                        Ok(None) => fallback(cached),
                        Err(e) => {
                            tracing::warn!("package {name}@{version}: {e:#}");
                            source_error = Some(e);
                            fallback(cached)
                        }
                    }
                } else {
                    cached.map(|(root, found_version)| (root, kind, found_version))
                }
            }
        };
        (found, inexact, source_error)
    }
}

#[cfg(test)]
pub(super) fn find_git(
    dirs: &[PathBuf],
    user: usize,
    name: &str,
    hash: Option<&str>,
) -> (Option<(PathBuf, String)>, Option<(PathBuf, String)>) {
    CacheDirIndex::scan(dirs).find_git(dirs.len(), user, name, hash)
}
