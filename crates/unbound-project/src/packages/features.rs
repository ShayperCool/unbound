use super::hub;
use super::lockfile::{Manifest, package_dependencies, read_package_bytes, read_package_json};
use super::policy::merged_unity_package_alias;
use super::registry::registry_document;
use super::types::{Package, PackageSource, Resolution};
use super::unbound_index::UnboundPackageIndex;
use crate::install::UnityInstall;
use anyhow::Result;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use unbound_compat::UnityVersion;

#[derive(Deserialize)]
pub(super) struct EditorPackageVersions {
    #[serde(default, rename = "minimumVersion")]
    pub(super) minimum_version: Option<String>,
    #[serde(default)]
    pub(super) version: Option<String>,
}

/// The minimum and recommended versions named by the installed Editor's package catalog.
pub(super) fn editor_package_versions(bundled: &Path) -> BTreeMap<String, EditorPackageVersions> {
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
pub(super) fn is_feature_package(root: &Path) -> bool {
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
pub(super) fn feature_default_members(root: &Path) -> impl Iterator<Item = String> {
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

pub(super) struct FeatureChoice {
    pub(super) recommended: String,
    pub(super) effective: String,
    pub(super) registry: bool,
    pub(super) displaced_requirements: Option<BTreeMap<String, String>>,
}

pub(super) fn select_feature_version(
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
pub(super) type PackageRequest = (String, (String, String, Option<String>), bool);

pub(super) fn dependency_requests<'a>(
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

pub(super) fn feature_graph_requests(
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

pub(super) fn latest_feature_version(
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
pub(super) fn newer(a: &str, b: &str) -> bool {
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

/// Replays only the requirements of the currently selected, reachable packages until fixed point.
/// If replaying oscillates between a lower version that pulls in an upgrade and a higher version
/// that drops the upgrader, pins the oscillating package to its highest version in the cycle and
/// replays to a consistent fixed point.
#[allow(clippy::too_many_arguments)]
pub(super) fn reconcile_feature_graph(
    mut resolution: Resolution,
    roots: &[PackageRequest],
    builtin: &Path,
    planning: Option<&hub::Planning<'_>>,
    unbound_index: Option<&UnboundPackageIndex>,
    unity_version: UnityVersion,
    protected: &BTreeSet<String>,
    floors: &mut BTreeMap<String, String>,
    mut resolve_requests: impl FnMut(
        &[PackageRequest],
        bool,
        &BTreeMap<String, String>,
    ) -> Result<Resolution>,
) -> Result<Resolution> {
    let mut previous = Vec::new();
    let mut history: Vec<(Vec<PackageRequest>, BTreeMap<String, (String, PathBuf)>)> = Vec::new();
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
            roots,
            builtin,
            planning,
            unbound_index,
            unity_version,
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
            resolution = resolve_requests(&requests, false, floors)?;
            history.push((previous.clone(), registry_versions(&resolution)));
            continue;
        }
        previous = requests.clone();
        resolution = resolve_requests(&requests, false, floors)?;
        history.push((previous.clone(), registry_versions(&resolution)));
    }
    Ok(resolution)
}
