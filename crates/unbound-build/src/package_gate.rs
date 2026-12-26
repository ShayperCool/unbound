//! Strict publication gate and readiness audit for `--package-provider=unbound`.
//!
//! Ensures that player builds created under `--package-provider=unbound` contain no active
//! non-module `com.unity.*` runtime packages and that no compiled script source, managed plugin,
//! or bundled resource originates from Unity's `BuiltInPackages`, `Library/PackageCache/com.unity.*`,
//! or `<cache>/packages/com.unity.*`.

use anyhow::Result;
use serde::Serialize;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
pub use unbound_project::packages::{PackageBuildRole, classify_package_role};
use unbound_project::{
    PackageProvider, PackageSource, Project,
    packages::{
        UnboundPackageIndex, classify_active_package_role, classify_unreplaced_unity_package,
        format_skipped_non_player_packages_log, is_replaceable_unity_package,
        is_well_known_non_player_unity_package, major_minor_of,
    },
};

/// One non-module `com.unity.*` package flagged by the strict gate or readiness audit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OffendingPackage {
    pub name: String,
    pub requested_version: String,
    pub requested_major_minor: String,
    pub role: PackageBuildRole,
    pub reason: String,
}

/// Summary of how ready a project is for `--package-provider=unbound`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnboundReadinessReport {
    pub provider: String,
    pub replaced: Vec<ReplacedPackageSummary>,
    pub missing_runtime: Vec<OffendingPackage>,
    pub missing_editor_only: Vec<OffendingPackage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplacedPackageSummary {
    pub unity_name: String,
    pub requested_version: String,
    pub unbound_name: String,
    pub unbound_version: String,
}

/// Audits a project's readiness for `--package-provider=unbound`, splitting unreplaced non-module
/// `com.unity.*` packages into runtime vs editor-only.
pub fn audit_unbound_readiness(project: &Project) -> UnboundReadinessReport {
    let mut replaced = Vec::new();
    let mut missing_runtime = Vec::new();
    let mut missing_editor_only = Vec::new();
    let unbound_index = UnboundPackageIndex::scan(&project.package_policy.unbound_package_dirs);

    let strict_active = project.package_policy.provider == PackageProvider::Unbound;
    for pkg in &project.packages {
        if let Some(orig) = &pkg.replaces {
            replaced.push(ReplacedPackageSummary {
                unity_name: orig.clone(),
                requested_version: pkg
                    .replaced_requested_version
                    .clone()
                    .unwrap_or_else(|| pkg.compat_version_or_version().to_string()),
                unbound_name: pkg.name.clone(),
                unbound_version: pkg.version.clone(),
            });
            continue;
        }
        if !is_replaceable_unity_package(&pkg.name) || pkg.source == PackageSource::Unbound {
            continue;
        }
        if strict_active {
            // Under strict `unbound`, an active Unity package in `project.packages` (e.g. via
            // `--package-override <PKG>=unity`) is audited strictly structurally — matching
            // `enforce_strict_package_gate_with_logging` — even if a `com.unbound.*` replacement
            // exists or the package is in the well-known non-player name list.
            let role = classify_active_package_role(&pkg.root, pkg.testable);
            let entry = OffendingPackage {
                name: pkg.name.clone(),
                requested_major_minor: major_minor_of(&pkg.version),
                requested_version: pkg.version.clone(),
                role,
                reason: format!(
                    "resolved from Unity source '{}' instead of com.unbound.*",
                    pkg.source.as_str()
                ),
            };
            match role {
                PackageBuildRole::Runtime => missing_runtime.push(entry),
                PackageBuildRole::EditorOnly => missing_editor_only.push(entry),
            }
        } else if let Err(reason) =
            unbound_index.find_replacement_for_release(&pkg.name, &pkg.version, project.version)
        {
            let role = if is_well_known_non_player_unity_package(&pkg.name) {
                PackageBuildRole::EditorOnly
            } else {
                classify_package_role(&pkg.root)
            };
            let entry = OffendingPackage {
                name: pkg.name.clone(),
                requested_major_minor: major_minor_of(&pkg.version),
                requested_version: pkg.version.clone(),
                role,
                reason,
            };
            match role {
                PackageBuildRole::Runtime => missing_runtime.push(entry),
                PackageBuildRole::EditorOnly => missing_editor_only.push(entry),
            }
        }
    }

    for unreplaced in &project.unreplaced_unity_packages {
        let role = classify_unreplaced_unity_package(unreplaced);
        let entry = OffendingPackage {
            name: unreplaced.name.clone(),
            requested_version: unreplaced.requested_version.clone(),
            requested_major_minor: unreplaced.requested_major_minor.clone(),
            role,
            reason: unreplaced.reason.clone(),
        };
        match role {
            PackageBuildRole::Runtime => missing_runtime.push(entry),
            PackageBuildRole::EditorOnly => missing_editor_only.push(entry),
        }
    }

    replaced.sort_by(|a, b| a.unity_name.cmp(&b.unity_name));
    missing_runtime.sort_by(|a, b| a.name.cmp(&b.name));
    missing_editor_only.sort_by(|a, b| a.name.cmp(&b.name));

    UnboundReadinessReport {
        provider: project.package_policy.provider.as_str().to_string(),
        replaced,
        missing_runtime,
        missing_editor_only,
    }
}

/// Enforces the strict publication package gate before building or running a player.
///
/// - Always fails if an explicit `--package-override <PKG>=unbound` failed to resolve.
/// - When `provider == PackageProvider::Unbound`, rejects the build if any active non-module
///   `com.unity.*` runtime package remains unreplaced or resolved from a Unity source (allowing
///   `com.unity.modules.*` built-in engine modules and excluded non-player editor/IDE/test-only
///   packages that contribute zero runtime artifacts).
pub fn enforce_strict_package_gate(project: &Project) -> Result<()> {
    enforce_strict_package_gate_with_logging(project, true)
}

