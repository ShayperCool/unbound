use super::policy::PACKAGE_UPGRADE_NOTICE_DISMISSED_FILE;
use crate::semver;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageSource {
    Embedded,
    Local,
    BuiltIn,
    Registry,
    Git,
    /// A `file:<path>.tgz` dependency, unpacked into the store.
    LocalTarball,
    /// A clean-room `com.unbound.*` package resolved from an Unbound package store.
    /// Immutable, like `Registry` and `BuiltIn`.
    Unbound,
}

impl PackageSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Embedded => "embedded",
            Self::Local => "local",
            Self::BuiltIn => "builtin",
            Self::Registry => "registry",
            Self::Git => "git",
            Self::LocalTarball => "local-tarball",
            Self::Unbound => "unbound",
        }
    }
}

/// Clean-room replacement descriptor (`unbound-compat.json`) stored in a `com.unbound.*` package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnboundCompat {
    pub schema_version: u32,
    pub replaces: String,
    #[serde(default)]
    pub compat_version: String,
    #[serde(default)]
    pub supported_versions: String,
    #[serde(default)]
    pub virtual_path_alias: bool,
    #[serde(default)]
    pub asmdef_guid_map: BTreeMap<String, String>,
    #[serde(default)]
    pub guid_map: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub source: PackageSource,
    pub root: PathBuf,
    /// Its test assemblies build: listed in the manifest's `testables`, or embedded.
    pub testable: bool,
    /// Original `com.unity.*` package name when transparently replaced by `com.unbound.*`.
    pub replaces: Option<String>,
    /// Version of the original `com.unity.*` package requested by the project manifest/lock.
    pub replaced_requested_version: Option<String>,
    /// Effective Unity-compatible version reported to `versionDefines` under `replaces`.
    pub compat_version: Option<String>,
    /// Parsed `unbound-compat.json` descriptor when `source == PackageSource::Unbound`.
    pub compat: Option<UnboundCompat>,
}

impl Package {
    /// Effective version reported under `replaces` for `versionDefines`.
    pub fn compat_version_or_version(&self) -> &str {
        self.compat_version
            .as_deref()
            .filter(|v| !v.is_empty())
            .unwrap_or(&self.version)
    }

    /// Original `com.unity.*` package name this package represents: `self.replaces` when resolved
    /// as a transparent replacement, or non-empty `compat.replaces` when resolved as a direct
    /// `com.unbound.*` dependency (excluding self-references).
    pub fn effective_replaces(&self) -> Option<&str> {
        self.replaces
            .as_deref()
            .filter(|r| !r.is_empty() && !r.eq_ignore_ascii_case(&self.name))
            .or_else(|| {
                self.compat
                    .as_ref()
                    .map(|compat| compat.replaces.as_str())
                    .filter(|r| !r.is_empty() && !r.eq_ignore_ascii_case(&self.name))
            })
    }

    /// Target `com.unity.*` package name for `Packages/<alias>/...` virtual path aliasing when
    /// `compat.virtual_path_alias == true` and an effective replacement name is declared.
    ///
    /// Prefer [`Self::virtual_alias_in`] or [`virtual_package_aliases`] when the full resolved
    /// package slice is available so a direct `com.unbound.*` dependency never shadows an actual
    /// resolved package with that name.
    pub fn virtual_alias_name(&self) -> Option<&str> {
        let compat = self.compat.as_ref()?;
        if !compat.virtual_path_alias {
            return None;
        }
        self.effective_replaces()
    }

    /// Returns this package's `Packages/<alias>/...` virtual alias target when
    /// `compat.virtual_path_alias == true` and no package in `packages` already owns that exact
    /// package name (case-insensitive).
    pub fn virtual_alias_in(&self, packages: &[Package]) -> Option<&str> {
        let alias = self.virtual_alias_name()?;
        if packages
            .iter()
            .any(|other| other.name.eq_ignore_ascii_case(alias))
        {
            return None;
        }
        Some(alias)
    }

    /// Whether `Packages/<alias>/...` should alias to this package's root.
    pub fn virtual_path_alias(&self) -> bool {
        self.virtual_alias_name().is_some()
    }

    /// Whether this package is `name` directly or represents `name` via `replaces` / `compat.replaces`.
    pub fn matches_name(&self, name: &str) -> bool {
        self.name == name || self.effective_replaces() == Some(name)
    }

    /// Resolves the package owning `Packages/<pkg_name>/...`: matches an exact package `name`
    /// first (case-insensitive), then falls back to virtual path aliases (preferring explicit
    /// `replaces` over direct `com.unbound.*` packages, with zero allocations).
    pub fn find_for_virtual_path<'a>(
        packages: &'a [Package],
        pkg_name: &str,
    ) -> Option<&'a Package> {
        if let Some(exact) = packages
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(pkg_name))
        {
            return Some(exact);
        }
        for only_explicit_replaces in [true, false] {
            if let Some(pkg) = packages.iter().find(|p| {
                p.replaces.is_some() == only_explicit_replaces
                    && p.virtual_alias_name()
                        .is_some_and(|alias| alias.eq_ignore_ascii_case(pkg_name))
            }) {
                return Some(pkg);
            }
        }
        None
    }
}

