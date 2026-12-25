use super::features::{PackageRequest, dependency_requests};
use super::hub;
use super::lockfile::read_package_json;
use super::policy::merged_unity_package_alias;
use super::types::{PackageSource, Resolution, UnboundCompat};
use crate::semver;
use anyhow::Result;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
};
use unbound_compat::UnityVersion;

/// Summary of a matched `com.unbound.*` replacement candidate, for diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnboundReplacementPreview {
    pub name: String,
    pub version: String,
    pub compat_version: String,
    pub root: PathBuf,
}

#[derive(Debug, Clone)]
pub(crate) struct IndexedUnboundPackage {
    pub(super) pinned: bool,
    pub(super) dir_idx: usize,
    pub(super) name: String,
    pub(super) version: String,
    pub(super) pkg_ver: Option<semver::Version>,
    pub(super) root: PathBuf,
    pub(super) compat: Option<UnboundCompat>,
    pub(super) compat_version: String,
    pub(super) compat_ver: Option<semver::Version>,
}

/// Index over `com.unbound.*` package directories (`--unbound-packages`, cache, bundled).
pub struct UnboundPackageIndex {
    pub(super) by_replaces: HashMap<String, Vec<IndexedUnboundPackage>>,
    pub(super) by_name: HashMap<String, Vec<IndexedUnboundPackage>>,
}

impl UnboundPackageIndex {
    pub fn scan(dirs: &[PathBuf]) -> Self {
        Self::scan_roots(dirs, hub::grants().is_some())
    }

    pub(super) fn scan_roots(dirs: &[PathBuf], exact: bool) -> Self {
        let mut by_replaces: HashMap<String, Vec<IndexedUnboundPackage>> = HashMap::new();
        let mut by_name: HashMap<String, Vec<IndexedUnboundPackage>> = HashMap::new();
        for (dir_idx, dir) in dirs.iter().enumerate() {
            let mut roots = if exact
                || read_package_json(dir).is_some_and(|pkg| pkg.name.starts_with("com.unbound."))
            {
                vec![dir.clone()]
            } else if let Ok(entries) = std::fs::read_dir(dir) {
                entries.flatten().map(|entry| entry.path()).collect()
            } else {
                continue;
            };
            roots.sort();
            for root in roots {
                if !root.is_dir() {
                    continue;
                }
                let Some(pkg_json) = read_package_json(&root) else {
                    continue;
                };
                if !pkg_json.name.starts_with("com.unbound.") {
                    continue;
                }
                let compat_path = root.join("unbound-compat.json");
                let compat = if compat_path.is_file() {
                    match std::fs::read(&compat_path)
                        .ok()
                        .and_then(|bytes| serde_json::from_slice::<UnboundCompat>(&bytes).ok())
                    {
                        Some(compat) if compat.schema_version == 1 => Some(compat),
                        Some(compat) => {
                            tracing::warn!(
                                "{}: unsupported unbound-compat.json schemaVersion {}",
                                compat_path.display(),
                                compat.schema_version
                            );
                            continue;
                        }
                        None => {
                            tracing::warn!(
                                "{}: invalid unbound-compat.json; skipping package {}",
                                compat_path.display(),
                                pkg_json.name
                            );
                            continue;
                        }
                    }
                } else {
                    None
                };
                let compat_version = compat
                    .as_ref()
                    .map(|c| c.compat_version.trim())
                    .filter(|v| !v.is_empty())
                    .unwrap_or(&pkg_json.version)
                    .to_string();
                let indexed = IndexedUnboundPackage {
                    pinned: false,
                    dir_idx,
                    name: pkg_json.name.clone(),
                    version: pkg_json.version.clone(),
                    pkg_ver: semver::Version::parse(&pkg_json.version),
                    root,
                    compat_ver: semver::Version::parse(&compat_version),
                    compat_version,
                    compat,
                };
                if let Some(compat) = &indexed.compat
                    && !compat.replaces.is_empty()
                {
                    by_replaces
                        .entry(compat.replaces.clone())
                        .or_default()
                        .push(indexed.clone());
                }
                by_name.entry(pkg_json.name).or_default().push(indexed);
            }
        }
        Self {
            by_replaces,
            by_name,
        }
    }

