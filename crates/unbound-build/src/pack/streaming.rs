//! Shared StreamingAssets, Addressables, and baked UI Toolkit default theme staging helpers.

use anyhow::{Context, Result};
use std::path::{Component, Path, PathBuf};
use unbound_project::Project;
use walkdir::WalkDir;

/// Editor-resource path of the Unity UI Toolkit default theme stylesheet subset.
pub(crate) const DEFAULT_UI_THEME_PATH: &str = "StyleSheets/Generated/Default.tss.asset";

/// Walks `entries` from build callbacks (`AdditionalStreamingAsset`), normalizing relative paths
/// under `StreamingAssets`, rejecting unsafe `..`/root path components, and skipping `.meta` and
/// `AddressablesLink/` files. Returns `(relative_under_streaming_assets, source_file_path)` pairs.
pub(crate) fn collect_additional_streaming_assets_rel(
    entries: &[crate::build_callbacks::AdditionalStreamingAsset],
) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for entry in entries {
        if !entry.source_path.exists() {
            continue;
        }
        let target_rel_prefix = if entry.target_relative_path.is_empty() {
            String::new()
        } else {
            let normalized = entry.target_relative_path.replace('\\', "/");
            let mut parts: Vec<String> = Vec::new();
            let mut safe = true;
            for comp in Path::new(&normalized).components() {
                match comp {
                    Component::Normal(seg) => {
                        let s = seg.to_string_lossy();
                        if !s.is_empty() {
                            parts.push(s.into_owned());
                        }
                    }
                    Component::CurDir => {}
                    Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                        safe = false;
                        break;
                    }
                }
            }
            if !safe {
                continue;
            }
            parts.join("/")
        };
        if entry.source_path.is_file() {
            let rel_under_sa = if target_rel_prefix.is_empty() {
                match entry.source_path.file_name().and_then(|n| n.to_str()) {
                    Some(name) => name.to_string(),
                    None => continue,
                }
            } else {
                target_rel_prefix
            };
            out.push((rel_under_sa, entry.source_path.clone()));
        } else if entry.source_path.is_dir() {
            for item in WalkDir::new(&entry.source_path)
                .into_iter()
                .filter_map(|e| e.ok())
            {
                if !item.file_type().is_file() {
                    continue;
                }
                let p = item.path();
                if p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(".meta"))
                {
                    continue;
                }
                let Ok(rel) = p.strip_prefix(&entry.source_path) else {
                    continue;
                };
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                if rel_str.starts_with("AddressablesLink/") {
                    continue;
                }
                let rel_under_sa = if target_rel_prefix.is_empty() {
                    rel_str
                } else {
                    format!("{target_rel_prefix}/{rel_str}")
                };
                out.push((rel_under_sa, p.to_path_buf()));
            }
        }
    }
    out
}

/// Collects all non-`.meta`, non-`AddressablesLink/` files under a prebuilt Addressables root in
/// deterministic relative-path order.
pub(crate) fn collect_addressables_files_from_root(
    src_root: &Path,
) -> Result<Vec<(String, PathBuf)>> {
    let mut files = Vec::new();
    for entry in WalkDir::new(src_root).into_iter().filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() {
            continue;
        }
        let p = entry.path();
        if p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(".meta"))
        {
            continue;
        }
        let Ok(rel) = p.strip_prefix(src_root) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if rel_str.starts_with("AddressablesLink/") {
            continue;
        }
        files.push((rel_str, p.to_path_buf()));
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

/// Returns the Unity installation's `Resources/unity editor resources` path when present, logging
/// a warning and returning `None` if absent.
pub(crate) fn find_editor_resources_for_ui_theme(
    project: &Project,
    target_label: &str,
) -> Option<PathBuf> {
    let editor_res = project
        .install
        .data
        .join("Resources/unity editor resources");
    if !editor_res.is_file() {
        tracing::warn!(
            "skipping baked UI Toolkit default theme for {target_label}: {} not found",
            editor_res.display()
        );
        return None;
    }
    Some(editor_res)
}