fn collect_package_aliases<'a>(
    packages: &'a [Package],
    extract: impl Fn(&'a Package) -> Option<&'a str>,
) -> Vec<(&'a str, &'a Package)> {
    let mut seen: HashSet<String> = packages
        .iter()
        .map(|p| p.name.to_ascii_lowercase())
        .collect();
    let mut out = Vec::new();
    for only_explicit_replaces in [true, false] {
        for pkg in packages {
            if pkg.replaces.is_some() != only_explicit_replaces {
                continue;
            }
            if let Some(alias) = extract(pkg)
                && seen.insert(alias.to_ascii_lowercase())
            {
                out.push((alias, pkg));
            }
        }
    }
    out
}

/// Returns deduplicated `(unity_name, package)` pairs for every resolved package that represents
/// a `com.unity.*` package (via `replaces` or `compat.replaces`), excluding names already owned
/// by an actual package in `packages` (case-insensitive).
///
/// Packages with an explicit `replaces` take precedence over direct `com.unbound.*` packages.
pub fn effective_package_replaces(packages: &[Package]) -> Vec<(&str, &Package)> {
    collect_package_aliases(packages, Package::effective_replaces)
}

/// Returns deduplicated `(alias_name, package)` pairs for every resolved package that provides a
/// `Packages/<alias_name>/...` virtual path alias (`compat.virtual_path_alias == true`), excluding
/// names already owned by an actual package in `packages` (case-insensitive).
///
/// Packages with an explicit `replaces` take precedence over direct `com.unbound.*` packages.
pub fn virtual_package_aliases(packages: &[Package]) -> Vec<(&str, &Package)> {
    collect_package_aliases(packages, Package::virtual_alias_name)
}

/// A non-module `com.unity.*` package that required `PackageProvider::Unbound` (globally or via
/// `--package-override`) and had no compatible `com.unbound.*` replacement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreplacedUnityPackage {
    pub name: String,
    pub requested_version: String,
    pub requested_major_minor: String,
    pub reason: String,
    pub explicit_override: bool,
    /// Optional local Unity package root found on disk, used only for read-only diagnostics
    /// (such as classifying runtime vs editor-only packages in `unbound doctor` and build gates).
    pub inspected_unity_root: Option<PathBuf>,
}

/// Informational record of a `com.unity.*` package declared in `Packages/manifest.json`
/// that resolved to a newer compatible `com.unbound.*` version without modifying the manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageVersionUpgrade {
    pub package_id: String,
    pub requested_version: String,
    pub resolved_package_id: String,
    pub resolved_version: String,
}

/// Computes sorted `PackageVersionUpgrade` entries whenever a resolved `com.unbound.*` package
/// replaces a `com.unity.*` entry from `Packages/manifest.json` with a strictly newer semver
/// version. Exact version matches, downgrades, and non-semver specifiers (`file:`, git URLs) are
/// excluded. Purely informational; never mutates `Packages/manifest.json`.
pub fn compute_package_version_upgrades(
    manifest_dependencies: &BTreeMap<String, String>,
    packages: &[Package],
) -> Vec<PackageVersionUpgrade> {
    let mut upgrades = Vec::new();
    for pkg in packages {
        if pkg.source != PackageSource::Unbound {
            continue;
        }
        let Some(unity_id) = pkg.replaces.as_deref() else {
            continue;
        };
        if !unity_id.starts_with("com.unity.") {
            continue;
        }
        let Some(requested_raw) = manifest_dependencies.get(unity_id) else {
            continue;
        };
        let Some(requested_ver) = semver::Version::parse(requested_raw) else {
            continue;
        };
        let resolved_str = pkg.compat_version_or_version();
        let Some(resolved_ver) = semver::Version::parse(resolved_str) else {
            continue;
        };
        if resolved_ver.major() == requested_ver.major() && resolved_ver > requested_ver {
            upgrades.push(PackageVersionUpgrade {
                package_id: unity_id.to_string(),
                requested_version: requested_raw.clone(),
                resolved_package_id: pkg.name.clone(),
                resolved_version: resolved_str.to_string(),
            });
        }
    }
    upgrades.sort_by(|a, b| {
        (&a.package_id, &a.resolved_package_id).cmp(&(&b.package_id, &b.resolved_package_id))
    });
    upgrades.dedup();
    upgrades
}