    /// Selects the best `com.unbound.*` replacement for `unity_name` at `requested_version`:
    /// - Must match `replaces == unity_name` and `compat.supported_versions` (which is
    ///   authoritative, allowing ranges that explicitly span major versions such as
    ///   `>=1.20.0 <3.0.0`, while rejecting out-of-range majors such as `>=2.0.0 <3.0.0`).
    /// - Prefers pinned entries, then same `major`, then exact `major.minor` match, then highest
    ///   matching `compatVersion`, then highest `package.json` version, then earlier directory
    ///   priority.
    pub(crate) fn select_replacement(
        &self,
        unity_name: &str,
        requested_version: &str,
    ) -> std::result::Result<&IndexedUnboundPackage, String> {
        let Some(candidates) = self.by_replaces.get(unity_name) else {
            return Err(format!(
                "no com.unbound.* replacement found for {unity_name}"
            ));
        };
        let Some(req_ver) = semver::Version::parse(requested_version) else {
            return Err(format!(
                "requested version '{requested_version}' is not a valid semver"
            ));
        };
        let mut best: Option<&IndexedUnboundPackage> = None;
        for cand in candidates {
            let Some(compat) = &cand.compat else {
                continue;
            };
            let Some(cand_compat_ver) = &cand.compat_ver else {
                continue;
            };
            if !semver::matches_range(&compat.supported_versions, requested_version) {
                continue;
            }
            let replace_best = match best {
                None => true,
                Some(prev) => {
                    let prev_compat_ver = prev.compat_ver.as_ref().expect("checked");
                    let cand_same_major = cand_compat_ver.major() == req_ver.major();
                    let prev_same_major = prev_compat_ver.major() == req_ver.major();
                    let cand_exact_mm =
                        cand_same_major && cand_compat_ver.minor() == req_ver.minor();
                    let prev_exact_mm =
                        prev_same_major && prev_compat_ver.minor() == req_ver.minor();
                    (
                        cand.pinned,
                        cand_same_major,
                        cand_exact_mm,
                        cand_compat_ver,
                        cand.pkg_ver.as_ref(),
                        Reverse(cand.dir_idx),
                    ) > (
                        prev.pinned,
                        prev_same_major,
                        prev_exact_mm,
                        prev_compat_ver,
                        prev.pkg_ver.as_ref(),
                        Reverse(prev.dir_idx),
                    )
                }
            };
            if replace_best {
                best = Some(cand);
            }
        }
        if let Some(chosen) = best {
            return Ok(chosen);
        }
        let available: Vec<String> = candidates
            .iter()
            .map(|c| {
                let range = c
                    .compat
                    .as_ref()
                    .map(|compat| compat.supported_versions.as_str())
                    .unwrap_or("");
                format!("{}@{} ({range})", c.name, c.compat_version)
            })
            .collect();
        Err(format!(
            "no version-compatible com.unbound.* replacement for {unity_name}@{requested_version} (available: {})",
            available.join(", ")
        ))
    }

    /// Public preview lookup reusing this scanned index without re-reading disk directories.
    pub fn find_replacement(
        &self,
        unity_name: &str,
        requested_version: &str,
    ) -> std::result::Result<UnboundReplacementPreview, String> {
        self.select_replacement(unity_name, requested_version)
            .map(|cand| UnboundReplacementPreview {
                name: cand.name.clone(),
                version: cand.version.clone(),
                compat_version: cand.compat_version.clone(),
                root: cand.root.clone(),
            })
    }

    /// Like [`Self::find_replacement`], but also applies Unity release-specific merged package
    /// aliases (such as Unity 6 folding `com.unity.textmeshpro` into `com.unity.ugui@2.0.0`).
    ///
    /// Merged aliases are checked before direct lookup so a multi-release store containing a
    /// legacy replacement (e.g. `com.unbound.textmeshpro@3.0`) cannot satisfy or collide with a
    /// release where the package is folded into another package.
    pub fn find_replacement_for_release(
        &self,
        unity_name: &str,
        requested_version: &str,
        unity_version: UnityVersion,
    ) -> std::result::Result<UnboundReplacementPreview, String> {
        if let Some((alias_target, alias_version)) =
            merged_unity_package_alias(unity_name, unity_version)
        {
            return self
                .find_replacement(alias_target, alias_version)
                .map_err(|alias_err| {
                    format!(
                        "{unity_name}@{requested_version} is folded into {alias_target}@{alias_version} on Unity {unity_version}: {alias_err}"
                    )
                });
        }
        self.find_replacement(unity_name, requested_version)
    }

