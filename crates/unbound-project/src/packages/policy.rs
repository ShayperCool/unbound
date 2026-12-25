use super::hub;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use unbound_compat::UnityVersion;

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

/// Unity 2023.2+ (Unity 6) folded `com.unity.textmeshpro` into `com.unity.ugui@2.0.0`, shipping
/// `com.unity.textmeshpro@5.0.0` as an empty `"type": "shim"` package whose only dependency is
/// `com.unity.ugui@2.0.0`. Returns `(target_unity_package, default_target_version)` when `name` is
/// folded into another Unity package on `unity_version`.
pub(super) fn merged_unity_package_alias(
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
