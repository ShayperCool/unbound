//! Classifies `com.unity.*` packages by whether they contribute runtime artifacts to player
//! builds or are non-player (editor-only, IDE integration, test-framework, or build tooling).

use super::UnreplacedUnityPackage;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// Whether a package contributes runtime artifacts to player builds or is non-player
/// (editor-only, IDE-only, test-only, or metadata-only such as a feature bundle).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PackageBuildRole {
    Runtime,
    EditorOnly,
}

/// Returns `true` for pure IDE integration, build-toolchain/sysroot, and Unity-hosted editor
/// tooling packages (`com.unity.ide.*`, `com.unity.toolchain.*`, `com.unity.sysroot*`,
/// `com.unity.multiplayer.center`, `com.unity.collab-proxy`) that Unity project templates include
/// by default and that carry zero game-runtime APIs.
///
/// Even in default (non-`--player`) strict `--package-provider=unbound` opens, unreplaced packages
/// in this set are skipped (unless explicitly overridden via `--package-override <pkg>=unbound`)
/// so standard Unity projects open out of the box without manual edits to `Packages/manifest.json`.
pub fn is_pure_editor_tooling_unity_package(name: &str) -> bool {
    name.starts_with("com.unity.ide.")
        || name.starts_with("com.unity.toolchain.")
        || name.starts_with("com.unity.sysroot.")
        || matches!(
            name,
            "com.unity.sysroot" | "com.unity.multiplayer.center" | "com.unity.collab-proxy"
        )
}

/// Returns `true` for standard Unity Editor / IDE / test-runner / profiler / build-tooling
/// packages that are routinely listed in `Packages/manifest.json` (or `packages-lock.json`)
/// but are not required for player builds.
///
/// Used ONLY for unreplaced (excluded) packages under `--package-provider=unbound` and for
/// readiness auditing — NEVER to allow an active Unity package inside `Project::packages` to
/// bypass structural inspection or output origin verification.
///
/// Packages that ship genuine game-runtime APIs (such as `com.unity.profiling.core`,
/// `com.unity.purchasing`, `com.unity.cinemachine`, or `com.unity.ugui`) are intentionally
/// excluded from this list.
pub fn is_well_known_non_player_unity_package(name: &str) -> bool {
    if is_pure_editor_tooling_unity_package(name)
        || name.starts_with("com.unity.test-framework.")
        || name.starts_with("com.unity.feature.")
    {
        return true;
    }
    matches!(
        name,
        "com.unity.test-framework"
            | "com.unity.testtools.codecoverage"
            | "com.unity.settings-manager"
            | "com.unity.memoryprofiler"
            | "com.unity.editorcoroutines"
            | "com.unity.searcher"
            | "com.unity.recorder"
            | "com.unity.formats.fbx"
            | "com.unity.bindings.openimageio"
            | "com.unity.performance.profile-analyzer"
            | "com.unity.mobile.android-logcat"
            | "com.unity.device-simulator.devices"
            | "com.unity.assetbundlebrowser"
            | "com.unity.shaderanalysis"
            | "com.unity.services.deployment"
            | "com.unity.services.deployment.api"
            | "com.unity.learn.iet-framework.authoring"
            | "com.unity.package-manager-ui"
            | "com.unity.ui.builder"
    )
}

/// Classifies an unreplaced (excluded) `com.unity.*` package as either `Runtime` or
/// `EditorOnly` (non-player).
///
/// Because an unreplaced package is never added to `Project::packages`, zero scripts, managed
/// DLLs, native plugins, shaders, or assets from it can enter player builds. Well-known Unity
/// editor/IDE/test/profiler packages and packages structurally verified on disk to contain zero
/// runtime artifacts are classified as `EditorOnly`; everything else fails closed to `Runtime`.
pub fn classify_unreplaced_unity_package(unreplaced: &UnreplacedUnityPackage) -> PackageBuildRole {
    if is_well_known_non_player_unity_package(&unreplaced.name) {
        return PackageBuildRole::EditorOnly;
    }
    unreplaced
        .inspected_unity_root
        .as_deref()
        .map(classify_package_role)
        .unwrap_or(PackageBuildRole::Runtime)
}

/// Formats one concise structured info log line listing non-player `com.unity.*` packages skipped
/// under `--package-provider=unbound`.
pub fn format_skipped_non_player_packages_log(skipped: &[String]) -> Option<String> {
    if skipped.is_empty() {
        return None;
    }
    let mut sorted: Vec<&str> = skipped.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    sorted.dedup();
    Some(format!(
        "strict --package-provider=unbound: skipping {} non-player (editor/IDE/test-only) com.unity.* package(s): {}",
        sorted.len(),
        sorted.join(", ")
    ))
}

/// Verifies whether a package directory is strictly non-player (zero runtime DLLs, `.cs`,
/// shaders, native libraries, or runtime assets). Fails closed (`Runtime`) if the directory does
/// not exist or contains any file that cannot be proven non-player.
pub fn classify_package_role(root: &Path) -> PackageBuildRole {
    classify_package_role_inner(root, true)
}

/// Structural classification for an *active* Unity package present in `Project::packages`.
///
/// When `testable` is `true` (embedded or listed in `manifest.json`'s `testables`), assemblies
/// marked only with `optionalUnityReferences: ["TestAssemblies"]` could still be compiled unless
/// gated by `UNITY_INCLUDE_TESTS` or `includePlatforms: ["Editor"]`, so they fail closed to
/// `Runtime`.
pub fn classify_active_package_role(root: &Path, testable: bool) -> PackageBuildRole {
    classify_package_role_inner(root, !testable)
}

