//! Shared, target-parameterized asset-packing helpers used across Android, iOS, and Desktop
//! standalone player builders.
//!
//! Platform-specific policies (texture compression formats, sprite rect scaling, normal-map usage
//! modes, and target cache key formulas/version constants) remain explicit at each platform call
//! site so no target silently changes cache keys or output formats.

pub(crate) mod docs;
pub(crate) mod models;
pub(crate) mod shaders;
pub(crate) mod streaming;
pub(crate) mod textures;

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
        && let Some(pkg) = project.packages.iter().find(|p| {
            p.name == pkg_name
                || (p.virtual_path_alias() && p.replaces.as_deref() == Some(pkg_name))
        })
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
}
