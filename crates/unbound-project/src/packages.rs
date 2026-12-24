//! Package resolution without the Editor: `Packages/manifest.json` and `packages-lock.json` name the
//! packages; their contents come from the project (embedded, local), the Unity installation
//! (built-in), or a package cache (registry and git packages). A registry package no cache has is
//! unpacked from the tarball the installation ships (`Resources/PackageManager/Editor`) into the
//! Unbound package store, as the Editor does, else downloaded from its registry (with the user's
//! credentials: [`crate::upm_config`]); a local tarball is unpacked into the store, and a git
//! package no cache has is fetched into it ([`crate::git_packages`]). Without a lock file, the
//! packages' own dependencies are followed (the highest version asked for wins, and where the
//! release's rules say so no version below the Editor's own minimum for the package:
//! [`PackageResolutionRules`]).
pub mod hub;
mod role;

pub use role::{
    PackageBuildRole, classify_active_package_role, classify_package_role,
    classify_unreplaced_unity_package, format_skipped_non_player_packages_log,
    is_well_known_non_player_unity_package,
};

use crate::install::UnityInstall;
use crate::semver;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
};
use unbound_compat::{PackageResolutionRules, UnityVersion};

/// Environment variable for the global package provider (`unity` | `hybrid` | `unbound`).
pub const ENV_PACKAGE_PROVIDER: &str = "UNBOUND_PACKAGE_PROVIDER";
/// Environment variable for per-package provider overrides (`PKG=PROVIDER,...`).
pub const ENV_PACKAGE_OVERRIDES: &str = "UNBOUND_PACKAGE_OVERRIDES";
/// Environment variable for extra `com.unbound.*` package directories (`:` / `;` separated).
pub const ENV_UNBOUND_PACKAGES: &str = "UNBOUND_UNBOUND_PACKAGES";
/// Optional per-project package provider configuration file under `unbound_dir(&project)`.
pub const PROJECT_PROVIDER_CONFIG: &str = "package-provider.toml";
/// Per-project marker file stored inside `unbound_dir(&project)` when the user dismisses the
/// package version upgrade notice ("Don't show again for this project").
pub const PACKAGE_UPGRADE_NOTICE_DISMISSED_FILE: &str = "package-upgrade-notice-dismissed";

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

/// Strategy for resolving non-module `com.unity.*` package dependencies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PackageProvider {
    /// Resolve `com.unity.*` from Unity's built-ins, caches, or registry (default).
    #[default]
    Unity,
    /// Resolve non-module `com.unity.*` to a compatible `com.unbound.*` package when available;
    /// fall back to Unity otherwise.
    Hybrid,
    /// Strict mode: every non-module `com.unity.*` package must resolve to a compatible
    /// `com.unbound.*` replacement; missing or incompatible replacements fail loudly.
    Unbound,
}

impl PackageProvider {
    pub fn parse(text: &str) -> Result<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "unity" => Ok(Self::Unity),
            "hybrid" => Ok(Self::Hybrid),
            "unbound" => Ok(Self::Unbound),
            other => anyhow::bail!(
                "invalid package provider '{other}': expected 'unity', 'hybrid', or 'unbound'"
            ),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unity => "unity",
            Self::Hybrid => "hybrid",
            Self::Unbound => "unbound",
        }
    }
}