/// Formats ONE concise structured info log line summarizing resolved minor/patch `com.unbound.*`
/// upgrades while clarifying that `Packages/manifest.json` is untouched.
pub fn format_package_version_upgrades_log(upgrades: &[PackageVersionUpgrade]) -> Option<String> {
    if upgrades.is_empty() {
        return None;
    }
    let items: Vec<String> = upgrades
        .iter()
        .map(|u| {
            format!(
                "{} {} -> {} {}",
                u.package_id, u.requested_version, u.resolved_package_id, u.resolved_version
            )
        })
        .collect();
    Some(format!(
        "Resolved {} newer compatible Unbound package{}: {} (Packages/manifest.json untouched; backward-compatible within the major version)",
        upgrades.len(),
        if upgrades.len() == 1 { "" } else { "s" },
        items.join(", ")
    ))
}

/// Returns `true` if the user previously clicked "Don't show again for this project" for the
/// package version upgrade notice. Stored strictly under `unbound_dir` (never inside `Assets/`,
/// `Packages/`, or `ProjectSettings/`).
pub fn is_package_upgrade_notice_dismissed(unbound_dir: &Path) -> bool {
    unbound_dir
        .join(PACKAGE_UPGRADE_NOTICE_DISMISSED_FILE)
        .is_file()
}

/// Persists the per-project "Don't show again for this project" dismissal marker inside
/// `unbound_dir` (never writing into `Assets/`, `Packages/`, or `ProjectSettings/`).
pub fn dismiss_package_upgrade_notice(unbound_dir: &Path) -> Result<()> {
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    std::fs::create_dir_all(unbound_dir)
        .with_context(|| format!("creating {}", unbound_dir.display()))?;
    let target = unbound_dir.join(PACKAGE_UPGRADE_NOTICE_DISMISSED_FILE);
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = unbound_dir.join(format!(
        ".{PACKAGE_UPGRADE_NOTICE_DISMISSED_FILE}.{}.{seq}.tmp",
        std::process::id()
    ));
    std::fs::write(&tmp, b"dismissed\n").with_context(|| format!("writing {}", tmp.display()))?;
    if let Err(err) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("persisting {}", target.display()));
    }
    Ok(())
}

#[derive(Debug, Default)]
pub struct Resolution {
    pub packages: Vec<Package>,
    /// Packages the lock names that no source has: `(name, version, source)`.
    pub missing: Vec<(String, String, String)>,
    /// Registry packages taken at another version than asked for (a cached one, offline or when
    /// the download failed): `(name, asked for)`.
    pub inexact: Vec<(String, String)>,
    /// Non-module `com.unity.*` packages that required `unbound` provider and lacked a compatible
    /// `com.unbound.*` replacement (sorted by name).
    pub unreplaced_unity: Vec<UnreplacedUnityPackage>,
    /// Informational list of `Packages/manifest.json` `com.unity.*` entries that resolved to a
    /// strictly newer compatible `com.unbound.*` version without modifying `manifest.json`.
    pub package_version_upgrades: Vec<PackageVersionUpgrade>,
    /// Aliased `com.unity.*` packages folded into another replaced package (for example Unity 6
    /// `com.unity.textmeshpro` folded into `com.unity.ugui` -> `com.unbound.ugui@2.0`), mapped
    /// to their effective Unity package version so `.asmdef` `versionDefines` keep working without
    /// duplicating assemblies.
    pub replaced_package_aliases: BTreeMap<String, String>,
    pub feature_lock: FeatureLock,
}

impl Resolution {
    /// Virtual `Packages/<alias>/...` mappings for this resolution, respecting collisions with
    /// actual resolved packages.
    pub fn virtual_package_aliases(&self) -> Vec<(&str, &Package)> {
        virtual_package_aliases(&self.packages)
    }
}

/// Formats a clear diagnostic error for unreplaced `com.unity.*` packages.
pub fn format_unreplaced_unity_error(unreplaced: &[UnreplacedUnityPackage]) -> String {
    let mut sorted: Vec<&UnreplacedUnityPackage> = unreplaced.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    let mut out = format!(
        "strict unbound package provider failed: {} com.unity.* package(s) lack a compatible com.unbound.* replacement:",
        sorted.len()
    );
    for entry in sorted {
        let override_tag = if entry.explicit_override {
            " [explicit override]"
        } else {
            ""
        };
        out.push_str(&format!(
            "\n  - {} (requested {}, major.minor {}){}: {}",
            entry.name,
            entry.requested_version,
            entry.requested_major_minor,
            override_tag,
            entry.reason
        ));
    }
    out
}

/// Extracts `major.minor` from a version string, or returns the raw string if not parseable.
pub fn major_minor_of(version: &str) -> String {
    semver::Version::parse(version)
        .map(|v| v.major_minor_string())
        .unwrap_or_else(|| version.to_string())
}

/// Requirements selected while resolving built-in features for a fresh lock.
#[derive(Debug, Clone, Default)]
pub struct FeatureLock {
    pub(super) recommendations: BTreeMap<String, String>,
    pub(super) displaced: BTreeMap<String, Vec<String>>,
}