    /// Returns the `com.unity.*` package name replaced by `unbound_name`, if declared in its
    /// `unbound-compat.json`.
    pub(super) fn replaced_unity_name(&self, unbound_name: &str) -> Option<&str> {
        self.by_name.get(unbound_name)?.iter().find_map(|cand| {
            cand.compat
                .as_ref()
                .map(|c| c.replaces.as_str())
                .filter(|r| !r.is_empty())
        })
    }

    /// A saved compatible choice wins even if the exact version has since been published.
    pub(super) fn select_direct(
        &self,
        name: &str,
        requirements: &[&str],
    ) -> Option<&IndexedUnboundPackage> {
        self.by_name
            .get(name)?
            .iter()
            .filter(|candidate| {
                requirements
                    .iter()
                    .all(|req| direct_match(req, &candidate.version))
            })
            .max_by_key(|candidate| {
                (
                    candidate.pinned,
                    requirements.contains(&candidate.version.as_str()),
                    candidate.pkg_ver.as_ref(),
                    Reverse(candidate.dir_idx),
                )
            })
    }

    /// Unity's lock does not describe the dependencies of Unbound replacements. Check the
    /// final graph, including requests that were deduplicated while visiting the same package.
    /// Replay from the roots when an intersection requires changing a provisional version,
    /// since its dependencies may be entirely different.
    pub(super) fn check_direct(
        &self,
        resolution: &Resolution,
        roots: &[PackageRequest],
        builtin: &Path,
        planning: Option<&hub::Planning<'_>>,
        agreed: &mut BTreeMap<String, PathBuf>,
    ) -> Result<bool> {
        let mut needs = BTreeMap::<String, Vec<(String, String)>>::new();
        let mut selected = HashMap::new();
        for (name, (version, source, _), _) in roots {
            if name.starts_with("com.unbound.") && source == "registry" {
                needs
                    .entry(name.clone())
                    .or_default()
                    .push(("Project".into(), version.clone()));
            }
        }
        for package in &resolution.packages {
            if package.name.starts_with("com.unbound.") {
                selected.insert(package.name.as_str(), package);
            }
            if package.source != PackageSource::Unbound {
                continue;
            }
            for (name, (required, _, _), _) in dependency_requests(&package.root, builtin, planning)
            {
                if name.starts_with("com.unbound.") {
                    needs
                        .entry(name)
                        .or_default()
                        .push((format!("{}@{}", package.name, package.version), required));
                }
            }
        }
        let mut changed = false;
        for (name, requests) in needs {
            let Some(package) = selected.get(name.as_str()) else {
                // Missing packages are reported separately so Hub can check the catalog.
                continue;
            };
            let requirements: Vec<_> = requests.iter().map(|(_, req)| req.as_str()).collect();
            if requirements
                .iter()
                .all(|req| direct_match(req, &package.version))
            {
                continue;
            }
            if package.source == PackageSource::Unbound
                && package.replaces.is_none()
                && let Some(candidate) = self.select_direct(&name, &requirements)
                && agreed.get(&name) != Some(&candidate.root)
            {
                agreed.insert(name, candidate.root.clone());
                changed = true;
                continue;
            }
            let details = requests
                .iter()
                .map(|(owner, req)| format!("{owner} requires {req}"))
                .collect::<Vec<_>>()
                .join(", ");
            anyhow::bail!(
                "Conflicting requirements for {name} (selected {}). {details}",
                package.version
            );
        }
        Ok(changed)
    }
}

/// Bare versions are minimums on their own major line. Ranges constrain every candidate.
fn direct_match(requirement: &str, version: &str) -> bool {
    if requirement == version {
        return true;
    }
    match (
        semver::Version::parse(requirement),
        semver::Version::parse(version),
    ) {
        (Some(r), Some(v)) => v.major() == r.major() && v >= r,
        (None, Some(_)) => semver::matches_range(requirement, version),
        _ => false,
    }
}