fn classify_package_role_inner(root: &Path, allow_test_assemblies: bool) -> PackageBuildRole {
    if !root.is_dir() {
        return PackageBuildRole::Runtime;
    }

    let mut asmdef_non_player: BTreeMap<PathBuf, bool> = BTreeMap::new();
    let mut editor_only_folder_plugins: Vec<PathBuf> = Vec::new();
    let mut files: Vec<PathBuf> = Vec::new();

    let mut walker = walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0 || !crate::assetdb::is_hidden(&e.file_name().to_string_lossy())
        });

    while let Some(entry) = walker.next() {
        let Ok(entry) = entry else {
            return PackageBuildRole::Runtime;
        };
        // Fail closed on any symlink inside the package: script/plugin walkers follow symlinks,
        // so a symlinked runtime file or directory would otherwise be silently skipped here.
        if entry.depth() > 0 && entry.file_type().is_symlink() {
            return PackageBuildRole::Runtime;
        }
        let path = entry.path().to_path_buf();
        if entry.depth() > 0 && entry.file_type().is_dir() {
            let Ok(rel) = path.strip_prefix(root) else {
                return PackageBuildRole::Runtime;
            };
            // Skip hidden Unity `~` documentation/samples folders, which Unity never imports.
            if entry.file_name().to_string_lossy().ends_with('~') {
                walker.skip_current_dir();
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            if crate::plugin_defaults::FOLDER_PLUGIN_EXTENSIONS.contains(&ext.as_str()) {
                if !is_editor_only_plugin(&path, rel, &ext) {
                    return PackageBuildRole::Runtime;
                }
                // Record the verified editor-only folder plugin, but KEEP descending so nested
                // symlinks, `.asmdef`/`.asmref`/`.cs`/`.additionalfile`, or runtime plugins inside
                // it are still caught (script and plugin scanners also descend into folder plugins).
                editor_only_folder_plugins.push(path);
            }
            continue;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("asmdef"))
            && let Some(dir) = path.parent()
        {
            let is_non_player = is_non_player_asmdef(&path, allow_test_assemblies);
            asmdef_non_player
                .entry(dir.to_path_buf())
                .and_modify(|v| *v &= is_non_player)
                .or_insert(is_non_player);
        }
        files.push(path);
    }

    for file in &files {
        let Ok(rel) = file.strip_prefix(root) else {
            continue;
        };
        // Only skip hidden Unity `~` documentation/samples folders, which Unity never imports.
        // Do NOT blindly skip `Editor/` or `Tests/`: `.asmdef` platform filters and `.dll`
        // PluginImporter settings apply regardless of folder name.
        if has_ignored_tilde_folder_component(rel) {
            continue;
        }
        let ext = file
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if ext == "meta" {
            continue;
        }
        if is_package_metadata_file(rel, &ext) {
            continue;
        }

        let in_editor_folder = has_folder_component(rel, "Editor");
        let in_editor_only_folder_plugin = editor_only_folder_plugins
            .iter()
            .any(|dir| file.starts_with(dir));
        // Anything inside a `Resources/` folder outside `Editor/` is bundled into player builds.
        if !in_editor_folder && has_folder_component(rel, "Resources") {
            return PackageBuildRole::Runtime;
        }

        match ext.as_str() {
            "asmdef" => {
                if let Some(dir) = file.parent()
                    && !asmdef_non_player.get(dir).copied().unwrap_or(false)
                {
                    return PackageBuildRole::Runtime;
                }
            }
            "asmref" => {
                // `.asmref` attaches its folder's `.cs` files to a referenced assembly (which
                // can be any runtime assembly, overriding `Editor/` folder placement and any
                // parent `.asmdef`). Always fail closed to `Runtime`.
                return PackageBuildRole::Runtime;
            }
            "rsp" => {
                // Response files (`csc.rsp`, etc.) can inject `-define:` directives into assembly
                // `defineConstraints` evaluation even when placed inside `Editor/`. Fail closed.
                return PackageBuildRole::Runtime;
            }
            "additionalfile" => {
                // Roslyn analyzer additional files (`*.<Analyzer>.additionalfile`) are passed to
                // runtime assembly compilation regardless of `Editor/` folder placement.
                return PackageBuildRole::Runtime;
            }
            "cs" => {
                let is_non_player_cs =
                    match owning_asmdef_non_player(file, root, &asmdef_non_player) {
                        Some(is_np) => is_np,
                        None => in_editor_folder,
                    };
                if !is_non_player_cs {
                    return PackageBuildRole::Runtime;
                }
            }
            ext if is_plugin_file_extension(ext) => {
                if !is_editor_only_plugin(file, rel, ext) {
                    return PackageBuildRole::Runtime;
                }
            }
            _ => {
                // Strict allowlist outside `Editor/` (and verified editor-only folder plugins):
                // any unrecognized file (such as `Runtime/Config.json`, `Runtime/link.xml`,
                // `Runtime/Bridge.jslib`, `.java`, `.txt`, `.shader`, assets) fails closed.
                if !in_editor_folder
                    && !in_editor_only_folder_plugin
                    && !is_proven_non_runtime_file(rel, &ext)
                {
                    return PackageBuildRole::Runtime;
                }
            }
        }
    }

    PackageBuildRole::EditorOnly
}

