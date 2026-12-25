use super::cache::{CacheDirIndex, SourceContext, package_caches, user_package_dirs};
use super::features::{
    PackageRequest, dependency_requests, editor_package_versions, feature_default_members,
    is_feature_package, newer, reconcile_feature_graph, select_feature_version,
};
use super::hub;
use super::lockfile::{Lock, Manifest, UNITY_REGISTRY, package_dependencies, read_package_json};
use super::policy::{
    PackagePolicy, PackageProvider, is_builtin_engine_module, is_replaceable_unity_package,
    merged_unity_package_alias,
};
use super::registry::{is_tarball, local_path};
use super::types::{
    Package, PackageSource, Resolution, UnreplacedUnityPackage, compute_package_version_upgrades,
    major_minor_of,
};
use super::unbound_index::UnboundPackageIndex;
use crate::{install::UnityInstall, semver};
use anyhow::{Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
};
use unbound_compat::PackageResolutionRules;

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
    resolve_inner(
        project,
        install,
        rules,
        policy,
        None,
        hub::grants(),
        std::env::var_os("UNBOUND_OFFLINE").is_some(),
    )
}

fn manifest_source(name: &str, version: &str, builtin: &Path) -> &'static str {
    if version.starts_with("file:") && is_tarball(version) {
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
    } else if is_builtin_engine_module(name) || builtin.join(name).join("package.json").exists() {
        "builtin"
    } else {
        "registry"
    }
}

