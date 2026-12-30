//! Shared, target-parameterized asset-packing helpers used across Android, iOS, and Desktop
//! standalone player builders.
//!
//! Platform-specific policies (texture compression formats, sprite rect scaling, normal-map usage
//! modes, and target cache key formulas/version constants) remain explicit at each platform call
//! site so no target silently changes cache keys or output formats.

pub(crate) mod docs;
pub(crate) mod mesh_strip;
pub(crate) mod models;
pub(crate) mod ref_scan;
pub(crate) mod shaders;
pub(crate) mod streaming;
pub(crate) mod textures;
pub(crate) mod validate;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use unbound_project::Project;
use unbound_yaml::Guid;

/// `ProjectSettings/*.asset` files staged into standalone player bundles.
pub(crate) const ESSENTIAL_PROJECT_SETTINGS_FILES: &[&str] = &[
    "TagManager.asset",
    "Physics2DSettings.asset",
    "DynamicsManager.asset",
    "AudioManager.asset",
    "TimeManager.asset",
    "GraphicsSettings.asset",
    "QualitySettings.asset",
    "InputManager.asset",
    "ProjectSettings.asset",
];

/// Resolves a Unity asset path (`Assets/...` or `Packages/<name>/...`) to its source file on disk.
pub(crate) fn resolve_unity_source_path(project: &Project, unity_path: &str) -> PathBuf {
    if let Some(rest) = unity_path.strip_prefix("Packages/")
        && let Some((pkg_name, rel)) = rest.split_once('/')
        && let Some(pkg) =
            unbound_project::Package::find_for_virtual_path(&project.packages, pkg_name)
    {
        return pkg.root.join(rel);
    }
    project.root.join(unity_path)
}

/// Classifies a project asset path into the standalone pack asset kind string.
pub(crate) fn packed_asset_kind(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("prefab") => "prefab",
        Some("unity") => "scene",
        Some(
            "mat" | "asset" | "controller" | "anim" | "overridecontroller" | "physicmaterial"
            | "physicsmaterial" | "physicsmaterial2d" | "mixer" | "spriteatlas" | "spriteatlasv2"
            | "lighting" | "rendertexture" | "flare" | "guiskin" | "fontsettings" | "terrainlayer"
            | "playable" | "signal" | "mask" | "brush" | "cubemap" | "shadervariants" | "giparams",
        ) => "yaml",
        Some(
            "png" | "jpg" | "jpeg" | "tga" | "bmp" | "gif" | "psd" | "tif" | "tiff" | "exr" | "hdr"
            | "webp" | "iff" | "pict" | "dds" | "ktx" | "astc",
        ) => "texture",
        Some(
            "txt" | "json" | "xml" | "bytes" | "yaml" | "yml" | "csv" | "html" | "htm" | "fnt"
            | "md",
        ) => "text",
        Some("shader" | "cginc" | "hlsl" | "shadergraph") => "shader",
        Some("compute") => "compute",
        Some("vfx" | "vfxoperator" | "vfxblock") => "vfx",
        Some("raytrace") => "raytrace",
        Some("uxml") => "uxml",
        Some("uss") => "uss",
        Some("tss") => "tss",
        Some("wav" | "ogg" | "mp3" | "aiff" | "aif" | "flac" | "mod" | "it" | "s3m" | "xm") => {
            "audio"
        }
        Some("mp4" | "webm" | "mov" | "m4v") => "video",
        Some("ttf" | "otf" | "ttc" | "dfont") => "font",
        Some("fbx" | "obj" | "dae" | "3ds" | "blend" | "glb" | "gltf") => "model",
        Some("cs") => "script",
        _ => "unknown",
    }
}

/// Returns true when any path segment equals `Editor` (case-insensitive).
pub(crate) fn is_editor_path(path: &Path) -> bool {
    path.components().any(|c| {
        c.as_os_str()
            .to_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("Editor"))
    })
}

/// Parses the `guid:` field from a Unity `.meta` file's text.
pub(crate) fn parse_meta_guid(meta_text: &str) -> Option<Guid> {
    for line in meta_text.lines() {
        if let Some(rest) = line.trim().strip_prefix("guid:") {
            return Guid::parse(rest.trim());
        }
    }
    None
}

/// Returns true when `<asset>.meta` declares a `ScriptedImporter` (commonly used for custom
/// text/certificate/config extensions that emit a `TextAsset` or `ScriptableObject` in Unity
/// builds).
pub(crate) fn is_scripted_importer_meta(asset_path: &Path) -> bool {
    let meta_path = PathBuf::from(format!("{}.meta", asset_path.display()));
    fs::read_to_string(&meta_path)
        .ok()
        .is_some_and(|t| t.contains("\nScriptedImporter:") || t.starts_with("ScriptedImporter:"))
}

/// Excludes Editor-only and test-framework assemblies from standalone player builds so runtime
/// reflection does not trip on missing `nunit.framework` or `UnityEditor` dependencies.
pub(crate) fn is_excluded_player_assembly(name: &str) -> bool {
    let lower = name.trim_end_matches(".dll").to_ascii_lowercase();
    lower == "nunit.framework"
        || lower == "unityengine.testrunner"
        || lower == "unityeditor.testrunner"
        || lower == "unity.performancetesting"
        || lower.ends_with(".editor")
        || lower.ends_with(".tests")
        || lower.ends_with(".test")
        || lower.ends_with(".testframework")
        || lower.starts_with("unityeditor")
}