/// Same as [`enforce_strict_package_gate`], with optional suppression of the skipped-packages info
/// log when the caller already logged it while opening the project.
pub fn enforce_strict_package_gate_with_logging(
    project: &Project,
    log_skipped: bool,
) -> Result<()> {
    let explicit_failures: Vec<_> = project
        .unreplaced_unity_packages
        .iter()
        .filter(|u| u.explicit_override)
        .cloned()
        .collect();
    if !explicit_failures.is_empty() {
        anyhow::bail!(
            "{}",
            unbound_project::packages::format_unreplaced_unity_error(&explicit_failures)
        );
    }

    if project.package_policy.provider != PackageProvider::Unbound {
        return Ok(());
    }

    let mut offending: Vec<OffendingPackage> = Vec::new();
    let mut skipped_non_player: Vec<String> = Vec::new();
    for unreplaced in &project.unreplaced_unity_packages {
        let role = classify_unreplaced_unity_package(unreplaced);
        if role == PackageBuildRole::Runtime {
            offending.push(OffendingPackage {
                name: unreplaced.name.clone(),
                requested_version: unreplaced.requested_version.clone(),
                requested_major_minor: unreplaced.requested_major_minor.clone(),
                role,
                reason: unreplaced.reason.clone(),
            });
        } else {
            skipped_non_player.push(unreplaced.name.clone());
        }
    }

    // Active Unity packages inside `project.packages` (e.g. via `--package-override <pkg>=unity`)
    // are checked strictly structurally — NEVER exempted by well-known package name — so no
    // proprietary Unity runtime assembly, DLL, or asset can ever enter player compilation/packing.
    for pkg in &project.packages {
        if !is_replaceable_unity_package(&pkg.name) || pkg.source == PackageSource::Unbound {
            continue;
        }
        let role = classify_active_package_role(&pkg.root, pkg.testable);
        if role == PackageBuildRole::Runtime {
            offending.push(OffendingPackage {
                name: pkg.name.clone(),
                requested_major_minor: major_minor_of(&pkg.version),
                requested_version: pkg.version.clone(),
                role,
                reason: format!(
                    "resolved from Unity source '{}' instead of com.unbound.*",
                    pkg.source.as_str()
                ),
            });
        }
    }

    if offending.is_empty() {
        if log_skipped
            && let Some(summary) = format_skipped_non_player_packages_log(&skipped_non_player)
        {
            tracing::info!(
                target: "unbound::packages",
                skipped_count = skipped_non_player.len(),
                "{summary}"
            );
        }
        return Ok(());
    }

    offending.sort_by(|a, b| a.name.cmp(&b.name));
    anyhow::bail!("{}", format_gate_failure_table(&offending));
}

/// Formats a diagnostic table listing every offending `com.unity.*` package and requested
/// `major.minor`.
pub fn format_gate_failure_table(offending: &[OffendingPackage]) -> String {
    let mut out = format!(
        "strict --package-provider=unbound publication gate failed: {} non-module com.unity.* runtime package(s) remain:\n",
        offending.len()
    );
    out.push_str(&format!(
        "  {:<44} {:<14} {:<12} {}\n",
        "PACKAGE", "REQUESTED", "MAJOR.MINOR", "REASON"
    ));
    out.push_str(&format!("  {}\n", "-".repeat(96)));
    for entry in offending {
        out.push_str(&format!(
            "  {:<44} {:<14} {:<12} {}\n",
            entry.name, entry.requested_version, entry.requested_major_minor, entry.reason
        ));
    }
    out
}

/// Collects all runtime assembly source files and plugin DLL paths from `graph` for origin
/// verification via [`verify_player_outputs`].
pub fn collect_graph_source_paths(graph: &unbound_project::Graph) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for asm in &graph.assemblies {
        if asm.editor_only {
            continue;
        }
        for src in &asm.sources {
            out.push(src.file.clone());
        }
        for plugin in &asm.plugins {
            out.push(plugin.clone());
        }
        for analyzer in &asm.analyzers {
            out.push(analyzer.clone());
        }
        for add in &asm.additional_files {
            out.push(add.file.clone());
        }
        if let Some(rsp) = &asm.response_file {
            out.push(rsp.path.clone());
            for reference in &rsp.references {
                out.push(reference.clone());
            }
            for (_, reference) in &rsp.aliased {
                out.push(reference.clone());
            }
        }
    }
    out
}

/// Collects bundled scene, shader, and reachable asset file paths from [`DiscoveredAssets`] for
/// origin verification via [`verify_player_outputs`].
pub fn collect_discovered_asset_paths(
    discovered: &crate::asset_discovery::DiscoveredAssets,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    out.extend(discovered.scenes.iter().map(|(_, p)| p.clone()));
    out.extend(discovered.shader_files.iter().cloned());
    match &discovered.reachable_files {
        Some(files) => out.extend(files.iter().cloned()),
        None => out.extend(discovered.path_to_unity.keys().cloned()),
    }
    out
}

/// Verifies that no player build artifact source (output DLL, compiled script assembly input,
/// plugin, or bundled resource) originates from Unity's `BuiltInPackages`,
/// `Library/PackageCache/com.unity.*`, or `<cache>/packages/com.unity.*` when
/// `provider == PackageProvider::Unbound`.
pub fn verify_player_outputs(project: &Project, artifact_sources: &[PathBuf]) -> Result<()> {
    if project.package_policy.provider != PackageProvider::Unbound {
        return Ok(());
    }

    let builtin_dir = normalize_for_prefix(&project.install.builtin_packages_dir());
    let project_pkg_cache =
        normalize_for_prefix(&project.packages_root.join("Library/PackageCache"));
    let unbound_pkg_cache = normalize_for_prefix(&unbound_project::cache_root().join("packages"));
    let allowed_unbound_dirs: BTreeSet<PathBuf> = project
        .package_policy
        .unbound_package_dirs
        .iter()
        .map(|d| normalize_for_prefix(d))
        .collect();
    let user_unity_dirs: Vec<PathBuf> = unbound_project::packages::user_package_dirs()
        .into_iter()
        .map(|d| normalize_for_prefix(&d))
        .filter(|d| !allowed_unbound_dirs.contains(d))
        .collect();

    let mut violations: BTreeSet<(String, String)> = BTreeSet::new();
    for path in artifact_sources {
        let norm = normalize_for_prefix(path);
        if let Some(origin) = forbidden_unity_origin(
            &norm,
            &builtin_dir,
            &project_pkg_cache,
            &unbound_pkg_cache,
            &user_unity_dirs,
        ) {
            violations.insert((path.display().to_string(), origin));
        }
    }

    if violations.is_empty() {
        return Ok(());
    }

    let mut out = format!(
        "strict --package-provider=unbound output gate failed: {} artifact(s) originate from Unity package stores:\n",
        violations.len()
    );
    for (path, origin) in violations {
        out.push_str(&format!("  - {path} ({origin})\n"));
    }
    anyhow::bail!("{out}");
}

fn normalize_for_prefix(path: &Path) -> PathBuf {
    unbound_project::landing(path)
}