pub(super) fn resolve_inner(
    project: &Path,
    install: &UnityInstall,
    rules: PackageResolutionRules,
    policy: &PackagePolicy,
    planning: Option<&hub::Planning<'_>>,
    grants: Option<&BTreeSet<String>>,
    offline: bool,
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

    let caches = package_caches(project);
    // The user's directories and the project's own cache, without the store.
    let user_dirs = user_package_dirs().len();
    let project_caches_len = caches.len().saturating_sub(1);
    let mut cache_index = CacheDirIndex::scan(&caches);
    let builtin = install.builtin_packages_dir();

    // Every package the lock knows, else the manifest's direct dependencies.
    let has_lock = lock.is_some();
    let mut wanted: BTreeMap<String, (String, String, Option<String>)> = BTreeMap::new();
    let mut fallback_builtins: BTreeSet<String> = BTreeSet::new();
    match lock {
        Some(lock) => {
            // Highest valid semver requested for each dependency across the lockfile, used only
            // when a newer-release `"builtin"` package is missing from the active installation and
            // not directly listed in `Packages/manifest.json`.
            let mut lock_dep_versions: BTreeMap<String, String> = BTreeMap::new();
            for entry in lock.dependencies.values() {
                for (dep_name, dep_ver) in &entry.dependencies {
                    if semver::Version::parse(dep_ver).is_none() {
                        continue;
                    }
                    lock_dep_versions
                        .entry(dep_name.clone())
                        .and_modify(|current| {
                            if newer(dep_ver, current) {
                                current.clone_from(dep_ver);
                            }
                        })
                        .or_insert_with(|| dep_ver.clone());
                }
            }

            for (name, entry) in lock.dependencies {
                if entry.source == "builtin" && !is_builtin_engine_module(&name) {
                    if cache_index
                        .find_exact(project_caches_len, &name, &entry.version)
                        .is_some()
                    {
                        wanted.insert(name, (entry.version, entry.source, entry.hash));
                    } else if let Some(installed) = read_package_json(&builtin.join(&name)) {
                        let major_mismatch = semver::Version::parse(&installed.version)
                            .is_some_and(|inst_v| {
                                semver::Version::parse(&entry.version)
                                    .is_none_or(|lock_v| lock_v.major() != inst_v.major())
                            });
                        if major_mismatch {
                            tracing::info!(
                                target: "unbound::packages",
                                package = %name,
                                locked_version = %entry.version,
                                installed_version = %installed.version,
                                "locked built-in package {name}@{} has a different major version than active install ({}); using installed built-in version",
                                entry.version,
                                installed.version
                            );
                            fallback_builtins.insert(name.clone());
                            wanted.insert(name, (installed.version, "builtin".into(), None));
                        } else {
                            wanted.insert(name, (entry.version, entry.source, entry.hash));
                        }
                    } else if builtin.is_dir() {
                        if let Some(manifest_ver) = manifest
                            .dependencies
                            .get(&name)
                            .filter(|v| v.as_str() != "default")
                        {
                            let fallback_src = manifest_source(&name, manifest_ver, &builtin);
                            tracing::info!(
                                target: "unbound::packages",
                                package = %name,
                                locked_version = %entry.version,
                                fallback_version = %manifest_ver,
                                fallback_source = fallback_src,
                                "locked built-in package {name}@{} is absent from active install; falling back to manifest {manifest_ver} ({fallback_src})",
                                entry.version
                            );
                            fallback_builtins.insert(name.clone());
                            wanted.insert(name, (manifest_ver.clone(), fallback_src.into(), None));
                        } else if let Some(dep_ver) = lock_dep_versions.get(&name) {
                            tracing::info!(
                                target: "unbound::packages",
                                package = %name,
                                locked_version = %entry.version,
                                fallback_version = %dep_ver,
                                "locked built-in package {name}@{} is absent from active install; falling back to lock dependency version {dep_ver} (registry)",
                                entry.version
                            );
                            fallback_builtins.insert(name.clone());
                            wanted.insert(name, (dep_ver.clone(), "registry".into(), None));
                        } else {
                            tracing::info!(
                                target: "unbound::packages",
                                package = %name,
                                locked_version = %entry.version,
                                "locked built-in package {name}@{} is absent from active install; falling back to registry",
                                entry.version
                            );
                            fallback_builtins.insert(name.clone());
                            wanted.insert(name, (entry.version, "registry".into(), None));
                        }
                    } else {
                        wanted.insert(name, (entry.version, entry.source, entry.hash));
                    }
                } else {
                    wanted.insert(name, (entry.version, entry.source, entry.hash));
                }
            }
        }
        None => {
            for (name, version) in &manifest.dependencies {
                let source = manifest_source(name, version, &builtin);
                wanted.insert(name.clone(), (version.clone(), source.into(), None));
            }
        }
    }
    // Embedded packages: any folder of `Packages/` with a package.json wins over the lock.
    let mut embedded_roots: HashMap<String, PathBuf> = HashMap::new();
    for entry in std::fs::read_dir(&packages_dir)?.flatten() {
        let root = entry.path();
        if let Some(json) = read_package_json(&root) {
            fallback_builtins.remove(&json.name);
            embedded_roots.entry(json.name.clone()).or_insert(root);
            wanted.insert(json.name, (json.version, "embedded".into(), None));
        }
    }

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
    let bundled = install.data.join("Resources/PackageManager/Editor");
    let store = crate::cache_root().join("packages");
    let source_ctx = SourceContext {
        packages_dir: &packages_dir,
        builtin: &builtin,
        bundled: &bundled,
        store: &store,
        manifest: &manifest,
        embedded_roots: &embedded_roots,
        project_caches_len,
        user_dirs,
        grants,
        offline,
    };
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
            if let Some(choice) = select_feature_version(
                &manifest,
                install,
                &builtin,
                &name,
                recommendation,
                pin,
                offline,
            ) {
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
        let mut expand_missing: BTreeSet<String> = BTreeSet::new();
        let mut tarball_versions: HashMap<PathBuf, Option<String>> = HashMap::new();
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
            let match_ver = source_ctx.match_version_of(
                req_name,
                req_source,
                &effective_ver,
                req_hash.as_deref(),
                &mut tarball_versions,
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
                            source_ctx.match_version_of(
                                &name,
                                &source,
                                &version,
                                hash.as_deref(),
                                &mut tarball_versions,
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
                    let match_version = source_ctx.match_version_of(
                        &name,
                        &source,
                        &version,
                        hash.as_deref(),
                        &mut tarball_versions,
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
                        let inspected_unity_root = source_ctx.inspect_unreplaced_unity_root(
                            &name,
                            &source,
                            &version,
                            hash.as_deref(),
                            &mut cache_index,
                        );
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
                if resolution
                    .packages
                    .iter()
                    .any(|p| p.effective_replaces() == Some(name.as_str()))
                {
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
                    let cross_release_fallback = fallback_builtins.contains(&name)
                        || expand_missing.contains(&name)
                        || (source == "builtin"
                            && root
                                .as_deref()
                                .and_then(read_package_json)
                                .is_some_and(|j| j.version != version));
                    let (root, kind, actual) = plan
                        .inspect(
                            &request,
                            expand || cross_release_fallback,
                            missing_reason.as_deref(),
                        )
                        .with_context(|| {
                            format!(
                                "Reading metadata for {name}@{}",
                                crate::git_packages::redacted(&version)
                            )
                        })?;
                    if expand {
                        queue.extend(dependency_requests(&root, &builtin, planning));
                    } else if fallback_builtins.contains(&name)
                        || expand_missing.contains(&name)
                        || (kind == PackageSource::BuiltIn && actual != version)
                    {
                        for req in dependency_requests(&root, &builtin, planning) {
                            if !root_names.contains(&req.0) {
                                expand_missing.insert(req.0.clone());
                                queue.push(req);
                            }
                        }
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
                let (found, inexact, err) = source_ctx.locate_package(
                    &name,
                    &source,
                    &version,
                    hash.as_deref(),
                    &mut cache_index,
                );
                source_error = err;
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
                let (path, _, _) = found.as_ref().with_context(|| {
                    format!(
                        "Could not resolve {name}@{} from {source}. Check the package source and retry.",
                        crate::git_packages::redacted(&version)
                    )
                })?;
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
            if let Some((root, found_source, found_version)) = &found {
                if expand {
                    queue.extend(dependency_requests(root, &builtin, planning));
                } else if fallback_builtins.contains(&name)
                    || expand_missing.contains(&name)
                    || (*found_source == PackageSource::BuiltIn && found_version != &version)
                {
                    // A newer-release built-in package that fell back to a registry/manifest
                    // package or resolved to a different installed built-in version (e.g.
                    // 17.4.0 in a 6000.4 lockfile resolving to 17.0.4 on a 6000.0 install) may
                    // require transitive dependencies absent from the lockfile; add only
                    // dependencies not already locked at the root.
                    for req in dependency_requests(root, &builtin, planning) {
                        if !root_names.contains(&req.0) {
                            expand_missing.insert(req.0.clone());
                            queue.push(req);
                        }
                    }
                }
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
        resolution = reconcile_feature_graph(
            resolution,
            &roots,
            &builtin,
            planning,
            unbound_index.as_ref(),
            install.version,
            &protected,
            &mut floors,
            &mut resolve_requests,
        )?;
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