/// Rewrites `packed_assets` entries according to `replaced` (`old_pack -> new_pack`) and restores
/// deterministic sorted, deduplicated order.
pub(crate) fn replace_packed_paths(
    packed_assets: &mut Vec<String>,
    replaced: &BTreeMap<String, String>,
) {
    if replaced.is_empty() {
        return;
    }
    for p in packed_assets.iter_mut() {
        if let Some(new_p) = replaced.get(p) {
            *p = new_p.clone();
        }
    }
    packed_assets.sort();
    packed_assets.dedup();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_packed_paths_rewrites_sorts_and_deduplicates() {
        let mut packed = vec![
            "assets/b.png".to_string(),
            "assets/a.mat".to_string(),
            "assets/a.mat.udoc".to_string(),
        ];
        let mut replaced = BTreeMap::new();
        replaced.insert("assets/a.mat".to_string(), "assets/a.mat.udoc".to_string());
        replaced.insert("assets/b.png".to_string(), "assets/b.png.utex".to_string());

        replace_packed_paths(&mut packed, &replaced);
        assert_eq!(
            packed,
            vec![
                "assets/a.mat.udoc".to_string(),
                "assets/b.png.utex".to_string()
            ]
        );
    }

    #[test]
    fn excluded_player_assemblies_filter_editor_and_tests_only() {
        assert!(is_excluded_player_assembly("nunit.framework.dll"));
        assert!(is_excluded_player_assembly("UnityEditor.CoreModule.dll"));
        assert!(is_excluded_player_assembly("MyGame.Editor.dll"));
        assert!(is_excluded_player_assembly("MyGame.Tests.dll"));
        assert!(!is_excluded_player_assembly("Assembly-CSharp.dll"));
        assert!(!is_excluded_player_assembly("UnityEngine.CoreModule.dll"));
    }

    #[test]
    fn parse_meta_guid_and_editor_path_work() {
        let g = parse_meta_guid("fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\n");
        assert_eq!(
            g.map(|v| v.to_string()),
            Some("0123456789abcdef0123456789abcdef".to_string())
        );
        assert!(is_editor_path(Path::new("Assets/Scripts/Editor/Foo.cs")));
        assert!(!is_editor_path(Path::new("Assets/Scripts/Runtime/Foo.cs")));
    }

    #[test]
    fn resolve_unity_source_path_direct_unbound_virtual_alias_and_controls() {
        let base = std::env::temp_dir().join(format!(
            "unbound-pack-direct-alias-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let root = base.join("Project");
        let unbound_core = base.join("store/com.unbound.render-pipelines.core");
        let unity_core = base.join("cache/com.unity.render-pipelines.core");
        let version = unbound_compat::UnityVersion::new(6000, 0, 71);
        let make_project = |packages: Vec<unbound_project::Package>| Project {
            root: root.clone(),
            assets: root.join("Assets"),
            packages_root: root.clone(),
            library_redirect: None,
            open_options: unbound_project::OpenOptions::default(),
            version,
            profile: unbound_compat::Profile::for_version(version).unwrap(),
            install: unbound_project::UnityInstall {
                data: base.join("install/Data"),
                version,
            },
            settings: unbound_project::Settings::default(),
            packages,
            missing_packages: Vec::new(),
            inexact_packages: Vec::new(),
            package_policy: unbound_project::PackagePolicy::default(),
            unreplaced_unity_packages: Vec::new(),
            package_version_upgrades: Vec::new(),
            replaced_package_aliases: BTreeMap::new(),
            package_feature_lock: Default::default(),
        };

        let direct_unbound = unbound_project::Package {
            name: "com.unbound.render-pipelines.core".into(),
            version: "17.0.3".into(),
            source: unbound_project::PackageSource::Unbound,
            root: unbound_core.clone(),
            testable: false,
            replaces: None,
            replaced_requested_version: None,
            compat_version: Some("17.0.3".into()),
            compat: Some(unbound_project::UnboundCompat {
                schema_version: 1,
                replaces: "com.unity.render-pipelines.core".into(),
                compat_version: "17.0.3".into(),
                supported_versions: ">=17.0.0 <18.0.0".into(),
                virtual_path_alias: true,
                asmdef_guid_map: BTreeMap::new(),
                guid_map: BTreeMap::new(),
            }),
        };

        let query = "Packages/com.unity.render-pipelines.core/ShaderLibrary/Common.hlsl";

        // Main case: direct com.unbound.* dep resolves virtual path alias.
        let project = make_project(vec![direct_unbound.clone()]);
        assert_eq!(
            resolve_unity_source_path(&project, query),
            unbound_core.join("ShaderLibrary/Common.hlsl")
        );

        // Control 1: actual com.unity.* package wins even when placed AFTER direct com.unbound.*.
        let actual_unity = unbound_project::Package {
            name: "com.unity.render-pipelines.core".into(),
            version: "17.0.1".into(),
            source: unbound_project::PackageSource::Registry,
            root: unity_core.clone(),
            testable: false,
            replaces: None,
            replaced_requested_version: None,
            compat_version: None,
            compat: None,
        };
        let colliding = make_project(vec![direct_unbound.clone(), actual_unity]);
        assert_eq!(
            resolve_unity_source_path(&colliding, query),
            unity_core.join("ShaderLibrary/Common.hlsl")
        );

        // Control 2: virtualPathAlias: false does not resolve via the alias.
        let mut no_alias = direct_unbound;
        no_alias.compat.as_mut().unwrap().virtual_path_alias = false;
        let project_no_alias = make_project(vec![no_alias]);
        assert_eq!(
            resolve_unity_source_path(&project_no_alias, query),
            root.join(query)
        );
    }
}
