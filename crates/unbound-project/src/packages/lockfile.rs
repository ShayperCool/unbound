use super::features::feature_default_members;
use super::types::{FeatureLock, Package, PackageSource};
use crate::install::UnityInstall;
use anyhow::{Context, Result};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Deserialize)]
pub(super) struct Lock {
    pub(super) dependencies: BTreeMap<String, LockEntry>,
}

#[derive(Deserialize)]
pub(super) struct LockEntry {
    pub(super) version: String,
    pub(super) source: String,
    #[serde(default)]
    pub(super) hash: Option<String>,
    #[serde(default)]
    pub(super) dependencies: BTreeMap<String, String>,
}

#[derive(Deserialize)]
pub(super) struct Manifest {
    #[serde(default)]
    pub(super) dependencies: BTreeMap<String, String>,
    #[serde(default)]
    pub(super) testables: Vec<String>,
    #[serde(default, rename = "scopedRegistries")]
    pub(super) scoped_registries: Vec<ScopedRegistry>,
}

#[derive(Deserialize)]
pub(super) struct ScopedRegistry {
    pub(super) url: String,
    #[serde(default)]
    pub(super) scopes: Vec<String>,
}

/// Unity's package registry, for packages no scoped registry claims.
pub(super) const UNITY_REGISTRY: &str = "https://packages.unity.com";

impl Manifest {
    /// The registry `name` comes from: the scoped registry with the longest matching scope, else
    /// Unity's.
    pub(super) fn registry_for(&self, name: &str) -> &str {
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
pub(super) struct PackageJson {
    pub(super) name: String,
    #[serde(default)]
    pub(super) version: String,
    #[serde(default)]
    pub(super) dependencies: BTreeMap<String, String>,
}

/// A JSON object's members in the order its text lists them (serde_json's maps sort them).
pub(super) struct Ordered(Vec<(String, String)>);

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
pub(super) fn package_dependencies(root: &Path) -> Vec<(String, String)> {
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

/// The name in `root`'s package.json.
pub(crate) fn package_name(root: &Path) -> Option<String> {
    read_package_json(root).map(|json| json.name)
}

pub(super) fn read_package_json(root: &Path) -> Option<PackageJson> {
    let bytes = read_package_bytes(root).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// A package's `package.json`, without the UTF-8 byte order mark editors often save it with:
/// the Package Manager reads such a manifest (and the Editor compiles the package), where
/// serde_json rejects the mark.
pub(super) fn read_package_bytes(root: &Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = std::fs::read(root.join("package.json"))?;
    if bytes.starts_with(UTF8_BOM) {
        bytes.drain(..UTF8_BOM.len());
    }
    Ok(bytes)
}

pub(super) const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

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

/// The names of the project's packages that decide its engine modules: the resolved ones, the
/// manifest's own dependencies (the Editor resolves those even when a stale lock lacks them) and
/// the built-in modules those depend on.
pub fn module_packages(
    project: &Path,
    install: &UnityInstall,
    resolved: &[Package],
) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = resolved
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