fn is_doc_file_name(name: &str, ext: &str) -> bool {
    if ext == "md" {
        return true;
    }
    if !ext.is_empty() && ext != "txt" {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    lower.starts_with("license")
        || lower.starts_with("third party notices")
        || lower.starts_with("thirdpartynotices")
        || lower.starts_with("changelog")
        || lower.starts_with("readme")
}

fn is_package_metadata_file(rel: &Path, ext: &str) -> bool {
    let mut comps = rel.components();
    let Some(first) = comps.next() else {
        return false;
    };
    if comps.next().is_some() {
        return false;
    }
    let name = first.as_os_str().to_string_lossy();
    let lower = name.to_ascii_lowercase();
    lower == "package.json"
        || lower == "unbound-compat.json"
        || lower == "validationconfig.json"
        || lower == "validationexceptions.json"
        || is_doc_file_name(&name, ext)
}

fn is_proven_non_runtime_file(rel: &Path, ext: &str) -> bool {
    rel.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| is_doc_file_name(name, ext))
}

fn has_folder_component(rel: &Path, target: &str) -> bool {
    rel.parent().is_some_and(|parent| {
        parent
            .components()
            .any(|c| c.as_os_str().to_string_lossy().eq_ignore_ascii_case(target))
    })
}

fn has_ignored_tilde_folder_component(rel: &Path) -> bool {
    rel.parent().is_some_and(|parent| {
        parent
            .components()
            .any(|c| c.as_os_str().to_string_lossy().ends_with('~'))
    })
}

fn is_non_player_asmdef(path: &Path, allow_test_assemblies: bool) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(val) = crate::assemblies::parse_lenient_json::<serde_json::Value>(&text) else {
        return false;
    };
    if let Some(include) = val.get("includePlatforms").and_then(|v| v.as_array())
        && !include.is_empty()
        && include
            .iter()
            .all(|v| v.as_str().is_some_and(|p| p == "Editor"))
    {
        return true;
    }
    if allow_test_assemblies
        && let Some(opt_refs) = val
            .get("optionalUnityReferences")
            .and_then(|v| v.as_array())
        && opt_refs
            .iter()
            .any(|v| v.as_str().is_some_and(|r| r == "TestAssemblies"))
    {
        return true;
    }
    // `defineConstraints` are ANDed in Unity: an exact unconditional `UNITY_EDITOR` (or
    // `UNITY_INCLUDE_TESTS` when test assemblies are not compiled) constraint prevents compilation
    // in standard player builds, PROVIDED `versionDefines` on the same asmdef cannot supply that
    // define in player mode. Compound expressions (such as `UNITY_EDITOR || RUNTIME_FLAG`) and
    // negations intentionally do not match and fail closed to `Runtime`.
    let version_defined: std::collections::BTreeSet<&str> = val
        .get("versionDefines")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|vd| vd.get("define").and_then(|d| d.as_str()).map(str::trim))
        .collect();
    if let Some(constraints) = val.get("defineConstraints").and_then(|v| v.as_array())
        && constraints.iter().any(|v| {
            v.as_str().is_some_and(|c| {
                let c = c.trim();
                !version_defined.contains(c)
                    && (c == "UNITY_EDITOR"
                        || (allow_test_assemblies && c == "UNITY_INCLUDE_TESTS"))
            })
        })
    {
        return true;
    }
    false
}

fn owning_asmdef_non_player(
    file: &Path,
    root: &Path,
    asmdef_non_player: &BTreeMap<PathBuf, bool>,
) -> Option<bool> {
    let mut cur = file.parent();
    while let Some(dir) = cur {
        if let Some(&is_np) = asmdef_non_player.get(dir) {
            return Some(is_np);
        }
        if dir == root {
            break;
        }
        cur = dir.parent();
    }
    None
}

fn is_plugin_file_extension(ext: &str) -> bool {
    crate::plugin_defaults::PLUGIN_FILE_EXTENSIONS.contains(&ext) || matches!(ext, "bundle" | "hpp")
}

