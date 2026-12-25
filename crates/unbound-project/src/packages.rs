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
mod cache;
mod features;
pub mod hub;
mod lockfile;
mod policy;
mod registry;
mod resolver;
mod role;
#[cfg(test)]
mod tests;
mod types;
mod unbound_index;

pub use cache::{package_caches, user_package_dirs};
pub use lockfile::{lock_text, module_packages};
pub use policy::{
    ENV_PACKAGE_OVERRIDES, ENV_PACKAGE_PROVIDER, ENV_UNBOUND_PACKAGES,
    PACKAGE_UPGRADE_NOTICE_DISMISSED_FILE, PROJECT_PROVIDER_CONFIG, PackagePolicy, PackageProvider,
    ProjectProviderConfig, is_builtin_engine_module, is_replaceable_unity_package,
};
pub use resolver::{resolve, resolve_with_policy};
pub use role::{
    PackageBuildRole, classify_active_package_role, classify_package_role,
    classify_unreplaced_unity_package, format_skipped_non_player_packages_log,
    is_pure_editor_tooling_unity_package, is_well_known_non_player_unity_package,
};
pub use types::{
    FeatureLock, Package, PackageSource, PackageVersionUpgrade, Resolution, UnboundCompat,
    UnreplacedUnityPackage, compute_package_version_upgrades, dismiss_package_upgrade_notice,
    effective_package_replaces, format_package_version_upgrades_log, format_unreplaced_unity_error,
    is_package_upgrade_notice_dismissed, major_minor_of, virtual_package_aliases,
};
pub use unbound_index::{UnboundPackageIndex, UnboundReplacementPreview, find_unbound_replacement};

pub(crate) use lockfile::package_name;
pub(crate) use registry::STORE_FORMAT;
pub(crate) use unbound_index::IndexedUnboundPackage;

// Shared imports for `hub` (and `tests`) which `use super::*;`.
#[allow(unused_imports)]
use crate::install::UnityInstall;
#[allow(unused_imports)]
use crate::semver;
#[allow(unused_imports)]
use anyhow::{Context, Result};
#[allow(unused_imports)]
use lockfile::read_package_bytes;
#[allow(unused_imports)]
use registry::registry_document;
#[allow(unused_imports)]
use resolver::resolve_inner;
#[allow(unused_imports)]
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
};
#[allow(unused_imports)]
use unbound_compat::{PackageResolutionRules, UnityVersion};

#[cfg(test)]
#[allow(unused_imports)]
use cache::find_git;
#[cfg(test)]
#[allow(unused_imports)]
use features::{feature_default_members, feature_graph_requests, latest_feature_version, newer};
#[cfg(test)]
#[allow(unused_imports)]
use lockfile::{Ordered, UTF8_BOM, read_package_json};
#[cfg(test)]
#[allow(unused_imports)]
use registry::{is_tarball, local_path, tar_entries, unpack_local_tarball};
#[cfg(test)]
#[allow(unused_imports)]
use serde::Deserialize;