fn forbidden_unity_origin(
    path: &Path,
    builtin_dir: &Path,
    project_pkg_cache: &Path,
    unbound_pkg_cache: &Path,
    user_unity_dirs: &[PathBuf],
) -> Option<String> {
    if let Ok(rel) = path.strip_prefix(builtin_dir)
        && let Some(pkg_folder) = first_folder_name(rel)
        && !is_module_folder(&pkg_folder)
    {
        return Some(format!("Unity BuiltInPackages/{pkg_folder}"));
    }
    if let Ok(rel) = path.strip_prefix(project_pkg_cache)
        && let Some(pkg_folder) = first_folder_name(rel)
        && is_non_module_unity_folder(&pkg_folder)
    {
        return Some(format!("Library/PackageCache/{pkg_folder}"));
    }
    if let Ok(rel) = path.strip_prefix(unbound_pkg_cache)
        && let Some(pkg_folder) = first_folder_name(rel)
        && is_non_module_unity_folder(&pkg_folder)
    {
        return Some(format!("unbound cache packages/{pkg_folder}"));
    }
    for user_dir in user_unity_dirs {
        if let Ok(rel) = path.strip_prefix(user_dir)
            && let Some(pkg_folder) = first_folder_name(rel)
            && is_non_module_unity_folder(&pkg_folder)
        {
            return Some(format!("user package dir/{pkg_folder}"));
        }
    }

    // Fallback structural check in case a path came through an alternate mount/symlink spelling.
    let parts: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    for (i, part) in parts.iter().enumerate() {
        let Some(next) = parts.get(i + 1) else {
            continue;
        };
        if part == "BuiltInPackages" && !is_module_folder(next) {
            return Some(format!("Unity BuiltInPackages/{next}"));
        }
        if part == "PackageCache"
            && i > 0
            && parts[i - 1] == "Library"
            && is_non_module_unity_folder(next)
        {
            return Some(format!("Library/PackageCache/{next}"));
        }
        if part == "packages" && is_non_module_unity_folder(next) {
            return Some(format!("package cache/{next}"));
        }
    }
    None
}

fn first_folder_name(rel: &Path) -> Option<String> {
    rel.components()
        .next()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
}

fn is_module_folder(folder: &str) -> bool {
    let base = folder.split('@').next().unwrap_or(folder);
    unbound_project::packages::is_builtin_engine_module(base)
}