fn is_editor_only_plugin(file: &Path, rel: &Path, ext: &str) -> bool {
    let unity_rel = format!("Packages/_pkg/{}", crate::unity_path(rel));
    let plugin = if ext == "dll" {
        crate::plugins::read_plugin(file, unity_rel.clone(), false)
            .or_else(|| crate::plugins::native_plugin(file, &unity_rel))
    } else {
        crate::plugins::native_plugin(file, &unity_rel)
    };
    let Some(plugin) = plugin else {
        return false;
    };
    plugin.is_strictly_editor_only()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "unbound-pkg-role-{label}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn classifies_editor_ide_and_test_asmdefs_and_validation_metadata() {
        let dir = scratch_dir("editor-and-tests");

        // 1. IDE package with root ValidationConfig.json / ValidationExceptions.json + Editor asmdef.
        let ide_pkg = dir.join("com.unity.custom.ide");
        std::fs::create_dir_all(ide_pkg.join("Editor")).unwrap();
        std::fs::write(
            ide_pkg.join("package.json"),
            r#"{"name":"com.unity.custom.ide","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(ide_pkg.join("ValidationConfig.json"), "{}").unwrap();
        std::fs::write(ide_pkg.join("ValidationExceptions.json"), "{}").unwrap();
        std::fs::write(
            ide_pkg.join("Editor/Ide.asmdef"),
            r#"{"name":"Ide.Editor","includePlatforms":["Editor"]}"#,
        )
        .unwrap();
        std::fs::write(ide_pkg.join("Editor/Ide.cs"), "public class Ide {}\n").unwrap();
        assert_eq!(
            classify_package_role(&ide_pkg),
            PackageBuildRole::EditorOnly
        );

        // 2. Test-only asmdef via optionalUnityReferences: ["TestAssemblies"].
        let test_pkg = dir.join("com.unity.custom.tests");
        std::fs::create_dir_all(test_pkg.join("Tests/Runtime")).unwrap();
        std::fs::write(
            test_pkg.join("package.json"),
            r#"{"name":"com.unity.custom.tests","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            test_pkg.join("Tests/Runtime/Custom.Tests.asmdef"),
            r#"{"name":"Custom.Tests","includePlatforms":[],"optionalUnityReferences":["TestAssemblies"]}"#,
        )
        .unwrap();
        std::fs::write(
            test_pkg.join("Tests/Runtime/SampleTest.cs"),
            "public class SampleTest {}\n",
        )
        .unwrap();
        assert_eq!(
            classify_package_role(&test_pkg),
            PackageBuildRole::EditorOnly
        );
        assert_eq!(
            classify_active_package_role(&test_pkg, false),
            PackageBuildRole::EditorOnly
        );
        // Active testable packages with TestAssemblies fail closed to Runtime.
        assert_eq!(
            classify_active_package_role(&test_pkg, true),
            PackageBuildRole::Runtime
        );

        // 3. Test-only asmdef via exact defineConstraints: ["UNITY_INCLUDE_TESTS"].
        let define_test_pkg = dir.join("com.unity.custom.define-tests");
        std::fs::create_dir_all(define_test_pkg.join("Tests")).unwrap();
        std::fs::write(
            define_test_pkg.join("package.json"),
            r#"{"name":"com.unity.custom.define-tests","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            define_test_pkg.join("Tests/DefineTests.asmdef"),
            r#"{"name":"DefineTests","includePlatforms":[],"defineConstraints":["UNITY_INCLUDE_TESTS"]}"#,
        )
        .unwrap();
        std::fs::write(
            define_test_pkg.join("Tests/Test.cs"),
            "public class Test {}\n",
        )
        .unwrap();
        assert_eq!(
            classify_package_role(&define_test_pkg),
            PackageBuildRole::EditorOnly
        );

        // 4. Negative controls: compound OR defineConstraint and negated defineConstraint fail closed.
        let or_constraint_pkg = dir.join("com.unity.custom.or-constraint");
        std::fs::create_dir_all(or_constraint_pkg.join("Runtime")).unwrap();
        std::fs::write(
            or_constraint_pkg.join("package.json"),
            r#"{"name":"com.unity.custom.or-constraint","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            or_constraint_pkg.join("Runtime/Or.asmdef"),
            r#"{"name":"Or","includePlatforms":[],"defineConstraints":["UNITY_EDITOR || MY_RUNTIME_FLAG"]}"#,
        )
        .unwrap();
        std::fs::write(
            or_constraint_pkg.join("Runtime/Or.cs"),
            "public class Or {}\n",
        )
        .unwrap();
        assert_eq!(
            classify_package_role(&or_constraint_pkg),
            PackageBuildRole::Runtime
        );

        let negated_constraint_pkg = dir.join("com.unity.custom.neg-constraint");
        std::fs::create_dir_all(negated_constraint_pkg.join("Runtime")).unwrap();
        std::fs::write(
            negated_constraint_pkg.join("package.json"),
            r#"{"name":"com.unity.custom.neg-constraint","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            negated_constraint_pkg.join("Runtime/Neg.asmdef"),
            r#"{"name":"Neg","includePlatforms":[],"defineConstraints":["!UNITY_EDITOR"]}"#,
        )
        .unwrap();
        std::fs::write(
            negated_constraint_pkg.join("Runtime/Neg.cs"),
            "public class Neg {}\n",
        )
        .unwrap();
        assert_eq!(
            classify_package_role(&negated_constraint_pkg),
            PackageBuildRole::Runtime
        );

        // 5. Negative control: Runtime/ValidationConfig.json is NOT root metadata -> Runtime.
        let nested_json_pkg = dir.join("com.unity.custom.nested-json");
        std::fs::create_dir_all(nested_json_pkg.join("Runtime")).unwrap();
        std::fs::write(
            nested_json_pkg.join("package.json"),
            r#"{"name":"com.unity.custom.nested-json","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(nested_json_pkg.join("Runtime/ValidationConfig.json"), "{}").unwrap();
        assert_eq!(
            classify_package_role(&nested_json_pkg),
            PackageBuildRole::Runtime
        );

        // 6. Native plugins: editor-only `.so`/native `.dll` with all player platforms disabled
        //    classify as EditorOnly; a runtime `.so` (even inside `Editor/`) or `.so` without a
        //    `.meta` fails closed to Runtime.
        let editor_native_pkg = dir.join("com.unity.custom.editor-native");
        std::fs::create_dir_all(editor_native_pkg.join("Plugins/Linux")).unwrap();
        std::fs::write(
            editor_native_pkg.join("package.json"),
            r#"{"name":"com.unity.custom.editor-native","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(editor_native_pkg.join("Plugins/Linux/libTool.so"), b"ELF").unwrap();
        std::fs::write(
            editor_native_pkg.join("Plugins/Linux/libTool.so.meta"),
            r#"fileFormatVersion: 2
guid: 463def677815a3a408a3f8435fef7057
PluginImporter:
  platformData:
  - first:
      Any: 
    second:
      enabled: 0
      settings: {}
  - first:
      Editor: Editor
    second:
      enabled: 1
      settings:
        OS: Linux
  - first:
      Standalone: Linux64
    second:
      enabled: 0
      settings:
        CPU: None
"#,
        )
        .unwrap();
        assert_eq!(
            classify_package_role(&editor_native_pkg),
            PackageBuildRole::EditorOnly
        );

        let runtime_native_in_editor = dir.join("com.unity.custom.runtime-native-in-editor");
        std::fs::create_dir_all(runtime_native_in_editor.join("Editor")).unwrap();
        std::fs::write(
            runtime_native_in_editor.join("package.json"),
            r#"{"name":"com.unity.custom.runtime-native-in-editor","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(runtime_native_in_editor.join("Editor/libLeak.so"), b"ELF").unwrap();
        std::fs::write(
            runtime_native_in_editor.join("Editor/libLeak.so.meta"),
            r#"fileFormatVersion: 2
guid: 563def677815a3a408a3f8435fef7057
PluginImporter:
  platformData:
  - first:
      Any: 
    second:
      enabled: 0
      settings: {}
  - first:
      Standalone: Linux64
    second:
      enabled: 1
      settings:
        CPU: x86_64
"#,
        )
        .unwrap();
        assert_eq!(
            classify_package_role(&runtime_native_in_editor),
            PackageBuildRole::Runtime
        );

        let native_without_meta = dir.join("com.unity.custom.native-no-meta");
        std::fs::create_dir_all(native_without_meta.join("Plugins/Linux")).unwrap();
        std::fs::write(
            native_without_meta.join("package.json"),
            r#"{"name":"com.unity.custom.native-no-meta","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            native_without_meta.join("Plugins/Linux/libNoMeta.so"),
            b"ELF",
        )
        .unwrap();
        assert_eq!(
            classify_package_role(&native_without_meta),
            PackageBuildRole::Runtime
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_structural_bypasses_symlinks_asmref_plugins_analyzers_and_asmdef_edge_cases() {
        let dir = scratch_dir("structural-bypasses");

        // 1. Symlink inside package fails closed to Runtime (both file and directory symlinks).
        #[cfg(unix)]
        {
            let outside = dir.join("outside-runtime");
            std::fs::create_dir_all(&outside).unwrap();
            std::fs::write(outside.join("Leak.cs"), "public class Leak {}\n").unwrap();

            let sym_file_pkg = dir.join("com.unity.custom.sym-file");
            std::fs::create_dir_all(&sym_file_pkg).unwrap();
            std::fs::write(
                sym_file_pkg.join("package.json"),
                r#"{"name":"com.unity.custom.sym-file","version":"1.0.0"}"#,
            )
            .unwrap();
            std::os::unix::fs::symlink(outside.join("Leak.cs"), sym_file_pkg.join("Leak.cs"))
                .unwrap();
            assert_eq!(
                classify_package_role(&sym_file_pkg),
                PackageBuildRole::Runtime
            );

            let sym_dir_pkg = dir.join("com.unity.custom.sym-dir");
            std::fs::create_dir_all(&sym_dir_pkg).unwrap();
            std::fs::write(
                sym_dir_pkg.join("package.json"),
                r#"{"name":"com.unity.custom.sym-dir","version":"1.0.0"}"#,
            )
            .unwrap();
            std::os::unix::fs::symlink(&outside, sym_dir_pkg.join("Runtime")).unwrap();
            assert_eq!(
                classify_package_role(&sym_dir_pkg),
                PackageBuildRole::Runtime
            );
        }

        // 2. `.asmref` inside `Editor/` fails closed to Runtime (even under an Editor-only asmdef).
        let asmref_pkg = dir.join("com.unity.custom.asmref-in-editor");
        std::fs::create_dir_all(asmref_pkg.join("Editor/Sub")).unwrap();
        std::fs::write(
            asmref_pkg.join("package.json"),
            r#"{"name":"com.unity.custom.asmref-in-editor","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            asmref_pkg.join("Editor/Pkg.Editor.asmdef"),
            r#"{"name":"Pkg.Editor","includePlatforms":["Editor"]}"#,
        )
        .unwrap();
        std::fs::write(
            asmref_pkg.join("Editor/Sub/Link.asmref"),
            r#"{"reference":"SomeRuntimeAsm"}"#,
        )
        .unwrap();
        std::fs::write(
            asmref_pkg.join("Editor/Sub/Leak.cs"),
            "public class Leak {}\n",
        )
        .unwrap();
        assert_eq!(
            classify_package_role(&asmref_pkg),
            PackageBuildRole::Runtime
        );

        // 3. Folder plugin (`.framework`) and native source (`.mm`) inside `Editor/` with iOS
        //    enabled fail closed to Runtime; an editor-only `.bundle` classifies as EditorOnly.
        let ios_framework_pkg = dir.join("com.unity.custom.ios-framework-in-editor");
        std::fs::create_dir_all(ios_framework_pkg.join("Editor/Sdk.framework")).unwrap();
        std::fs::write(
            ios_framework_pkg.join("package.json"),
            r#"{"name":"com.unity.custom.ios-framework-in-editor","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(ios_framework_pkg.join("Editor/Sdk.framework/Sdk"), b"MACHO").unwrap();
        std::fs::write(
            ios_framework_pkg.join("Editor/Sdk.framework.meta"),
            r#"fileFormatVersion: 2
guid: 663def677815a3a408a3f8435fef7057
PluginImporter:
  platformData:
  - first:
      Any: 
    second:
      enabled: 0
      settings: {}
  - first:
      iPhone: iOS
    second:
      enabled: 1
      settings: {}
"#,
        )
        .unwrap();
        assert_eq!(
            classify_package_role(&ios_framework_pkg),
            PackageBuildRole::Runtime
        );

        let ios_mm_pkg = dir.join("com.unity.custom.ios-mm-in-editor");
        std::fs::create_dir_all(ios_mm_pkg.join("Editor")).unwrap();
        std::fs::write(
            ios_mm_pkg.join("package.json"),
            r#"{"name":"com.unity.custom.ios-mm-in-editor","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(ios_mm_pkg.join("Editor/Bridge.mm"), "void f() {}\n").unwrap();
        std::fs::write(
            ios_mm_pkg.join("Editor/Bridge.mm.meta"),
            r#"fileFormatVersion: 2
guid: 763def677815a3a408a3f8435fef7057
PluginImporter:
  platformData:
  - first:
      Any: 
    second:
      enabled: 0
      settings: {}
  - first:
      iPhone: iOS
    second:
      enabled: 1
      settings: {}
"#,
        )
        .unwrap();
        assert_eq!(
            classify_package_role(&ios_mm_pkg),
            PackageBuildRole::Runtime
        );

        let editor_bundle_pkg = dir.join("com.unity.custom.editor-bundle");
        std::fs::create_dir_all(editor_bundle_pkg.join("Plugins/macOS/Tool.bundle/Contents/MacOS"))
            .unwrap();
        std::fs::write(
            editor_bundle_pkg.join("package.json"),
            r#"{"name":"com.unity.custom.editor-bundle","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            editor_bundle_pkg.join("Plugins/macOS/Tool.bundle/Contents/MacOS/Tool"),
            b"MACHO",
        )
        .unwrap();
        std::fs::write(
            editor_bundle_pkg.join("Plugins/macOS/Tool.bundle.meta"),
            r#"fileFormatVersion: 2
guid: 863def677815a3a408a3f8435fef7057
PluginImporter:
  platformData:
  - first:
      Any: 
    second:
      enabled: 0
      settings: {}
  - first:
      Editor: Editor
    second:
      enabled: 1
      settings:
        OS: OSX
"#,
        )
        .unwrap();
        assert_eq!(
            classify_package_role(&editor_bundle_pkg),
            PackageBuildRole::EditorOnly
        );

        // 4. RoslynAnalyzer DLL (even with all platforms disabled) fails closed to Runtime.
        let analyzer_pkg = dir.join("com.unity.custom.roslyn-analyzer");
        std::fs::create_dir_all(analyzer_pkg.join("Editor")).unwrap();
        std::fs::write(
            analyzer_pkg.join("package.json"),
            r#"{"name":"com.unity.custom.roslyn-analyzer","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(analyzer_pkg.join("Editor/Gen.dll"), b"DLL").unwrap();
        std::fs::write(
            analyzer_pkg.join("Editor/Gen.dll.meta"),
            r#"fileFormatVersion: 2
guid: 963def677815a3a408a3f8435fef7057
labels:
- RoslynAnalyzer
PluginImporter:
  platformData:
  - first:
      Any: 
    second:
      enabled: 0
      settings: {}
"#,
        )
        .unwrap();
        assert_eq!(
            classify_package_role(&analyzer_pkg),
            PackageBuildRole::Runtime
        );

        // 5. Non-standard runtime platform (VisionOS / PS5) fails closed to Runtime.
        let vision_pkg = dir.join("com.unity.custom.visionos-plugin");
        std::fs::create_dir_all(vision_pkg.join("Plugins")).unwrap();
        std::fs::write(
            vision_pkg.join("package.json"),
            r#"{"name":"com.unity.custom.visionos-plugin","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(vision_pkg.join("Plugins/libVis.a"), b"ARCH").unwrap();
        std::fs::write(
            vision_pkg.join("Plugins/libVis.a.meta"),
            r#"fileFormatVersion: 2
guid: a63def677815a3a408a3f8435fef7057
PluginImporter:
  platformData:
  - first:
      Any: 
    second:
      enabled: 0
      settings: {}
  - first:
      VisionOS: VisionOS
    second:
      enabled: 1
      settings: {}
"#,
        )
        .unwrap();
        assert_eq!(
            classify_package_role(&vision_pkg),
            PackageBuildRole::Runtime
        );

        // 6. Duplicate JSON key in `.asmdef` follows FirstWins (matching assemblies.rs):
        //    first `includePlatforms: []` makes it a runtime assembly despite a later `["Editor"]`.
        let dup_key_pkg = dir.join("com.unity.custom.dup-key-asmdef");
        std::fs::create_dir_all(dup_key_pkg.join("Editor")).unwrap();
        std::fs::write(
            dup_key_pkg.join("package.json"),
            r#"{"name":"com.unity.custom.dup-key-asmdef","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            dup_key_pkg.join("Editor/Dup.asmdef"),
            r#"{"name":"Dup","includePlatforms":[],"includePlatforms":["Editor"]}"#,
        )
        .unwrap();
        std::fs::write(dup_key_pkg.join("Editor/Dup.cs"), "public class Dup {}\n").unwrap();
        assert_eq!(
            classify_package_role(&dup_key_pkg),
            PackageBuildRole::Runtime
        );

        // 7. `defineConstraints: ["UNITY_INCLUDE_TESTS"]` fails closed for active testable packages.
        let testable_define_pkg = dir.join("com.unity.custom.testable-define");
        std::fs::create_dir_all(testable_define_pkg.join("Tests")).unwrap();
        std::fs::write(
            testable_define_pkg.join("package.json"),
            r#"{"name":"com.unity.custom.testable-define","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            testable_define_pkg.join("Tests/T.asmdef"),
            r#"{"name":"T","includePlatforms":[],"defineConstraints":["UNITY_INCLUDE_TESTS"]}"#,
        )
        .unwrap();
        std::fs::write(
            testable_define_pkg.join("Tests/T.cs"),
            "public class T {}\n",
        )
        .unwrap();
        assert_eq!(
            classify_active_package_role(&testable_define_pkg, false),
            PackageBuildRole::EditorOnly
        );
        assert_eq!(
            classify_active_package_role(&testable_define_pkg, true),
            PackageBuildRole::Runtime
        );

        // 8. `Editor/csc.rsp` fails closed to Runtime (could inject `-define:UNITY_EDITOR`).
        let rsp_pkg = dir.join("com.unity.custom.rsp-in-editor");
        std::fs::create_dir_all(rsp_pkg.join("Editor")).unwrap();
        std::fs::write(
            rsp_pkg.join("package.json"),
            r#"{"name":"com.unity.custom.rsp-in-editor","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(rsp_pkg.join("Editor/csc.rsp"), "-define:UNITY_EDITOR\n").unwrap();
        std::fs::write(
            rsp_pkg.join("Editor/Foo.asmdef"),
            r#"{"name":"Foo","includePlatforms":[],"defineConstraints":["UNITY_EDITOR"]}"#,
        )
        .unwrap();
        std::fs::write(rsp_pkg.join("Editor/Foo.cs"), "public class Foo {}\n").unwrap();
        assert_eq!(classify_package_role(&rsp_pkg), PackageBuildRole::Runtime);

        // 9. Runtime `.asmdef`/`.cs` nested inside a verified editor-only folder plugin
        //    (`.plugin`) still fails closed to Runtime.
        let nested_in_plugin_pkg = dir.join("com.unity.custom.nested-in-editor-plugin");
        std::fs::create_dir_all(nested_in_plugin_pkg.join("Editor/Tool.plugin")).unwrap();
        std::fs::write(
            nested_in_plugin_pkg.join("package.json"),
            r#"{"name":"com.unity.custom.nested-in-editor-plugin","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            nested_in_plugin_pkg.join("Editor/Tool.plugin.meta"),
            r#"fileFormatVersion: 2
guid: b63def677815a3a408a3f8435fef7057
PluginImporter:
  platformData:
  - first:
      Any: 
    second:
      enabled: 0
      settings: {}
  - first:
      Editor: Editor
    second:
      enabled: 1
      settings: {}
"#,
        )
        .unwrap();
        std::fs::write(
            nested_in_plugin_pkg.join("Editor/Tool.plugin/Leak.asmdef"),
            r#"{"name":"Leak","includePlatforms":[]}"#,
        )
        .unwrap();
        std::fs::write(
            nested_in_plugin_pkg.join("Editor/Tool.plugin/Leak.cs"),
            "public class Leak {}\n",
        )
        .unwrap();
        assert_eq!(
            classify_package_role(&nested_in_plugin_pkg),
            PackageBuildRole::Runtime
        );

        // 10. `*.additionalfile` inside `Editor/` fails closed to Runtime.
        let addfile_pkg = dir.join("com.unity.custom.additionalfile-in-editor");
        std::fs::create_dir_all(addfile_pkg.join("Editor")).unwrap();
        std::fs::write(
            addfile_pkg.join("package.json"),
            r#"{"name":"com.unity.custom.additionalfile-in-editor","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            addfile_pkg.join("Editor/Config.Gen.additionalfile"),
            "key=value\n",
        )
        .unwrap();
        assert_eq!(
            classify_package_role(&addfile_pkg),
            PackageBuildRole::Runtime
        );

        // 11. Doc-name prefixes with non-doc extensions (`readme.dll`, `license.asmdef`,
        //     `Runtime/license.shader`) must NOT be exempted as metadata/doc files.
        for (label, rel_path, content) in [
            ("readme-dll", "readme.dll", "DLL"),
            (
                "license-asmdef",
                "license.asmdef",
                r#"{"name":"Lic","includePlatforms":[]}"#,
            ),
            (
                "runtime-license-shader",
                "Runtime/license.shader",
                "Shader \"X\" {}",
            ),
        ] {
            let pkg = dir.join(format!("com.unity.custom.{label}"));
            let full = pkg.join(rel_path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(
                pkg.join("package.json"),
                format!(r#"{{"name":"com.unity.custom.{label}","version":"1.0.0"}}"#),
            )
            .unwrap();
            std::fs::write(&full, content).unwrap();
            assert_eq!(
                classify_package_role(&pkg),
                PackageBuildRole::Runtime,
                "expected {rel_path} to fail closed to Runtime"
            );
        }

        // 12. `.asmdef` with `versionDefines` supplying `UNITY_EDITOR` to satisfy its own
        //     `defineConstraints: ["UNITY_EDITOR"]` fails closed to Runtime.
        let vd_pkg = dir.join("com.unity.custom.version-define-bypass");
        std::fs::create_dir_all(vd_pkg.join("Runtime")).unwrap();
        std::fs::write(
            vd_pkg.join("package.json"),
            r#"{"name":"com.unity.custom.version-define-bypass","version":"1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            vd_pkg.join("Runtime/Bypass.asmdef"),
            r#"{"name":"Bypass","includePlatforms":[],"defineConstraints":["UNITY_EDITOR"],"versionDefines":[{"name":"Unity","expression":"","define":"UNITY_EDITOR"}]}"#,
        )
        .unwrap();
        std::fs::write(vd_pkg.join("Runtime/Bypass.cs"), "public class Bypass {}\n").unwrap();
        assert_eq!(classify_package_role(&vd_pkg), PackageBuildRole::Runtime);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn well_known_non_player_list_allows_editor_ide_test_tools_and_rejects_runtime_packages() {
        for expected_non_player in [
            "com.unity.ide.visualstudio",
            "com.unity.ide.rider",
            "com.unity.ide.vscode",
            "com.unity.memoryprofiler",
            "com.unity.settings-manager",
            "com.unity.test-framework",
            "com.unity.test-framework.performance",
            "com.unity.collab-proxy",
            "com.unity.multiplayer.center",
            "com.unity.recorder",
            "com.unity.formats.fbx",
            "com.unity.bindings.openimageio",
            "com.unity.feature.development",
            "com.unity.searcher",
            "com.unity.editorcoroutines",
            "com.unity.performance.profile-analyzer",
            "com.unity.mobile.android-logcat",
            "com.unity.testtools.codecoverage",
        ] {
            assert!(
                is_well_known_non_player_unity_package(expected_non_player),
                "expected {expected_non_player} to be classified as non-player"
            );
            // Even without any local Unity cache (`inspected_unity_root: None`), excluded
            // well-known non-player packages classify as EditorOnly.
            let unreplaced = UnreplacedUnityPackage {
                name: expected_non_player.to_string(),
                requested_version: "1.0.0".to_string(),
                requested_major_minor: "1.0".to_string(),
                reason: "no replacement".to_string(),
                explicit_override: false,
                inspected_unity_root: None,
            };
            assert_eq!(
                classify_unreplaced_unity_package(&unreplaced),
                PackageBuildRole::EditorOnly,
                "expected unreplaced {expected_non_player} to classify as EditorOnly"
            );
        }

        // Runtime Unity packages must NEVER be treated as well-known non-player packages.
        for runtime_pkg in [
            "com.unity.profiling.core",
            "com.unity.purchasing",
            "com.unity.ads",
            "com.unity.cinemachine",
            "com.unity.inputsystem",
            "com.unity.ugui",
            "com.unity.addressables",
            "com.unity.render-pipelines.universal",
            "com.unity.services.economy",
            "com.unity.visualscripting",
            "com.unity.formats.alembic",
            "com.unity.probuilder",
            "com.unity.nonexistent.runtime",
        ] {
            assert!(
                !is_well_known_non_player_unity_package(runtime_pkg),
                "runtime package {runtime_pkg} must not be classified as non-player"
            );
            let unreplaced = UnreplacedUnityPackage {
                name: runtime_pkg.to_string(),
                requested_version: "1.0.0".to_string(),
                requested_major_minor: "1.0".to_string(),
                reason: "no replacement".to_string(),
                explicit_override: false,
                inspected_unity_root: None,
            };
            assert_eq!(
                classify_unreplaced_unity_package(&unreplaced),
                PackageBuildRole::Runtime,
                "expected unreplaced {runtime_pkg} to fail closed to Runtime"
            );
        }

        // `com.unity.formats.fbx` is non-player when unreplaced (even when its on-disk `Runtime/`
        // asmdef exists for Editor prefab-sync metadata), but MUST NOT be treated as pure IDE
        // tooling for default opens and MUST still fail closed structurally when active.
        assert!(!is_pure_editor_tooling_unity_package(
            "com.unity.formats.fbx"
        ));
        let dir = scratch_dir("fbx-exporter-role");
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
        assert_eq!(
            classify_unreplaced_unity_package(&UnreplacedUnityPackage {
                name: "com.unity.formats.fbx".to_string(),
                requested_version: "5.1.4".to_string(),
                requested_major_minor: "5.1".to_string(),
                reason: "no replacement".to_string(),
                explicit_override: false,
                inspected_unity_root: Some(fbx_root.clone()),
            }),
            PackageBuildRole::EditorOnly
        );
        assert_eq!(
            classify_active_package_role(&fbx_root, false),
            PackageBuildRole::Runtime
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