/// Returns the Unity installation's `Resources/unity default resources` path when present.
pub(crate) fn find_default_resources_file(project: &Project) -> Option<PathBuf> {
    let default_res = project
        .install
        .data
        .join("Resources/unity default resources");
    default_res.is_file().then_some(default_res)
}

/// Exports the baked standalone built-in resources bundle (`Resources/ui_default_theme.bin`):
/// `GameSkin` from `unity default resources`, plus the UI Toolkit default theme subset
/// (`StyleSheets/Generated/Default.tss.asset`) when `include_ui_theme` is true and
/// `unity editor resources` is present.
pub(crate) fn export_baked_standalone_resources(
    project: &Project,
    include_ui_theme: bool,
) -> Result<Vec<u8>> {
    let roots: &[&str] = if include_ui_theme {
        &[DEFAULT_UI_THEME_PATH]
    } else {
        &[]
    };
    unbound_runtime::editor_resources::export_baked_builtin_resources(
        &project.install.data,
        roots,
        true,
    )
    .context("exporting baked standalone built-in resources subset")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build_callbacks::AdditionalStreamingAsset;
    use std::fs;

    #[test]
    fn collect_additional_streaming_assets_skips_meta_link_and_traversal() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_pack_sa_test_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let aa = dir.join("aa");
        fs::create_dir_all(aa.join("AddressablesLink")).unwrap();
        fs::write(aa.join("settings.json"), "{}").unwrap();
        fs::write(aa.join("settings.json.meta"), "guid: 1").unwrap();
        fs::write(aa.join("AddressablesLink/link.xml"), "<linker/>").unwrap();
        let single = dir.join("extra.bin");
        fs::write(&single, b"abc").unwrap();

        let dot_dir = dir.join("dot_src");
        fs::create_dir_all(dot_dir.join("Audio")).unwrap();
        fs::create_dir_all(dot_dir.join("unbound")).unwrap();
        fs::write(dot_dir.join("Audio/Init.bnk"), b"init").unwrap();
        fs::write(dot_dir.join("unbound/docs.udocpack"), b"user").unwrap();

        let collected = collect_additional_streaming_assets_rel(&[
            AdditionalStreamingAsset {
                source_path: aa.clone(),
                target_relative_path: "aa".to_string(),
            },
            AdditionalStreamingAsset {
                source_path: single.clone(),
                target_relative_path: "../escape.bin".to_string(),
            },
            AdditionalStreamingAsset {
                source_path: single.clone(),
                target_relative_path: "sub/../unbound/escape.bin".to_string(),
            },
            AdditionalStreamingAsset {
                source_path: single.clone(),
                target_relative_path: "/abs/escape.bin".to_string(),
            },
            AdditionalStreamingAsset {
                source_path: single.clone(),
                target_relative_path: String::new(),
            },
            AdditionalStreamingAsset {
                source_path: single.clone(),
                target_relative_path: ".".to_string(),
            },
            AdditionalStreamingAsset {
                source_path: single.clone(),
                target_relative_path: "./".to_string(),
            },
            AdditionalStreamingAsset {
                source_path: dot_dir.clone(),
                target_relative_path: ".".to_string(),
            },
            AdditionalStreamingAsset {
                source_path: single.clone(),
                target_relative_path: "./sub\\./nested.bin".to_string(),
            },
        ]);
        let mut rels: Vec<&str> = collected.iter().map(|(r, _)| r.as_str()).collect();
        rels.sort();
        assert_eq!(
            rels,
            vec![
                "Audio/Init.bnk",
                "aa/settings.json",
                "extra.bin",
                "extra.bin",
                "extra.bin",
                "sub/nested.bin",
                "unbound/docs.udocpack",
            ]
        );
        // No normalized StreamingAssets path may retain `.` segments or backslashes.
        for r in &rels {
            assert!(!r.contains('\\'), "backslash leaked in {r}");
            assert!(
                !r.split('/').any(|s| s == "." || s == ".." || s.is_empty()),
                "non-normal segment leaked in {r}"
            );
        }

        let aa_files = collect_addressables_files_from_root(&aa).unwrap();
        assert_eq!(aa_files.len(), 1);
        assert_eq!(aa_files[0].0, "settings.json");

        let _ = fs::remove_dir_all(&dir);
    }
}