fn is_non_module_unity_folder(folder: &str) -> bool {
    let base = folder.split('@').next().unwrap_or(folder);
    is_replaceable_unity_package(base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use unbound_compat::{Profile, UnityVersion};
    use unbound_project::{
        OpenOptions, Package, PackagePolicy, Settings, UnboundCompat, UnityInstall,
        UnreplacedUnityPackage, packages::FeatureLock,
    };

    fn scratch_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "unbound-pkg-gate-{label}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_project(
        root: &Path,
        policy: PackagePolicy,
        packages: Vec<Package>,
        unreplaced: Vec<UnreplacedUnityPackage>,
    ) -> Project {
        let version: UnityVersion = "6000.0.71f1".parse().unwrap();
        Project {
            root: root.to_path_buf(),
            assets: root.join("Assets"),
            packages_root: root.to_path_buf(),
            library_redirect: None,
            open_options: OpenOptions::default(),
            version,
            profile: Profile::for_version(version).unwrap(),
            install: UnityInstall {
                data: root.join("UnityEditor/Data"),
                version,
            },
            settings: Settings::default(),
            packages,
            missing_packages: Vec::new(),
            inexact_packages: Vec::new(),
            package_policy: policy,
            unreplaced_unity_packages: unreplaced,
            package_version_upgrades: Vec::new(),
            replaced_package_aliases: std::collections::BTreeMap::new(),
            package_feature_lock: FeatureLock::default(),
        }
    }

    #[test]
    fn strict_gate_rejects_unreplaced_runtime_unity_and_allows_modules_and_editor_only() {
        let dir = scratch_dir("strict");
        let editor_only_root = dir.join("unity-editor-pkg");
        std::fs::create_dir_all(editor_only_root.join("Editor")).unwrap();
        std::fs::write(
            editor_only_root.join("package.json"),
            r#"{"name":"com.unity.ide.sample","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            editor_only_root.join("Editor/Sample.Editor.asmdef"),
            r#"{"name":"Sample.Editor","includePlatforms":["Editor"]}"#,
        )
        .unwrap();
        std::fs::write(
            editor_only_root.join("Editor/Tool.cs"),
            "public class Tool {}\n",
        )
        .unwrap();
        assert_eq!(
            classify_package_role(&editor_only_root),
            PackageBuildRole::EditorOnly
        );

        let runtime_root = dir.join("unity-runtime-pkg");
        std::fs::create_dir_all(runtime_root.join("Runtime")).unwrap();
        std::fs::write(
            runtime_root.join("package.json"),
            r#"{"name":"com.unity.sample","version":"2.3.1"}"#,
        )
        .unwrap();
        std::fs::write(
            runtime_root.join("Runtime/Sample.cs"),
            "public class Sample {}\n",
        )
        .unwrap();
        assert_eq!(
            classify_package_role(&runtime_root),
            PackageBuildRole::Runtime
        );

        let unbound_root = dir.join("com.unbound.sample");
        std::fs::create_dir_all(&unbound_root).unwrap();

        let policy = PackagePolicy {
            provider: PackageProvider::Unbound,
            ..Default::default()
        };

        // 1. Fails when a runtime com.unity.* package is unreplaced.
        let failing = make_project(
            &dir,
            policy.clone(),
            vec![Package {
                name: "com.unity.modules.core".into(),
                version: "1.0.0".into(),
                source: PackageSource::BuiltIn,
                root: dir.join("UnityEditor/Data/Resources/PackageManager/BuiltInPackages/com.unity.modules.core"),
                testable: false,
                replaces: None,
                replaced_requested_version: None,
                compat_version: None,
                compat: None,
            }],
            vec![UnreplacedUnityPackage {
                name: "com.unity.sample".into(),
                requested_version: "2.3.1".into(),
                requested_major_minor: "2.3".into(),
                reason: "no com.unbound.* replacement found for com.unity.sample".into(),
                explicit_override: false,
                inspected_unity_root: Some(runtime_root),
            }],
        );
        let err = enforce_strict_package_gate(&failing)
            .unwrap_err()
            .to_string();
        assert!(err.contains("com.unity.sample"), "{err}");
        assert!(err.contains("2.3"), "{err}");

        // 2. Passes once replaced with com.unbound.sample, with com.unity.modules.* and verified
        //    editor-only package allowed.
        let passing = make_project(
            &dir,
            policy,
            vec![
                Package {
                    name: "com.unity.modules.core".into(),
                    version: "1.0.0".into(),
                    source: PackageSource::BuiltIn,
                    root: dir.join("UnityEditor/Data/Resources/PackageManager/BuiltInPackages/com.unity.modules.core"),
                    testable: false,
                    replaces: None,
                    replaced_requested_version: None,
                    compat_version: None,
                    compat: None,
                },
                Package {
                    name: "com.unbound.sample".into(),
                    version: "2.3.0".into(),
                    source: PackageSource::Unbound,
                    root: unbound_root.clone(),
                    testable: false,
                    replaces: Some("com.unity.sample".into()),
                    replaced_requested_version: Some("2.3.1".into()),
                    compat_version: Some("2.3.0".into()),
                    compat: Some(UnboundCompat {
                        schema_version: 1,
                        replaces: "com.unity.sample".into(),
                        compat_version: "2.3.0".into(),
                        supported_versions: ">=2.0.0 <3.0.0".into(),
                        virtual_path_alias: true,
                        asmdef_guid_map: BTreeMap::new(),
                        guid_map: BTreeMap::new(),
                    }),
                },
            ],
            vec![UnreplacedUnityPackage {
                name: "com.unity.ide.sample".into(),
                requested_version: "1.0.0".into(),
                requested_major_minor: "1.0".into(),
                reason: "no replacement".into(),
                explicit_override: false,
                inspected_unity_root: Some(editor_only_root),
            }],
        );
        enforce_strict_package_gate(&passing).unwrap();

        // 3. Output artifact origin check rejects Unity BuiltInPackages / PackageCache / cache
        //    packages while allowing Assets and com.unbound.* outputs.
        verify_player_outputs(
            &passing,
            &[
                dir.join("Assets/Scripts/Game.cs"),
                unbound_root.join("Runtime/Sample.cs"),
            ],
        )
        .unwrap();

        let bad_cache = dir.join("Library/PackageCache/com.unity.ugui@2.0.0/Runtime/Image.cs");
        let out_err = verify_player_outputs(&passing, &[bad_cache])
            .unwrap_err()
            .to_string();
        assert!(
            out_err.contains("Library/PackageCache/com.unity.ugui@2.0.0"),
            "{out_err}"
        );

        let bad_builtin = dir.join(
            "UnityEditor/Data/Resources/PackageManager/BuiltInPackages/com.unity.ugui/Runtime/Image.cs",
        );
        assert!(verify_player_outputs(&passing, &[bad_builtin]).is_err());

        let bad_unbound_cache = unbound_project::cache_root()
            .join("packages/com.unity.addressables@2.0.0/Runtime/A.cs");
        assert!(verify_player_outputs(&passing, &[bad_unbound_cache]).is_err());

        // 4. Readiness audit splits runtime vs editor-only packages cleanly.
        let audit = audit_unbound_readiness(&failing);
        assert_eq!(audit.missing_runtime.len(), 1);
        assert_eq!(audit.missing_runtime[0].name, "com.unity.sample");
        assert!(audit.missing_editor_only.is_empty());

        let audit_passing = audit_unbound_readiness(&passing);
        assert_eq!(audit_passing.replaced.len(), 1);
        assert!(audit_passing.missing_runtime.is_empty());
        assert_eq!(audit_passing.missing_editor_only.len(), 1);
        assert_eq!(
            audit_passing.missing_editor_only[0].name,
            "com.unity.ide.sample"
        );

        // 5. Explicit `=unbound` override failure is rejected even in `hybrid` mode.
        let hybrid_explicit_fail = make_project(
            &dir,
            PackagePolicy {
                provider: PackageProvider::Hybrid,
                ..Default::default()
            },
            Vec::new(),
            vec![UnreplacedUnityPackage {
                name: "com.unity.missing".into(),
                requested_version: "1.0.0".into(),
                requested_major_minor: "1.0".into(),
                reason: "no com.unbound.* replacement found".into(),
                explicit_override: true,
                inspected_unity_root: None,
            }],
        );
        assert!(enforce_strict_package_gate(&hybrid_explicit_fail).is_err());

        // 6. Negative controls for `classify_package_role`: fail closed on runtime JSON/jslib,
        //    and on non-editor-only `.asmdef` inside `Tests/` or `Editor/`.
        let json_pkg = dir.join("pkg-runtime-json");
        std::fs::create_dir_all(json_pkg.join("Runtime")).unwrap();
        std::fs::write(
            json_pkg.join("package.json"),
            r#"{"name":"com.unity.j","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(json_pkg.join("Runtime/Config.json"), "{}").unwrap();
        assert_eq!(classify_package_role(&json_pkg), PackageBuildRole::Runtime);

        let jslib_pkg = dir.join("pkg-runtime-jslib");
        std::fs::create_dir_all(jslib_pkg.join("Runtime")).unwrap();
        std::fs::write(
            jslib_pkg.join("package.json"),
            r#"{"name":"com.unity.js","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            jslib_pkg.join("Runtime/Bridge.jslib"),
            "mergeInto(LibraryManager.library, {});",
        )
        .unwrap();
        assert_eq!(classify_package_role(&jslib_pkg), PackageBuildRole::Runtime);

        let tests_runtime_pkg = dir.join("pkg-tests-runtime-asmdef");
        std::fs::create_dir_all(tests_runtime_pkg.join("Tests/Runtime")).unwrap();
        std::fs::write(
            tests_runtime_pkg.join("package.json"),
            r#"{"name":"com.unity.t","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            tests_runtime_pkg.join("Tests/Runtime/PlayTests.asmdef"),
            r#"{"name":"PlayTests","includePlatforms":[]}"#,
        )
        .unwrap();
        assert_eq!(
            classify_package_role(&tests_runtime_pkg),
            PackageBuildRole::Runtime
        );

        let bad_editor_asmdef_pkg = dir.join("pkg-editor-bad-asmdef");
        std::fs::create_dir_all(bad_editor_asmdef_pkg.join("Editor")).unwrap();
        std::fs::write(
            bad_editor_asmdef_pkg.join("package.json"),
            r#"{"name":"com.unity.e","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            bad_editor_asmdef_pkg.join("Editor/Bad.asmdef"),
            r#"{"name":"Bad","includePlatforms":[]}"#,
        )
        .unwrap();
        assert_eq!(
            classify_package_role(&bad_editor_asmdef_pkg),
            PackageBuildRole::Runtime
        );

        // 7. Extra user Unity package directory (`--packages`) is also caught by forbidden_unity_origin.
        let user_unity_dir = dir.join("extra-user-unity-pkgs");
        let bad_user_file = user_unity_dir.join("com.unity.ugui@2.0.0/Runtime/Image.cs");
        assert!(
            forbidden_unity_origin(
                &bad_user_file,
                &dir.join("UnityEditor/Data/Resources/PackageManager/BuiltInPackages"),
                &dir.join("Library/PackageCache"),
                &unbound_project::cache_root().join("packages"),
                std::slice::from_ref(&user_unity_dir),
            )
            .is_some()
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn strict_gate_skips_standard_editor_ide_test_packages_and_blocks_active_or_runtime_leaks() {
        let dir = scratch_dir("editor-ide-test-skip");
        let policy = PackagePolicy {
            provider: PackageProvider::Unbound,
            ..Default::default()
        };

        // Create realistic on-disk layouts matching the 5 standard non-player packages + a
        // TestAssemblies-only package.
        let vs_root = dir.join("com.unity.ide.visualstudio@2.0.22");
        std::fs::create_dir_all(vs_root.join("Editor")).unwrap();
        std::fs::write(
            vs_root.join("package.json"),
            r#"{"name":"com.unity.ide.visualstudio","version":"2.0.22"}"#,
        )
        .unwrap();
        std::fs::write(vs_root.join("ValidationConfig.json"), "{}").unwrap();
        std::fs::write(vs_root.join("ValidationExceptions.json"), "{}").unwrap();
        std::fs::write(
            vs_root.join("Editor/com.unity.ide.visualstudio.asmdef"),
            r#"{"name":"Unity.VisualStudio.Editor","includePlatforms":["Editor"]}"#,
        )
        .unwrap();
        std::fs::write(vs_root.join("Editor/Vs.cs"), "public class Vs {}\n").unwrap();

        let mem_root = dir.join("com.unity.memoryprofiler@1.1.1");
        std::fs::create_dir_all(mem_root.join("Runtime")).unwrap();
        std::fs::write(
            mem_root.join("package.json"),
            r#"{"name":"com.unity.memoryprofiler","version":"1.1.1"}"#,
        )
        .unwrap();
        std::fs::write(
            mem_root.join("Runtime/Unity.MemoryProfiler.asmdef"),
            r#"{"name":"Unity.MemoryProfiler","includePlatforms":[]}"#,
        )
        .unwrap();
        std::fs::write(
            mem_root.join("Runtime/MetadataInjector.cs"),
            "public class MetadataInjector {}\n",
        )
        .unwrap();

        let settings_root = dir.join("com.unity.settings-manager@2.1.0");
        std::fs::create_dir_all(settings_root.join("Editor")).unwrap();
        std::fs::create_dir_all(settings_root.join("Content")).unwrap();
        std::fs::write(
            settings_root.join("package.json"),
            r#"{"name":"com.unity.settings-manager","version":"2.1.0"}"#,
        )
        .unwrap();
        std::fs::write(settings_root.join("ValidationExceptions.json"), "{}").unwrap();
        std::fs::write(settings_root.join("Content/Options.png"), b"PNG").unwrap();
        std::fs::write(
            settings_root.join("Editor/Unity.Settings.Editor.asmdef"),
            r#"{"name":"Unity.Settings.Editor","includePlatforms":["Editor"]}"#,
        )
        .unwrap();

        let custom_test_root = dir.join("com.unity.custom.test-helper@1.0.0");
        std::fs::create_dir_all(custom_test_root.join("Tests")).unwrap();
        std::fs::write(
            custom_test_root.join("package.json"),
            r#"{"name":"com.unity.custom.test-helper","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            custom_test_root.join("Tests/Helper.Tests.asmdef"),
            r#"{"name":"Helper.Tests","includePlatforms":[],"optionalUnityReferences":["TestAssemblies"]}"#,
        )
        .unwrap();
        std::fs::write(
            custom_test_root.join("Tests/HelperTest.cs"),
            "public class HelperTest {}\n",
        )
        .unwrap();

        // 1. All 5 standard non-player packages (both with inspected_unity_root and with None,
        //    simulating a clean machine without Unity caches) plus a TestAssemblies-only package
        //    are cleanly skipped by strict player gate.
        let unreplaced = vec![
            UnreplacedUnityPackage {
                name: "com.unity.ide.visualstudio".into(),
                requested_version: "2.0.22".into(),
                requested_major_minor: "2.0".into(),
                reason: "no replacement".into(),
                explicit_override: false,
                inspected_unity_root: Some(vs_root.clone()),
            },
            UnreplacedUnityPackage {
                name: "com.unity.memoryprofiler".into(),
                requested_version: "1.1.1".into(),
                requested_major_minor: "1.1".into(),
                reason: "no replacement".into(),
                explicit_override: false,
                inspected_unity_root: Some(mem_root.clone()),
            },
            UnreplacedUnityPackage {
                name: "com.unity.settings-manager".into(),
                requested_version: "2.1.0".into(),
                requested_major_minor: "2.1".into(),
                reason: "no replacement".into(),
                explicit_override: false,
                inspected_unity_root: Some(settings_root),
            },
            UnreplacedUnityPackage {
                name: "com.unity.test-framework".into(),
                requested_version: "1.6.0".into(),
                requested_major_minor: "1.6".into(),
                reason: "no replacement".into(),
                explicit_override: false,
                inspected_unity_root: None,
            },
            UnreplacedUnityPackage {
                name: "com.unity.test-framework.performance".into(),
                requested_version: "3.2.0".into(),
                requested_major_minor: "3.2".into(),
                reason: "no replacement".into(),
                explicit_override: false,
                inspected_unity_root: None,
            },
            UnreplacedUnityPackage {
                name: "com.unity.custom.test-helper".into(),
                requested_version: "1.0.0".into(),
                requested_major_minor: "1.0".into(),
                reason: "no replacement".into(),
                explicit_override: false,
                inspected_unity_root: Some(custom_test_root.clone()),
            },
            UnreplacedUnityPackage {
                name: "com.unity.multiplayer.center".into(),
                requested_version: "1.0.0".into(),
                requested_major_minor: "1.0".into(),
                reason: "no replacement".into(),
                explicit_override: false,
                inspected_unity_root: None,
            },
            UnreplacedUnityPackage {
                name: "com.unity.collab-proxy".into(),
                requested_version: "2.11.4".into(),
                requested_major_minor: "2.11".into(),
                reason: "no replacement".into(),
                explicit_override: false,
                inspected_unity_root: None,
            },
            UnreplacedUnityPackage {
                name: "com.unity.editorcoroutines".into(),
                requested_version: "1.0.0".into(),
                requested_major_minor: "1.0".into(),
                reason: "no replacement".into(),
                explicit_override: false,
                inspected_unity_root: None,
            },
            UnreplacedUnityPackage {
                name: "com.unity.recorder".into(),
                requested_version: "5.1.7".into(),
                requested_major_minor: "5.1".into(),
                reason: "no replacement".into(),
                explicit_override: false,
                inspected_unity_root: None,
            },
            UnreplacedUnityPackage {
                name: "com.unity.formats.fbx".into(),
                requested_version: "5.1.4".into(),
                requested_major_minor: "5.1".into(),
                reason: "no replacement".into(),
                explicit_override: false,
                inspected_unity_root: None,
            },
        ];
        let project = make_project(&dir, policy.clone(), Vec::new(), unreplaced.clone());
        enforce_strict_package_gate(&project).unwrap();

        let audit = audit_unbound_readiness(&project);
        assert!(
            audit.missing_runtime.is_empty(),
            "{:?}",
            audit.missing_runtime
        );
        assert_eq!(audit.missing_editor_only.len(), 11);

        // 2. Adding a runtime package without replacement (even one whose name sounds profiler-
        //    adjacent, such as com.unity.profiling.core) MUST still fail loudly.
        let mut with_runtime = unreplaced.clone();
        with_runtime.push(UnreplacedUnityPackage {
            name: "com.unity.profiling.core".into(),
            requested_version: "1.0.3".into(),
            requested_major_minor: "1.0".into(),
            reason: "no com.unbound.* replacement found".into(),
            explicit_override: false,
            inspected_unity_root: None,
        });
        let failing_runtime = make_project(&dir, policy.clone(), Vec::new(), with_runtime);
        let err = enforce_strict_package_gate(&failing_runtime)
            .unwrap_err()
            .to_string();
        assert!(err.contains("com.unity.profiling.core"), "{err}");
        assert!(!err.contains("com.unity.ide.visualstudio"), "{err}");
        assert!(!err.contains("com.unity.memoryprofiler"), "{err}");

        // 3. Explicit `--package-override com.unity.ide.visualstudio=unbound` MUST still fail.
        let explicit_override = make_project(
            &dir,
            policy.clone(),
            Vec::new(),
            vec![UnreplacedUnityPackage {
                name: "com.unity.ide.visualstudio".into(),
                requested_version: "2.0.22".into(),
                requested_major_minor: "2.0".into(),
                reason: "no replacement".into(),
                explicit_override: true,
                inspected_unity_root: Some(vs_root),
            }],
        );
        assert!(enforce_strict_package_gate(&explicit_override).is_err());

        // 4. Security invariant: an ACTIVE Unity package in `project.packages` (e.g. via
        //    `--package-override com.unity.memoryprofiler=unity` under global `unbound`) is NOT
        //    exempted by the well-known name list because its `Runtime/` asmdef would enter the
        //    player build.
        let active_mem_leak = make_project(
            &dir,
            policy.clone(),
            vec![Package {
                name: "com.unity.memoryprofiler".into(),
                version: "1.1.1".into(),
                source: PackageSource::Registry,
                root: mem_root,
                testable: false,
                replaces: None,
                replaced_requested_version: None,
                compat_version: None,
                compat: None,
            }],
            Vec::new(),
        );
        let err = enforce_strict_package_gate(&active_mem_leak)
            .unwrap_err()
            .to_string();
        assert!(err.contains("com.unity.memoryprofiler"), "{err}");
        // Audit agrees with strict gate under `provider == Unbound` for active Unity packages.
        let active_mem_audit = audit_unbound_readiness(&active_mem_leak);
        assert_eq!(active_mem_audit.missing_runtime.len(), 1);
        assert_eq!(
            active_mem_audit.missing_runtime[0].name,
            "com.unity.memoryprofiler"
        );

        // 5. Security invariant: an ACTIVE testable Unity package with `TestAssemblies` fails
        //    closed to Runtime because `testable: true` allows compiling its test assembly.
        let active_testable_leak = make_project(
            &dir,
            policy.clone(),
            vec![Package {
                name: "com.unity.custom.test-helper".into(),
                version: "1.0.0".into(),
                source: PackageSource::Embedded,
                root: custom_test_root,
                testable: true,
                replaces: None,
                replaced_requested_version: None,
                compat_version: None,
                compat: None,
            }],
            Vec::new(),
        );
        assert!(enforce_strict_package_gate(&active_testable_leak).is_err());
        let active_testable_audit = audit_unbound_readiness(&active_testable_leak);
        assert_eq!(active_testable_audit.missing_runtime.len(), 1);
        assert_eq!(
            active_testable_audit.missing_runtime[0].name,
            "com.unity.custom.test-helper"
        );

        // 6. Security invariant: an ACTIVE `com.unity.recorder` (e.g. via `--package-override
        //    com.unity.recorder=unity`) is STILL rejected structurally because its `Runtime/`
        //    asmdef would enter the player build.
        let recorder_root = dir.join("com.unity.recorder@5.1.7");
        std::fs::create_dir_all(recorder_root.join("Runtime")).unwrap();
        std::fs::write(
            recorder_root.join("package.json"),
            r#"{"name":"com.unity.recorder","version":"5.1.7"}"#,
        )
        .unwrap();
        std::fs::write(
            recorder_root.join("Runtime/Unity.Recorder.asmdef"),
            r#"{"name":"Unity.Recorder","includePlatforms":[]}"#,
        )
        .unwrap();
        std::fs::write(
            recorder_root.join("Runtime/RecorderBindings.cs"),
            "public class RecorderBindings {}\n",
        )
        .unwrap();
        let active_recorder_leak = make_project(
            &dir,
            policy.clone(),
            vec![Package {
                name: "com.unity.recorder".into(),
                version: "5.1.7".into(),
                source: PackageSource::Registry,
                root: recorder_root,
                testable: false,
                replaces: None,
                replaced_requested_version: None,
                compat_version: None,
                compat: None,
            }],
            Vec::new(),
        );
        let err = enforce_strict_package_gate(&active_recorder_leak)
            .unwrap_err()
            .to_string();
        assert!(err.contains("com.unity.recorder"), "{err}");
        let active_recorder_audit = audit_unbound_readiness(&active_recorder_leak);
        assert_eq!(active_recorder_audit.missing_runtime.len(), 1);
        assert_eq!(
            active_recorder_audit.missing_runtime[0].name,
            "com.unity.recorder"
        );

        // 6b. Security invariant: `com.unity.formats.fbx` is skipped when excluded (even with its
        //     on-disk `Runtime/Unity.Formats.Fbx.Runtime.asmdef` present), STILL fails on explicit
        //     `=unbound` override, and when ACTIVE via `--package-override com.unity.formats.fbx=unity`
        //     is STILL rejected structurally by both strict gate and readiness audit. Meanwhile, a
        //     genuine runtime format package (`com.unity.formats.alembic`) is still rejected even
        //     when excluded.
        let fbx_root = dir.join("com.unity.formats.fbx@5.1.4");
        std::fs::create_dir_all(fbx_root.join("Editor")).unwrap();
        std::fs::create_dir_all(fbx_root.join("Runtime")).unwrap();
        std::fs::write(
            fbx_root.join("package.json"),
            r#"{"name":"com.unity.formats.fbx","version":"5.1.4"}"#,
        )
        .unwrap();
        std::fs::write(
            fbx_root.join("Editor/Unity.Formats.Fbx.Editor.asmdef"),
            r#"{"name":"Unity.Formats.Fbx.Editor","includePlatforms":["Editor"]}"#,
        )
        .unwrap();
        std::fs::write(
            fbx_root.join("Runtime/Unity.Formats.Fbx.Runtime.asmdef"),
            r#"{"name":"Unity.Formats.Fbx.Runtime","includePlatforms":[]}"#,
        )
        .unwrap();
        std::fs::write(
            fbx_root.join("Runtime/FbxPrefab.cs"),
            "using UnityEngine;\ninternal class FbxPrefab : MonoBehaviour {}\n",
        )
        .unwrap();

        let excluded_fbx_with_root = make_project(
            &dir,
            policy.clone(),
            Vec::new(),
            vec![UnreplacedUnityPackage {
                name: "com.unity.formats.fbx".into(),
                requested_version: "5.1.4".into(),
                requested_major_minor: "5.1".into(),
                reason: "no com.unbound.* replacement found for com.unity.formats.fbx".into(),
                explicit_override: false,
                inspected_unity_root: Some(fbx_root.clone()),
            }],
        );
        enforce_strict_package_gate(&excluded_fbx_with_root).unwrap();
        let excluded_fbx_audit = audit_unbound_readiness(&excluded_fbx_with_root);
        assert!(excluded_fbx_audit.missing_runtime.is_empty());
        assert_eq!(excluded_fbx_audit.missing_editor_only.len(), 1);
        assert_eq!(
            excluded_fbx_audit.missing_editor_only[0].name,
            "com.unity.formats.fbx"
        );

        let explicit_fbx_override = make_project(
            &dir,
            policy.clone(),
            Vec::new(),
            vec![UnreplacedUnityPackage {
                name: "com.unity.formats.fbx".into(),
                requested_version: "5.1.4".into(),
                requested_major_minor: "5.1".into(),
                reason: "no com.unbound.* replacement found for com.unity.formats.fbx".into(),
                explicit_override: true,
                inspected_unity_root: Some(fbx_root.clone()),
            }],
        );
        assert!(enforce_strict_package_gate(&explicit_fbx_override).is_err());

        let active_fbx_leak = make_project(
            &dir,
            policy.clone(),
            vec![Package {
                name: "com.unity.formats.fbx".into(),
                version: "5.1.4".into(),
                source: PackageSource::Registry,
                root: fbx_root,
                testable: false,
                replaces: None,
                replaced_requested_version: None,
                compat_version: None,
                compat: None,
            }],
            Vec::new(),
        );
        let err = enforce_strict_package_gate(&active_fbx_leak)
            .unwrap_err()
            .to_string();
        assert!(err.contains("com.unity.formats.fbx"), "{err}");
        let active_fbx_audit = audit_unbound_readiness(&active_fbx_leak);
        assert_eq!(active_fbx_audit.missing_runtime.len(), 1);
        assert_eq!(
            active_fbx_audit.missing_runtime[0].name,
            "com.unity.formats.fbx"
        );

        let alembic_runtime = make_project(
            &dir,
            policy,
            Vec::new(),
            vec![UnreplacedUnityPackage {
                name: "com.unity.formats.alembic".into(),
                requested_version: "2.3.4".into(),
                requested_major_minor: "2.3".into(),
                reason: "no com.unbound.* replacement found for com.unity.formats.alembic".into(),
                explicit_override: false,
                inspected_unity_root: None,
            }],
        );
        let err = enforce_strict_package_gate(&alembic_runtime)
            .unwrap_err()
            .to_string();
        assert!(err.contains("com.unity.formats.alembic"), "{err}");
        let alembic_audit = audit_unbound_readiness(&alembic_runtime);
        assert_eq!(alembic_audit.missing_runtime.len(), 1);
        assert_eq!(
            alembic_audit.missing_runtime[0].name,
            "com.unity.formats.alembic"
        );

        // 7. `collect_graph_source_paths` includes Roslyn analyzers, additional files, and
        //    response-file paths/references so `verify_player_outputs` blocks Unity-cached inputs.
        let unity_analyzer =
            dir.join("Library/PackageCache/com.unity.burst@1.8.0/Runtime/Burst.Analyzer.dll");
        let unity_additional =
            dir.join("Library/PackageCache/com.unity.burst@1.8.0/Editor/Data.Gen.additionalfile");
        let unity_rsp_ref =
            dir.join("Library/PackageCache/com.unity.ugui@2.0.0/Runtime/UnityEngine.UI.dll");
        let unity_rsp_aliased =
            dir.join("Library/PackageCache/com.unity.timeline@1.8.0/Runtime/Timeline.dll");
        let graph = unbound_project::Graph {
            assemblies: vec![unbound_project::ScriptAssembly {
                name: "Assembly-CSharp".into(),
                asmdef: None,
                predefined: None,
                sources: Vec::new(),
                defines: Vec::new(),
                references: Vec::new(),
                plugins: Vec::new(),
                analyzers: vec![unity_analyzer.clone()],
                additional_files: vec![unbound_project::assemblies::Source {
                    file: unity_additional.clone(),
                    path: "Packages/com.unity.burst/Editor/Data.Gen.additionalfile".into(),
                }],
                allow_unsafe: false,
                no_engine_references: false,
                editor_only: false,
                net_standard: false,
                root_namespace: String::new(),
                response_file: Some(unbound_project::response_files::ResponseFile {
                    path: dir.join("Assets/csc.rsp"),
                    defines: Vec::new(),
                    references: vec![unity_rsp_ref.clone()],
                    aliased: vec![("tl".into(), unity_rsp_aliased.clone())],
                    arguments: Vec::new(),
                    errors: Vec::new(),
                }),
            }],
            warnings: Vec::new(),
            excluded_modules: BTreeSet::new(),
            disabled_modules: Vec::new(),
        };
        let collected = collect_graph_source_paths(&graph);
        assert!(collected.contains(&unity_analyzer));
        assert!(collected.contains(&unity_additional));
        assert!(collected.contains(&unity_rsp_ref));
        assert!(collected.contains(&unity_rsp_aliased));
        let out_err = verify_player_outputs(&active_recorder_leak, &collected)
            .unwrap_err()
            .to_string();
        assert!(out_err.contains("Burst.Analyzer.dll"), "{out_err}");
        assert!(out_err.contains("Data.Gen.additionalfile"), "{out_err}");
        assert!(out_err.contains("UnityEngine.UI.dll"), "{out_err}");
        assert!(out_err.contains("Timeline.dll"), "{out_err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn audit_unbound_readiness_recognizes_unity6_textmeshpro_alias_only_on_unity6() {
        let dir = scratch_dir("tmp-alias-readiness");
        let ugui_store = dir.join("ugui-store");
        let ugui_dir = ugui_store.join("com.unbound.ugui@2.0");
        std::fs::create_dir_all(&ugui_dir).unwrap();
        std::fs::write(
            ugui_dir.join("package.json"),
            r#"{"name":"com.unbound.ugui","version":"2.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            ugui_dir.join("unbound-compat.json"),
            r#"{"schemaVersion":1,"replaces":"com.unity.ugui","compatVersion":"2.0.0","supportedVersions":">=2.0.0 <3.0.0","virtualPathAlias":true}"#,
        )
        .unwrap();

        let tmp3_store = dir.join("tmp3-store");
        let tmp3_dir = tmp3_store.join("com.unbound.textmeshpro@3.0");
        std::fs::create_dir_all(&tmp3_dir).unwrap();
        std::fs::write(
            tmp3_dir.join("package.json"),
            r#"{"name":"com.unbound.textmeshpro","version":"3.0.6"}"#,
        )
        .unwrap();
        std::fs::write(
            tmp3_dir.join("unbound-compat.json"),
            r#"{"schemaVersion":1,"replaces":"com.unity.textmeshpro","compatVersion":"3.0.6","supportedVersions":">=3.0.0 <4.0.0","virtualPathAlias":true}"#,
        )
        .unwrap();

        let tmp_pkg_root = dir.join("unity-tmp");
        std::fs::create_dir_all(&tmp_pkg_root).unwrap();
        std::fs::write(
            tmp_pkg_root.join("package.json"),
            r#"{"name":"com.unity.textmeshpro","version":"5.0.0"}"#,
        )
        .unwrap();

        let make_policy = |dirs: Vec<PathBuf>| PackagePolicy {
            provider: PackageProvider::Unity,
            overrides: std::collections::BTreeMap::new(),
            unbound_package_dirs: dirs,
        };
        let make_tmp_pkg = |ver: &str| Package {
            name: "com.unity.textmeshpro".into(),
            version: ver.into(),
            source: PackageSource::BuiltIn,
            root: tmp_pkg_root.clone(),
            testable: false,
            replaces: None,
            replaced_requested_version: None,
            compat_version: None,
            compat: None,
        };

        // 1. Unity 6 (6000.0.71f1): com.unity.textmeshpro@5.0.0 and legacy @3.0.6 are covered
        //    by com.unbound.ugui@2.0.
        for ver in ["5.0.0", "3.0.6"] {
            let proj6 = make_project(
                &dir,
                make_policy(vec![ugui_store.clone()]),
                vec![make_tmp_pkg(ver)],
                Vec::new(),
            );
            let report6 = audit_unbound_readiness(&proj6);
            assert!(
                report6.missing_runtime.is_empty() && report6.missing_editor_only.is_empty(),
                "Unity 6 audit should recognize com.unity.textmeshpro@{ver} via com.unbound.ugui@2.0: {report6:?}"
            );
        }

        // 2. Unity 6 with ONLY legacy com.unbound.textmeshpro@3.0 (no com.unbound.ugui@2.0) must
        //    still flag com.unity.textmeshpro@3.0.6 as missing because Unity 6 folded TMP into ugui.
        let proj6_only_tmp3 = make_project(
            &dir,
            make_policy(vec![tmp3_store.clone()]),
            vec![make_tmp_pkg("3.0.6")],
            Vec::new(),
        );
        let report6_only_tmp3 = audit_unbound_readiness(&proj6_only_tmp3);
        assert!(
            report6_only_tmp3
                .missing_runtime
                .iter()
                .chain(report6_only_tmp3.missing_editor_only.iter())
                .any(|p| p.name == "com.unity.textmeshpro"),
            "Unity 6 must require com.unbound.ugui@2.0, not legacy com.unbound.textmeshpro@3.0: {report6_only_tmp3:?}"
        );

        // 3. Control: Unity 2022.3.10f1 (< Feature::UguiContainsTextMeshPro) must NOT accept
        //    com.unbound.ugui@2.0, and MUST accept com.unbound.textmeshpro@3.0.
        let mut proj2022_ugui = make_project(
            &dir,
            make_policy(vec![ugui_store]),
            vec![make_tmp_pkg("3.0.6")],
            Vec::new(),
        );
        proj2022_ugui.version = unbound_compat::UnityVersion::new(2022, 3, 10);
        let report2022_ugui = audit_unbound_readiness(&proj2022_ugui);
        assert!(
            report2022_ugui
                .missing_runtime
                .iter()
                .chain(report2022_ugui.missing_editor_only.iter())
                .any(|p| p.name == "com.unity.textmeshpro"),
            "Unity 2022.3 audit must still flag com.unity.textmeshpro when only com.unbound.ugui@2.0 exists"
        );

        let mut proj2022_tmp3 = make_project(
            &dir,
            make_policy(vec![tmp3_store]),
            vec![make_tmp_pkg("3.0.6")],
            Vec::new(),
        );
        proj2022_tmp3.version = unbound_compat::UnityVersion::new(2022, 3, 10);
        let report2022_tmp3 = audit_unbound_readiness(&proj2022_tmp3);
        assert!(
            report2022_tmp3.missing_runtime.is_empty()
                && report2022_tmp3.missing_editor_only.is_empty(),
            "Unity 2022.3 audit should accept com.unbound.textmeshpro@3.0: {report2022_tmp3:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