impl std::fmt::Display for PackageProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Deserialized `<unbound_dir>/package-provider.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectProviderConfig {
    #[serde(default)]
    pub provider: Option<PackageProvider>,
    #[serde(default)]
    pub overrides: BTreeMap<String, PackageProvider>,
}

/// Active package-provider configuration for resolving a project's packages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackagePolicy {
    pub provider: PackageProvider,
    pub overrides: BTreeMap<String, PackageProvider>,
    pub unbound_package_dirs: Vec<PathBuf>,
}

impl PackagePolicy {
    /// Parses a single `PKG=PROVIDER` override entry.
    pub fn parse_override(spec: &str) -> Result<(String, PackageProvider)> {
        let Some((pkg, provider)) = spec.split_once('=') else {
            anyhow::bail!(
                "invalid package override '{spec}': expected '<PKG>=<unity|hybrid|unbound>'"
            );
        };
        let pkg = pkg.trim();
        if pkg.is_empty() {
            anyhow::bail!("invalid package override '{spec}': package name is empty");
        }
        let provider = PackageProvider::parse(provider)?;
        Ok((pkg.to_string(), provider))
    }

    /// Parses comma-separated `PKG=PROVIDER` overrides (later entries override earlier ones).
    pub fn parse_overrides_list(raw: &str) -> Result<BTreeMap<String, PackageProvider>> {
        let mut map = BTreeMap::new();
        for item in raw.split(',') {
            let trimmed = item.trim();
            if trimmed.is_empty() {
                continue;
            }
            let (pkg, provider) = Self::parse_override(trimmed)?;
            map.insert(pkg, provider);
        }
        Ok(map)
    }

    /// Formats an overrides map as a comma-separated `PKG=PROVIDER` string.
    pub fn format_overrides_list(overrides: &BTreeMap<String, PackageProvider>) -> String {
        overrides
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(",")
    }

    /// Default search locations for `com.unbound.*` stores appended after explicit dirs:
    /// 1. `<cache_root>/unbound-packages`
    /// 2. `<binary_dir>/unbound-packages` (when present)
    pub fn default_unbound_package_dirs() -> Vec<PathBuf> {
        let mut dirs = vec![crate::cache_root().join("unbound-packages")];
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            let bundled = dir.join("unbound-packages");
            if bundled.is_dir() && !dirs.contains(&bundled) {
                dirs.push(bundled);
            }
        }
        dirs
    }

    /// Reads optional `<unbound_dir>/package-provider.toml`.
    pub fn load_project_config(unbound_dir: &Path) -> Result<ProjectProviderConfig> {
        let path = unbound_dir.join(PROJECT_PROVIDER_CONFIG);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(ProjectProviderConfig::default());
            }
            Err(err) => {
                return Err(err).with_context(|| format!("reading {}", path.display()));
            }
        };
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }

    /// Builds a `PackagePolicy` from explicit layers with the exact precedence (highest wins):
    /// 1. CLI `--package-override`
    /// 2. Env `UNBOUND_PACKAGE_OVERRIDES`
    /// 3. Per-project `package-provider.toml` `[overrides]`
    /// 4. CLI `--package-provider`
    /// 5. Env `UNBOUND_PACKAGE_PROVIDER`
    /// 6. Per-project `package-provider.toml` `provider`
    /// 7. Default (`unity`)
    #[allow(clippy::too_many_arguments)]
    pub fn from_layers(
        cli_provider: Option<PackageProvider>,
        cli_overrides: &[(String, PackageProvider)],
        cli_unbound_dirs: &[PathBuf],
        env_provider: Option<&str>,
        env_overrides: Option<&str>,
        env_unbound_dirs: &[PathBuf],
        project_config: &ProjectProviderConfig,
        default_dirs: &[PathBuf],
    ) -> Result<Self> {
        let parsed_env_provider = match env_provider.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => Some(PackageProvider::parse(raw)?),
            None => None,
        };
        let provider = cli_provider
            .or(parsed_env_provider)
            .or(project_config.provider)
            .unwrap_or(PackageProvider::Unity);

        let mut overrides = project_config.overrides.clone();
        if let Some(raw) = env_overrides.filter(|s| !s.trim().is_empty()) {
            overrides.extend(Self::parse_overrides_list(raw)?);
        }
        for (pkg, prov) in cli_overrides {
            overrides.insert(pkg.clone(), *prov);
        }

        let mut unbound_package_dirs = Vec::new();
        for dir in cli_unbound_dirs
            .iter()
            .chain(env_unbound_dirs.iter())
            .chain(default_dirs.iter())
        {
            if !dir.as_os_str().is_empty() && !unbound_package_dirs.contains(dir) {
                unbound_package_dirs.push(dir.clone());
            }
        }

        Ok(Self {
            provider,
            overrides,
            unbound_package_dirs,
        })
    }

    /// Resolves the effective policy for a project from environment variables (including CLI flags
    /// forwarded by `unbound`), `<unbound_dir>/package-provider.toml`, and default store locations.
    pub fn resolve_for_project(unbound_dir: &Path) -> Result<Self> {
        if let Some(policy) = hub::policy() {
            return Ok(policy);
        }
        let project_config = Self::load_project_config(unbound_dir)?;
        let env_provider = std::env::var(ENV_PACKAGE_PROVIDER).ok();
        let env_overrides = std::env::var(ENV_PACKAGE_OVERRIDES).ok();
        let env_unbound_dirs: Vec<PathBuf> = std::env::var_os(ENV_UNBOUND_PACKAGES)
            .map(|list| {
                std::env::split_paths(&list)
                    .filter(|d| !d.as_os_str().is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let default_dirs = Self::default_unbound_package_dirs();
        Self::from_layers(
            None,
            &[],
            &[],
            env_provider.as_deref(),
            env_overrides.as_deref(),
            &env_unbound_dirs,
            &project_config,
            &default_dirs,
        )
    }

    /// Effective provider for `package_name` (override wins over global provider).
    pub fn effective_provider(&self, package_name: &str) -> PackageProvider {
        self.overrides
            .get(package_name)
            .copied()
            .unwrap_or(self.provider)
    }

    /// Whether any non-default provider switching is configured.
    pub fn is_active(&self) -> bool {
        self.provider != PackageProvider::Unity
            || self
                .overrides
                .values()
                .any(|&p| p != PackageProvider::Unity)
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

/// Whether `name` is a built-in engine module toggle (`com.unity.modules.*`).
/// Built-in engine modules are not replaceable UPM packages and are never flagged in strict
/// `unbound` provider mode.
pub fn is_builtin_engine_module(name: &str) -> bool {
    name.starts_with("com.unity.modules.")
}

/// Whether `name` is a non-module `com.unity.*` package subject to provider switching.
pub fn is_replaceable_unity_package(name: &str) -> bool {
    name.starts_with("com.unity.") && !is_builtin_engine_module(name)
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

    /// Whether `Packages/<replaces>/...` should alias to this package's root.
    pub fn virtual_path_alias(&self) -> bool {
        self.replaces.is_some()
            && self
                .compat
                .as_ref()
                .is_some_and(|compat| compat.virtual_path_alias)
    }

    /// Whether this package is `name` directly or transparently replaces `name`.
    pub fn matches_name(&self, name: &str) -> bool {
        self.name == name || self.replaces.as_deref() == Some(name)
    }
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
    recommendations: BTreeMap<String, String>,
    displaced: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
struct Lock {
    dependencies: BTreeMap<String, LockEntry>,
}

#[derive(Deserialize)]
struct LockEntry {
    version: String,
    source: String,
    #[serde(default)]
    hash: Option<String>,
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(default)]
    dependencies: BTreeMap<String, String>,
    #[serde(default)]
    testables: Vec<String>,
    #[serde(default, rename = "scopedRegistries")]
    scoped_registries: Vec<ScopedRegistry>,
}

#[derive(Deserialize)]
struct ScopedRegistry {
    url: String,
    #[serde(default)]
    scopes: Vec<String>,
}

/// Unity's package registry, for packages no scoped registry claims.
const UNITY_REGISTRY: &str = "https://packages.unity.com";

impl Manifest {
    /// The registry `name` comes from: the scoped registry with the longest matching scope, else
    /// Unity's.
    fn registry_for(&self, name: &str) -> &str {
        self.scoped_registries
            .iter()
            .flat_map(|r| r.scopes.iter().map(move |scope| (scope, r.url.as_str())))
            .filter(|(scope, _)| {
                name == scope.as_str()
                    || name
                        .strip_prefix(scope.as_str())
                        .is_some_and(|rest| rest.starts_with('.'))
            })
            .max_by_key(|(scope, _)| scope.len())
            .map_or(UNITY_REGISTRY, |(_, url)| url)
    }
}

#[derive(Deserialize)]
struct PackageJson {
    name: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    dependencies: BTreeMap<String, String>,
}

/// A JSON object's members in the order its text lists them (serde_json's maps sort them).
struct Ordered(Vec<(String, String)>);

impl<'de> Deserialize<'de> for Ordered {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Members;
        impl<'de> serde::de::Visitor<'de> for Members {
            type Value = Ordered;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object of strings")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Ordered, A::Error> {
                let mut members = Vec::new();
                while let Some(member) = map.next_entry::<String, String>()? {
                    members.push(member);
                }
                Ok(Ordered(members))
            }
        }
        deserializer.deserialize_map(Members)
    }
}

/// What a package's `package.json` asks for, in its own order.
fn package_dependencies(root: &Path) -> Vec<(String, String)> {
    #[derive(Deserialize)]
    struct Dependencies {
        #[serde(default)]
        dependencies: Option<Ordered>,
    }
    read_package_bytes(root)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Dependencies>(&bytes).ok())
        .and_then(|json| json.dependencies)
        .map_or_else(Vec::new, |ordered| ordered.0)
}

/// The `Packages/packages-lock.json` the Package Manager writes for the project's `packages`:
/// each package by name (the engine's modules last), with its version (an embedded package's folder as `file:<folder>`, a
/// local one's manifest path), its depth from the manifest, its source and its `package.json`'s
/// dependencies in that file's order, and a registry package's registry; two-space JSON with LF
/// endings (matches the Unity 6000.0.71f1 Editor, tests/projects/projectwrites
/// `exit.Packages/packages-lock.json`, and the locks the Editor wrote in tests/projects). A
/// project with a Git or local tarball package gets none: the lock records what was fetched (a
/// commit, a hash), which Unbound does not know when there was no lock.
pub fn lock_text(
    project: &Path,
    packages: &[Package],
    features: &FeatureLock,
) -> Result<Option<String>> {
    let manifest: Manifest = serde_json::from_slice(
        &std::fs::read(project.join("Packages/manifest.json")).context("Packages/manifest.json")?,
    )?;
    if packages.iter().any(|p| {
        matches!(
            p.source,
            PackageSource::Git | PackageSource::LocalTarball | PackageSource::Unbound
        )
    }) {
        return Ok(None);
    }
    let by_name: BTreeMap<&str, &Package> = packages.iter().map(|p| (p.name.as_str(), p)).collect();
    let feature_members: BTreeMap<&str, BTreeSet<String>> = packages
        .iter()
        .filter(|package| package.source == PackageSource::BuiltIn)
        .filter_map(|package| {
            let members: BTreeSet<_> = feature_default_members(&package.root).collect();
            (!members.is_empty()).then_some((package.name.as_str(), members))
        })
        .collect();
    for (feature, members) in &feature_members {
        if let Some(member) = members
            .iter()
            .find(|member| !features.recommendations.contains_key(member.as_str()))
        {
            anyhow::bail!(
                "built-in feature {feature} has an unresolved default dependency {member}"
            );
        }
    }
    // The manifest dependencies and embedded packages start at depth zero. A feature
    // supplies the depth of a displaced pin's replacement. Unchanged requirements shared
    // by the pin and the replacement still come from the manifest at depth one.
    let mut depth: BTreeMap<&str, usize> = BTreeMap::new();
    let mut level: Vec<&str> = manifest
        .dependencies
        .keys()
        .map(String::as_str)
        .filter(|name| by_name.contains_key(name) && !features.displaced.contains_key(*name))
        .chain(
            packages
                .iter()
                .filter(|p| p.source == PackageSource::Embedded)
                .map(|p| p.name.as_str()),
        )
        .collect();
    let mut d = 0;
    while !level.is_empty() {
        let mut next = Vec::new();
        for name in level {
            if depth.contains_key(name) {
                continue;
            }
            depth.insert(name, d);
            for (dependency, _) in package_dependencies(&by_name[name].root) {
                if let Some((key, _)) = by_name.get_key_value(dependency.as_str()) {
                    next.push(*key);
                }
            }
        }
        if d == 0 {
            for dependency in features.displaced.values().flatten() {
                if let Some((key, _)) = by_name.get_key_value(dependency.as_str()) {
                    next.push(*key);
                }
            }
        }
        level = next;
        d += 1;
    }
    // A lock without a resolved package would hold the project to less than it uses.
    if let Some(name) = by_name.keys().find(|name| !depth.contains_key(*name)) {
        anyhow::bail!("{name} is not reached from the manifest or an embedded package");
    }
    let quote = |s: &str| serde_json::to_string(s).expect("a string");
    let mut out = String::from("{\n  \"dependencies\": {");
    let mut first = true;
    // By name, the engine's module packages after all others.
    let mut order: Vec<(&&str, &&Package)> = by_name.iter().collect();
    order.sort_by_key(|(name, _)| (name.starts_with("com.unity.modules."), **name));
    for (name, package) in order {
        let depth = depth[name];
        let (version, source) = match package.source {
            PackageSource::Embedded => (
                format!(
                    "file:{}",
                    package
                        .root
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                ),
                "embedded",
            ),
            PackageSource::Local => (
                manifest
                    .dependencies
                    .get(*name)
                    .cloned()
                    .unwrap_or_else(|| package.version.clone()),
                "local",
            ),
            PackageSource::BuiltIn => (package.version.clone(), "builtin"),
            _ => (package.version.clone(), "registry"),
        };
        out.push_str(if first { "\n" } else { ",\n" });
        first = false;
        out.push_str(&format!(
            "    {}: {{\n      \"version\": {},\n      \"depth\": {depth},\n      \"source\": {},\n      \"dependencies\": {{",
            quote(name),
            quote(&version),
            quote(source)
        ));
        let dependencies = package_dependencies(&package.root);
        for (i, (dependency, wanted)) in dependencies.iter().enumerate() {
            out.push_str(if i == 0 { "\n" } else { ",\n" });
            let selected = feature_members
                .get(name)
                .filter(|members| members.contains(dependency))
                .and_then(|_| features.recommendations.get(dependency.as_str()));
            let version = selected.map_or(wanted.as_str(), String::as_str);
            out.push_str(&format!(
                "        {}: {}",
                quote(dependency),
                quote(version)
            ));
        }
        out.push_str(if dependencies.is_empty() {
            "}"
        } else {
            "\n      }"
        });
        if source == "registry" {
            out.push_str(&format!(
                ",\n      \"url\": {}",
                quote(manifest.registry_for(name))
            ));
        }
        out.push_str("\n    }");
    }
    out.push_str("\n  }\n}\n");
    Ok(Some(out))
}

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
    pinned: bool,
    dir_idx: usize,
    name: String,
    version: String,
    pkg_ver: Option<semver::Version>,
    root: PathBuf,
    compat: Option<UnboundCompat>,
    compat_version: String,
    compat_ver: Option<semver::Version>,
}

/// Index over `com.unbound.*` package directories (`--unbound-packages`, cache, bundled).
pub struct UnboundPackageIndex {
    by_replaces: HashMap<String, Vec<IndexedUnboundPackage>>,
    by_name: HashMap<String, Vec<IndexedUnboundPackage>>,
}

impl UnboundPackageIndex {
    pub fn scan(dirs: &[PathBuf]) -> Self {
        Self::scan_roots(dirs, hub::grants().is_some())
    }

    fn scan_roots(dirs: &[PathBuf], exact: bool) -> Self {
        let mut by_replaces: HashMap<String, Vec<IndexedUnboundPackage>> = HashMap::new();
        let mut by_name: HashMap<String, Vec<IndexedUnboundPackage>> = HashMap::new();
        for (dir_idx, dir) in dirs.iter().enumerate() {
            let mut roots = if exact {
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
    fn replaced_unity_name(&self, unbound_name: &str) -> Option<&str> {
        self.by_name.get(unbound_name)?.iter().find_map(|cand| {
            cand.compat
                .as_ref()
                .map(|c| c.replaces.as_str())
                .filter(|r| !r.is_empty())
        })
    }

    /// A saved compatible choice wins even if the exact version has since been published.
    fn select_direct(&self, name: &str, requirements: &[&str]) -> Option<&IndexedUnboundPackage> {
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
    fn check_direct(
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

pub fn resolve(
    project: &Path,
    install: &UnityInstall,
    rules: PackageResolutionRules,
) -> Result<Resolution> {
    resolve_with_policy(project, install, rules, &PackagePolicy::default())
}

pub fn resolve_with_policy(
    project: &Path,
    install: &UnityInstall,
    rules: PackageResolutionRules,
    policy: &PackagePolicy,
) -> Result<Resolution> {
    resolve_inner(project, install, rules, policy, None, hub::grants())
}

fn resolve_inner(
    project: &Path,
    install: &UnityInstall,
    rules: PackageResolutionRules,
    policy: &PackagePolicy,
    planning: Option<&hub::Planning<'_>>,
    grants: Option<&BTreeSet<String>>,
) -> Result<Resolution> {
    let packages_dir = project.join("Packages");
    let manifest: Manifest = serde_json::from_slice(
        &std::fs::read(packages_dir.join("manifest.json")).context("Packages/manifest.json")?,
    )?;
    let lock: Option<Lock> = std::fs::read(packages_dir.join("packages-lock.json"))
        .ok()
        .map(|bytes| serde_json::from_slice(&bytes))
        .transpose()
        .context("Packages/packages-lock.json")?;

    // Every package the lock knows, else the manifest's direct dependencies.
    let has_lock = lock.is_some();
    let mut wanted: BTreeMap<String, (String, String, Option<String>)> = BTreeMap::new();
    match lock {
        Some(lock) => {
            for (name, entry) in lock.dependencies {
                wanted.insert(name, (entry.version, entry.source, entry.hash));
            }
        }
        None => {
            for (name, version) in &manifest.dependencies {
                let source = if version.starts_with("file:") && is_tarball(version) {
                    "local-tarball"
                } else if version.starts_with("file:") {
                    "local"
                } else if version.contains(".git")
                    || version.starts_with("git")
                    || version.starts_with("https://")
                    || version.starts_with("http://")
                    || version.starts_with("ssh://")
                {
                    "git"
                } else if name.starts_with("com.unity.modules.")
                    || install
                        .builtin_packages_dir()
                        .join(name)
                        .join("package.json")
                        .exists()
                {
                    "builtin"
                } else {
                    "registry"
                };
                wanted.insert(name.clone(), (version.clone(), source.into(), None));
            }
        }
    }
    // Embedded packages: any folder of `Packages/` with a package.json wins over the lock.
    let mut embedded_roots: HashMap<String, PathBuf> = HashMap::new();
    for entry in std::fs::read_dir(&packages_dir)?.flatten() {
        let root = entry.path();
        if let Some(json) = read_package_json(&root) {
            embedded_roots.entry(json.name.clone()).or_insert(root);
            wanted.insert(json.name, (json.version, "embedded".into(), None));
        }
    }

    let caches = package_caches(project);
    // The user's directories and the project's own cache, without the store.
    let user_dirs = user_package_dirs().len();
    let project_caches_len = caches.len().saturating_sub(1);
    let mut cache_index = CacheDirIndex::scan(&caches);
    let unbound_index =
        if planning.is_some() || policy.is_active() || !policy.unbound_package_dirs.is_empty() {
            let mut index =
                UnboundPackageIndex::scan_roots(&policy.unbound_package_dirs, grants.is_some());
            if let Some(plan) = planning {
                plan.add_catalog(&mut index);
            }
            Some(index)
        } else {
            None
        };
    let builtin = install.builtin_packages_dir();
    let bundled = install.data.join("Resources/PackageManager/Editor");
    let store = crate::cache_root().join("packages");
    let editor_packages =
        if !has_lock && (rules.editor_minimum_versions || rules.builtin_feature_defaults) {
            editor_package_versions(&bundled)
        } else {
            BTreeMap::new()
        };
    let mut features = BTreeMap::new();
    let mut protected = BTreeSet::new();
    if !has_lock && rules.builtin_feature_defaults {
        // A configured source has priority over every transitive version request, including
        // dependencies of registry packages reached through a feature.
        protected.extend(wanted.iter().filter_map(|(name, (_, source, _))| {
            matches!(
                source.as_str(),
                "embedded" | "local" | "local-tarball" | "git"
            )
            .then(|| name.clone())
        }));
        let mut members = BTreeSet::new();
        for (name, (_, source, _)) in &wanted {
            if source == "builtin" {
                members.extend(feature_default_members(&builtin.join(name)));
            }
        }
        for name in members {
            let direct = wanted.get(&name);
            let recommendation = editor_packages
                .get(&name)
                .and_then(|entry| entry.version.as_deref());
            let pin = direct
                .filter(|(_, source, _)| source == "registry")
                .map(|(version, _, _)| version.as_str());
            if let Some(choice) =
                select_feature_version(&manifest, install, &builtin, &name, recommendation, pin)
            {
                features.insert(name, choice);
            }
        }
    }
    let reconcile = features.values().any(|choice| choice.registry);
    let roots: Vec<PackageRequest> = wanted
        .into_iter()
        .map(|(name, want)| (name, want, false))
        .collect();
    let mut candidates: BTreeMap<
        (String, String, String, Option<String>),
        (PathBuf, PackageSource, String),
    > = BTreeMap::new();
    let mut resolve_once = |mut queue: Vec<PackageRequest>,
                            expand: bool,
                            floors: &BTreeMap<String, String>,
                            agreed: &BTreeMap<String, PathBuf>|
     -> Result<Resolution> {
        let mut resolution = Resolution::default();
        let mut seen: BTreeMap<String, String> = BTreeMap::new();
        let mut tarball_versions: HashMap<PathBuf, Option<String>> = HashMap::new();
        let mut match_version_of = |name: &str,
                                    source: &str,
                                    version: &str,
                                    hash: Option<&str>,
                                    cache_index: &mut CacheDirIndex|
         -> String {
            match source {
                // For `local` (`file:../dir`) dependencies, read `package.json` version so semver
                // matching sees the actual package version instead of the `file:` URL.
                "local" => {
                    let root = local_path(&packages_dir, version);
                    read_package_json(&root)
                        .map(|json| json.version)
                        .filter(|v| !v.is_empty())
                        .unwrap_or_else(|| version.to_owned())
                }
                // For `local-tarball` (`file:../foo.tgz`), read `package/package.json` directly
                // from the archive (read-only, memoized per pass).
                "local-tarball" => {
                    let tarball = local_path(&packages_dir, version);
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
                        cache_index.find_git(project_caches_len, user_dirs, name, hash);
                    if let Some((_, pkg_ver)) = locked.filter(|(_, v)| !v.is_empty()) {
                        return pkg_ver;
                    }
                    let spec = crate::git_packages::parse_spec(version);
                    if let Some(h) = hash
                        && let Some(root) =
                            crate::git_packages::cached_checkout(&store, name, &spec, h)
                        && let Some(pkg_ver) = read_package_json(&root)
                            .map(|json| json.version)
                            .filter(|v| !v.is_empty())
                    {
                        return pkg_ver;
                    }
                    if let Some(tag_ver) = crate::git_packages::semver_tag(&spec) {
                        return tag_ver;
                    }
                    if grants.is_none()
                        && let Some((_, pkg_ver)) = other.filter(|(_, v)| !v.is_empty())
                    {
                        return pkg_ver;
                    }
                    crate::git_packages::redacted(version)
                }
                // For `builtin` entries with a non-semver specifier (e.g. `"default"` in a
                // lockless manifest), read the built-in package's actual version from the install.
                "builtin" if semver::Version::parse(version).is_none() => {
                    read_package_json(&builtin.join(name))
                        .map(|json| json.version)
                        .filter(|v| !v.is_empty())
                        .unwrap_or_else(|| version.to_owned())
                }
                _ => version.to_owned(),
            }
        };
        let root_names: BTreeSet<String> = queue
            .iter()
            .map(|(req_name, _, _)| req_name.clone())
            .collect();
        let mut root_match_versions: BTreeMap<String, String> = BTreeMap::new();
        for (req_name, (req_version, req_source, req_hash), req_indirect) in &queue {
            if *req_indirect {
                continue;
            }
            let mut effective_ver = req_version.clone();
            if let Some(feature) = features.get(req_name)
                && !protected.contains(req_name)
                && (effective_ver == "default"
                    || (req_source == "registry" && newer(&feature.effective, &effective_ver)))
            {
                effective_ver.clone_from(&feature.effective);
            }
            if let Some(floor) = floors.get(req_name)
                && !protected.contains(req_name)
                && req_source == "registry"
                && newer(floor, &effective_ver)
            {
                effective_ver.clone_from(floor);
            }
            let match_ver = match_version_of(
                req_name,
                req_source,
                &effective_ver,
                req_hash.as_deref(),
                &mut cache_index,
            );
            root_match_versions.insert(req_name.clone(), match_ver);
        }
        let configured_roots: BTreeSet<String> = queue
            .iter()
            .filter_map(|(req_name, (_, req_source, _), req_indirect)| {
                (!*req_indirect
                    && matches!(
                        req_source.as_str(),
                        "embedded" | "local" | "local-tarball" | "git"
                    ))
                .then(|| req_name.clone())
            })
            .collect();
        let mut direct_unbound_replaces: BTreeSet<String> = BTreeSet::new();
        if let Some(index) = unbound_index.as_ref() {
            for (req_name, _, req_indirect) in &queue {
                if !*req_indirect
                    && req_name.starts_with("com.unbound.")
                    && let Some(unity_name) = index.replaced_unity_name(req_name)
                {
                    direct_unbound_replaces.insert(unity_name.to_owned());
                }
            }
        }
        // Root `com.unity.*` packages that fall back to Unity in Hybrid mode (e.g. major-version
        // mismatch with any available `com.unbound.*` replacement). Precomputing them keeps
        // deduplication independent of `queue.pop()` order.
        let mut hybrid_unity_fallback_roots: BTreeSet<String> = BTreeSet::new();
        for (req_name, (req_version, _, _), req_indirect) in &queue {
            if !*req_indirect
                && is_replaceable_unity_package(req_name)
                && !direct_unbound_replaces.contains(req_name)
                && policy.effective_provider(req_name) == PackageProvider::Hybrid
            {
                let match_ver = root_match_versions
                    .get(req_name)
                    .map(String::as_str)
                    .unwrap_or(req_version.as_str());
                let has_replacement = unbound_index.as_ref().is_some_and(|idx| {
                    if let Some((alias_target, alias_ver)) =
                        merged_unity_package_alias(req_name, install.version)
                    {
                        let target_ver = root_match_versions
                            .get(alias_target)
                            .map(String::as_str)
                            .unwrap_or(alias_ver);
                        direct_unbound_replaces.contains(alias_target)
                            || (policy.effective_provider(alias_target) != PackageProvider::Unity
                                && idx.select_replacement(alias_target, target_ver).is_ok())
                    } else {
                        idx.select_replacement(req_name, match_ver).is_ok()
                    }
                });
                if !has_replacement {
                    hybrid_unity_fallback_roots.insert(req_name.clone());
                }
            }
        }
        while let Some((mut name, (mut version, mut source, mut hash), indirect)) = queue.pop() {
            // Avoid resolving both `com.unity.<pkg>` and `com.unbound.<pkg>` when a `com.unbound.*`
            // package transitively depends on another `com.unbound.*` replacement whose Unity
            // counterpart resolves from Unity (for example `--package-provider=unity` +
            // `--package-override com.unity.a=unbound`, `--package-provider=hybrid` +
            // `--package-override com.unity.b=unity`, or a Hybrid major-mismatch root fallback).
            if indirect
                && name.starts_with("com.unbound.")
                && source == "registry"
                && !manifest.dependencies.contains_key(&name)
                && !policy
                    .overrides
                    .get(&name)
                    .is_some_and(|p| *p != PackageProvider::Unity)
                && let Some((replaces_unity, fallback_ver)) =
                    unbound_index.as_ref().and_then(|idx| {
                        let chosen = match agreed.get(&name) {
                            Some(root) => idx.by_name.get(&name)?.iter().find(|p| &p.root == root),
                            None => idx.select_direct(&name, &[&version]),
                        }
                        .or_else(|| idx.by_name.get(&name)?.first())?;
                        let unity_name = chosen
                            .compat
                            .as_ref()
                            .map(|c| c.replaces.as_str())
                            .filter(|r| !r.is_empty())?;
                        Some((unity_name.to_owned(), chosen.compat_version.clone()))
                    })
                && !direct_unbound_replaces.contains(&replaces_unity)
            {
                if hybrid_unity_fallback_roots.contains(&replaces_unity) {
                    continue;
                }
                if policy.effective_provider(&replaces_unity) == PackageProvider::Unity {
                    if (has_lock && root_names.contains(&replaces_unity))
                        || configured_roots.contains(&replaces_unity)
                    {
                        continue;
                    }
                    name = replaces_unity;
                    if !fallback_ver.is_empty() {
                        version = fallback_ver;
                    }
                    source = if builtin.join(&name).join("package.json").exists() {
                        "builtin".into()
                    } else {
                        "registry".into()
                    };
                    hash = None;
                }
            }
            if indirect && protected.contains(&name) {
                continue;
            }
            if let Some(feature) = features.get(&name)
                && !protected.contains(&name)
                && (version == "default"
                    || (source == "registry" && newer(&feature.effective, &version)))
            {
                version.clone_from(&feature.effective);
            }
            if let Some(floor) = floors.get(&name)
                && !protected.contains(&name)
                && source == "registry"
                && newer(floor, &version)
            {
                version.clone_from(floor);
            }
            // Without a lock, a package asking for a registry package below the Editor's minimum gets
            // the minimum; the project's own dependencies keep the version they name (also when a
            // package asks for them too: unmeasured).
            if indirect
                && source == "registry"
                && !manifest.dependencies.contains_key(&name)
                && rules.editor_minimum_versions
                && let Some(minimum) = editor_packages
                    .get(&name)
                    .and_then(|entry| entry.minimum_version.as_ref())
                && newer(minimum, &version)
            {
                version = minimum.clone();
            }
            // Without a lock, a package asked for again at a higher version replaces the first.
            if let Some(previous) = seen.get(&name) {
                if !has_lock
                    && source == "registry"
                    && !name.starts_with("com.unbound.")
                    && newer(&version, previous)
                {
                    resolution
                        .packages
                        .retain(|p| p.name != name && p.replaces.as_deref() != Some(name.as_str()));
                    resolution.missing.retain(|m| m.0 != name);
                    resolution.unreplaced_unity.retain(|u| u.name != name);
                    if reconcile {
                        resolution.inexact.retain(|m| m.0 != name);
                    }
                } else {
                    continue;
                }
            }
            seen.insert(name.clone(), version.clone());

            if planning.is_some() || grants.is_some() {
                anyhow::ensure!(
                    !name.is_empty()
                        && name
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                        && name != "."
                        && name != "..",
                    "Invalid package name {name:?}"
                );
                anyhow::ensure!(
                    matches!(
                        source.as_str(),
                        "embedded" | "local" | "local-tarball" | "builtin" | "git" | "registry"
                    ),
                    "Unsupported package source {source:?} for {name}"
                );
                if source == "registry" {
                    anyhow::ensure!(
                        !version.contains(['/', '\\']),
                        "Invalid package version for {name}"
                    );
                }
            }
            let mut missing_reason = None;
            // Transparent `com.unity.*` -> `com.unbound.*` replacement for non-module packages.
            if is_replaceable_unity_package(&name) {
                if direct_unbound_replaces.contains(&name) {
                    continue;
                }
                let merged_alias = merged_unity_package_alias(&name, install.version);
                if let Some((alias_target, _)) = merged_alias
                    && direct_unbound_replaces.contains(alias_target)
                {
                    let alias_ver = read_package_json(&builtin.join(&name))
                        .map(|j| j.version)
                        .filter(|v| !v.is_empty())
                        .unwrap_or_else(|| {
                            match_version_of(
                                &name,
                                &source,
                                &version,
                                hash.as_deref(),
                                &mut cache_index,
                            )
                        });
                    resolution.replaced_package_aliases.insert(name, alias_ver);
                    continue;
                }
                let mut effective = policy.effective_provider(&name);
                let mut explicit_override = policy.overrides.contains_key(&name);
                if effective == PackageProvider::Unity
                    && !explicit_override
                    && let Some((alias_target, _)) = merged_alias
                {
                    // When a merged package's target (e.g. `com.unity.ugui` on Unity 6) is
                    // overridden to Unbound/Hybrid under `--package-provider=unity`, fold the
                    // merged alias (`com.unity.textmeshpro`) into that target instead of resolving
                    // both `com.unbound.ugui` and Unity `com.unity.textmeshpro`.
                    let target_effective = policy.effective_provider(alias_target);
                    if target_effective != PackageProvider::Unity {
                        effective = target_effective;
                        explicit_override |= policy.overrides.contains_key(alias_target);
                    }
                }
                if matches!(
                    effective,
                    PackageProvider::Hybrid | PackageProvider::Unbound
                ) {
                    let match_version = match_version_of(
                        &name,
                        &source,
                        &version,
                        hash.as_deref(),
                        &mut cache_index,
                    );
                    let effective_reason = if let Some((alias_target, alias_default_ver)) =
                        merged_alias
                    {
                        // Unity 6 (`Feature::UguiContainsTextMeshPro`) folded
                        // `com.unity.textmeshpro` into `com.unity.ugui@2.0.0`. Map it cleanly to
                        // `com.unbound.ugui@2.0` before direct lookup so a multi-release store
                        // containing `com.unbound.textmeshpro@3.0` cannot collide with
                        // `com.unbound.ugui@2.0` on Unity 6, while preserving the shim version for
                        // `.asmdef` `versionDefines`.
                        let alias_ver = read_package_json(&builtin.join(&name))
                            .map(|j| j.version)
                            .filter(|v| !v.is_empty())
                            .unwrap_or_else(|| match_version.clone());
                        let alias_uses_unity = resolution
                            .packages
                            .iter()
                            .any(|p| p.name == alias_target && p.source != PackageSource::Unbound)
                            || hybrid_unity_fallback_roots.contains(alias_target)
                            || policy.effective_provider(alias_target) == PackageProvider::Unity;
                        if alias_uses_unity {
                            format!(
                                "{name} is folded into {alias_target}, which is resolved from Unity"
                            )
                        } else {
                            let target_ver = root_match_versions
                                .get(alias_target)
                                .map(String::as_str)
                                .unwrap_or(alias_default_ver);
                            let alias_replacement = match unbound_index.as_ref() {
                                Some(index) => index.select_replacement(alias_target, target_ver),
                                None => Err(format!(
                                    "no com.unbound.* replacement found for {alias_target}"
                                )),
                            };
                            match alias_replacement {
                                Ok(chosen) => {
                                    let resolved_name = chosen.name.clone();
                                    resolution
                                        .replaced_package_aliases
                                        .insert(name.clone(), alias_ver);
                                    if let Some(existing) =
                                        resolution.packages.iter_mut().find(|p| {
                                            p.name == resolved_name
                                                || p.replaces.as_deref() == Some(alias_target)
                                        })
                                    {
                                        existing.testable |= manifest.testables.contains(&name);
                                    } else {
                                        let resolved_root = chosen.root.clone();
                                        let resolved_version = chosen.version.clone();
                                        let compat_version = chosen.compat_version.clone();
                                        let compat = chosen.compat.clone();
                                        queue.extend(dependency_requests(
                                            &resolved_root,
                                            &builtin,
                                            planning,
                                        ));
                                        seen.entry(alias_target.to_owned())
                                            .or_insert_with(|| target_ver.to_owned());
                                        resolution.packages.push(Package {
                                            testable: manifest.testables.contains(&name)
                                                || manifest
                                                    .testables
                                                    .iter()
                                                    .any(|t| t == alias_target)
                                                || manifest.testables.contains(&resolved_name),
                                            name: resolved_name,
                                            version: resolved_version,
                                            source: PackageSource::Unbound,
                                            root: resolved_root,
                                            replaces: Some(alias_target.to_owned()),
                                            replaced_requested_version: Some(target_ver.to_owned()),
                                            compat_version: Some(compat_version),
                                            compat,
                                        });
                                    }
                                    continue;
                                }
                                Err(alias_reason) => {
                                    format!(
                                        "{name}@{match_version} is folded into {alias_target}@{target_ver}: {alias_reason}"
                                    )
                                }
                            }
                        }
                    } else {
                        let direct_replacement = match unbound_index.as_ref() {
                            Some(index) => index.select_replacement(&name, &match_version),
                            None => Err(format!("no com.unbound.* replacement found for {name}")),
                        };
                        match direct_replacement {
                            Ok(chosen) => {
                                let resolved_name = chosen.name.clone();
                                let resolved_root = chosen.root.clone();
                                let resolved_version = chosen.version.clone();
                                let compat_version = chosen.compat_version.clone();
                                let compat = chosen.compat.clone();
                                // Always follow a `com.unbound.*` package's own `dependencies`
                                // (even when the project had a Unity packages-lock.json).
                                queue.extend(dependency_requests(
                                    &resolved_root,
                                    &builtin,
                                    planning,
                                ));
                                // Avoid duplicates if the replacement package was also requested directly.
                                resolution.packages.retain(|p| p.name != resolved_name);
                                resolution.packages.push(Package {
                                    testable: manifest.testables.contains(&name)
                                        || manifest.testables.contains(&resolved_name),
                                    name: resolved_name,
                                    version: resolved_version,
                                    source: PackageSource::Unbound,
                                    root: resolved_root,
                                    replaces: Some(name),
                                    replaced_requested_version: Some(match_version),
                                    compat_version: Some(compat_version),
                                    compat,
                                });
                                continue;
                            }
                            Err(primary_reason) => primary_reason,
                        }
                    };
                    if effective == PackageProvider::Unbound {
                        // Never silently fall back to Unity in strict mode or explicit
                        // `=unbound` override; optionally locate any local Unity folder
                        // only for read-only diagnostics (e.g. editor-only classification).
                        let inspected_unity_root = match source.as_str() {
                            "embedded" => embedded_roots.get(&name).cloned(),
                            "local" => {
                                let root = local_path(&packages_dir, &version);
                                root.is_dir().then_some(root)
                            }
                            "git" => {
                                let (locked, other) = cache_index.find_git(
                                    project_caches_len,
                                    user_dirs,
                                    &name,
                                    hash.as_deref(),
                                );
                                locked
                                    .map(|(root, _)| root)
                                    .or_else(|| {
                                        let spec = crate::git_packages::parse_spec(&version);
                                        hash.as_deref().and_then(|h| {
                                            crate::git_packages::cached_checkout(
                                                &store, &name, &spec, h,
                                            )
                                        })
                                    })
                                    .or_else(|| other.map(|(root, _)| root))
                            }
                            "builtin" => cache_index
                                .find_exact(project_caches_len, &name, &version)
                                .map(|(root, _)| root)
                                .or_else(|| {
                                    let root = builtin.join(&name);
                                    read_package_json(&root).map(|_| root)
                                }),
                            _ => cache_index
                                .find_in_caches(&name, Some(&version))
                                .map(|(root, _)| root),
                        };
                        // Without a lock, a built-in feature bundle (`"type": "feature"`)
                        // only declares member dependencies; keep expanding them so member
                        // `com.unity.*` packages are still resolved, replaced, and audited.
                        if expand
                            && let Some(root) = inspected_unity_root.as_deref()
                            && is_feature_package(root)
                        {
                            queue.extend(dependency_requests(root, &builtin, planning));
                        }
                        resolution.unreplaced_unity.push(UnreplacedUnityPackage {
                            requested_major_minor: major_minor_of(&match_version),
                            name: name.clone(),
                            requested_version: match_version,
                            reason: effective_reason,
                            explicit_override,
                            inspected_unity_root,
                        });
                        continue;
                    }
                    missing_reason = Some(effective_reason);
                }
                if resolution.packages.iter().any(|p| {
                    p.replaces.as_deref() == Some(name.as_str())
                        || p.compat.as_ref().is_some_and(|c| c.replaces == name)
                }) {
                    continue;
                }
            }

            // Direct `com.unbound.*` dependency (for example, declared in a `com.unbound.*`
            // package's own `package.json`).
            if name.starts_with("com.unbound.")
                && source == "registry"
                && let Some(chosen) =
                    unbound_index
                        .as_ref()
                        .and_then(|idx| match agreed.get(&name) {
                            Some(root) => idx.by_name.get(&name)?.iter().find(|p| &p.root == root),
                            None => idx.select_direct(&name, &[&version]),
                        })
            {
                let replaces_unity = chosen
                    .compat
                    .as_ref()
                    .map(|c| c.replaces.as_str())
                    .filter(|r| !r.is_empty());
                if indirect
                    && replaces_unity.is_some_and(|u| {
                        hybrid_unity_fallback_roots.contains(u)
                            || resolution.packages.iter().any(|p| p.name == u)
                    })
                {
                    continue;
                }
                let resolved_root = chosen.root.clone();
                let resolved_version = chosen.version.clone();
                let compat = chosen.compat.clone();
                let compat_version = compat.as_ref().map(|_| chosen.compat_version.clone());
                queue.extend(dependency_requests(&resolved_root, &builtin, planning));
                if !resolution.packages.iter().any(|p| p.name == name) {
                    resolution.packages.push(Package {
                        testable: manifest.testables.contains(&name),
                        name,
                        version: resolved_version,
                        source: PackageSource::Unbound,
                        root: resolved_root,
                        replaces: None,
                        replaced_requested_version: None,
                        compat_version,
                        compat,
                    });
                }
                continue;
            }

            // Neither a project override nor an extra dependency discovered during launch
            // can silently add a Unity package to the set the user reviewed in the Hub.
            let original = is_replaceable_unity_package(&name);
            if (planning.is_some() || grants.is_some())
                && source == "registry"
                && name.starts_with("com.unbound.")
            {
                anyhow::ensure!(
                    planning.is_some(),
                    "The approved Unbound package {name}@{version} is missing. Reopen the project in Hub."
                );
                resolution.missing.push((name, version, source));
                continue;
            }
            if planning.is_some() || (grants.is_some() && original) {
                let registry = manifest.registry_for(&name);
                if original && source == "registry" {
                    anyhow::ensure!(
                        registry.trim_end_matches('/') == UNITY_REGISTRY,
                        "{name} must come directly from {UNITY_REGISTRY}. Check the project's scoped registries."
                    );
                }
                let root = match source.as_str() {
                    "embedded" => embedded_roots.get(&name).cloned(),
                    "local" | "local-tarball" => Some(local_path(&packages_dir, &version)),
                    "builtin" => cache_index
                        .find_exact(project_caches_len, &name, &version)
                        .map(|(path, _)| path)
                        .or_else(|| Some(builtin.join(&name))),
                    "git" => cache_index
                        .find_git(project_caches_len, user_dirs, &name, hash.as_deref())
                        .0
                        .map(|(path, _)| path),
                    _ if planning.is_some() => cache_index
                        .find_exact(caches.len(), &name, &version)
                        .map(|(path, _)| path)
                        .or_else(|| {
                            let archive = bundled.join(format!("{name}-{version}.tgz"));
                            archive.is_file().then_some(archive)
                        }),
                    _ => None,
                };
                let request = hub::Request {
                    project,
                    name: &name,
                    version: &version,
                    source: &source,
                    registry,
                    revision: hash.as_deref(),
                    root: root.as_deref(),
                };
                if let Some(plan) = planning {
                    let (root, kind, actual) = plan
                        .inspect(&request, expand, missing_reason.as_deref())
                        .with_context(|| {
                            format!(
                                "Reading metadata for {name}@{}",
                                crate::git_packages::redacted(&version)
                            )
                        })?;
                    if expand {
                        queue.extend(dependency_requests(&root, &builtin, planning));
                    }
                    resolution.packages.push(Package {
                        name,
                        version: actual,
                        source: kind,
                        root,
                        testable: false,
                        replaces: None,
                        replaced_requested_version: None,
                        compat_version: None,
                        compat: None,
                    });
                    continue;
                }
                if let Some(allowed) = grants {
                    request.authorize(allowed)?;
                }
            }
            if grants.is_some() {
                crate::launcher::report_status(&format!("Resolving package {name}"));
            }
            let mut source_error = None;
            let mut locate = || {
                let mut inexact = false;
                let found = match source.as_str() {
                    "embedded" => embedded_roots
                        .get(&name)
                        .cloned()
                        .map(|root| (root, PackageSource::Embedded, version.clone())),
                    "local" => {
                        let root = local_path(&packages_dir, &version);
                        read_package_json(&root)
                            .map(|json| (root, PackageSource::Local, json.version))
                    }
                    "local-tarball" => {
                        let tarball = local_path(&packages_dir, &version);
                        match unpack_local_tarball(&tarball, &store, &name) {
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
                        let (locked, other) = cache_index.find_git(
                            project_caches_len,
                            user_dirs,
                            &name,
                            hash.as_deref(),
                        );
                        let found = locked.or_else(|| {
                            let spec = crate::git_packages::parse_spec(&version);
                            match crate::git_packages::fetch(
                                &store,
                                &name,
                                &spec,
                                hash.as_deref(),
                                std::env::var_os("UNBOUND_OFFLINE").is_some(),
                            ) {
                                Ok(root) => read_package_json(&root).map(|json| (root, json.version)),
                                Err(e) => match other.filter(|_| grants.is_none()) {
                                    Some((root, found)) => {
                                        tracing::warn!(
                                            "git package {name}: {e:#}; using {} (another commit than the lock's {})",
                                            root.display(),
                                            hash.as_deref().unwrap_or("?")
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
                        .find_exact(project_caches_len, &name, &version)
                        .or_else(|| {
                            let root = builtin.join(&name);
                            read_package_json(&root).map(|json| (root, json.version))
                        })
                        .map(|(root, version)| (root, PackageSource::BuiltIn, version)),
                    _ => {
                        let kind = PackageSource::Registry;
                        let cached = cache_index.find_in_caches(&name, Some(&version));
                        let exact = cached.as_ref().is_some_and(|(_, v)| *v == version);
                        if !exact {
                            let fetched = unpack_bundled(&bundled, &store, &name, &version)
                                .with_context(|| "unpacking the installation's tarball".to_string())
                                .and_then(|found| match found {
                                    Some(root) => Ok(Some(root)),
                                    None => download_package(
                                        manifest.registry_for(&name),
                                        &store,
                                        &name,
                                        &version,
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
                                    cache_index.record_store_entry(&name, &version, root.clone());
                                    Some((root, kind, version.clone()))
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
                (found, inexact)
            };
            let (found, inexact) = if reconcile {
                let key = (name.clone(), version.clone(), source.clone(), hash.clone());
                if let Some(hit) = candidates.get(&key) {
                    (Some(hit.clone()), false)
                } else {
                    let (found, inexact) = locate();
                    if !inexact && let Some(hit) = &found {
                        candidates.insert(key, hit.clone());
                    }
                    (found, inexact)
                }
            } else {
                locate()
            };
            if grants.is_some() {
                if let Some(error) = source_error {
                    return Err(error)
                        .with_context(|| format!("Could not prepare {name} from {source}"));
                }
                anyhow::ensure!(
                    !inexact,
                    "The requested package {name}@{version} is unavailable. Check your connection and try again."
                );
                let (path, _, _) = found.as_ref().with_context(|| format!("Could not resolve {name}@{} from {source}. Check the package source and retry.",crate::git_packages::redacted(&version)))?;
                let metadata = read_package_json(path)
                    .with_context(|| format!("Invalid package metadata for {name}"))?;
                anyhow::ensure!(
                    metadata.name == name && (source != "registry" || metadata.version == version),
                    "Unexpected package {}@{} at {}",
                    metadata.name,
                    metadata.version,
                    path.display()
                );
            }
            if inexact {
                resolution.inexact.push((name.clone(), version.clone()));
            }
            if expand && let Some((root, _, _)) = &found {
                queue.extend(dependency_requests(root, &builtin, planning));
            }
            match found {
                Some((root, source, version)) => resolution.packages.push(Package {
                    // Unity 6000.0.71f1 builds an embedded package's test assemblies without a
                    // `testables` entry, a local folder's or tarball's not (tests/projects/compilesetup
                    // `assemblies`).
                    testable: source == PackageSource::Embedded
                        || manifest.testables.contains(&name),
                    name,
                    version,
                    source,
                    root,
                    replaces: None,
                    replaced_requested_version: None,
                    compat_version: None,
                    compat: None,
                }),
                None => resolution.missing.push((name, version, source)),
            }
        }
        resolution
            .unreplaced_unity
            .sort_by(|a, b| a.name.cmp(&b.name));
        Ok(resolution)
    };
    let mut resolve_requests = |queue: &[PackageRequest],
                                expand,
                                floors: &BTreeMap<String, String>|
     -> Result<Resolution> {
        let mut agreed = BTreeMap::new();
        let mut previous = BTreeSet::new();
        let notices = planning.map(|p| (p, p.notices.borrow().clone()));
        loop {
            let resolution = resolve_once(queue.to_vec(), expand, floors, &agreed)?;
            if let Some(index) = &unbound_index
                && index.check_direct(&resolution, &roots, &builtin, planning, &mut agreed)?
            {
                anyhow::ensure!(
                    previous.insert(agreed.clone()),
                    "Unbound package requirements do not converge"
                );
                // Discard requests reached only through a superseded replacement.
                if let Some((plan, before)) = &notices {
                    plan.notices.borrow_mut().clone_from(before);
                }
                continue;
            }
            return Ok(resolution);
        }
    };
    let mut floors: BTreeMap<String, String> = BTreeMap::new();
    let mut resolution = resolve_requests(&roots, !has_lock, &floors)?;
    if reconcile {
        // A provisional choice can leave requirements behind even for packages still used
        // elsewhere. Replay only the requirements of the currently selected, reachable packages.
        // If replaying oscillates between a lower version that pulls in an upgrade and a higher
        // version that drops the upgrader, pin the oscillating package to its highest version in
        // the cycle and replay to a consistent fixed point.
        let mut previous = Vec::new();
        let mut history: Vec<(Vec<PackageRequest>, BTreeMap<String, (String, PathBuf)>)> =
            Vec::new();
        let registry_versions = |resolution: &Resolution| -> BTreeMap<String, (String, PathBuf)> {
            resolution
                .packages
                .iter()
                .filter(|p| p.source == PackageSource::Registry)
                .map(|p| (p.name.clone(), (p.version.clone(), p.root.clone())))
                .collect()
        };
        loop {
            let requests = feature_graph_requests(
                &resolution,
                &roots,
                &builtin,
                planning,
                unbound_index.as_ref(),
                install.version,
            );
            if requests == previous {
                break;
            }
            if let Some(cycle_start) = history.iter().position(|(past, _)| *past == requests) {
                let mut highest: BTreeMap<&str, &str> = BTreeMap::new();
                for (_, versions) in &history[cycle_start..] {
                    for (name, (version, _)) in versions {
                        highest
                            .entry(name.as_str())
                            .and_modify(|best| {
                                if newer(version, best) {
                                    *best = version.as_str();
                                }
                            })
                            .or_insert(version.as_str());
                    }
                }
                let mut varying: Vec<(&str, &str, bool)> = Vec::new();
                for (name, best) in highest {
                    let varies = history[cycle_start..]
                        .iter()
                        .any(|(_, versions)| versions.get(name).is_some_and(|(v, _)| v != best));
                    if varies
                        && !protected.contains(name)
                        && floors.get(name).is_none_or(|current| newer(best, current))
                    {
                        let mut first_deps: Option<Vec<(String, String)>> = None;
                        let mut deps_vary = false;
                        for (_, versions) in &history[cycle_start..] {
                            if let Some((_, root)) = versions.get(name) {
                                let deps = package_dependencies(root);
                                match &first_deps {
                                    None => first_deps = Some(deps),
                                    Some(prev) if *prev != deps => {
                                        deps_vary = true;
                                        break;
                                    }
                                    Some(_) => {}
                                }
                            }
                        }
                        varying.push((name, best, deps_vary));
                    }
                }
                let chosen = varying
                    .iter()
                    .find(|(_, _, deps_vary)| *deps_vary)
                    .or_else(|| varying.first())
                    .copied();
                let Some((name, best, _)) = chosen else {
                    anyhow::bail!("built-in feature package requirements do not converge");
                };
                floors.insert(name.to_owned(), best.to_owned());
                history.clear();
                previous = requests.clone();
                resolution = resolve_requests(&requests, false, &floors)?;
                history.push((previous.clone(), registry_versions(&resolution)));
                continue;
            }
            previous = requests.clone();
            resolution = resolve_requests(&requests, false, &floors)?;
            history.push((previous.clone(), registry_versions(&resolution)));
        }
    }
    if !features.is_empty() {
        for package in &resolution.packages {
            if let Some(choice) = features.remove(&package.name) {
                if package.version == choice.recommended
                    && let Some(prior) = choice.displaced_requirements
                {
                    let shared = package_dependencies(&package.root)
                        .into_iter()
                        .filter_map(|(dependency, version)| {
                            (prior.get(&dependency) == Some(&version)).then_some(dependency)
                        })
                        .collect();
                    resolution
                        .feature_lock
                        .displaced
                        .insert(package.name.clone(), shared);
                }
                resolution
                    .feature_lock
                    .recommendations
                    .insert(package.name.clone(), choice.recommended);
            }
        }
    }
    resolution.package_version_upgrades =
        compute_package_version_upgrades(&manifest.dependencies, &resolution.packages);
    Ok(resolution)
}

/// The names of the project's packages that decide its engine modules: the resolved ones, the
/// manifest's own dependencies (the Editor resolves those even when a stale lock lacks them) and
/// the built-in modules those depend on.
pub fn module_packages(
    project: &Path,
    install: &UnityInstall,
    resolved: &[Package],
) -> std::collections::BTreeSet<String> {
    let mut names: std::collections::BTreeSet<String> = resolved
        .iter()
        .flat_map(|p| std::iter::once(p.name.clone()).chain(p.replaces.iter().cloned()))
        .collect();
    if let Ok(bytes) = std::fs::read(project.join("Packages/manifest.json"))
        && let Ok(manifest) = serde_json::from_slice::<Manifest>(&bytes)
    {
        names.extend(manifest.dependencies.into_keys());
    }
    let builtin = install.builtin_packages_dir();
    let mut queue: Vec<String> = names
        .iter()
        .filter(|n| n.starts_with("com.unity.modules."))
        .cloned()
        .collect();
    while let Some(name) = queue.pop() {
        for dependency in read_package_json(&builtin.join(&name))
            .map(|json| json.dependencies)
            .unwrap_or_default()
            .into_keys()
        {
            if names.insert(dependency.clone()) {
                queue.push(dependency);
            }
        }
    }
    names
}

#[derive(Deserialize)]
struct EditorPackageVersions {
    #[serde(default, rename = "minimumVersion")]
    minimum_version: Option<String>,
    #[serde(default)]
    version: Option<String>,
}

/// The minimum and recommended versions named by the installed Editor's package catalog.
fn editor_package_versions(bundled: &Path) -> BTreeMap<String, EditorPackageVersions> {
    #[derive(Deserialize)]
    struct EditorManifest {
        #[serde(default)]
        packages: BTreeMap<String, EditorPackageVersions>,
    }
    let path = bundled.join("manifest.json");
    let Ok(bytes) = std::fs::read(&path) else {
        return BTreeMap::new();
    };
    match serde_json::from_slice::<EditorManifest>(&bytes) {
        Ok(manifest) => manifest.packages,
        Err(e) => {
            tracing::warn!(
                "{}: {e}; package versions from the Editor are unavailable",
                path.display()
            );
            BTreeMap::new()
        }
    }
}

/// Whether `root`'s `package.json` declares `"type": "feature"`.
fn is_feature_package(root: &Path) -> bool {
    #[derive(Deserialize)]
    struct ManifestKind {
        #[serde(default, rename = "type")]
        kind: serde_json::Value,
    }
    read_package_bytes(root)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<ManifestKind>(&bytes).ok())
        .is_some_and(|package| package.kind == "feature")
}

/// Feature detection must stay separate from the reader for ordinary package manifests.
fn feature_default_members(root: &Path) -> impl Iterator<Item = String> {
    #[derive(Deserialize)]
    struct ManifestKind {
        #[serde(default, rename = "type")]
        kind: serde_json::Value,
        #[serde(default)]
        dependencies: BTreeMap<String, String>,
    }
    read_package_bytes(root)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<ManifestKind>(&bytes).ok())
        .filter(|package| package.kind == "feature")
        .into_iter()
        .flat_map(|package| package.dependencies)
        .filter_map(|(name, selector)| (selector == "default").then_some(name))
}

struct FeatureChoice {
    recommended: String,
    effective: String,
    registry: bool,
    displaced_requirements: Option<BTreeMap<String, String>>,
}

fn select_feature_version(
    manifest: &Manifest,
    install: &UnityInstall,
    builtin: &Path,
    name: &str,
    installed_recommendation: Option<&str>,
    pin: Option<&str>,
) -> Option<FeatureChoice> {
    if let Some(package) = read_package_json(&builtin.join(name)) {
        return Some(FeatureChoice {
            recommended: package.version.clone(),
            effective: package.version,
            registry: false,
            displaced_requirements: None,
        });
    }
    let Some(installed_recommendation) = installed_recommendation else {
        tracing::warn!(
            "feature package {name}: no default version in the Unity installation manifest"
        );
        return None;
    };
    if std::env::var_os("UNBOUND_OFFLINE").is_some() {
        tracing::warn!("feature package {name}: offline; default version cannot be resolved");
        return None;
    }
    let registry = manifest.registry_for(name);
    let document = match registry_document(registry, name, crate::upm_config::user()) {
        Ok(Some(document)) => document,
        Ok(None) => {
            tracing::warn!("feature package {name}: not found in registry {registry}");
            return None;
        }
        Err(error) => {
            tracing::warn!("feature package {name}: {error:#}");
            return None;
        }
    };
    let Some(recommended) =
        latest_feature_version(&document, install.version, installed_recommendation)
    else {
        tracing::warn!(
            "feature package {name}: no compatible stable version found for line {installed_recommendation}"
        );
        return None;
    };
    let effective = pin
        .filter(|p| newer(p, &recommended))
        .unwrap_or(&recommended)
        .to_owned();
    let displaced_requirements = pin.filter(|p| newer(&recommended, p)).map(|pin| {
        document["versions"][pin]["dependencies"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(dependency, version)| {
                version
                    .as_str()
                    .map(|version| (dependency.clone(), version.to_owned()))
            })
            .collect()
    });
    Some(FeatureChoice {
        recommended,
        effective,
        registry: true,
        displaced_requirements,
    })
}

// The package name, requested version/source/commit, and whether a package asked for it.
type PackageRequest = (String, (String, String, Option<String>), bool);

fn dependency_requests<'a>(
    root: &Path,
    builtin: &'a Path,
    planning: Option<&hub::Planning<'_>>,
) -> impl Iterator<Item = PackageRequest> + 'a {
    planning
        .and_then(|plan| plan.dependencies(root))
        .or_else(|| read_package_json(root).map(|package| package.dependencies))
        .into_iter()
        .flatten()
        .map(move |(dependency, version)| {
            let source = if dependency.starts_with("com.unity.modules.")
                || builtin.join(&dependency).join("package.json").exists()
            {
                "builtin"
            } else {
                "registry"
            };
            (dependency, (version, source.into(), None), true)
        })
}

fn feature_graph_requests(
    resolution: &Resolution,
    roots: &[PackageRequest],
    builtin: &Path,
    planning: Option<&hub::Planning<'_>>,
    unbound_index: Option<&UnboundPackageIndex>,
    unity_version: UnityVersion,
) -> Vec<PackageRequest> {
    let mut by_name: BTreeMap<&str, &Package> = BTreeMap::new();
    for package in &resolution.packages {
        by_name.insert(package.name.as_str(), package);
        if let Some(orig) = package.replaces.as_deref() {
            by_name.insert(orig, package);
        } else if let Some(orig) = package
            .compat
            .as_ref()
            .map(|c| c.replaces.as_str())
            .filter(|r| !r.is_empty())
        {
            by_name.entry(orig).or_insert(package);
        }
    }
    let mut reachable = BTreeSet::new();
    let mut requests = roots.to_vec();
    let mut index = 0;
    while index < requests.len() {
        let name = requests[index].0.as_str();
        let package = by_name
            .get(name)
            .copied()
            .or_else(|| {
                merged_unity_package_alias(name, unity_version)
                    .and_then(|(alias_target, _)| by_name.get(alias_target).copied())
            })
            .or_else(|| {
                unbound_index
                    .and_then(|idx| idx.replaced_unity_name(name))
                    .and_then(|unity_name| by_name.get(unity_name).copied())
            });
        if let Some(package) = package
            && reachable.insert(package.name.clone())
        {
            requests.extend(dependency_requests(&package.root, builtin, planning));
        }
        index += 1;
    }
    requests.sort();
    requests.dedup();
    requests
}

fn latest_feature_version(
    document: &serde_json::Value,
    editor: UnityVersion,
    recommended: &str,
) -> Option<String> {
    let mut line = recommended.split('.');
    let recommended_line = [
        line.next()?.parse::<u64>().ok()?,
        line.next()?.parse::<u64>().ok()?,
    ];
    document["versions"]
        .as_object()?
        .iter()
        .filter_map(|(version, entry)| {
            // The feature selects a stable version compatible with the installed release.
            // A package without a Unity minimum supports any Editor.
            let mut parts = version.split('.');
            let numbers = [
                parts.next()?.parse::<u64>().ok()?,
                parts.next()?.parse::<u64>().ok()?,
                parts.next()?.parse::<u64>().ok()?,
            ];
            if parts.next().is_some()
                || numbers[..2] != recommended_line
                || newer(recommended, version)
            {
                return None;
            }
            if let Some(family) = entry["unity"].as_str() {
                let release = entry["unityRelease"].as_str().unwrap_or("0a0");
                let minimum = format!("{family}.{release}").parse::<UnityVersion>().ok()?;
                if minimum > editor {
                    return None;
                }
            }
            Some((numbers, version))
        })
        .max_by_key(|(numbers, _)| *numbers)
        .map(|(_, version)| version.clone())
}

/// Whether version `a` is higher than `b` (dotted numbers, a pre-release lower than its release).
fn newer(a: &str, b: &str) -> bool {
    fn parts(v: &str) -> (Vec<u64>, bool) {
        let (core, pre) = v.split_once('-').map_or((v, false), |(c, _)| (c, true));
        (
            core.split('.').map(|p| p.parse().unwrap_or(0)).collect(),
            pre,
        )
    }
    let (pa, pre_a) = parts(a);
    let (pb, pre_b) = parts(b);
    match pa.cmp(&pb) {
        std::cmp::Ordering::Equal => pre_b && !pre_a,
        order => order == std::cmp::Ordering::Greater,
    }
}

/// The installation's tarball of `name@version` unpacked into the store (`name@version`, its
/// `package/` folder's contents); None when the installation does not ship that version.
fn unpack_bundled(
    bundled: &Path,
    store: &Path,
    name: &str,
    version: &str,
) -> Result<Option<PathBuf>> {
    let tarball = bundled.join(format!("{name}-{version}.tgz"));
    if !tarball.is_file() {
        return Ok(None);
    }
    let root = store.join(format!("{name}@{version}"));
    if read_package_json(&root).is_some_and(|json| json.name == name && json.version == version) {
        return Ok(Some(root));
    }
    let bytes =
        std::fs::read(&tarball).with_context(|| format!("opening {}", tarball.display()))?;
    unpack_tarball(&bytes, store, name, version, "the Unity installation").map(Some)
}

/// `name@version` downloaded from `registry` (an npm registry: the package's document names its
/// tarball) and unpacked into the store; None when the registry does not have that version.
/// `UNBOUND_OFFLINE` forbids the download.
fn download_package(
    registry: &str,
    store: &Path,
    name: &str,
    version: &str,
) -> Result<Option<PathBuf>> {
    let root = store.join(format!("{name}@{version}"));
    if read_package_json(&root).is_some_and(|json| json.name == name && json.version == version) {
        return Ok(Some(root));
    }
    if std::env::var_os("UNBOUND_OFFLINE").is_some() {
        return Ok(None);
    }
    let credentials = crate::upm_config::user();
    let Some(document) = registry_document(registry, name, credentials)? else {
        return Ok(None);
    };
    let Some(tarball) = document["versions"][version]["dist"]["tarball"].as_str() else {
        return Ok(None);
    };
    if crate::launcher::launched_from_hub() {
        crate::launcher::report_status(&format!("Downloading {name} {version}"));
    }
    tracing::info!("package {name}@{version}: downloading {tarball}");
    let bytes = crate::net::get_authorized(
        tarball,
        credentials.tarball_authorization(registry, tarball),
        |mut response| {
            Ok(response
                .body_mut()
                .with_config()
                .limit(1 << 30)
                .read_to_vec()?)
        },
    )
    .with_context(|| format!("downloading {tarball}"))?;
    unpack_tarball(&bytes, store, name, version, registry).map(Some)
}

fn registry_document(
    registry: &str,
    name: &str,
    credentials: &crate::upm_config::UpmConfig,
) -> Result<Option<serde_json::Value>> {
    let url = format!("{}/{name}", registry.trim_end_matches('/'));
    let text = match crate::net::get_authorized(
        &url,
        credentials.document_authorization(registry),
        |mut response| {
            Ok(response
                .body_mut()
                .with_config()
                .limit(64 << 20)
                .read_to_string()?)
        },
    ) {
        Ok(text) => text,
        Err(e) if crate::net::is_not_found(&e) => return Ok(None),
        Err(e) => {
            let hint = if crate::net::is_unauthorized(&e)
                && credentials.document_authorization(registry).is_none()
            {
                format!(
                    " (the Package Manager's user configuration, {}, has no [npmAuth.\"{registry}\"] section)",
                    crate::upm_config::user_config_path().display()
                )
            } else {
                String::new()
            };
            return Err(e).with_context(|| format!("querying {url}{hint}"));
        }
    };
    Ok(Some(
        serde_json::from_str(&text).with_context(|| format!("reading {url}"))?,
    ))
}

/// A package's gzipped npm tarball unpacked into the store as `name@version` (the contents of its
/// `package/` folder).
fn unpack_tarball(
    gzipped: &[u8],
    store: &Path,
    name: &str,
    version: &str,
    origin: &str,
) -> Result<PathBuf> {
    unpack_tarball_at(gzipped, &store.join(format!("{name}@{version}")))?;
    let root = store.join(format!("{name}@{version}"));
    tracing::info!(
        "package {name}@{version}: unpacked from {origin} into {}",
        root.display()
    );
    Ok(root)
}

/// A gzipped npm tarball's `package/` folder unpacked as `root` (staged beside it, then moved).
fn unpack_tarball_at(gzipped: &[u8], root: &Path) -> Result<()> {
    let parent = root.parent().context("a store entry has a parent")?;
    std::fs::create_dir_all(parent)?;
    let file_name = root
        .file_name()
        .context("a store entry has a name")?
        .to_string_lossy();
    let staging = parent.join(format!(".{file_name}.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    let mut data = Vec::new();
    std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(gzipped), &mut data)
        .context("not a gzipped tarball")?;
    let result = extract_tar(&data, "package", &staging).and_then(|()| {
        let _ = std::fs::remove_dir_all(root);
        Ok(std::fs::rename(&staging, root)?)
    });
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result
}

/// The files and folders of tar archive `data` under its folder `prefix` ("" for all of it)
/// written to `target`; nothing may leave `target`, and links are skipped.
fn extract_tar(data: &[u8], prefix: &str, target: &Path) -> Result<()> {
    std::fs::create_dir_all(target)?;
    for (path, kind, contents) in tar_entries(data)? {
        let Ok(relative) = Path::new(&path).strip_prefix(prefix) else {
            continue;
        };
        if relative.as_os_str().is_empty()
            || relative
                .components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            continue;
        }
        let destination = target.join(relative);
        match kind {
            b'5' => std::fs::create_dir_all(&destination)?,
            b'0' | 0 | b'7' => {
                if let Some(parent) = destination.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&destination, contents)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// The format of the store's `git/` and `tarballs/` entries, part of their keys: bump it when
/// what an entry holds changes, so an older entry is never used.
pub(crate) const STORE_FORMAT: u32 = 1;

/// Whether a `file:` dependency names a tarball rather than a folder (the Editor's
/// `local-tarball`).
fn is_tarball(version: &str) -> bool {
    let path = version.to_ascii_lowercase();
    path.ends_with(".tgz") || path.ends_with(".tar.gz")
}

/// A `file:` dependency's path: absolute, or relative to the `Packages` folder (the Unity 6000.0
/// Manual's "Local folder or local tarball paths").
fn local_path(packages_dir: &Path, version: &str) -> PathBuf {
    let path = version.trim_start_matches("file:");
    if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        packages_dir.join(path)
    }
}

/// A local tarball unpacked into the store's `tarballs/` folder, keyed by a hash of its contents
/// (and the store format), so a replaced archive is unpacked again whatever its size and time.
fn unpack_local_tarball(tarball: &Path, store: &Path, name: &str) -> Result<PathBuf> {
    let bytes = std::fs::read(tarball).with_context(|| format!("opening {}", tarball.display()))?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(&STORE_FORMAT.to_le_bytes());
    hasher.update(&bytes);
    let key = hasher.finalize().to_hex();
    let root = store
        .join("tarballs")
        .join(format!("{name}@{}", &key[..16]));
    if package_name(&root).as_deref() == Some(name) {
        return Ok(root);
    }
    unpack_tarball_at(&bytes, &root).with_context(|| format!("unpacking {}", tarball.display()))?;
    anyhow::ensure!(
        package_name(&root).as_deref() == Some(name),
        "{} holds no package/package.json naming {name}",
        tarball.display()
    );
    tracing::info!(
        "package {name}: unpacked {} into {}",
        tarball.display(),
        root.display()
    );
    Ok(root)
}

/// Unity 2023.2+ (Unity 6) folded `com.unity.textmeshpro` into `com.unity.ugui@2.0.0`, shipping
/// `com.unity.textmeshpro@5.0.0` as an empty `"type": "shim"` package whose only dependency is
/// `com.unity.ugui@2.0.0`. Returns `(target_unity_package, default_target_version)` when `name` is
/// folded into another Unity package on `unity_version`.
fn merged_unity_package_alias(
    name: &str,
    unity_version: UnityVersion,
) -> Option<(&'static str, &'static str)> {
    if name == "com.unity.textmeshpro"
        && unity_version >= unbound_compat::Feature::UguiContainsTextMeshPro.since()
    {
        Some(("com.unity.ugui", "2.0.0"))
    } else {
        None
    }
}

/// Reads `package/package.json` directly from a gzipped `.tgz` tarball without unpacking it to
/// disk. Used to obtain the actual semver version of `local-tarball` dependencies.
fn read_tarball_package_json(tarball: &Path) -> Option<PackageJson> {
    let gzipped = std::fs::read(tarball).ok()?;
    let mut data = Vec::new();
    std::io::Read::read_to_end(
        &mut flate2::read::GzDecoder::new(gzipped.as_slice()),
        &mut data,
    )
    .ok()?;
    let entries = tar_entries(&data).ok()?;
    for (path, kind, contents) in entries {
        if !matches!(kind, b'0' | 0 | b'7') {
            continue;
        }
        let normalized = path.trim_start_matches("./");
        if normalized == "package/package.json" {
            let bytes = contents.strip_prefix(UTF8_BOM).unwrap_or(contents);
            return serde_json::from_slice(bytes).ok();
        }
    }
    None
}

/// The name in `root`'s package.json.
pub(crate) fn package_name(root: &Path) -> Option<String> {
    read_package_json(root).map(|json| json.name)
}

/// A tar archive's entries: path, type flag, contents. Reads ustar names with their prefix, GNU
/// long names (`L` entries, whatever the header's magic: npm's tarballs of Unity packages carry
/// `ustar\0 \0`, which stricter readers take for neither format) and PAX `path` records.
fn tar_entries(data: &[u8]) -> Result<Vec<(String, u8, &[u8])>> {
    fn field(bytes: &[u8]) -> &[u8] {
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        &bytes[..end]
    }
    fn octal(bytes: &[u8]) -> Result<usize> {
        let text = std::str::from_utf8(field(bytes))?.trim();
        if text.is_empty() {
            return Ok(0);
        }
        usize::from_str_radix(text, 8).with_context(|| format!("bad tar number `{text}`"))
    }
    let mut entries = Vec::new();
    let mut offset = 0;
    let mut long_name: Option<String> = None;
    while offset + 512 <= data.len() {
        let header = &data[offset..offset + 512];
        if header.iter().all(|&b| b == 0) {
            break;
        }
        let size = octal(&header[124..136])?;
        let kind = header[156];
        let start = offset + 512;
        let end = start + size;
        anyhow::ensure!(end <= data.len(), "a truncated tar entry");
        let contents = &data[start..end];
        offset = start + size.div_ceil(512) * 512;
        match kind {
            b'L' => {
                long_name = Some(String::from_utf8_lossy(field(contents)).into_owned());
                continue;
            }
            b'x' => {
                // PAX records: "<length> <key>=<value>\n".
                let text = String::from_utf8_lossy(contents);
                for record in text.split('\n') {
                    if let Some((_, pair)) = record.split_once(' ')
                        && let Some(path) = pair.strip_prefix("path=")
                    {
                        long_name = Some(path.to_string());
                    }
                }
                continue;
            }
            b'g' => continue,
            _ => {}
        }
        let path = match long_name.take() {
            Some(name) => name,
            None => {
                let name = String::from_utf8_lossy(field(&header[0..100])).into_owned();
                let prefix = if header[257..262] == *b"ustar" {
                    String::from_utf8_lossy(field(&header[345..500])).into_owned()
                } else {
                    String::new()
                };
                if prefix.is_empty() {
                    name
                } else {
                    format!("{prefix}/{name}")
                }
            }
        };
        entries.push((path, kind, contents));
    }
    Ok(entries)
}

fn read_package_json(root: &Path) -> Option<PackageJson> {
    let bytes = read_package_bytes(root).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// A package's `package.json`, without the UTF-8 byte order mark editors often save it with:
/// the Package Manager reads such a manifest (and the Editor compiles the package), where
/// serde_json rejects the mark.
fn read_package_bytes(root: &Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = std::fs::read(root.join("package.json"))?;
    if bytes.starts_with(UTF8_BOM) {
        bytes.drain(..UTF8_BOM.len());
    }
    Ok(bytes)
}

const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

struct IndexedCacheEntry {
    cache_idx: usize,
    root: PathBuf,
    suffix: String,
}

/// One-pass directory index over package cache roots (`user_package_dirs`, `Library/PackageCache`,
/// and the Unbound package store) so resolving N packages does O(caches + N) instead of O(N * entries)
/// `read_dir` scans and redundant `package.json` reads.
struct CacheDirIndex {
    store_cache_idx: usize,
    by_base: HashMap<String, Vec<IndexedCacheEntry>>,
    package_meta: HashMap<PathBuf, Option<(String, String)>>,
}

impl CacheDirIndex {
    fn scan(caches: &[PathBuf]) -> Self {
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

    fn record_store_entry(&mut self, name: &str, version: &str, root: PathBuf) {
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
    fn find_exact(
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
    fn find_git(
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

    fn find_in_caches(&mut self, name: &str, version: Option<&str>) -> Option<(PathBuf, String)> {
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

#[cfg(test)]
fn find_git(
    dirs: &[PathBuf],
    user: usize,
    name: &str,
    hash: Option<&str>,
) -> (Option<(PathBuf, String)>, Option<(PathBuf, String)>) {
    CacheDirIndex::scan(dirs).find_git(dirs.len(), user, name, hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_feature_defaults_select_stable_compatible_registry_versions() {
        let metadata = serde_json::json!({
            "dist-tags": {"latest": "18.0.1"},
            "versions": {
                "10.1.4": {"unity": "6000.0"},
                "10.2.4": {"unity": "6000.0"},
                "10.2.5-pre.1": {"unity": "6000.0"},
                "10.2.6": {"unity": "6000.0", "unityRelease": "80f1"},
                "10.3.0": {"unity": "6000.0"},
                "13.0.6": {"unity": "6000.3"},
                "18.0.1": {"unity": "7000.0", "unityRelease": "0a1"}
            }
        });
        let editor = UnityVersion::new(6000, 0, 71);
        assert_eq!(
            latest_feature_version(&metadata, editor, "10.2.2").as_deref(),
            Some("10.2.4")
        );
        assert_eq!(
            latest_feature_version(&metadata, UnityVersion::new(6000, 0, 80), "10.2.2").as_deref(),
            Some("10.2.6")
        );
        assert_eq!(
            latest_feature_version(&metadata, UnityVersion::new(6000, 3, 0), "13.0.0").as_deref(),
            Some("13.0.6")
        );
        let alpha: UnityVersion = "6000.0.0a1".parse().unwrap();
        assert_eq!(
            latest_feature_version(&metadata, alpha, "10.2.2").as_deref(),
            Some("10.2.4")
        );
    }

    #[test]
    fn feature_lock_depth_reflects_displaced_and_matching_manifest_versions() {
        let project =
            std::env::temp_dir().join(format!("unbound-feature-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&project);
        let manifest = project.join("Packages/manifest.json");
        let feature = project.join("feature");
        let member = project.join("member");
        write(
            &feature.join("package.json"),
            r#"{"name":"com.probe.feature","type":"feature","version":"1.0.0","dependencies":{"com.probe.member":"default"}}"#,
        );
        let shared = project.join("shared");
        let changed = project.join("changed");
        package(
            &member,
            "com.probe.member",
            "2.0.0",
            r#""com.probe.shared": "1.0.0", "com.probe.changed": "2.0.0""#,
        );
        package(&shared, "com.probe.shared", "1.0.0", "");
        package(&changed, "com.probe.changed", "2.0.0", "");
        let packages = [
            Package {
                name: "com.probe.feature".into(),
                root: feature,
                source: PackageSource::BuiltIn,
                version: "1.0.0".into(),
                testable: false,
                replaces: None,
                replaced_requested_version: None,
                compat_version: None,
                compat: None,
            },
            Package {
                name: "com.probe.member".into(),
                root: member,
                source: PackageSource::Registry,
                version: "2.0.0".into(),
                testable: false,
                replaces: None,
                replaced_requested_version: None,
                compat_version: None,
                compat: None,
            },
            Package {
                name: "com.probe.shared".into(),
                root: shared,
                source: PackageSource::Registry,
                version: "1.0.0".into(),
                testable: false,
                replaces: None,
                replaced_requested_version: None,
                compat_version: None,
                compat: None,
            },
            Package {
                name: "com.probe.changed".into(),
                root: changed,
                source: PackageSource::Registry,
                version: "2.0.0".into(),
                testable: false,
                replaces: None,
                replaced_requested_version: None,
                compat_version: None,
                compat: None,
            },
        ];
        let mut features = FeatureLock::default();
        features
            .recommendations
            .insert("com.probe.member".into(), "2.0.0".into());
        for (pin, expected_depth) in [("1.0.0", 1), ("2.0.0", 0)] {
            write(
                &manifest,
                &format!(
                    r#"{{"dependencies":{{"com.probe.feature":"1.0.0","com.probe.member":"{pin}"}}}}"#
                ),
            );
            if expected_depth == 1 {
                features
                    .displaced
                    .insert("com.probe.member".into(), vec!["com.probe.shared".into()]);
            } else {
                features.displaced.clear();
            }
            let text = lock_text(&project, &packages, &features).unwrap().unwrap();
            let lock: serde_json::Value = serde_json::from_str(&text).unwrap();
            let deps = &lock["dependencies"];
            assert_eq!(
                deps["com.probe.feature"]["dependencies"]["com.probe.member"],
                "2.0.0"
            );
            assert_eq!(deps["com.probe.member"]["depth"], expected_depth);
            assert_eq!(deps["com.probe.shared"]["depth"], 1);
            assert_eq!(deps["com.probe.changed"]["depth"], expected_depth + 1);
        }
        write(
            &manifest,
            r#"{"dependencies":{"com.probe.feature":"1.0.0","com.probe.member":"1.0.0"}}"#,
        );
        let err = lock_text(&project, &packages, &FeatureLock::default())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("com.probe.member"),
            "expected unresolved default member error, got: {err}"
        );
        std::fs::remove_dir_all(&project).unwrap();
    }

    #[test]
    fn package_json_with_a_byte_order_mark_is_read() {
        let root = std::env::temp_dir().join(format!("unbound-package-bom-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut text = UTF8_BOM.to_vec();
        text.extend_from_slice(
            br#"{"name":"com.probe.bom","version":"1.2.3","dependencies":{"com.probe.dep":"1.0.0"}}"#,
        );
        std::fs::write(root.join("package.json"), text).unwrap();
        let json = read_package_json(&root).unwrap();
        assert_eq!(json.name, "com.probe.bom");
        assert_eq!(json.version, "1.2.3");
        assert_eq!(
            json.dependencies.keys().collect::<Vec<_>>(),
            ["com.probe.dep"]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn ordinary_manifest_type_does_not_restrict_package_discovery() {
        let root =
            std::env::temp_dir().join(format!("unbound-package-null-type-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write(
            &root.join("package.json"),
            r#"{"name":"com.probe.local","version":"1.0.0","type":null}"#,
        );
        assert_eq!(read_package_json(&root).unwrap().name, "com.probe.local");
        assert_eq!(feature_default_members(&root).count(), 0);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn final_feature_graph_retracts_requests_of_a_replaced_version() {
        let root =
            std::env::temp_dir().join(format!("unbound-feature-graph-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = [
            (
                "com.probe.feature",
                "1.0.0",
                r#""com.probe.member":"default""#,
            ),
            ("com.probe.member", "2.0.0", ""),
            (
                "com.probe.other-root",
                "1.0.0",
                r#""com.probe.shared":"1.0.0""#,
            ),
            ("com.probe.shared", "2.0.0", ""),
            ("com.probe.removed", "1.0.0", ""),
        ];
        let mut resolution = Resolution::default();
        for (name, version, dependencies) in paths {
            let path = root.join(name);
            package(&path, name, version, dependencies);
            resolution.packages.push(Package {
                name: name.into(),
                version: version.into(),
                root: path,
                source: PackageSource::Registry,
                testable: false,
                replaces: None,
                replaced_requested_version: None,
                compat_version: None,
                compat: None,
            });
        }
        let direct = |name: &str, version: &str| {
            (
                name.into(),
                (version.into(), "registry".into(), None),
                false,
            )
        };
        let roots = [
            direct("com.probe.feature", "1.0.0"),
            direct("com.probe.member", "1.0.0"),
            direct("com.probe.other-root", "1.0.0"),
        ];
        let requests = feature_graph_requests(
            &resolution,
            &roots,
            &root.join("builtin"),
            None,
            None,
            UnityVersion::new(6000, 0, 71),
        );
        assert_eq!(
            requests
                .iter()
                .filter(|entry| entry.0 == "com.probe.shared")
                .map(|entry| entry.1.0.as_str())
                .collect::<Vec<_>>(),
            ["1.0.0"]
        );
        assert!(!requests.iter().any(|entry| entry.0 == "com.probe.removed"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Rewrites each lock the Editor wrote for a probe project from that project's manifest and
    /// packages (each package's `package.json` asking for what its lock entry lists), and expects
    /// the Editor's bytes: entry order, depths, sources, registries and layout.
    #[test]
    fn lock_files_are_written_as_the_editor_writes_them() {
        let projects = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/projects");
        for probe in [
            "gameinterop",
            "avoidance",
            "gamepad",
            "urp",
            "buildplayerhandlers",
        ] {
            let project = projects.join(probe);
            let committed =
                std::fs::read_to_string(project.join("Packages/packages-lock.json")).unwrap();
            let lock: serde_json::Value = serde_json::from_str(&committed).unwrap();
            let scratch =
                std::env::temp_dir().join(format!("unbound-lock-{probe}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&scratch);
            std::fs::create_dir_all(scratch.join("Packages")).unwrap();
            std::fs::copy(
                project.join("Packages/manifest.json"),
                scratch.join("Packages/manifest.json"),
            )
            .unwrap();
            let entries = Ordered::deserialize(&lock["dependencies"]).ok();
            assert!(entries.is_none(), "objects of objects are not strings");
            let mut packages = Vec::new();
            for (name, entry) in lock["dependencies"].as_object().unwrap() {
                let source = entry["source"].as_str().unwrap();
                let version = entry["version"].as_str().unwrap();
                let root = match source {
                    "embedded" => scratch
                        .join("Packages")
                        .join(version.strip_prefix("file:").unwrap()),
                    _ => scratch.join("cache").join(name),
                };
                std::fs::create_dir_all(&root).unwrap();
                // The dependencies in the lock's order, which is the package.json's.
                let start = committed.find(&format!("\"{name}\": {{")).unwrap();
                let block = &committed[start..];
                let deps = &block
                    [block.find("\"dependencies\": {").unwrap()..block.find('}').unwrap() + 1];
                std::fs::write(
                    root.join("package.json"),
                    format!("{{\"name\": \"{name}\", \"version\": \"{version}\", {deps}}}"),
                )
                .unwrap();
                packages.push(Package {
                    name: name.clone(),
                    version: version.to_string(),
                    source: match source {
                        "embedded" => PackageSource::Embedded,
                        "builtin" => PackageSource::BuiltIn,
                        "registry" => PackageSource::Registry,
                        other => panic!("{probe}: no {other} packages expected"),
                    },
                    root,
                    testable: false,
                    replaces: None,
                    replaced_requested_version: None,
                    compat_version: None,
                    compat: None,
                });
            }
            // Resolution order is not the lock's.
            packages.reverse();
            assert_eq!(
                lock_text(&scratch, &packages, &FeatureLock::default())
                    .unwrap()
                    .as_deref(),
                Some(committed.as_str()),
                "{probe}"
            );
            std::fs::remove_dir_all(&scratch).unwrap();
        }
    }

    #[test]
    fn a_git_package_leaves_the_lock_unwritten() {
        let scratch = std::env::temp_dir().join(format!("unbound-lock-git-{}", std::process::id()));
        std::fs::create_dir_all(scratch.join("Packages")).unwrap();
        std::fs::write(
            scratch.join("Packages/manifest.json"),
            "{\"dependencies\": {\"a\": \"https://x/a.git\"}}",
        )
        .unwrap();
        let git = Package {
            name: "a".into(),
            version: "1.0.0".into(),
            source: PackageSource::Git,
            root: scratch.join("a"),
            testable: false,
            replaces: None,
            replaced_requested_version: None,
            compat_version: None,
            compat: None,
        };
        assert_eq!(
            lock_text(&scratch, &[git], &FeatureLock::default()).unwrap(),
            None
        );
        std::fs::remove_dir_all(&scratch).unwrap();
    }

    /// An embedded package the manifest does not name brings what it asks for into the lock
    /// (tests/projects/packageresolve: Timeline and Settings Manager, which only it asks for).
    #[test]
    fn what_only_an_embedded_package_asks_for_is_locked() {
        let scratch =
            std::env::temp_dir().join(format!("unbound-lock-embedded-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        let embedded = scratch.join("Packages/com.probe.own");
        let timeline = scratch.join("cache/com.unity.timeline");
        std::fs::create_dir_all(&embedded).unwrap();
        std::fs::create_dir_all(&timeline).unwrap();
        std::fs::write(
            scratch.join("Packages/manifest.json"),
            "{\"dependencies\": {}}",
        )
        .unwrap();
        std::fs::write(
            embedded.join("package.json"),
            "{\"name\": \"com.probe.own\", \"version\": \"1.0.0\", \
             \"dependencies\": {\"com.unity.timeline\": \"1.7.0\"}}",
        )
        .unwrap();
        std::fs::write(
            timeline.join("package.json"),
            "{\"name\": \"com.unity.timeline\", \"version\": \"1.8.10\", \"dependencies\": {}}",
        )
        .unwrap();
        let package = |name: &str, version: &str, source, root: &Path| Package {
            name: name.into(),
            version: version.into(),
            source,
            root: root.to_path_buf(),
            testable: false,
            replaces: None,
            replaced_requested_version: None,
            compat_version: None,
            compat: None,
        };
        let packages = [
            package(
                "com.unity.timeline",
                "1.8.10",
                PackageSource::Registry,
                &timeline,
            ),
            package("com.probe.own", "1.0.0", PackageSource::Embedded, &embedded),
        ];
        let text = lock_text(&scratch, &packages, &FeatureLock::default())
            .unwrap()
            .unwrap();
        let lock: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(lock["dependencies"]["com.probe.own"]["depth"], 0);
        assert_eq!(
            lock["dependencies"]["com.unity.timeline"]["version"],
            "1.8.10"
        );
        assert_eq!(lock["dependencies"]["com.unity.timeline"]["depth"], 1);
        std::fs::remove_dir_all(&scratch).unwrap();
    }

    fn header(name: &str, size: usize, kind: u8, magic: &[u8; 8], prefix: &str) -> Vec<u8> {
        let mut h = vec![0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        let size = format!("{size:011o}\0");
        h[124..136].copy_from_slice(size.as_bytes());
        h[156] = kind;
        h[257..265].copy_from_slice(magic);
        h[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
        h
    }

    fn padded(data: &[u8]) -> Vec<u8> {
        let mut v = data.to_vec();
        v.resize(data.len().div_ceil(512) * 512, 0);
        v
    }

    /// npm's tarballs of Unity packages: a GNU long name under the magic `ustar\0 \0`, whose
    /// truncated 100-byte name equals another entry's.
    #[test]
    fn long_names_under_any_magic_and_ustar_prefixes() {
        let odd = b"ustar\0 \0";
        let long = "package/".to_string() + &"a".repeat(92) + ".meta";
        let mut tar = Vec::new();
        tar.extend(header(&long[..100], 3, b'0', odd, ""));
        tar.extend(padded(b"one"));
        tar.extend(header("././@LongLink", long.len() + 1, b'L', odd, ""));
        tar.extend(padded(format!("{long}\0").as_bytes()));
        tar.extend(header(&long[..100], 3, b'0', odd, ""));
        tar.extend(padded(b"two"));
        tar.extend(header("file.txt", 5, b'0', b"ustar\x0000", "package/dir"));
        tar.extend(padded(b"three"));
        tar.extend(vec![0u8; 1024]);
        let entries = tar_entries(&tar).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].0, long[..100]);
        assert_eq!(entries[1].0, long);
        assert_eq!(entries[1].2, b"two");
        assert_eq!(entries[2].0, "package/dir/file.txt");
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn package(dir: &Path, name: &str, version: &str, dependencies: &str) {
        write(
            &dir.join("package.json"),
            &format!(
                r#"{{"name": "{name}", "version": "{version}", "dependencies": {{{dependencies}}}}}"#
            ),
        );
    }

    /// A lock-less project: an embedded package asks for `com.example.dep`, `com.example.free` and
    /// `com.example.direct` 1.0.0, the project for `com.example.direct` 1.0.0 too; the installation's manifest names 2.0.0 as
    /// each one's minimum but `com.example.free`'s (which has a version only).
    fn minimum_project(root: &Path) -> (PathBuf, UnityInstall) {
        let _ = std::fs::remove_dir_all(root);
        let project = root.join("project");
        write(
            &project.join("Packages/manifest.json"),
            r#"{"dependencies": {"com.example.direct": "1.0.0"}}"#,
        );
        package(
            &project.join("Packages/com.example.embedded"),
            "com.example.embedded",
            "1.0.0",
            r#""com.example.dep": "1.0.0", "com.example.free": "1.0.0", "com.example.direct": "1.0.0""#,
        );
        let cache = project.join("Library/PackageCache");
        for name in ["com.example.dep", "com.example.direct", "com.example.free"] {
            for version in ["1.0.0", "2.0.0"] {
                package(&cache.join(format!("{name}@{version}")), name, version, "");
            }
        }
        let data = root.join("Data");
        write(
            &data.join("Resources/PackageManager/Editor/manifest.json"),
            r#"{"packages": {"com.example.dep": {"minimumVersion": "2.0.0", "version": "2.0.0"},
                "com.example.direct": {"minimumVersion": "2.0.0"}, "com.example.free": {"version": "2.0.0"}}}"#,
        );
        let install = UnityInstall {
            data,
            version: unbound_compat::UnityVersion::new(6000, 0, 71),
        };
        (project, install)
    }

    fn versions(resolution: &Resolution) -> BTreeMap<String, String> {
        resolution
            .packages
            .iter()
            .map(|p| (p.name.clone(), p.version.clone()))
            .collect()
    }

    #[test]
    fn lockless_packages_take_the_editors_minimum_where_the_release_does() {
        let root = std::env::temp_dir().join(format!("unbound-minimums-{}", std::process::id()));
        let (project, install) = minimum_project(&root);
        let measured = PackageResolutionRules {
            editor_minimum_versions: true,
            ..PackageResolutionRules::default()
        };
        let raised = versions(&resolve(&project, &install, measured).unwrap());
        assert_eq!(raised["com.example.dep"], "2.0.0");
        // The project's own dependency keeps the version it names, also when a package asks for it.
        assert_eq!(raised["com.example.direct"], "1.0.0");
        // A package with a version but no minimum keeps the version asked for.
        assert_eq!(raised["com.example.free"], "1.0.0");
        // Releases without the rule keep the highest version asked for.
        let kept =
            versions(&resolve(&project, &install, PackageResolutionRules::default()).unwrap());
        assert_eq!(kept["com.example.dep"], "1.0.0");
        assert_eq!(kept["com.example.direct"], "1.0.0");
        // A lock decides on its own.
        write(
            &project.join("Packages/packages-lock.json"),
            r#"{"dependencies": {"com.example.dep": {"version": "1.0.0", "source": "registry"}}}"#,
        );
        let locked = versions(&resolve(&project, &install, measured).unwrap());
        assert_eq!(locked["com.example.dep"], "1.0.0");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Test assemblies build for an embedded package and those the manifest lists in `testables`.
    #[test]
    fn embedded_and_listed_packages_are_testable() {
        let root = std::env::temp_dir().join(format!("unbound-testables-{}", std::process::id()));
        let (project, install) = minimum_project(&root);
        write(
            &project.join("Packages/manifest.json"),
            r#"{"dependencies": {"com.example.direct": "1.0.0"}, "testables": ["com.example.free"]}"#,
        );
        let resolution = resolve(&project, &install, PackageResolutionRules::default()).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        let testable: BTreeMap<&str, bool> = resolution
            .packages
            .iter()
            .map(|p| (p.name.as_str(), p.testable))
            .collect();
        assert!(testable["com.example.embedded"]);
        assert!(testable["com.example.free"]);
        assert!(!testable["com.example.dep"]);
        assert!(!testable["com.example.direct"]);
    }

    #[test]
    fn versions_compare_by_number_then_release() {
        assert!(newer("1.10.0", "1.9.3"));
        assert!(newer("2.0.0", "2.0.0-pre.1"));
        assert!(!newer("1.2.0", "1.2.0"));
    }

    /// A gzipped npm tarball of `files` under `package/`.
    fn npm_tarball(files: &[(&str, &str)]) -> Vec<u8> {
        let mut tar = Vec::new();
        for (path, text) in files {
            tar.extend(header(
                &format!("package/{path}"),
                text.len(),
                b'0',
                b"ustar\x0000",
                "",
            ));
            tar.extend(padded(text.as_bytes()));
        }
        tar.extend(vec![0u8; 1024]);
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut encoder, &tar).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn local_tarballs_are_unpacked_by_their_contents() {
        let dir = std::env::temp_dir().join(format!("unbound-tarball-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = dir.join("store");
        let tarball = dir.join("com.test.local-1.0.0.tgz");
        let package =
            |version: &str| format!(r#"{{"name": "com.test.local", "version": "{version}"}}"#);
        let write = |version: &str, marker: &str| {
            std::fs::write(
                &tarball,
                npm_tarball(&[("package.json", &package(version)), ("Marker.txt", marker)]),
            )
            .unwrap();
            let file = std::fs::File::options().write(true).open(&tarball).unwrap();
            file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000))
                .unwrap();
        };
        write("1.0.0", "one");
        let first = unpack_local_tarball(&tarball, &store, "com.test.local").unwrap();
        assert_eq!(
            std::fs::read_to_string(first.join("Marker.txt")).unwrap(),
            "one"
        );
        assert!(first.starts_with(store.join("tarballs")));
        // Replaced by an archive of the same size and time: unpacked again.
        write("1.0.0", "two");
        let second = unpack_local_tarball(&tarball, &store, "com.test.local").unwrap();
        assert_ne!(first, second);
        assert_eq!(
            std::fs::read_to_string(second.join("Marker.txt")).unwrap(),
            "two"
        );
        // The same contents again: the first entry.
        write("1.0.0", "one");
        assert_eq!(
            unpack_local_tarball(&tarball, &store, "com.test.local").unwrap(),
            first
        );
        // An archive of another package, or not an archive, fails.
        assert!(unpack_local_tarball(&tarball, &store, "com.test.other").is_err());
        std::fs::write(&tarball, b"not a tarball").unwrap();
        assert!(unpack_local_tarball(&tarball, &store, "com.test.local").is_err());
        assert!(unpack_local_tarball(&dir.join("absent.tgz"), &store, "com.test.local").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A git package's folder in the project's cache is taken only when its name holds the lock's
    /// commit (the Editor names it `<name>@<the commit's first 12 hexadecimal digits>`); a
    /// folder of another commit is kept as the fallback, one without a commit in the name is taken
    /// from the user's directories only, and without a locked commit any folder is taken.
    #[test]
    fn git_package_folders_are_taken_for_the_locked_commit() {
        let root = std::env::temp_dir().join(format!("unbound-git-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let user = root.join("user");
        let cache = root.join("Library/PackageCache");
        let name = "com.example.git";
        package(
            &cache.join(format!("{name}@aaaaaaaaaaaa")),
            name,
            "1.0.0",
            "",
        );
        package(
            &cache.join(format!("{name}@bbbbbbbbbbbb")),
            name,
            "2.0.0",
            "",
        );
        let locked_a = "aaaaaaaaaaaa1111111111111111111111111111";
        let locked_c = "cccccccccccc1111111111111111111111111111";
        let dirs = vec![user.clone(), cache.clone()];

        let (locked, other) = find_git(&dirs, 1, name, Some(locked_a));
        assert_eq!(locked.map(|(_, v)| v).as_deref(), Some("1.0.0"));
        assert!(other.is_none());
        // Upper-case hashes name the same commit.
        let upper = locked_a.to_ascii_uppercase();
        let (locked, _) = find_git(&dirs, 1, name, Some(&upper));
        assert_eq!(locked.map(|(_, v)| v).as_deref(), Some("1.0.0"));

        let (locked, other) = find_git(&dirs, 1, name, Some(locked_c));
        assert!(locked.is_none(), "no cached folder holds the lock's commit");
        assert_eq!(other.map(|(_, v)| v).as_deref(), Some("1.0.0"));

        let (locked, _) = find_git(&dirs, 1, name, None);
        assert_eq!(locked.map(|(_, v)| v).as_deref(), Some("1.0.0"));

        // A folder without a commit: the user's is taken, the project cache's is not.
        package(&cache.join(name), name, "3.0.0", "");
        let (locked, other) = find_git(&dirs, 1, name, Some(locked_c));
        assert!(locked.is_none());
        assert!(other.is_some());
        package(&user.join(name), name, "4.0.0", "");
        let (locked, _) = find_git(&dirs, 1, name, Some(locked_c));
        assert_eq!(locked.map(|(_, v)| v).as_deref(), Some("4.0.0"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn file_dependencies_name_folders_or_tarballs_relative_to_packages() {
        assert!(is_tarball("file:../LocalPackages/a-1.0.0.tgz"));
        assert!(is_tarball("file:/abs/A.TAR.GZ"));
        assert!(!is_tarball("file:../my_package_folder"));
        let packages = Path::new("/project/Packages");
        assert_eq!(
            local_path(packages, "file:../x.tgz"),
            Path::new("/project/Packages/../x.tgz")
        );
        assert_eq!(
            local_path(packages, "file:/abs/x.tgz"),
            Path::new("/abs/x.tgz")
        );
    }

    fn serve_registry(
        responses: BTreeMap<String, String>,
    ) -> (
        String,
        std::sync::Arc<std::sync::atomic::AtomicBool>,
        std::thread::JoinHandle<()>,
    ) {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !stop_thread.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    continue;
                };
                let _ = stream.set_nonblocking(false);
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (status, body) = match responses.get(path) {
                    Some(body) => ("200 OK", body.as_str()),
                    None => ("404 Not Found", "{}"),
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        (format!("http://{addr}"), stop, handle)
    }

    #[test]
    fn feature_reconcile_converges_without_alternating_on_self_upgrading_cycle() {
        let root =
            std::env::temp_dir().join(format!("unbound-feature-cycle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut responses = BTreeMap::new();
        responses.insert(
            "/com.probe.member".into(),
            r#"{"versions":{"1.0.0":{"unity":"6000.0"}}}"#.into(),
        );
        let (registry, stop, server) = serve_registry(responses);
        let project = root.join("project");
        write(
            &project.join("Packages/manifest.json"),
            &format!(
                r#"{{"scopedRegistries":[{{"name":"test","url":"{registry}","scopes":["com.probe"]}}],"dependencies":{{"com.probe.feature":"1.0.0","com.probe.root":"1.0.0"}}}}"#
            ),
        );
        let data = root.join("Data");
        write(
            &data.join("Resources/PackageManager/BuiltInPackages/com.probe.feature/package.json"),
            r#"{"name":"com.probe.feature","type":"feature","version":"1.0.0","dependencies":{"com.probe.member":"default"}}"#,
        );
        write(
            &data.join("Resources/PackageManager/Editor/manifest.json"),
            r#"{"packages":{"com.probe.member":{"version":"1.0.0"}}}"#,
        );
        let cache = project.join("Library/PackageCache");
        package(
            &cache.join("com.probe.member@1.0.0"),
            "com.probe.member",
            "1.0.0",
            "",
        );
        package(
            &cache.join("com.probe.root@1.0.0"),
            "com.probe.root",
            "1.0.0",
            r#""com.probe.cycle":"1.0.0","com.probe.aa-collateral":"1.0.0""#,
        );
        package(
            &cache.join("com.probe.cycle@1.0.0"),
            "com.probe.cycle",
            "1.0.0",
            r#""com.probe.helper":"1.0.0""#,
        );
        package(
            &cache.join("com.probe.helper@1.0.0"),
            "com.probe.helper",
            "1.0.0",
            r#""com.probe.cycle":"2.0.0","com.probe.aa-collateral":"2.0.0""#,
        );
        package(
            &cache.join("com.probe.aa-collateral@1.0.0"),
            "com.probe.aa-collateral",
            "1.0.0",
            "",
        );
        package(
            &cache.join("com.probe.aa-collateral@2.0.0"),
            "com.probe.aa-collateral",
            "2.0.0",
            "",
        );
        package(
            &cache.join("com.probe.cycle@2.0.0"),
            "com.probe.cycle",
            "2.0.0",
            "",
        );
        let install = UnityInstall {
            data,
            version: UnityVersion::new(6000, 0, 71),
        };
        let rules = PackageResolutionRules {
            builtin_feature_defaults: true,
            ..PackageResolutionRules::default()
        };
        let resolution = resolve(&project, &install, rules).unwrap();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = server.join();
        let selected = versions(&resolution);
        assert_eq!(
            selected.get("com.probe.cycle").map(String::as_str),
            Some("2.0.0")
        );
        assert_eq!(
            selected.get("com.probe.aa-collateral").map(String::as_str),
            Some("1.0.0")
        );
        assert!(!selected.contains_key("com.probe.helper"));
        assert!(resolution.missing.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn feature_lock_refuses_to_write_default_when_registry_lookup_fails() {
        let root = std::env::temp_dir().join(format!(
            "unbound-feature-unresolved-lock-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let (registry, stop, server) = serve_registry(BTreeMap::new());
        let project = root.join("project");
        write(
            &project.join("Packages/manifest.json"),
            &format!(
                r#"{{"scopedRegistries":[{{"name":"test","url":"{registry}","scopes":["com.probe"]}}],"dependencies":{{"com.probe.feature":"1.0.0","com.probe.member":"1.0.0"}}}}"#
            ),
        );
        let data = root.join("Data");
        write(
            &data.join("Resources/PackageManager/BuiltInPackages/com.probe.feature/package.json"),
            r#"{"name":"com.probe.feature","type":"feature","version":"1.0.0","dependencies":{"com.probe.member":"default"}}"#,
        );
        write(
            &data.join("Resources/PackageManager/Editor/manifest.json"),
            r#"{"packages":{"com.probe.member":{"version":"1.0.0"}}}"#,
        );
        package(
            &project.join("Library/PackageCache/com.probe.member@1.0.0"),
            "com.probe.member",
            "1.0.0",
            "",
        );
        let install = UnityInstall {
            data,
            version: UnityVersion::new(6000, 0, 71),
        };
        let rules = PackageResolutionRules {
            builtin_feature_defaults: true,
            ..PackageResolutionRules::default()
        };
        let resolution = resolve(&project, &install, rules).unwrap();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = server.join();
        assert!(resolution.missing.is_empty());
        assert!(resolution.inexact.is_empty());
        let err = lock_text(&project, &resolution.packages, &resolution.feature_lock)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("com.probe.feature") && err.contains("com.probe.member"),
            "expected unresolved feature default error, got: {err}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn feature_reconcile_does_not_memoize_missing_candidates_hiding_later_fallback() {
        let pid = std::process::id();
        let root = std::env::temp_dir().join(format!("unbound-feature-miss-{pid}"));
        let _ = std::fs::remove_dir_all(&root);
        let late = format!("com.probe.late-{pid}");
        let store_entry = crate::cache_root()
            .join("packages")
            .join(format!("{late}@2.0.0"));
        let _ = std::fs::remove_dir_all(&store_entry);

        let mut responses = BTreeMap::new();
        responses.insert(
            "/com.probe.member".into(),
            r#"{"versions":{"1.0.0":{"unity":"6000.0"}}}"#.into(),
        );
        let (registry, stop, server) = serve_registry(responses);
        let project = root.join("project");
        write(
            &project.join("Packages/manifest.json"),
            &format!(
                r#"{{"scopedRegistries":[{{"name":"test","url":"{registry}","scopes":["com.probe"]}}],"dependencies":{{"com.probe.feature":"1.0.0","com.probe.mid":"1.0.0","com.probe.zzz":"1.0.0"}}}}"#
            ),
        );
        let data = root.join("Data");
        let bundled = data.join("Resources/PackageManager/Editor");
        write(
            &data.join("Resources/PackageManager/BuiltInPackages/com.probe.feature/package.json"),
            r#"{"name":"com.probe.feature","type":"feature","version":"1.0.0","dependencies":{"com.probe.member":"default"}}"#,
        );
        write(
            &bundled.join("manifest.json"),
            r#"{"packages":{"com.probe.member":{"version":"1.0.0"}}}"#,
        );
        // Bundled tarball unpacked into the store only when provisional com.probe.mid@1.0.0 runs.
        std::fs::write(
            bundled.join(format!("{late}-2.0.0.tgz")),
            npm_tarball(&[(
                "package.json",
                &format!(r#"{{"name":"{late}","version":"2.0.0","dependencies":{{}}}}"#),
            )]),
        )
        .unwrap();
        let cache = project.join("Library/PackageCache");
        // Queue pops in reverse key order: zzz (asks for late@1.0.0 -> initial miss),
        // mid@1.0.0 (unpacks bundled late@2.0.0), then feature -> member@1.0.0 -> mid@2.0.0
        // (replaces mid@1.0.0 and drops its late@2.0.0 request).
        package(
            &cache.join("com.probe.zzz@1.0.0"),
            "com.probe.zzz",
            "1.0.0",
            &format!(r#""{late}":"1.0.0""#),
        );
        package(
            &cache.join("com.probe.member@1.0.0"),
            "com.probe.member",
            "1.0.0",
            r#""com.probe.mid":"2.0.0""#,
        );
        package(
            &cache.join("com.probe.mid@1.0.0"),
            "com.probe.mid",
            "1.0.0",
            &format!(r#""{late}":"2.0.0""#),
        );
        package(
            &cache.join("com.probe.mid@2.0.0"),
            "com.probe.mid",
            "2.0.0",
            "",
        );
        let install = UnityInstall {
            data,
            version: UnityVersion::new(6000, 0, 71),
        };
        let rules = PackageResolutionRules {
            builtin_feature_defaults: true,
            ..PackageResolutionRules::default()
        };
        let resolution = resolve(&project, &install, rules).unwrap();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = server.join();
        let _ = std::fs::remove_dir_all(&store_entry);
        let _ = std::fs::remove_dir_all(&root);
        let selected = versions(&resolution);
        assert_eq!(selected.get(&late).map(String::as_str), Some("2.0.0"));
        assert!(resolution.missing.is_empty());
        assert!(resolution.inexact.contains(&(late, "1.0.0".to_string())));
    }

    #[test]
    fn edited_manifest_resolves_new_dependency_and_updates_lock_text() {
        let pid = std::process::id();
        let root = std::env::temp_dir().join(format!("unbound-manifest-edit-{pid}"));
        let _ = std::fs::remove_dir_all(&root);
        let project = root.join("project");
        let cache = project.join("Library/PackageCache");
        package(
            &cache.join("com.probe.alpha@1.0.0"),
            "com.probe.alpha",
            "1.0.0",
            "",
        );
        package(
            &cache.join("com.probe.beta@2.1.0"),
            "com.probe.beta",
            "2.1.0",
            "",
        );
        let install = UnityInstall {
            data: root.join("Data"),
            version: UnityVersion::new(6000, 0, 71),
        };
        std::fs::create_dir_all(install.builtin_packages_dir()).unwrap();

        // Initial manifest has only com.probe.alpha.
        write(
            &project.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.probe.alpha":"1.0.0"}}"#,
        );
        let first = resolve(&project, &install, PackageResolutionRules::default()).unwrap();
        let first_lock = lock_text(&project, &first.packages, &first.feature_lock)
            .unwrap()
            .unwrap();
        assert!(first_lock.contains("\"com.probe.alpha\""));
        assert!(!first_lock.contains("\"com.probe.beta\""));

        // Edit manifest.json to add com.probe.beta; re-resolving updates lock_text cleanly.
        write(
            &project.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.probe.alpha":"1.0.0","com.probe.beta":"2.1.0"}}"#,
        );
        let second = resolve(&project, &install, PackageResolutionRules::default()).unwrap();
        let second_lock = lock_text(&project, &second.packages, &second.feature_lock)
            .unwrap()
            .unwrap();
        assert!(second_lock.contains("\"com.probe.alpha\""));
        assert!(second_lock.contains("\"com.probe.beta\""));
        assert!(second_lock.contains("\"version\": \"2.1.0\""));

        let _ = std::fs::remove_dir_all(&root);
    }

    fn write_unbound_pkg(
        store: &Path,
        folder: &str,
        name: &str,
        version: &str,
        deps_json: &str,
        compat_json: Option<&str>,
    ) -> PathBuf {
        let dir = store.join(folder);
        package(&dir, name, version, deps_json);
        if let Some(compat) = compat_json {
            write(&dir.join("unbound-compat.json"), compat);
        }
        dir
    }

    #[test]
    fn provider_modes_selection_overrides_and_zero_manifest_mutation() {
        let root = std::env::temp_dir().join(format!(
            "unbound-provider-switch-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let project = root.join("project");
        let unbound_store = root.join("unbound-packages");
        let install = UnityInstall {
            data: root.join("UnityEditor/Data"),
            version: UnityVersion::new(6000, 0, 71),
        };
        let builtin = install.builtin_packages_dir();
        let pkg_cache = project.join("Library/PackageCache");

        // Built-in engine module (must never be flagged in strict unbound mode).
        package(
            &builtin.join("com.unity.modules.core"),
            "com.unity.modules.core",
            "1.0.0",
            "",
        );
        // Cached Unity packages.
        package(
            &pkg_cache.join("com.unity.sample@2.7.6"),
            "com.unity.sample",
            "2.7.6",
            "",
        );
        package(
            &pkg_cache.join("com.unity.other@1.2.0"),
            "com.unity.other",
            "1.2.0",
            "",
        );

        // Unbound clean-room store: two versions of com.unbound.sample + a transitive helper.
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.sample@1.24",
            "com.unbound.sample",
            "1.24.0",
            "",
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.sample",
                    "compatVersion": "1.24.0",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.sample@2.9",
            "com.unbound.sample",
            "2.9.0",
            r#""com.unbound.helper": "1.0.0""#,
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.sample",
                    "compatVersion": "2.9.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.helper",
            "com.unbound.helper",
            "1.0.0",
            "",
            None,
        );

        let manifest_text = r#"{
  "dependencies": {
    "com.unity.modules.core": "1.0.0",
    "com.unity.sample": "2.7.6",
    "com.unity.other": "1.2.0"
  }
}
"#;
        let lock_text_orig = r#"{
  "dependencies": {
    "com.unity.sample": {
      "version": "2.7.6",
      "depth": 0,
      "source": "registry",
      "dependencies": {},
      "url": "https://packages.unity.com"
    },
    "com.unity.other": {
      "version": "1.2.0",
      "depth": 0,
      "source": "registry",
      "dependencies": {},
      "url": "https://packages.unity.com"
    },
    "com.unity.modules.core": {
      "version": "1.0.0",
      "depth": 0,
      "source": "builtin",
      "dependencies": {}
    }
  }
}
"#;
        write(&project.join("Packages/manifest.json"), manifest_text);
        write(&project.join("Packages/packages-lock.json"), lock_text_orig);

        // 1. unity mode ignores com.unbound.* stores and resolves Unity packages normally.
        let unity_policy = PackagePolicy {
            provider: PackageProvider::Unity,
            overrides: BTreeMap::new(),
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let unity_res = resolve_with_policy(
            &project,
            &install,
            PackageResolutionRules::default(),
            &unity_policy,
        )
        .unwrap();
        assert!(unity_res.unreplaced_unity.is_empty());
        assert!(
            unity_res
                .packages
                .iter()
                .any(|p| p.name == "com.unity.sample" && p.source == PackageSource::Registry)
        );
        assert!(
            !unity_res
                .packages
                .iter()
                .any(|p| p.name == "com.unbound.sample")
        );

        // 2. hybrid mode replaces com.unity.sample -> com.unbound.sample@2.9 (plus transitive
        //    com.unbound.helper), and falls back to Unity for com.unity.other.
        let hybrid_policy = PackagePolicy {
            provider: PackageProvider::Hybrid,
            overrides: BTreeMap::new(),
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let hybrid_res = resolve_with_policy(
            &project,
            &install,
            PackageResolutionRules::default(),
            &hybrid_policy,
        )
        .unwrap();
        assert!(hybrid_res.unreplaced_unity.is_empty());
        let replaced = hybrid_res
            .packages
            .iter()
            .find(|p| p.name == "com.unbound.sample")
            .expect("replaced sample");
        assert_eq!(replaced.source, PackageSource::Unbound);
        assert_eq!(replaced.version, "2.9.0");
        assert_eq!(replaced.replaces.as_deref(), Some("com.unity.sample"));
        assert_eq!(
            replaced.replaced_requested_version.as_deref(),
            Some("2.7.6")
        );
        assert_eq!(replaced.compat_version.as_deref(), Some("2.9.0"));
        assert!(
            hybrid_res
                .packages
                .iter()
                .any(|p| p.name == "com.unbound.helper" && p.source == PackageSource::Unbound)
        );
        assert!(
            hybrid_res
                .packages
                .iter()
                .any(|p| p.name == "com.unity.other" && p.source == PackageSource::Registry)
        );
        // lock_text must never write com.unbound.* into packages-lock.json.
        assert_eq!(
            lock_text(&project, &hybrid_res.packages, &hybrid_res.feature_lock).unwrap(),
            None
        );

        // 3. unbound strict mode records com.unity.other in unreplaced_unity while allowing
        //    com.unity.modules.core.
        let strict_policy = PackagePolicy {
            provider: PackageProvider::Unbound,
            overrides: BTreeMap::new(),
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let strict_res = resolve_with_policy(
            &project,
            &install,
            PackageResolutionRules::default(),
            &strict_policy,
        )
        .unwrap();
        assert_eq!(strict_res.unreplaced_unity.len(), 1);
        assert_eq!(strict_res.unreplaced_unity[0].name, "com.unity.other");
        assert_eq!(strict_res.unreplaced_unity[0].requested_major_minor, "1.2");
        assert!(
            strict_res
                .packages
                .iter()
                .any(|p| p.name == "com.unity.modules.core")
        );
        let msg = format_unreplaced_unity_error(&strict_res.unreplaced_unity);
        assert!(msg.contains("com.unity.other"));
        assert!(msg.contains("1.2"));

        // 4. Explicit override `com.unity.other=unbound` fails loudly even when global is `unity`.
        let mut override_map = BTreeMap::new();
        override_map.insert("com.unity.other".into(), PackageProvider::Unbound);
        let override_policy = PackagePolicy {
            provider: PackageProvider::Unity,
            overrides: override_map,
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let override_res = resolve_with_policy(
            &project,
            &install,
            PackageResolutionRules::default(),
            &override_policy,
        )
        .unwrap();
        assert_eq!(override_res.unreplaced_unity.len(), 1);
        assert_eq!(override_res.unreplaced_unity[0].name, "com.unity.other");
        assert!(override_res.unreplaced_unity[0].explicit_override);

        // 5. Project manifest.json and packages-lock.json are byte-for-byte untouched.
        assert_eq!(
            std::fs::read_to_string(project.join("Packages/manifest.json")).unwrap(),
            manifest_text
        );
        assert_eq!(
            std::fs::read_to_string(project.join("Packages/packages-lock.json")).unwrap(),
            lock_text_orig
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unbound_version_selection_respects_major_boundary_and_prefers_exact_minor() {
        let root = std::env::temp_dir().join(format!(
            "unbound-ver-select-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let store = root.join("store");

        // Only v2.9 exists initially: 1.24.0 must NOT match across major boundary.
        write_unbound_pkg(
            &store,
            "com.unbound.addr@2.9",
            "com.unbound.addr",
            "2.9.0",
            "",
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.addressables",
                    "compatVersion": "2.9.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        let idx = UnboundPackageIndex::scan(std::slice::from_ref(&store));
        assert!(
            idx.select_replacement("com.unity.addressables", "1.24.0")
                .is_err()
        );
        assert_eq!(
            idx.select_replacement("com.unity.addressables", "2.7.6")
                .unwrap()
                .compat_version,
            "2.9.0"
        );

        // Add @1.24 and @2.7: 1.24.5 picks @1.24; 2.7.6 prefers exact minor @2.7; 2.8.0 picks
        // highest matching in major 2 (@2.9).
        write_unbound_pkg(
            &store,
            "com.unbound.addr@1.24",
            "com.unbound.addr",
            "1.24.0",
            "",
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.addressables",
                    "compatVersion": "1.24.0",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        write_unbound_pkg(
            &store,
            "com.unbound.addr@2.7",
            "com.unbound.addr",
            "2.7.0",
            "",
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.addressables",
                    "compatVersion": "2.7.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        let idx2 = UnboundPackageIndex::scan(std::slice::from_ref(&store));
        assert_eq!(
            idx2.select_replacement("com.unity.addressables", "1.24.5")
                .unwrap()
                .compat_version,
            "1.24.0"
        );
        assert_eq!(
            idx2.select_replacement("com.unity.addressables", "2.7.6")
                .unwrap()
                .compat_version,
            "2.7.0"
        );
        assert_eq!(
            idx2.select_replacement("com.unity.addressables", "2.8.0")
                .unwrap()
                .compat_version,
            "2.9.0"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn policy_precedence_layers_and_toml_config() {
        let root = std::env::temp_dir().join(format!(
            "unbound-policy-prec-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        write(
            &root.join(PROJECT_PROVIDER_CONFIG),
            r#"
provider = "hybrid"

[overrides]
"com.unity.a" = "unbound"
"com.unity.b" = "unbound"
"com.unity.c" = "unity"
"#,
        );
        let proj_cfg = PackagePolicy::load_project_config(&root).unwrap();
        assert_eq!(proj_cfg.provider, Some(PackageProvider::Hybrid));

        // Precedence: CLI override > Env override > TOML override > CLI provider > Env provider > TOML provider > default.
        let policy = PackagePolicy::from_layers(
            Some(PackageProvider::Unbound),
            &[("com.unity.a".into(), PackageProvider::Unity)],
            &[PathBuf::from("/cli/pkgs")],
            Some("unity"),
            Some("com.unity.a=hybrid,com.unity.b=unity"),
            &[PathBuf::from("/env/pkgs")],
            &proj_cfg,
            &[PathBuf::from("/default/pkgs")],
        )
        .unwrap();

        assert_eq!(policy.provider, PackageProvider::Unbound); // CLI provider beats Env & TOML
        assert_eq!(
            policy.effective_provider("com.unity.a"),
            PackageProvider::Unity
        ); // CLI override beats Env & TOML
        assert_eq!(
            policy.effective_provider("com.unity.b"),
            PackageProvider::Unity
        ); // Env override beats TOML
        assert_eq!(
            policy.effective_provider("com.unity.c"),
            PackageProvider::Unity
        ); // TOML override beats CLI provider
        assert_eq!(
            policy.effective_provider("com.unity.d"),
            PackageProvider::Unbound
        ); // falls back to global CLI provider
        assert_eq!(
            policy.unbound_package_dirs,
            vec![
                PathBuf::from("/cli/pkgs"),
                PathBuf::from("/env/pkgs"),
                PathBuf::from("/default/pkgs"),
            ]
        );

        // Without CLI/Env provider, TOML provider applies.
        let from_toml =
            PackagePolicy::from_layers(None, &[], &[], None, None, &[], &proj_cfg, &[]).unwrap();
        assert_eq!(from_toml.provider, PackageProvider::Hybrid);

        // Without anything, default is Unity.
        let default_pol = PackagePolicy::from_layers(
            None,
            &[],
            &[],
            None,
            None,
            &[],
            &ProjectProviderConfig::default(),
            &[],
        )
        .unwrap();
        assert_eq!(default_pol.provider, PackageProvider::Unity);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn local_unity_package_and_builtin_feature_expand_under_unbound_policy() {
        let root = std::env::temp_dir().join(format!(
            "unbound-local-feature-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let project = root.join("project");
        let local_unity = root.join("local-unity-sample");
        let unbound_store = root.join("unbound-store");
        let install = UnityInstall {
            data: root.join("UnityEditor/Data"),
            version: UnityVersion::new(6000, 0, 71),
        };
        let builtin = install.builtin_packages_dir();

        // 1. Local `com.unity.sample` referenced via `file:../local-unity-sample` (version 2.4.0 in package.json).
        package(&local_unity, "com.unity.sample", "2.4.0", "");
        // 2. Built-in feature bundle (`"type": "feature"`) depending on `com.unity.member`.
        write(
            &builtin.join("com.unity.feature.sample/package.json"),
            r#"{"name":"com.unity.feature.sample","type":"feature","version":"1.0.0","dependencies":{"com.unity.member":"2.1.0"}}"#,
        );
        // 3. Clean-room replacements for both `com.unity.sample` and `com.unity.member`.
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.sample@2.4",
            "com.unbound.sample",
            "2.4.0",
            "",
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.sample",
                    "compatVersion": "2.4.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.member@2.1",
            "com.unbound.member",
            "2.1.0",
            "",
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.member",
                    "compatVersion": "2.1.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        write(
            &project.join("Packages/manifest.json"),
            r#"{
                "dependencies": {
                    "com.unity.sample": "file:../../local-unity-sample",
                    "com.unity.feature.sample": "1.0.0"
                }
            }"#,
        );

        let policy = PackagePolicy {
            provider: PackageProvider::Unbound,
            overrides: BTreeMap::new(),
            unbound_package_dirs: vec![unbound_store],
        };
        let res = resolve_with_policy(
            &project,
            &install,
            PackageResolutionRules::default(),
            &policy,
        )
        .unwrap();

        // Both the `file:` local dependency and the feature bundle's member must resolve to com.unbound.*.
        assert!(
            res.packages
                .iter()
                .any(|p| p.name == "com.unbound.sample" && p.source == PackageSource::Unbound),
            "local file: com.unity.sample must match via its package.json semver: {:?}",
            res.packages.iter().map(|p| &p.name).collect::<Vec<_>>()
        );
        assert!(
            res.packages
                .iter()
                .any(|p| p.name == "com.unbound.member" && p.source == PackageSource::Unbound),
            "built-in feature bundle must expand member dependencies in strict unbound mode"
        );
        // The feature bundle itself is recorded in unreplaced_unity with its inspected_unity_root.
        assert!(
            res.unreplaced_unity
                .iter()
                .any(|u| u.name == "com.unity.feature.sample" && u.inspected_unity_root.is_some())
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn package_version_upgrades_triggers_only_when_resolved_is_newer_and_never_touches_manifest() {
        let root =
            std::env::temp_dir().join(format!("unbound-pkg-upgrade-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let project = root.join("proj");
        let unity_data = root.join("unity/Editor/Data");
        let unbound_store = root.join("unbound-store");
        std::fs::create_dir_all(&unity_data).unwrap();
        std::fs::create_dir_all(project.join("Assets")).unwrap();
        std::fs::create_dir_all(project.join("ProjectSettings")).unwrap();

        let install = UnityInstall {
            data: unity_data,
            version: UnityVersion::new(6000, 0, 71),
        };

        // 1. Upgraded: manifest asks 1.11.2 -> com.unbound.inputsystem resolves 1.20.2.
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.inputsystem@1.20.2",
            "com.unbound.inputsystem",
            "1.20.2",
            "",
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.inputsystem",
                    "compatVersion": "1.20.2",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        // 2. Exact match: manifest asks 2.9.0 -> com.unbound.exact resolves 2.9.0 (must NOT trigger).
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.exact@2.9.0",
            "com.unbound.exact",
            "2.9.0",
            "",
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.exact",
                    "compatVersion": "2.9.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        // 3. Older compat version: manifest asks 1.5.0 -> com.unbound.older resolves 1.4.0 (must NOT trigger).
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.older@1.4.0",
            "com.unbound.older",
            "1.4.0",
            "",
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.older",
                    "compatVersion": "1.4.0",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );

        let manifest_path = project.join("Packages/manifest.json");
        let manifest_before = r#"{
  "dependencies": {
    "com.unity.inputsystem": "1.11.2",
    "com.unity.exact": "2.9.0",
    "com.unity.older": "1.5.0"
  }
}
"#;
        write(&manifest_path, manifest_before);

        let policy = PackagePolicy {
            provider: PackageProvider::Unbound,
            overrides: BTreeMap::new(),
            unbound_package_dirs: vec![unbound_store],
        };
        let res = resolve_with_policy(
            &project,
            &install,
            PackageResolutionRules::default(),
            &policy,
        )
        .unwrap();

        // Only com.unity.inputsystem 1.11.2 -> com.unbound.inputsystem 1.20.2 triggers!
        assert_eq!(
            res.package_version_upgrades,
            vec![PackageVersionUpgrade {
                package_id: "com.unity.inputsystem".into(),
                requested_version: "1.11.2".into(),
                resolved_package_id: "com.unbound.inputsystem".into(),
                resolved_version: "1.20.2".into(),
            }]
        );

        // Packages/manifest.json must be byte-for-byte identical.
        let manifest_after = std::fs::read_to_string(&manifest_path).unwrap();
        assert_eq!(manifest_after, manifest_before);

        // Structured CLI log line includes exact upgrade and untouched manifest note.
        let log_line = format_package_version_upgrades_log(&res.package_version_upgrades).unwrap();
        assert!(
            log_line.contains("com.unity.inputsystem 1.11.2 -> com.unbound.inputsystem 1.20.2")
        );
        assert!(log_line.contains("Packages/manifest.json untouched"));
        assert!(format_package_version_upgrades_log(&[]).is_none());

        // Per-project dismissal persists strictly under unbound_dir, never inside Assets/Packages/ProjectSettings.
        let project_unbound_dir = crate::unbound_dir(&project);
        let other_unbound_dir = root.join("other-proj/Library/Unbound");
        assert!(!is_package_upgrade_notice_dismissed(&project_unbound_dir));
        assert!(!is_package_upgrade_notice_dismissed(&other_unbound_dir));
        dismiss_package_upgrade_notice(&project_unbound_dir).unwrap();
        assert!(is_package_upgrade_notice_dismissed(&project_unbound_dir));
        assert!(!is_package_upgrade_notice_dismissed(&other_unbound_dir));
        assert!(
            std::fs::read_dir(project.join("Assets"))
                .unwrap()
                .next()
                .is_none(),
            "dismissal must never write into Assets/"
        );
        assert!(
            std::fs::read_dir(project.join("ProjectSettings"))
                .unwrap()
                .next()
                .is_none(),
            "dismissal must never write into ProjectSettings/"
        );
        let pkg_entries: Vec<_> = std::fs::read_dir(project.join("Packages"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(pkg_entries, vec![std::ffi::OsString::from("manifest.json")]);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn compute_package_version_upgrades_handles_semver_and_specifier_edge_cases() {
        let make_pkg =
            |name: &str, version: &str, replaces: Option<&str>, source: PackageSource| Package {
                name: name.into(),
                version: version.into(),
                root: PathBuf::from("/tmp/fake"),
                source,
                testable: false,
                replaces: replaces.map(str::to_string),
                replaced_requested_version: None,
                compat_version: Some(version.into()),
                compat: None,
            };

        let mut manifest = BTreeMap::new();
        // 1. Build metadata equal -> NOT an upgrade.
        manifest.insert("com.unity.meta".into(), "1.2.3".into());
        // 2. Prerelease -> release within major -> IS an upgrade.
        manifest.insert("com.unity.prerelease".into(), "1.2.3-pre.1".into());
        // 3. Prerelease numeric upgrade: pre.2 -> pre.10 -> IS an upgrade.
        manifest.insert("com.unity.prenum".into(), "1.2.3-pre.2".into());
        // 4. Prerelease numeric downgrade: pre.10 -> pre.2 -> NOT an upgrade.
        manifest.insert("com.unity.predown".into(), "1.2.3-pre.10".into());
        // 5. Major version mismatch: 1.9.0 -> 2.0.0 -> NOT an upgrade (out of major-compat scope).
        manifest.insert("com.unity.major".into(), "1.9.0".into());
        // 6. Non-semver specifiers (git, file:, tarball) -> NOT upgrades.
        manifest.insert(
            "com.unity.git".into(),
            "https://example.com/pkg.git#v1.0.0".into(),
        );
        manifest.insert("com.unity.local".into(), "file:../local-pkg".into());
        manifest.insert("com.unity.tgz".into(), "file:../pkg-1.0.0.tgz".into());
        // 7. Non-Unity package -> NOT an upgrade.
        manifest.insert("com.thirdparty.foo".into(), "1.0.0".into());

        let packages = vec![
            make_pkg(
                "com.unbound.meta",
                "1.2.3+build99",
                Some("com.unity.meta"),
                PackageSource::Unbound,
            ),
            make_pkg(
                "com.unbound.prerelease",
                "1.2.3",
                Some("com.unity.prerelease"),
                PackageSource::Unbound,
            ),
            make_pkg(
                "com.unbound.prenum",
                "1.2.3-pre.10",
                Some("com.unity.prenum"),
                PackageSource::Unbound,
            ),
            make_pkg(
                "com.unbound.predown",
                "1.2.3-pre.2",
                Some("com.unity.predown"),
                PackageSource::Unbound,
            ),
            make_pkg(
                "com.unbound.major",
                "2.0.0",
                Some("com.unity.major"),
                PackageSource::Unbound,
            ),
            make_pkg(
                "com.unbound.git",
                "1.5.0",
                Some("com.unity.git"),
                PackageSource::Unbound,
            ),
            make_pkg(
                "com.unbound.local",
                "1.5.0",
                Some("com.unity.local"),
                PackageSource::Unbound,
            ),
            make_pkg(
                "com.unbound.tgz",
                "1.5.0",
                Some("com.unity.tgz"),
                PackageSource::Unbound,
            ),
            make_pkg(
                "com.unbound.thirdparty",
                "1.5.0",
                Some("com.thirdparty.foo"),
                PackageSource::Unbound,
            ),
        ];

        let upgrades = compute_package_version_upgrades(&manifest, &packages);
        assert_eq!(
            upgrades,
            vec![
                PackageVersionUpgrade {
                    package_id: "com.unity.prenum".into(),
                    requested_version: "1.2.3-pre.2".into(),
                    resolved_package_id: "com.unbound.prenum".into(),
                    resolved_version: "1.2.3-pre.10".into(),
                },
                PackageVersionUpgrade {
                    package_id: "com.unity.prerelease".into(),
                    requested_version: "1.2.3-pre.1".into(),
                    resolved_package_id: "com.unbound.prerelease".into(),
                    resolved_version: "1.2.3".into(),
                },
            ]
        );
    }

    #[test]
    fn mixed_provider_never_resolves_both_unity_and_unbound_replacements() {
        let root = std::env::temp_dir().join(format!(
            "unbound-mixed-dedup-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let install = UnityInstall {
            data: root.join("UnityEditor/Data"),
            version: UnityVersion::new(6000, 0, 71),
        };
        let unbound_store = root.join("unbound-packages");

        // Unbound packages:
        // - com.unbound.alpha (replaces com.unity.alpha) depends on com.unbound.beta@1.3.2 & com.unbound.helper@1.0.0
        // - com.unbound.zeta (replaces com.unity.zeta) depends on com.unbound.beta@1.3.2 (tests opposite queue pop order)
        // - com.unbound.beta@1.3.2 (replaces com.unity.beta >=1.0.0 <2.0.0)
        // - com.unbound.helper@1.0.0 (pure helper, no `replaces`)
        // - com.unbound.gamma@2.0.0 (replaces com.unity.gamma >=2.0.0 <3.0.0)
        // - com.unbound.delta@1.0.0 (replaces com.unity.delta) depends on com.unbound.gamma@2.0.0
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.alpha@1.0",
            "com.unbound.alpha",
            "1.0.0",
            r#""com.unbound.beta": "1.3.2", "com.unbound.helper": "1.0.0""#,
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.alpha",
                    "compatVersion": "1.0.0",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.zeta@1.0",
            "com.unbound.zeta",
            "1.0.0",
            r#""com.unbound.beta": "1.3.2""#,
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.zeta",
                    "compatVersion": "1.0.0",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.beta@1.3",
            "com.unbound.beta",
            "1.3.2",
            "",
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.beta",
                    "compatVersion": "1.3.2",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.helper@1.0",
            "com.unbound.helper",
            "1.0.0",
            "",
            None,
        );
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.gamma@2.0",
            "com.unbound.gamma",
            "2.0.0",
            "",
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.gamma",
                    "compatVersion": "2.0.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.delta@1.0",
            "com.unbound.delta",
            "1.0.0",
            r#""com.unbound.gamma": "2.0.0""#,
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.delta",
                    "compatVersion": "1.0.0",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.omega@1.0",
            "com.unbound.omega",
            "1.0.0",
            r#""com.unbound.gamma": "2.0.0""#,
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.omega",
                    "compatVersion": "1.0.0",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );

        let setup_cache = |project: &Path| {
            let cache = project.join("Library/PackageCache");
            package(
                &cache.join("com.unity.alpha@1.0.0"),
                "com.unity.alpha",
                "1.0.0",
                r#""com.unity.beta": "1.2.0""#,
            );
            package(
                &cache.join("com.unity.zeta@1.0.0"),
                "com.unity.zeta",
                "1.0.0",
                r#""com.unity.beta": "1.2.0""#,
            );
            package(
                &cache.join("com.unity.beta@1.2.0"),
                "com.unity.beta",
                "1.2.0",
                "",
            );
            package(
                &cache.join("com.unity.beta@1.3.2"),
                "com.unity.beta",
                "1.3.2",
                "",
            );
            package(
                &cache.join("com.unity.consumer@1.0.0"),
                "com.unity.consumer",
                "1.0.0",
                r#""com.unity.beta": "1.2.0""#,
            );
            package(
                &cache.join("com.unity.gamma@1.2.0"),
                "com.unity.gamma",
                "1.2.0",
                "",
            );
            package(
                &cache.join("com.unity.delta@1.0.0"),
                "com.unity.delta",
                "1.0.0",
                r#""com.unity.gamma": "1.2.0""#,
            );
            package(
                &cache.join("com.unity.omega@1.0.0"),
                "com.unity.omega",
                "1.0.0",
                r#""com.unity.gamma": "1.2.0""#,
            );
            package(
                &cache.join("com.unity.gamma-consumer@1.0.0"),
                "com.unity.gamma-consumer",
                "1.0.0",
                r#""com.unity.gamma": "1.2.0""#,
            );
        };

        // Case 1: --package-provider=unity + --package-override com.unity.alpha=unbound (and zeta=unbound
        // for opposite BTreeMap pop order), tested both with and without packages-lock.json.
        for (idx, (pkg_name, with_lock)) in [
            ("com.unity.alpha", true),
            ("com.unity.alpha", false),
            ("com.unity.zeta", true),
            ("com.unity.zeta", false),
        ]
        .into_iter()
        .enumerate()
        {
            let project = root.join(format!("case1-{idx}"));
            setup_cache(&project);
            write(
                &project.join("Packages/manifest.json"),
                &format!(r#"{{"dependencies":{{"{pkg_name}":"1.0.0","com.unity.beta":"1.2.0"}}}}"#),
            );
            if with_lock {
                write(
                    &project.join("Packages/packages-lock.json"),
                    &format!(
                        r#"{{"dependencies":{{"{pkg_name}":{{"version":"1.0.0","source":"registry"}},"com.unity.beta":{{"version":"1.2.0","source":"registry"}}}}}}"#
                    ),
                );
            }
            let mut overrides = BTreeMap::new();
            overrides.insert(pkg_name.into(), PackageProvider::Unbound);
            let policy = PackagePolicy {
                provider: PackageProvider::Unity,
                overrides,
                unbound_package_dirs: vec![unbound_store.clone()],
            };
            let res = resolve_with_policy(
                &project,
                &install,
                PackageResolutionRules::default(),
                &policy,
            )
            .unwrap();
            let expected_unbound = pkg_name.replace("com.unity.", "com.unbound.");
            assert!(
                res.packages.iter().any(|p| p.name == expected_unbound),
                "case {idx}: expected {expected_unbound}, got {:?}",
                res.packages.iter().map(|p| &p.name).collect::<Vec<_>>()
            );
            assert!(
                !res.packages.iter().any(|p| p.name == pkg_name),
                "case {idx}: must not also resolve {pkg_name}"
            );
            assert!(
                res.packages.iter().any(|p| p.name == "com.unity.beta"),
                "case {idx}: expected com.unity.beta"
            );
            assert!(
                !res.packages.iter().any(|p| p.name == "com.unbound.beta"),
                "case {idx}: must not resolve both com.unity.beta and com.unbound.beta"
            );
            if with_lock {
                let beta = res
                    .packages
                    .iter()
                    .find(|p| p.name == "com.unity.beta")
                    .unwrap();
                assert_eq!(beta.version, "1.2.0", "case {idx}: locked version must win");
            }
            if pkg_name == "com.unity.alpha" {
                // Control: pure helper with no `replaces` must still resolve.
                assert!(
                    res.packages
                        .iter()
                        .any(|p| p.name == "com.unbound.helper"
                            && p.source == PackageSource::Unbound),
                    "case {idx}: pure com.unbound.helper must still resolve"
                );
            }
        }

        // Case 2: --package-provider=hybrid + --package-override com.unity.beta=unity.
        {
            let project = root.join("case2");
            setup_cache(&project);
            write(
                &project.join("Packages/manifest.json"),
                r#"{"dependencies":{"com.unity.alpha":"1.0.0","com.unity.beta":"1.2.0"}}"#,
            );
            let mut overrides = BTreeMap::new();
            overrides.insert("com.unity.beta".into(), PackageProvider::Unity);
            let policy = PackagePolicy {
                provider: PackageProvider::Hybrid,
                overrides,
                unbound_package_dirs: vec![unbound_store.clone()],
            };
            let res = resolve_with_policy(
                &project,
                &install,
                PackageResolutionRules::default(),
                &policy,
            )
            .unwrap();
            assert!(res.packages.iter().any(|p| p.name == "com.unbound.alpha"));
            assert!(res.packages.iter().any(|p| p.name == "com.unity.beta"));
            assert!(!res.packages.iter().any(|p| p.name == "com.unbound.beta"));
        }

        // Case 3: --package-provider=unity + --package-override com.unity.alpha=unbound when
        // com.unity.beta is NOT in manifest.json (only reached via com.unbound.alpha -> com.unbound.beta).
        {
            let project = root.join("case3");
            setup_cache(&project);
            write(
                &project.join("Packages/manifest.json"),
                r#"{"dependencies":{"com.unity.alpha":"1.0.0"}}"#,
            );
            let mut overrides = BTreeMap::new();
            overrides.insert("com.unity.alpha".into(), PackageProvider::Unbound);
            let policy = PackagePolicy {
                provider: PackageProvider::Unity,
                overrides,
                unbound_package_dirs: vec![unbound_store.clone()],
            };
            let res = resolve_with_policy(
                &project,
                &install,
                PackageResolutionRules::default(),
                &policy,
            )
            .unwrap();
            assert!(res.packages.iter().any(|p| p.name == "com.unbound.alpha"));
            assert!(res.packages.iter().any(|p| p.name == "com.unity.beta"));
            assert!(!res.packages.iter().any(|p| p.name == "com.unbound.beta"));
        }

        // Case 4: Direct com.unbound.beta in manifest.json + transitive com.unity.beta from
        // com.unity.consumer under --package-provider=unity.
        {
            let project = root.join("case4");
            setup_cache(&project);
            write(
                &project.join("Packages/manifest.json"),
                r#"{"dependencies":{"com.unbound.beta":"1.3.2","com.unity.consumer":"1.0.0"}}"#,
            );
            let policy = PackagePolicy {
                provider: PackageProvider::Unity,
                overrides: BTreeMap::new(),
                unbound_package_dirs: vec![unbound_store.clone()],
            };
            let res = resolve_with_policy(
                &project,
                &install,
                PackageResolutionRules::default(),
                &policy,
            )
            .unwrap();
            assert!(res.packages.iter().any(|p| p.name == "com.unbound.beta"));
            assert!(res.packages.iter().any(|p| p.name == "com.unity.consumer"));
            assert!(!res.packages.iter().any(|p| p.name == "com.unity.beta"));
        }

        // Case 5: Hybrid fallback on major mismatch (com.unity.gamma@1.2.0 falls back to Unity while
        // com.unbound.{delta,omega} depend on com.unbound.gamma@2.0.0): must consistently keep Unity
        // com.unity.gamma@1.2.0 regardless of alphabetical / queue.pop() order.
        for (idx, requester) in ["com.unity.delta", "com.unity.omega"]
            .into_iter()
            .enumerate()
        {
            let project = root.join(format!("case5-{idx}"));
            setup_cache(&project);
            write(
                &project.join("Packages/manifest.json"),
                &format!(
                    r#"{{"dependencies":{{"{requester}":"1.0.0","com.unity.gamma":"1.2.0"}}}}"#
                ),
            );
            let policy = PackagePolicy {
                provider: PackageProvider::Hybrid,
                overrides: BTreeMap::new(),
                unbound_package_dirs: vec![unbound_store.clone()],
            };
            let res = resolve_with_policy(
                &project,
                &install,
                PackageResolutionRules::default(),
                &policy,
            )
            .unwrap();
            let unity_gamma = res.packages.iter().find(|p| p.name == "com.unity.gamma");
            let has_unbound_gamma = res.packages.iter().any(|p| p.name == "com.unbound.gamma");
            assert!(
                unity_gamma.is_some() && !has_unbound_gamma,
                "case5-{idx} ({requester}): expected Unity com.unity.gamma@1.2.0 without com.unbound.gamma, got {:?}",
                res.packages
                    .iter()
                    .map(|p| (&p.name, &p.version))
                    .collect::<Vec<_>>()
            );
            assert_eq!(unity_gamma.unwrap().version, "1.2.0");
        }

        // Case 6: Stale `com.unbound.*=unbound` override must NOT drop a project's `com.unity.*`
        // dependency when `com.unbound.*` was never requested.
        {
            let project = root.join("case6");
            setup_cache(&project);
            write(
                &project.join("Packages/manifest.json"),
                r#"{"dependencies":{"com.unity.beta":"1.2.0"}}"#,
            );
            let mut overrides = BTreeMap::new();
            overrides.insert("com.unbound.beta".into(), PackageProvider::Unbound);
            let policy = PackagePolicy {
                provider: PackageProvider::Unity,
                overrides,
                unbound_package_dirs: vec![unbound_store.clone()],
            };
            let res = resolve_with_policy(
                &project,
                &install,
                PackageResolutionRules::default(),
                &policy,
            )
            .unwrap();
            assert!(res.packages.iter().any(|p| p.name == "com.unity.beta"));
            assert!(!res.packages.iter().any(|p| p.name == "com.unbound.beta"));
        }

        // Case 7: Direct `com.unbound.gamma@2.0.0` in manifest.json + transitive major-mismatched
        // `com.unity.gamma@1.2.0` from `com.unity.gamma-consumer` under Hybrid and Unbound:
        // direct `com.unbound.gamma` must stay resolved and never drop or fail strict mode.
        for (idx, provider) in [PackageProvider::Hybrid, PackageProvider::Unbound]
            .into_iter()
            .enumerate()
        {
            let project = root.join(format!("case7-{idx}"));
            setup_cache(&project);
            write(
                &project.join("Packages/manifest.json"),
                r#"{"dependencies":{"com.unbound.gamma":"2.0.0","com.unity.gamma-consumer":"1.0.0"}}"#,
            );
            let policy = PackagePolicy {
                provider,
                overrides: BTreeMap::new(),
                unbound_package_dirs: vec![unbound_store.clone()],
            };
            let res = resolve_with_policy(
                &project,
                &install,
                PackageResolutionRules::default(),
                &policy,
            )
            .unwrap();
            assert!(
                res.packages.iter().any(|p| p.name == "com.unbound.gamma"),
                "case7-{idx} ({provider:?}): direct com.unbound.gamma must remain resolved"
            );
            assert!(
                !res.packages.iter().any(|p| p.name == "com.unity.gamma"),
                "case7-{idx} ({provider:?}): transitive com.unity.gamma must not also resolve"
            );
            assert!(
                !res.unreplaced_unity
                    .iter()
                    .any(|u| u.name == "com.unity.gamma"),
                "case7-{idx} ({provider:?}): com.unity.gamma must not fail strict mode"
            );
        }

        // Case 8: Direct local (`file:`) `com.unity.beta` + `com.unity.zeta=unbound` without lockfile
        // must keep the local `com.unity.beta` rather than overwriting it with a registry copy.
        {
            let project = root.join("case8");
            setup_cache(&project);
            let local_beta = root.join("local-beta");
            package(&local_beta, "com.unity.beta", "1.1.0", "");
            write(
                &project.join("Packages/manifest.json"),
                r#"{"dependencies":{"com.unity.zeta":"1.0.0","com.unity.beta":"file:../../local-beta"}}"#,
            );
            let mut overrides = BTreeMap::new();
            overrides.insert("com.unity.zeta".into(), PackageProvider::Unbound);
            let policy = PackagePolicy {
                provider: PackageProvider::Unity,
                overrides,
                unbound_package_dirs: vec![unbound_store.clone()],
            };
            let res = resolve_with_policy(
                &project,
                &install,
                PackageResolutionRules::default(),
                &policy,
            )
            .unwrap();
            let beta = res
                .packages
                .iter()
                .find(|p| p.name == "com.unity.beta")
                .expect("local com.unity.beta");
            assert_eq!(beta.source, PackageSource::Local);
            assert_eq!(beta.version, "1.1.0");
            assert!(res.packages.iter().any(|p| p.name == "com.unbound.zeta"));
            assert!(!res.packages.iter().any(|p| p.name == "com.unbound.beta"));
        }

        // Case 9: Feature reconciliation (`reconcile == true` with `builtin_feature_defaults` and
        // no lockfile) must preserve transitive dependencies (`com.unity.sub`) of a `com.unbound.*`
        // dependency rewritten to `com.unity.*` (`com.unbound.alpha` -> `com.unbound.beta` ->
        // `com.unity.beta` -> `com.unity.sub`).
        {
            let mut responses = BTreeMap::new();
            responses.insert(
                "/com.probe.member".into(),
                r#"{"versions":{"1.0.0":{"unity":"6000.0"}}}"#.into(),
            );
            let (registry, stop, server) = serve_registry(responses);
            let project = root.join("case9");
            let data = root.join("case9-data");
            write(
                &data.join(
                    "Resources/PackageManager/BuiltInPackages/com.probe.feature/package.json",
                ),
                r#"{"name":"com.probe.feature","type":"feature","version":"1.0.0","dependencies":{"com.probe.member":"default"}}"#,
            );
            write(
                &data.join("Resources/PackageManager/Editor/manifest.json"),
                r#"{"packages":{"com.probe.member":{"version":"1.0.0"}}}"#,
            );
            let cache = project.join("Library/PackageCache");
            package(
                &cache.join("com.probe.member@1.0.0"),
                "com.probe.member",
                "1.0.0",
                "",
            );
            package(
                &cache.join("com.unity.alpha@1.0.0"),
                "com.unity.alpha",
                "1.0.0",
                r#""com.unity.beta": "1.3.2""#,
            );
            package(
                &cache.join("com.unity.beta@1.3.2"),
                "com.unity.beta",
                "1.3.2",
                r#""com.unity.sub": "1.0.0""#,
            );
            package(
                &cache.join("com.unity.sub@1.0.0"),
                "com.unity.sub",
                "1.0.0",
                "",
            );
            write(
                &project.join("Packages/manifest.json"),
                &format!(
                    r#"{{"scopedRegistries":[{{"name":"test","url":"{registry}","scopes":["com.probe"]}}],"dependencies":{{"com.probe.feature":"1.0.0","com.unity.alpha":"1.0.0"}}}}"#
                ),
            );
            let case9_install = UnityInstall {
                data,
                version: UnityVersion::new(6000, 0, 71),
            };
            let mut overrides = BTreeMap::new();
            overrides.insert("com.unity.alpha".into(), PackageProvider::Unbound);
            let policy = PackagePolicy {
                provider: PackageProvider::Unity,
                overrides,
                unbound_package_dirs: vec![unbound_store.clone()],
            };
            let rules = PackageResolutionRules {
                builtin_feature_defaults: true,
                ..PackageResolutionRules::default()
            };
            let res = resolve_with_policy(&project, &case9_install, rules, &policy).unwrap();
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            let _ = server.join();
            assert!(res.packages.iter().any(|p| p.name == "com.unbound.alpha"));
            assert!(res.packages.iter().any(|p| p.name == "com.unity.beta"));
            assert!(
                res.packages.iter().any(|p| p.name == "com.unity.sub"),
                "transitive dependency com.unity.sub of rewritten com.unity.beta must survive feature reconciliation"
            );
            assert!(!res.packages.iter().any(|p| p.name == "com.unbound.beta"));
        }

        // Case 10: Reverse override direction (`--package-provider=unbound` +
        // `--package-override com.unity.beta=unity`), with and without lockfile and in both
        // alphabetical pop orders (`alpha` and `zeta`): must resolve `com.unbound.{alpha,zeta}`
        // and Unity `com.unity.beta` without also resolving `com.unbound.beta`.
        for (idx, (pkg_name, with_lock)) in [
            ("com.unity.alpha", true),
            ("com.unity.alpha", false),
            ("com.unity.zeta", true),
            ("com.unity.zeta", false),
        ]
        .into_iter()
        .enumerate()
        {
            let project = root.join(format!("case10-{idx}"));
            setup_cache(&project);
            write(
                &project.join("Packages/manifest.json"),
                &format!(r#"{{"dependencies":{{"{pkg_name}":"1.0.0","com.unity.beta":"1.2.0"}}}}"#),
            );
            if with_lock {
                write(
                    &project.join("Packages/packages-lock.json"),
                    &format!(
                        r#"{{"dependencies":{{"{pkg_name}":{{"version":"1.0.0","source":"registry"}},"com.unity.beta":{{"version":"1.2.0","source":"registry"}}}}}}"#
                    ),
                );
            }
            let mut overrides = BTreeMap::new();
            overrides.insert("com.unity.beta".into(), PackageProvider::Unity);
            let policy = PackagePolicy {
                provider: PackageProvider::Unbound,
                overrides,
                unbound_package_dirs: vec![unbound_store.clone()],
            };
            let res = resolve_with_policy(
                &project,
                &install,
                PackageResolutionRules::default(),
                &policy,
            )
            .unwrap();
            let expected_unbound = pkg_name.replace("com.unity.", "com.unbound.");
            assert!(
                res.unreplaced_unity.is_empty(),
                "case10-{idx}: unexpected unreplaced {:?}",
                res.unreplaced_unity
            );
            assert!(
                res.packages.iter().any(|p| p.name == expected_unbound),
                "case10-{idx}: expected {expected_unbound}"
            );
            assert!(
                !res.packages.iter().any(|p| p.name == pkg_name),
                "case10-{idx}: must not also resolve {pkg_name}"
            );
            assert!(
                res.packages.iter().any(|p| p.name == "com.unity.beta"),
                "case10-{idx}: expected Unity com.unity.beta"
            );
            assert!(
                !res.packages.iter().any(|p| p.name == "com.unbound.beta"),
                "case10-{idx}: must not resolve both com.unity.beta and com.unbound.beta"
            );
            if with_lock {
                let beta = res
                    .packages
                    .iter()
                    .find(|p| p.name == "com.unity.beta")
                    .unwrap();
                assert_eq!(
                    beta.version, "1.2.0",
                    "case10-{idx}: locked version must win"
                );
            }
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cross_major_supported_versions_range_matches_and_prefers_same_major() {
        let root = std::env::temp_dir().join(format!(
            "unbound-cross-major-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let store = root.join("store");
        let project = root.join("project");
        let install = UnityInstall {
            data: root.join("UnityEditor/Data"),
            version: UnityVersion::new(6000, 0, 71),
        };

        // Cross-major replacement explicitly supporting >=1.20.0 <3.0.0.
        write_unbound_pkg(
            &store,
            "com.unbound.addressables@2.9",
            "com.unbound.addressables",
            "2.9.1",
            "",
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.addressables",
                    "compatVersion": "2.9.1",
                    "supportedVersions": ">=1.20.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        // Control: major-bounded replacement (>=2.0.0 <3.0.0) must still reject 1.24.0.
        write_unbound_pkg(
            &store,
            "com.unbound.bounded@2.0",
            "com.unbound.bounded",
            "2.0.0",
            "",
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.bounded",
                    "compatVersion": "2.0.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );

        let idx = UnboundPackageIndex::scan(std::slice::from_ref(&store));
        assert_eq!(
            idx.select_replacement("com.unity.addressables", "1.24.0")
                .unwrap()
                .compat_version,
            "2.9.1"
        );
        assert_eq!(
            idx.select_replacement("com.unity.addressables", "1.20.0")
                .unwrap()
                .compat_version,
            "2.9.1"
        );
        assert!(
            idx.select_replacement("com.unity.addressables", "1.19.9")
                .is_err()
        );
        assert!(
            idx.select_replacement("com.unity.addressables", "3.0.0")
                .is_err()
        );
        assert!(
            idx.select_replacement("com.unity.bounded", "1.24.0")
                .is_err()
        );

        // Full resolve_with_policy in Unbound and Hybrid modes resolves addressables@1.24.0.
        write(
            &project.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.unity.addressables":"1.24.0"}}"#,
        );
        for provider in [PackageProvider::Unbound, PackageProvider::Hybrid] {
            let policy = PackagePolicy {
                provider,
                overrides: BTreeMap::new(),
                unbound_package_dirs: vec![store.clone()],
            };
            let res = resolve_with_policy(
                &project,
                &install,
                PackageResolutionRules::default(),
                &policy,
            )
            .unwrap();
            assert!(
                res.unreplaced_unity.is_empty(),
                "{provider:?}: expected empty unreplaced_unity, got {:?}",
                res.unreplaced_unity
            );
            let pkg = res
                .packages
                .iter()
                .find(|p| p.name == "com.unbound.addressables")
                .expect("com.unbound.addressables must resolve");
            assert_eq!(pkg.replaces.as_deref(), Some("com.unity.addressables"));
            assert_eq!(pkg.replaced_requested_version.as_deref(), Some("1.24.0"));
            assert_eq!(pkg.version, "2.9.1");
        }

        // Control: when both a same-major 1.24.0 and cross-major 2.9.1 match 1.24.0, same-major wins.
        write_unbound_pkg(
            &store,
            "com.unbound.addressables@1.24",
            "com.unbound.addressables",
            "1.24.0",
            "",
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.addressables",
                    "compatVersion": "1.24.0",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        let idx2 = UnboundPackageIndex::scan(std::slice::from_ref(&store));
        assert_eq!(
            idx2.select_replacement("com.unity.addressables", "1.24.0")
                .unwrap()
                .compat_version,
            "1.24.0"
        );
        assert_eq!(
            idx2.select_replacement("com.unity.addressables", "2.7.6")
                .unwrap()
                .compat_version,
            "2.9.1"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn non_semver_local_tarball_local_dir_and_git_specs_resolve_cleanly() {
        let root = std::env::temp_dir().join(format!(
            "unbound-non-semver-specs-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let project = root.join("project");
        let local_pkgs = root.join("LocalPackages");
        let unbound_store = root.join("unbound-store");
        let install = UnityInstall {
            data: root.join("UnityEditor/Data"),
            version: UnityVersion::new(6000, 0, 71),
        };
        std::fs::create_dir_all(&local_pkgs).unwrap();

        // Unit-check git semver tag extraction (commit hashes and branch names must be rejected).
        assert_eq!(
            crate::git_packages::semver_tag(&crate::git_packages::parse_spec(
                "https://example.com/pkg.git#v1.5.2"
            ))
            .as_deref(),
            Some("1.5.2")
        );
        assert_eq!(
            crate::git_packages::semver_tag(&crate::git_packages::parse_spec(
                "https://example.com/pkg.git#1.5.2-pre.1"
            ))
            .as_deref(),
            Some("1.5.2-pre.1")
        );
        assert_eq!(
            crate::git_packages::semver_tag(&crate::git_packages::parse_spec(
                "https://example.com/pkg.git#184244fa1721e8e5da6aff2aca29b92f0a1e5ec7"
            )),
            None
        );
        assert_eq!(
            crate::git_packages::semver_tag(&crate::git_packages::parse_spec(
                "https://example.com/pkg.git#main"
            )),
            None
        );

        // 1. Local .tgz for a replaceable com.unity.* package (with UTF-8 BOM in package.json).
        let mut unity_tgz_pkg_json = String::from("\u{feff}");
        unity_tgz_pkg_json
            .push_str(r#"{"name":"com.unity.nuget.newtonsoft-json","version":"3.2.1"}"#);
        std::fs::write(
            local_pkgs.join("com.unity.nuget.newtonsoft-json-3.2.1.tgz"),
            npm_tarball(&[("package.json", &unity_tgz_pkg_json)]),
        )
        .unwrap();

        // 2. Local directory for a replaceable com.unity.* package.
        package(
            &local_pkgs.join("com.unity.localdir"),
            "com.unity.localdir",
            "2.4.0",
            "",
        );

        // 3. Third-party .tgz, local dir, and cached git package (must stay untouched).
        std::fs::write(
            local_pkgs.join("com.thirdparty.foo-1.0.0.tgz"),
            npm_tarball(&[(
                "package.json",
                r#"{"name":"com.thirdparty.foo","version":"1.0.0"}"#,
            )]),
        )
        .unwrap();
        package(
            &local_pkgs.join("com.thirdparty.dir"),
            "com.thirdparty.dir",
            "1.1.0",
            "",
        );
        let cache = project.join("Library/PackageCache");
        package(
            &cache.join("com.thirdparty.git@aaaaaaaaaaaa"),
            "com.thirdparty.git",
            "2.0.0",
            "",
        );
        // 4. Cached git com.unity.gitstub with version 1.0.0 (out of >=1.5.0 <2.0.0 range).
        package(
            &cache.join("com.unity.gitstub@184244fa1721"),
            "com.unity.gitstub",
            "1.0.0",
            "",
        );

        // Clean-room replacements in store.
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.newtonsoft-json@3.2",
            "com.unbound.newtonsoft-json",
            "3.2.1",
            "",
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.nuget.newtonsoft-json",
                    "compatVersion": "3.2.1",
                    "supportedVersions": ">=3.0.0 <4.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.localdir@2.4",
            "com.unbound.localdir",
            "2.4.0",
            "",
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.localdir",
                    "compatVersion": "2.4.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.gittagged@1.5",
            "com.unbound.gittagged",
            "1.5.12",
            "",
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.gittagged",
                    "compatVersion": "1.5.12",
                    "supportedVersions": ">=1.5.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.gitstub@1.5",
            "com.unbound.gitstub",
            "1.5.12",
            "",
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.gitstub",
                    "compatVersion": "1.5.12",
                    "supportedVersions": ">=1.5.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );

        write(
            &project.join("Packages/manifest.json"),
            r#"{
                "dependencies": {
                    "com.unity.nuget.newtonsoft-json": "file:../../LocalPackages/com.unity.nuget.newtonsoft-json-3.2.1.tgz",
                    "com.unity.localdir": "file:../../LocalPackages/com.unity.localdir",
                    "com.unity.gittagged": "https://example.com/unity-pkg.git#v1.5.2",
                    "com.unity.gitstub": "https://example.com/git-stub.git",
                    "com.unity.gituncached": "https://user:topsecret@example.com/uncached.git",
                    "com.thirdparty.foo": "file:../../LocalPackages/com.thirdparty.foo-1.0.0.tgz",
                    "com.thirdparty.dir": "file:../../LocalPackages/com.thirdparty.dir",
                    "com.thirdparty.git": "https://example.com/thirdparty.git#v2.0.0"
                }
            }"#,
        );
        write(
            &project.join("Packages/packages-lock.json"),
            r#"{
                "dependencies": {
                    "com.unity.nuget.newtonsoft-json": {"version": "file:../../LocalPackages/com.unity.nuget.newtonsoft-json-3.2.1.tgz", "source": "local-tarball"},
                    "com.unity.localdir": {"version": "file:../../LocalPackages/com.unity.localdir", "source": "local"},
                    "com.unity.gittagged": {"version": "https://example.com/unity-pkg.git#v1.5.2", "source": "git"},
                    "com.unity.gitstub": {"version": "https://example.com/git-stub.git", "source": "git", "hash": "184244fa1721e8e5da6aff2aca29b92f0a1e5ec7"},
                    "com.unity.gituncached": {"version": "https://user:topsecret@example.com/uncached.git", "source": "git"},
                    "com.thirdparty.foo": {"version": "file:../../LocalPackages/com.thirdparty.foo-1.0.0.tgz", "source": "local-tarball"},
                    "com.thirdparty.dir": {"version": "file:../../LocalPackages/com.thirdparty.dir", "source": "local"},
                    "com.thirdparty.git": {"version": "https://example.com/thirdparty.git#v2.0.0", "source": "git", "hash": "aaaaaaaaaaaa1111111111111111111111111111"}
                }
            }"#,
        );

        // Strict Unbound mode: .tgz, file: dir, and #v1.5.2 git tag all resolve to com.unbound.*;
        // third-party .tgz/dir/git stay intact; cached com.unity.gitstub reports its real version
        // 1.0.0 (not a semver parse error); uncached git URL redacts credentials.
        let strict_policy = PackagePolicy {
            provider: PackageProvider::Unbound,
            overrides: BTreeMap::new(),
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let strict = resolve_with_policy(
            &project,
            &install,
            PackageResolutionRules::default(),
            &strict_policy,
        )
        .unwrap();
        assert!(strict.packages.iter().any(|p| {
            p.name == "com.unbound.newtonsoft-json"
                && p.source == PackageSource::Unbound
                && p.replaced_requested_version.as_deref() == Some("3.2.1")
        }));
        assert!(strict.packages.iter().any(|p| {
            p.name == "com.unbound.localdir"
                && p.source == PackageSource::Unbound
                && p.replaced_requested_version.as_deref() == Some("2.4.0")
        }));
        assert!(strict.packages.iter().any(|p| {
            p.name == "com.unbound.gittagged"
                && p.source == PackageSource::Unbound
                && p.replaced_requested_version.as_deref() == Some("1.5.2")
        }));
        assert!(
            strict
                .packages
                .iter()
                .any(|p| p.name == "com.thirdparty.foo" && p.source == PackageSource::LocalTarball)
        );
        assert!(
            strict
                .packages
                .iter()
                .any(|p| p.name == "com.thirdparty.dir" && p.source == PackageSource::Local)
        );
        assert!(
            strict
                .packages
                .iter()
                .any(|p| p.name == "com.thirdparty.git" && p.source == PackageSource::Git)
        );
        let gitstub_unrep = strict
            .unreplaced_unity
            .iter()
            .find(|u| u.name == "com.unity.gitstub")
            .expect("com.unity.gitstub 1.0.0 must be reported as version-incompatible");
        assert_eq!(gitstub_unrep.requested_version, "1.0.0");
        assert!(!gitstub_unrep.reason.contains("not a valid semver"));
        assert!(gitstub_unrep.inspected_unity_root.is_some());
        let gituncached_unrep = strict
            .unreplaced_unity
            .iter()
            .find(|u| u.name == "com.unity.gituncached")
            .expect("uncached untagged git package must be reported");
        assert!(
            !gituncached_unrep.requested_version.contains("topsecret")
                && !gituncached_unrep.reason.contains("topsecret"),
            "credentials must be redacted in diagnostics"
        );

        // Hybrid mode: .tgz, file: dir, and #v1.5.2 git tag replace to com.unbound.*;
        // incompatible cached com.unity.gitstub falls back cleanly to PackageSource::Git.
        write(
            &project.join("Packages/packages-lock.json"),
            r#"{
                "dependencies": {
                    "com.unity.nuget.newtonsoft-json": {"version": "file:../../LocalPackages/com.unity.nuget.newtonsoft-json-3.2.1.tgz", "source": "local-tarball"},
                    "com.unity.localdir": {"version": "file:../../LocalPackages/com.unity.localdir", "source": "local"},
                    "com.unity.gittagged": {"version": "https://example.com/unity-pkg.git#v1.5.2", "source": "git"},
                    "com.unity.gitstub": {"version": "https://example.com/git-stub.git", "source": "git", "hash": "184244fa1721e8e5da6aff2aca29b92f0a1e5ec7"},
                    "com.thirdparty.foo": {"version": "file:../../LocalPackages/com.thirdparty.foo-1.0.0.tgz", "source": "local-tarball"},
                    "com.thirdparty.dir": {"version": "file:../../LocalPackages/com.thirdparty.dir", "source": "local"},
                    "com.thirdparty.git": {"version": "https://example.com/thirdparty.git#v2.0.0", "source": "git", "hash": "aaaaaaaaaaaa1111111111111111111111111111"}
                }
            }"#,
        );
        let hybrid_policy = PackagePolicy {
            provider: PackageProvider::Hybrid,
            overrides: BTreeMap::new(),
            unbound_package_dirs: vec![unbound_store],
        };
        let hybrid = resolve_with_policy(
            &project,
            &install,
            PackageResolutionRules::default(),
            &hybrid_policy,
        )
        .unwrap();
        assert!(hybrid.unreplaced_unity.is_empty());
        assert!(
            hybrid
                .packages
                .iter()
                .any(|p| p.name == "com.unbound.newtonsoft-json")
        );
        assert!(
            hybrid
                .packages
                .iter()
                .any(|p| p.name == "com.unbound.localdir")
        );
        assert!(
            hybrid
                .packages
                .iter()
                .any(|p| p.name == "com.unbound.gittagged")
        );
        assert!(hybrid.packages.iter().any(|p| p.name == "com.unity.gitstub"
            && p.source == PackageSource::Git
            && p.version == "1.0.0"));

        // Lockless manifest: `https://`, `http://`, and `ssh://` URLs without `.git` must still
        // classify as `git` and resolve `#vX.Y.Z` tags to `com.unbound.*` replacements.
        let lockless_project = root.join("lockless-git-urls");
        write(
            &lockless_project.join("Packages/manifest.json"),
            r#"{
                "dependencies": {
                    "com.unity.gittagged": "https://example.com/unity-pkg#v1.5.2",
                    "com.unity.githttp": "http://example.com/unity-http#v1.5.2",
                    "com.unity.gitssh": "ssh://git@example.com/unity-ssh#v1.5.2"
                }
            }"#,
        );
        let lockless_store = root.join("lockless-store");
        for (unity, unbound) in [
            ("com.unity.gittagged", "com.unbound.gittagged"),
            ("com.unity.githttp", "com.unbound.githttp"),
            ("com.unity.gitssh", "com.unbound.gitssh"),
        ] {
            write_unbound_pkg(
                &lockless_store,
                &format!("{unbound}@1.5"),
                unbound,
                "1.5.12",
                "",
                Some(&format!(
                    r#"{{
                        "schemaVersion": 1,
                        "replaces": "{unity}",
                        "compatVersion": "1.5.12",
                        "supportedVersions": ">=1.5.0 <2.0.0",
                        "virtualPathAlias": true
                    }}"#
                )),
            );
        }
        let lockless_policy = PackagePolicy {
            provider: PackageProvider::Unbound,
            overrides: BTreeMap::new(),
            unbound_package_dirs: vec![lockless_store],
        };
        let lockless = resolve_with_policy(
            &lockless_project,
            &install,
            PackageResolutionRules::default(),
            &lockless_policy,
        )
        .unwrap();
        assert!(
            lockless.unreplaced_unity.is_empty(),
            "lockless https/http/ssh git URLs without .git must resolve: {:?}",
            lockless.unreplaced_unity
        );
        for unbound in [
            "com.unbound.gittagged",
            "com.unbound.githttp",
            "com.unbound.gitssh",
        ] {
            assert!(
                lockless.packages.iter().any(|p| p.name == unbound
                    && p.source == PackageSource::Unbound
                    && p.replaced_requested_version.as_deref() == Some("1.5.2")),
                "expected {unbound} replaced from lockless git URL"
            );
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unity6_textmeshpro_aliases_to_unbound_ugui_without_duplicates() {
        let root = std::env::temp_dir().join(format!(
            "unbound-tmp-alias-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let unbound_store = root.join("unbound-store");
        let install6 = UnityInstall {
            data: root.join("Unity6/Data"),
            version: UnityVersion::new(6000, 0, 71),
        };
        let builtin6 = install6.builtin_packages_dir();
        package(
            &builtin6.join("com.unity.modules.ui"),
            "com.unity.modules.ui",
            "1.0.0",
            "",
        );
        package(
            &builtin6.join("com.unity.modules.imgui"),
            "com.unity.modules.imgui",
            "1.0.0",
            "",
        );
        package(
            &builtin6.join("com.unity.ugui"),
            "com.unity.ugui",
            "2.0.0",
            r#""com.unity.modules.ui":"1.0.0","com.unity.modules.imgui":"1.0.0""#,
        );
        write(
            &builtin6.join("com.unity.textmeshpro/package.json"),
            r#"{"name":"com.unity.textmeshpro","version":"5.0.0","type":"shim","dependencies":{"com.unity.ugui":"2.0.0"}}"#,
        );
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.ugui@2.0",
            "com.unbound.ugui",
            "2.0.0",
            r#""com.unity.modules.ui":"1.0.0","com.unity.modules.imgui":"1.0.0""#,
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.ugui",
                    "compatVersion": "2.0.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );

        // 1. Alone (`com.unity.textmeshpro@5.0.0` and legacy `@3.0.6`) under Unbound & Hybrid.
        for (idx, (ver, provider)) in [
            ("5.0.0", PackageProvider::Unbound),
            ("5.0.0", PackageProvider::Hybrid),
            ("3.0.6", PackageProvider::Unbound),
            ("3.0.6", PackageProvider::Hybrid),
        ]
        .into_iter()
        .enumerate()
        {
            let project = root.join(format!("alone-{idx}"));
            write(
                &project.join("Packages/manifest.json"),
                &format!(r#"{{"dependencies":{{"com.unity.textmeshpro":"{ver}"}}}}"#),
            );
            let policy = PackagePolicy {
                provider,
                overrides: BTreeMap::new(),
                unbound_package_dirs: vec![unbound_store.clone()],
            };
            let res = resolve_with_policy(
                &project,
                &install6,
                PackageResolutionRules::default(),
                &policy,
            )
            .unwrap();
            assert!(
                res.unreplaced_unity.is_empty(),
                "alone-{idx}: expected no unreplaced_unity, got {:?}",
                res.unreplaced_unity
            );
            let ugui_matches: Vec<_> = res
                .packages
                .iter()
                .filter(|p| p.name == "com.unbound.ugui")
                .collect();
            assert_eq!(
                ugui_matches.len(),
                1,
                "alone-{idx}: exactly one com.unbound.ugui"
            );
            assert_eq!(ugui_matches[0].replaces.as_deref(), Some("com.unity.ugui"));
            assert!(
                !res.packages
                    .iter()
                    .any(|p| p.name == "com.unity.textmeshpro")
            );
            assert!(!res.packages.iter().any(|p| p.name == "com.unity.ugui"));
            assert!(
                res.packages
                    .iter()
                    .any(|p| p.name == "com.unity.modules.ui"),
                "alone-{idx}: com.unbound.ugui dependencies must be expanded"
            );
            assert_eq!(
                res.replaced_package_aliases
                    .get("com.unity.textmeshpro")
                    .map(String::as_str),
                Some("5.0.0")
            );
        }

        // 2. Alongside `com.unity.ugui@2.0.0` (with and without lockfile) under Unbound & Hybrid:
        //    must resolve EXACTLY ONE `com.unbound.ugui` with `replaces == Some("com.unity.ugui")`.
        for (idx, (with_lock, provider)) in [
            (false, PackageProvider::Unbound),
            (true, PackageProvider::Unbound),
            (false, PackageProvider::Hybrid),
            (true, PackageProvider::Hybrid),
        ]
        .into_iter()
        .enumerate()
        {
            let project = root.join(format!("both-{idx}"));
            write(
                &project.join("Packages/manifest.json"),
                r#"{"dependencies":{"com.unity.textmeshpro":"5.0.0","com.unity.ugui":"2.0.0"}}"#,
            );
            if with_lock {
                write(
                    &project.join("Packages/packages-lock.json"),
                    r#"{
                        "dependencies": {
                            "com.unity.textmeshpro": {"version": "5.0.0", "source": "builtin"},
                            "com.unity.ugui": {"version": "2.0.0", "source": "builtin"}
                        }
                    }"#,
                );
            }
            let policy = PackagePolicy {
                provider,
                overrides: BTreeMap::new(),
                unbound_package_dirs: vec![unbound_store.clone()],
            };
            let res = resolve_with_policy(
                &project,
                &install6,
                PackageResolutionRules::default(),
                &policy,
            )
            .unwrap();
            assert!(res.unreplaced_unity.is_empty());
            let ugui_matches: Vec<_> = res
                .packages
                .iter()
                .filter(|p| p.name == "com.unbound.ugui")
                .collect();
            assert_eq!(
                ugui_matches.len(),
                1,
                "both-{idx}: must not duplicate com.unbound.ugui"
            );
            assert_eq!(ugui_matches[0].replaces.as_deref(), Some("com.unity.ugui"));
            assert!(
                !res.packages
                    .iter()
                    .any(|p| p.name == "com.unity.textmeshpro")
            );
            assert!(!res.packages.iter().any(|p| p.name == "com.unity.ugui"));
            assert_eq!(
                res.replaced_package_aliases
                    .get("com.unity.textmeshpro")
                    .map(String::as_str),
                Some("5.0.0")
            );
        }

        // 3. Control: on Unity 2022.3 (< Feature::UguiContainsTextMeshPro), com.unity.textmeshpro
        //    is a separate package and must NOT alias to com.unbound.ugui@2.0.
        let install2022 = UnityInstall {
            data: root.join("Unity2022/Data"),
            version: UnityVersion::new(2022, 3, 10),
        };
        let proj2022 = root.join("unity2022");
        write(
            &proj2022.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.unity.textmeshpro":"3.0.6"}}"#,
        );
        let strict_policy = PackagePolicy {
            provider: PackageProvider::Unbound,
            overrides: BTreeMap::new(),
            unbound_package_dirs: vec![unbound_store.clone()],
        };
        let res2022 = resolve_with_policy(
            &proj2022,
            &install2022,
            PackageResolutionRules::default(),
            &strict_policy,
        )
        .unwrap();
        assert!(
            res2022
                .unreplaced_unity
                .iter()
                .any(|u| u.name == "com.unity.textmeshpro"),
            "Unity 2022.3 must not alias com.unity.textmeshpro to com.unbound.ugui"
        );
        assert!(
            !res2022
                .packages
                .iter()
                .any(|p| p.name == "com.unbound.ugui")
        );

        // 4. Control: under Hybrid with explicit `com.unity.ugui=unity` override, aliasing
        //    `com.unity.textmeshpro` must NOT inject a duplicate `com.unbound.ugui`.
        let proj_override = root.join("ugui-unity-override");
        write(
            &proj_override.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.unity.textmeshpro":"5.0.0","com.unity.ugui":"2.0.0"}}"#,
        );
        let mut overrides = BTreeMap::new();
        overrides.insert("com.unity.ugui".into(), PackageProvider::Unity);
        let hybrid_override = PackagePolicy {
            provider: PackageProvider::Hybrid,
            overrides,
            unbound_package_dirs: vec![unbound_store],
        };
        let res_override = resolve_with_policy(
            &proj_override,
            &install6,
            PackageResolutionRules::default(),
            &hybrid_override,
        )
        .unwrap();
        assert!(
            res_override
                .packages
                .iter()
                .any(|p| p.name == "com.unity.ugui" && p.source == PackageSource::BuiltIn)
        );
        assert!(
            !res_override
                .packages
                .iter()
                .any(|p| p.name == "com.unbound.ugui"),
            "must not mix Unity com.unity.ugui with com.unbound.ugui"
        );

        // 5. Control: under Hybrid with `com.unity.ugui=unity` override and ONLY
        //    `com.unity.textmeshpro` in `manifest.json` (no direct `com.unity.ugui` root), plus a
        //    transitive dependency on `com.unbound.ugui`, must still honor `com.unity.ugui=unity`
        //    and NEVER inject `com.unbound.ugui`.
        let proj_override_no_root = root.join("ugui-unity-override-no-root");
        let helper_store = root.join("helper-store");
        write_unbound_pkg(
            &helper_store,
            "com.unbound.ugui@2.0",
            "com.unbound.ugui",
            "2.0.0",
            r#""com.unity.modules.ui":"1.0.0","com.unity.modules.imgui":"1.0.0""#,
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.ugui",
                    "compatVersion": "2.0.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        write_unbound_pkg(
            &helper_store,
            "com.unbound.uihelper@1.0",
            "com.unbound.uihelper",
            "1.0.0",
            r#""com.unbound.ugui":"2.0.0""#,
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.uihelper",
                    "compatVersion": "1.0.0",
                    "supportedVersions": ">=1.0.0 <2.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        write(
            &proj_override_no_root.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.unity.textmeshpro":"5.0.0","com.unity.uihelper":"1.0.0"}}"#,
        );
        let mut overrides_no_root = BTreeMap::new();
        overrides_no_root.insert("com.unity.ugui".into(), PackageProvider::Unity);
        let hybrid_override_no_root = PackagePolicy {
            provider: PackageProvider::Hybrid,
            overrides: overrides_no_root,
            unbound_package_dirs: vec![helper_store.clone()],
        };
        let res_override_no_root = resolve_with_policy(
            &proj_override_no_root,
            &install6,
            PackageResolutionRules::default(),
            &hybrid_override_no_root,
        )
        .unwrap();
        assert!(
            res_override_no_root
                .packages
                .iter()
                .any(|p| p.name == "com.unity.ugui" && p.source == PackageSource::BuiltIn),
            "expected Unity com.unity.ugui when com.unity.ugui=unity is set without direct root"
        );
        assert!(
            !res_override_no_root
                .packages
                .iter()
                .any(|p| p.name == "com.unbound.ugui"),
            "must not inject com.unbound.ugui when com.unity.ugui=unity is overridden"
        );

        // 6. Multi-release store containing BOTH `com.unbound.textmeshpro@3.0` and
        //    `com.unbound.ugui@2.0`: Unity 6 with legacy `"com.unity.textmeshpro": "3.0.6"`
        //    must resolve ONLY `com.unbound.ugui@2.0` (never both), while Unity 2022.3 with the
        //    same store resolves `com.unbound.textmeshpro@3.0`.
        let multi_store = root.join("multi-release-store");
        write_unbound_pkg(
            &multi_store,
            "com.unbound.ugui@2.0",
            "com.unbound.ugui",
            "2.0.0",
            r#""com.unity.modules.ui":"1.0.0","com.unity.modules.imgui":"1.0.0""#,
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.ugui",
                    "compatVersion": "2.0.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        write_unbound_pkg(
            &multi_store,
            "com.unbound.textmeshpro@3.0",
            "com.unbound.textmeshpro",
            "3.0.6",
            "",
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.textmeshpro",
                    "compatVersion": "3.0.6",
                    "supportedVersions": ">=3.0.0 <4.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );
        let multi_policy = PackagePolicy {
            provider: PackageProvider::Unbound,
            overrides: BTreeMap::new(),
            unbound_package_dirs: vec![multi_store],
        };
        let proj6_upgraded = root.join("unity6-upgraded-tmp3");
        write(
            &proj6_upgraded.join("Packages/manifest.json"),
            r#"{"dependencies":{"com.unity.textmeshpro":"3.0.6","com.unity.ugui":"2.0.0"}}"#,
        );
        let res6_upgraded = resolve_with_policy(
            &proj6_upgraded,
            &install6,
            PackageResolutionRules::default(),
            &multi_policy,
        )
        .unwrap();
        assert!(res6_upgraded.unreplaced_unity.is_empty());
        assert_eq!(
            res6_upgraded
                .packages
                .iter()
                .filter(|p| p.name == "com.unbound.ugui")
                .count(),
            1
        );
        assert!(
            !res6_upgraded
                .packages
                .iter()
                .any(|p| p.name == "com.unbound.textmeshpro"),
            "Unity 6 must not also resolve legacy com.unbound.textmeshpro@3.0 alongside com.unbound.ugui@2.0"
        );
        let res2022_multi = resolve_with_policy(
            &proj2022,
            &install2022,
            PackageResolutionRules::default(),
            &multi_policy,
        )
        .unwrap();
        assert!(res2022_multi.unreplaced_unity.is_empty());
        assert!(
            res2022_multi
                .packages
                .iter()
                .any(|p| p.name == "com.unbound.textmeshpro")
        );
        assert!(
            !res2022_multi
                .packages
                .iter()
                .any(|p| p.name == "com.unbound.ugui")
        );

        // 7. Non-semver `com.unity.ugui` root specifiers (`file:` dir, `.tgz` tarball, git `#v2.0.0`,
        //    and built-in `"default"`) alongside `com.unity.textmeshpro`, plus queue pop-order
        //    where `com.unity.textmeshpro` is popped BEFORE `com.unity.ugui` via a higher-sorting
        //    embedded package `com.zzz.consumer`.
        let local_ugui_dir = root.join("LocalPackages/com.unity.ugui");
        package(&local_ugui_dir, "com.unity.ugui", "2.0.0", "");
        let local_ugui_tgz = root.join("LocalPackages/com.unity.ugui-2.0.0.tgz");
        std::fs::write(
            &local_ugui_tgz,
            npm_tarball(&[(
                "package.json",
                r#"{"name":"com.unity.ugui","version":"2.0.0"}"#,
            )]),
        )
        .unwrap();
        for (idx, (ugui_spec, with_early_tmp_consumer)) in [
            ("file:../../LocalPackages/com.unity.ugui", false),
            ("file:../../LocalPackages/com.unity.ugui", true),
            ("file:../../LocalPackages/com.unity.ugui-2.0.0.tgz", false),
            ("https://example.com/ugui#v2.0.0", false),
            ("default", false),
            ("2.0.0", true),
        ]
        .into_iter()
        .enumerate()
        {
            for provider in [PackageProvider::Unbound, PackageProvider::Hybrid] {
                let proj_spec = root.join(format!("ugui-spec-{idx}-{provider:?}"));
                write(
                    &proj_spec.join("Packages/manifest.json"),
                    &format!(
                        r#"{{"dependencies":{{"com.unity.textmeshpro":"5.0.0","com.unity.ugui":"{ugui_spec}"}}}}"#
                    ),
                );
                if with_early_tmp_consumer {
                    // Embedded package sorting after `com.unity.ugui` pops first and pushes
                    // `com.unity.textmeshpro` onto the top of the stack so TMP pops before uGUI.
                    package(
                        &proj_spec.join("Packages/com.zzz.consumer"),
                        "com.zzz.consumer",
                        "1.0.0",
                        r#""com.unity.textmeshpro":"5.0.0""#,
                    );
                }
                let spec_policy = PackagePolicy {
                    provider,
                    overrides: BTreeMap::new(),
                    unbound_package_dirs: vec![helper_store.clone()],
                };
                let res_spec = resolve_with_policy(
                    &proj_spec,
                    &install6,
                    PackageResolutionRules::default(),
                    &spec_policy,
                )
                .unwrap();
                assert!(
                    res_spec.unreplaced_unity.is_empty(),
                    "ugui-spec-{idx}-{provider:?} ({ugui_spec}): unexpected unreplaced {:?}",
                    res_spec.unreplaced_unity
                );
                let ugui_pkgs: Vec<_> = res_spec
                    .packages
                    .iter()
                    .filter(|p| p.name == "com.unbound.ugui")
                    .collect();
                assert_eq!(
                    ugui_pkgs.len(),
                    1,
                    "ugui-spec-{idx}-{provider:?} ({ugui_spec}): expected exactly one com.unbound.ugui"
                );
                assert_eq!(ugui_pkgs[0].replaces.as_deref(), Some("com.unity.ugui"));
                assert_eq!(
                    ugui_pkgs[0].replaced_requested_version.as_deref(),
                    Some("2.0.0"),
                    "ugui-spec-{idx}-{provider:?} ({ugui_spec}): expected resolved semver 2.0.0"
                );
                assert_eq!(
                    res_spec
                        .replaced_package_aliases
                        .get("com.unity.textmeshpro")
                        .map(String::as_str),
                    Some("5.0.0")
                );
            }
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn mixed_unity_provider_with_ugui_unbound_override_aliases_unity6_tmp_without_duplicates() {
        let root = std::env::temp_dir().join(format!(
            "unbound-mixed-ugui-tmp-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let unbound_store = root.join("unbound-store");
        let install6 = UnityInstall {
            data: root.join("Unity6/Data"),
            version: UnityVersion::new(6000, 0, 71),
        };
        let builtin6 = install6.builtin_packages_dir();
        package(
            &builtin6.join("com.unity.modules.ui"),
            "com.unity.modules.ui",
            "1.0.0",
            "",
        );
        package(
            &builtin6.join("com.unity.ugui"),
            "com.unity.ugui",
            "2.0.0",
            r#""com.unity.modules.ui":"1.0.0""#,
        );
        write(
            &builtin6.join("com.unity.textmeshpro/package.json"),
            r#"{"name":"com.unity.textmeshpro","version":"5.0.0","type":"shim","dependencies":{"com.unity.ugui":"2.0.0"}}"#,
        );
        write_unbound_pkg(
            &unbound_store,
            "com.unbound.ugui@2.0",
            "com.unbound.ugui",
            "2.0.0",
            r#""com.unity.modules.ui":"1.0.0""#,
            Some(
                r#"{
                    "schemaVersion": 1,
                    "replaces": "com.unity.ugui",
                    "compatVersion": "2.0.0",
                    "supportedVersions": ">=2.0.0 <3.0.0",
                    "virtualPathAlias": true
                }"#,
            ),
        );

        // 1. Unity 6 with `--package-provider=unity --package-override=com.unity.ugui=unbound`
        //    and both `com.unity.ugui@2.0.0` and legacy `com.unity.textmeshpro@3.0.6` (with &
        //    without lockfile, and both pop orders): must resolve ONLY `com.unbound.ugui@2.0`,
        //    fold `com.unity.textmeshpro` into `replaced_package_aliases`, and never resolve
        //    Unity `com.unity.textmeshpro` alongside `com.unbound.ugui`.
        for (idx, (with_lock, early_tmp_consumer)) in [(false, false), (true, false), (false, true)]
            .into_iter()
            .enumerate()
        {
            let project = root.join(format!("unity-override-ugui-{idx}"));
            let cache = project.join("Library/PackageCache");
            package(
                &cache.join("com.unity.textmeshpro@3.0.6"),
                "com.unity.textmeshpro",
                "3.0.6",
                "",
            );
            write(
                &project.join("Packages/manifest.json"),
                r#"{"dependencies":{"com.unity.textmeshpro":"3.0.6","com.unity.ugui":"2.0.0"}}"#,
            );
            if with_lock {
                write(
                    &project.join("Packages/packages-lock.json"),
                    r#"{
                        "dependencies": {
                            "com.unity.textmeshpro": {"version": "3.0.6", "source": "registry"},
                            "com.unity.ugui": {"version": "2.0.0", "source": "builtin"}
                        }
                    }"#,
                );
            }
            if early_tmp_consumer {
                package(
                    &project.join("Packages/com.zzz.consumer"),
                    "com.zzz.consumer",
                    "1.0.0",
                    r#""com.unity.textmeshpro":"3.0.6""#,
                );
            }
            let mut overrides = BTreeMap::new();
            overrides.insert("com.unity.ugui".into(), PackageProvider::Unbound);
            let policy = PackagePolicy {
                provider: PackageProvider::Unity,
                overrides,
                unbound_package_dirs: vec![unbound_store.clone()],
            };
            let res = resolve_with_policy(
                &project,
                &install6,
                PackageResolutionRules::default(),
                &policy,
            )
            .unwrap();
            assert!(
                res.unreplaced_unity.is_empty(),
                "case {idx}: unexpected unreplaced {:?}",
                res.unreplaced_unity
            );
            assert_eq!(
                res.packages
                    .iter()
                    .filter(|p| p.name == "com.unbound.ugui")
                    .count(),
                1,
                "case {idx}: expected exactly one com.unbound.ugui"
            );
            assert!(
                !res.packages
                    .iter()
                    .any(|p| p.name == "com.unity.textmeshpro"),
                "case {idx}: must not resolve Unity com.unity.textmeshpro alongside com.unbound.ugui, got {:?}",
                res.packages.iter().map(|p| &p.name).collect::<Vec<_>>()
            );
            assert!(
                !res.packages.iter().any(|p| p.name == "com.unity.ugui"),
                "case {idx}: must not resolve Unity com.unity.ugui alongside com.unbound.ugui"
            );
            assert_eq!(
                res.replaced_package_aliases
                    .get("com.unity.textmeshpro")
                    .map(String::as_str),
                Some("5.0.0"),
                "case {idx}: expected com.unity.textmeshpro alias entry"
            );
        }

        // 2. Unity 6 with `--package-provider=unity` and direct `com.unbound.ugui@2.0.0` in
        //    `manifest.json` alongside `com.unity.textmeshpro@3.0.6`: must fold TMP into
        //    `replaced_package_aliases` instead of resolving both.
        {
            let project = root.join("direct-unbound-ugui-with-tmp");
            let cache = project.join("Library/PackageCache");
            package(
                &cache.join("com.unity.textmeshpro@3.0.6"),
                "com.unity.textmeshpro",
                "3.0.6",
                "",
            );
            write(
                &project.join("Packages/manifest.json"),
                r#"{"dependencies":{"com.unbound.ugui":"2.0.0","com.unity.textmeshpro":"3.0.6"}}"#,
            );
            let policy = PackagePolicy {
                provider: PackageProvider::Unity,
                overrides: BTreeMap::new(),
                unbound_package_dirs: vec![unbound_store.clone()],
            };
            let res = resolve_with_policy(
                &project,
                &install6,
                PackageResolutionRules::default(),
                &policy,
            )
            .unwrap();
            assert!(res.packages.iter().any(|p| p.name == "com.unbound.ugui"));
            assert!(
                !res.packages
                    .iter()
                    .any(|p| p.name == "com.unity.textmeshpro"),
                "direct com.unbound.ugui must suppress Unity com.unity.textmeshpro on Unity 6"
            );
            assert_eq!(
                res.replaced_package_aliases
                    .get("com.unity.textmeshpro")
                    .map(String::as_str),
                Some("5.0.0")
            );
        }

        // 3. Control: on Unity 2022.3 (< Feature::UguiContainsTextMeshPro), overriding
        //    `com.unity.ugui=unbound` under `--package-provider=unity` must keep
        //    `com.unity.textmeshpro@3.0.6` resolved from Unity as a separate package.
        {
            let install2022 = UnityInstall {
                data: root.join("Unity2022/Data"),
                version: UnityVersion::new(2022, 3, 10),
            };
            let builtin2022 = install2022.builtin_packages_dir();
            package(
                &builtin2022.join("com.unity.modules.ui"),
                "com.unity.modules.ui",
                "1.0.0",
                "",
            );
            let project = root.join("unity2022-control");
            let cache = project.join("Library/PackageCache");
            package(
                &cache.join("com.unity.textmeshpro@3.0.6"),
                "com.unity.textmeshpro",
                "3.0.6",
                "",
            );
            write(
                &project.join("Packages/manifest.json"),
                r#"{"dependencies":{"com.unity.textmeshpro":"3.0.6","com.unity.ugui":"2.0.0"}}"#,
            );
            let mut overrides = BTreeMap::new();
            overrides.insert("com.unity.ugui".into(), PackageProvider::Unbound);
            let policy = PackagePolicy {
                provider: PackageProvider::Unity,
                overrides,
                unbound_package_dirs: vec![unbound_store.clone()],
            };
            let res = resolve_with_policy(
                &project,
                &install2022,
                PackageResolutionRules::default(),
                &policy,
            )
            .unwrap();
            assert!(res.packages.iter().any(|p| p.name == "com.unbound.ugui"));
            assert!(
                res.packages
                    .iter()
                    .any(|p| p.name == "com.unity.textmeshpro"),
                "Unity 2022.3 must keep com.unity.textmeshpro separate from com.unbound.ugui"
            );
            assert!(
                !res.replaced_package_aliases
                    .contains_key("com.unity.textmeshpro")
            );
        }

        // 4. Inherited `com.unity.ugui=unbound` override on Unity 6 when `com.unity.textmeshpro`
        //    is listed alone and no compatible `com.unbound.ugui` exists must mark
        //    `explicit_override == true` so strict gates and `--player` never silently drop it.
        {
            let empty_store = root.join("empty-unbound-store");
            std::fs::create_dir_all(&empty_store).unwrap();
            let project = root.join("tmp-alone-missing-ugui");
            write(
                &project.join("Packages/manifest.json"),
                r#"{"dependencies":{"com.unity.textmeshpro":"5.0.0"}}"#,
            );
            let mut overrides = BTreeMap::new();
            overrides.insert("com.unity.ugui".into(), PackageProvider::Unbound);
            let policy = PackagePolicy {
                provider: PackageProvider::Unity,
                overrides,
                unbound_package_dirs: vec![empty_store],
            };
            let res = resolve_with_policy(
                &project,
                &install6,
                PackageResolutionRules::default(),
                &policy,
            )
            .unwrap();
            let unrep = res
                .unreplaced_unity
                .iter()
                .find(|u| u.name == "com.unity.textmeshpro")
                .expect(
                    "expected unreplaced com.unity.textmeshpro when com.unbound.ugui is absent",
                );
            assert!(
                unrep.explicit_override,
                "inherited com.unity.ugui=unbound override must propagate explicit_override = true"
            );
        }

        // 5. Control: explicit `com.unity.textmeshpro=unity` override prevents inheriting
        //    `com.unity.ugui=unbound` promotion.
        {
            let project = root.join("explicit-tmp-unity-override");
            let cache = project.join("Library/PackageCache");
            package(
                &cache.join("com.unity.textmeshpro@3.0.6"),
                "com.unity.textmeshpro",
                "3.0.6",
                "",
            );
            write(
                &project.join("Packages/manifest.json"),
                r#"{"dependencies":{"com.unity.textmeshpro":"3.0.6","com.unity.ugui":"2.0.0"}}"#,
            );
            let mut overrides = BTreeMap::new();
            overrides.insert("com.unity.ugui".into(), PackageProvider::Unbound);
            overrides.insert("com.unity.textmeshpro".into(), PackageProvider::Unity);
            let policy = PackagePolicy {
                provider: PackageProvider::Unity,
                overrides,
                unbound_package_dirs: vec![unbound_store],
            };
            let res = resolve_with_policy(
                &project,
                &install6,
                PackageResolutionRules::default(),
                &policy,
            )
            .unwrap();
            assert!(res.packages.iter().any(|p| p.name == "com.unbound.ugui"));
            assert!(
                res.packages
                    .iter()
                    .any(|p| p.name == "com.unity.textmeshpro"),
                "explicit com.unity.textmeshpro=unity override must keep com.unity.textmeshpro on Unity"
            );
            assert!(
                !res.replaced_package_aliases
                    .contains_key("com.unity.textmeshpro")
            );
        }

        // 6. Control: `--package-provider=unity --package-override=com.unity.ugui=hybrid` when
        //    `com.unbound.ugui` is missing or major-mismatched must fall back cleanly to Unity
        //    for both `com.unity.ugui` and `com.unity.textmeshpro` across both pop orders.
        {
            let mismatched_store = root.join("mismatched-ugui-store");
            write_unbound_pkg(
                &mismatched_store,
                "com.unbound.ugui@1.0",
                "com.unbound.ugui",
                "1.0.0",
                r#""com.unity.modules.ui":"1.0.0""#,
                Some(
                    r#"{
                        "schemaVersion": 1,
                        "replaces": "com.unity.ugui",
                        "compatVersion": "1.0.0",
                        "supportedVersions": ">=1.0.0 <2.0.0",
                        "virtualPathAlias": true
                    }"#,
                ),
            );
            for (idx, early_tmp_consumer) in [false, true].into_iter().enumerate() {
                let project = root.join(format!("hybrid-ugui-fallback-{idx}"));
                write(
                    &project.join("Packages/manifest.json"),
                    r#"{"dependencies":{"com.unity.textmeshpro":"5.0.0","com.unity.ugui":"2.0.0"}}"#,
                );
                if early_tmp_consumer {
                    package(
                        &project.join("Packages/com.zzz.consumer"),
                        "com.zzz.consumer",
                        "1.0.0",
                        r#""com.unity.textmeshpro":"5.0.0""#,
                    );
                }
                let mut overrides = BTreeMap::new();
                overrides.insert("com.unity.ugui".into(), PackageProvider::Hybrid);
                let policy = PackagePolicy {
                    provider: PackageProvider::Unity,
                    overrides,
                    unbound_package_dirs: vec![mismatched_store.clone()],
                };
                let res = resolve_with_policy(
                    &project,
                    &install6,
                    PackageResolutionRules::default(),
                    &policy,
                )
                .unwrap();
                assert!(
                    res.unreplaced_unity.is_empty(),
                    "hybrid fallback {idx}: unexpected unreplaced {:?}",
                    res.unreplaced_unity
                );
                assert!(
                    res.replaced_package_aliases.is_empty(),
                    "hybrid fallback {idx}: expected empty replaced_package_aliases, got {:?}",
                    res.replaced_package_aliases
                );
                assert!(
                    res.packages
                        .iter()
                        .any(|p| p.name == "com.unity.ugui" && p.source == PackageSource::BuiltIn),
                    "hybrid fallback {idx}: expected Unity com.unity.ugui"
                );
                assert!(
                    res.packages
                        .iter()
                        .any(|p| p.name == "com.unity.textmeshpro"
                            && p.source == PackageSource::BuiltIn),
                    "hybrid fallback {idx}: expected Unity com.unity.textmeshpro"
                );
                assert!(
                    !res.packages.iter().any(|p| p.name == "com.unbound.ugui"),
                    "hybrid fallback {idx}: must not resolve incompatible com.unbound.ugui"
                );
            }
        }

        let _ = std::fs::remove_dir_all(&root);
    }
}