/// Checks whether a compatible `com.unbound.*` replacement exists in `dirs` for
/// `unity_name@requested_version`, without resolving Unity packages.
pub fn find_unbound_replacement(
    dirs: &[PathBuf],
    unity_name: &str,
    requested_version: &str,
) -> std::result::Result<UnboundReplacementPreview, String> {
    UnboundPackageIndex::scan(dirs).find_replacement(unity_name, requested_version)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_pkg(root: &Path, name: &str, version: &str, replaces: &str, range: &str) {
        std::fs::create_dir_all(root).unwrap();
        std::fs::write(
            root.join("package.json"),
            format!(r#"{{"name":"{name}","version":"{version}"}}"#),
        )
        .unwrap();
        std::fs::write(
            root.join("unbound-compat.json"),
            format!(
                r#"{{"schemaVersion":1,"replaces":"{replaces}","compatVersion":"{version}","supportedVersions":"{range}"}}"#
            ),
        )
        .unwrap();
    }

    #[test]
    fn scan_roots_non_exact_discovers_direct_package_dirs_and_parent_containers() {
        let root = std::env::temp_dir().join(format!(
            "unbound-index-scan-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);

        // Hub-style content-addressed `<sha256>/package` directory passed directly.
        let direct_pkg = root
            .join("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
            .join("package");
        write_pkg(
            &direct_pkg,
            "com.unbound.inputsystem",
            "1.14.0",
            "com.unity.inputsystem",
            ">=1.0.0 <2.0.0",
        );

        // Parent container directory holding multiple sibling package directories.
        let container = root.join("unbound-packages");
        write_pkg(
            &container.join("com.unbound.ugui"),
            "com.unbound.ugui",
            "2.0.0",
            "com.unity.ugui",
            ">=2.0.0 <3.0.0",
        );
        write_pkg(
            &container.join("com.unbound.timeline"),
            "com.unbound.timeline",
            "1.8.7",
            "com.unity.timeline",
            ">=1.0.0 <2.0.0",
        );

        // Direct native/helper `com.unbound.*` package without `unbound-compat.json`.
        let direct_native_pkg = root
            .join("fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210")
            .join("package");
        std::fs::create_dir_all(&direct_native_pkg).unwrap();
        std::fs::write(
            direct_native_pkg.join("package.json"),
            r#"{"name":"com.unbound.helper","version":"1.2.0"}"#,
        )
        .unwrap();

        // Container directory that happens to hold a stray non-Unbound `package.json`
        // (even alongside an `unbound-compat.json`) must still scan its child directories.
        let stray_container = root.join("stray-container");
        std::fs::create_dir_all(&stray_container).unwrap();
        std::fs::write(
            stray_container.join("package.json"),
            r#"{"name":"workspace-root","version":"0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            stray_container.join("unbound-compat.json"),
            r#"{"schemaVersion":1,"replaces":"","compatVersion":"0.0.0","supportedVersions":"*"}"#,
        )
        .unwrap();
        write_pkg(
            &stray_container.join("com.unbound.mathematics"),
            "com.unbound.mathematics",
            "1.3.2",
            "com.unity.mathematics",
            ">=1.0.0 <2.0.0",
        );

        // Direct `<sha256>/package` alone under `exact = false`.
        let direct_only = UnboundPackageIndex::scan_roots(std::slice::from_ref(&direct_pkg), false);
        let input = direct_only
            .find_replacement("com.unity.inputsystem", "1.14.2")
            .unwrap();
        assert_eq!(input.name, "com.unbound.inputsystem");
        assert_eq!(input.root, direct_pkg);

        // Mixed direct packages (with and without `unbound-compat.json`) + parent containers under `exact = false`.
        let mixed = UnboundPackageIndex::scan_roots(
            &[
                direct_pkg.clone(),
                direct_native_pkg.clone(),
                container.clone(),
                stray_container,
            ],
            false,
        );
        assert_eq!(
            mixed
                .find_replacement("com.unity.inputsystem", "1.14.2")
                .unwrap()
                .root,
            direct_pkg
        );
        assert_eq!(
            mixed
                .select_direct("com.unbound.helper", &["1.0.0"])
                .unwrap()
                .root,
            direct_native_pkg
        );
        assert_eq!(
            mixed
                .find_replacement("com.unity.ugui", "2.0.0")
                .unwrap()
                .root,
            container.join("com.unbound.ugui")
        );
        assert_eq!(
            mixed
                .find_replacement("com.unity.timeline", "1.8.7")
                .unwrap()
                .root,
            container.join("com.unbound.timeline")
        );
        assert_eq!(
            mixed
                .find_replacement("com.unity.mathematics", "1.3.2")
                .unwrap()
                .name,
            "com.unbound.mathematics"
        );

        std::fs::remove_dir_all(&root).unwrap();
    }
}
