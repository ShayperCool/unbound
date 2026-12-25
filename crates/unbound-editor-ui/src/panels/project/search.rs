//! Project Browser search query parsing, scope filtering, type-token matching,
//! and visible asset collection.

use super::{
    FAV_MATERIALS, FAV_MODELS, FAV_PREFABS, FAV_SCENES, FAV_SCRIPTS,
    actions::{effective_search_folder, is_root_folder, synthetic_folder_entry},
};
use crate::state::{AssetEntry, EditorState, ProjectBrowserLayout, ProjectSearchScope};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ParsedSearchQuery {
    pub(super) type_tokens: Vec<String>,
    pub(super) label_tokens: Vec<String>,
    pub(super) name_tokens: Vec<String>,
}

impl ParsedSearchQuery {
    pub(super) fn parse(raw: &str) -> Self {
        let mut type_tokens = Vec::new();
        let mut label_tokens = Vec::new();
        let mut name_tokens = Vec::new();
        for token in raw.split_whitespace() {
            if let Some(value) = token
                .strip_prefix("t:")
                .or_else(|| token.strip_prefix("T:"))
            {
                let ty = value.trim().to_ascii_lowercase();
                if !ty.is_empty() {
                    type_tokens.push(ty);
                }
            } else if let Some(value) = token
                .strip_prefix("l:")
                .or_else(|| token.strip_prefix("L:"))
            {
                let lbl = value.trim().to_ascii_lowercase();
                if !lbl.is_empty() {
                    label_tokens.push(lbl);
                }
            } else {
                let lower = token.to_ascii_lowercase();
                if !lower.is_empty() {
                    name_tokens.push(lower);
                }
            }
        }
        Self {
            type_tokens,
            label_tokens,
            name_tokens,
        }
    }

    fn is_empty(&self) -> bool {
        self.type_tokens.is_empty() && self.label_tokens.is_empty() && self.name_tokens.is_empty()
    }
}

pub(super) fn collect_visible_assets(
    state: &EditorState,
    folder_tree: &BTreeMap<String, Vec<String>>,
) -> Vec<AssetEntry> {
    let mut parsed_query = ParsedSearchQuery::parse(&state.project_search);
    if !state.project_label_filter.is_empty() {
        parsed_query
            .label_tokens
            .push(state.project_label_filter.to_ascii_lowercase());
    }
    let fav_filter = if state.project_layout == ProjectBrowserLayout::TwoColumn {
        match state.project_current_folder.as_str() {
            FAV_MATERIALS => Some("Material"),
            FAV_MODELS => Some("Model"),
            FAV_PREFABS => Some("Prefab"),
            FAV_SCRIPTS => Some("Script"),
            FAV_SCENES => Some("Scene"),
            _ => None,
        }
    } else {
        None
    };
    let dropdown_type = if state.project_type_filter.is_empty() {
        None
    } else {
        Some(state.project_type_filter.as_str())
    };

    let search_bar_active = !parsed_query.is_empty() || dropdown_type.is_some();
    let global_mode = search_bar_active || fav_filter.is_some();

    let mut out: Vec<AssetEntry> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();

    if global_mode {
        // When browsing a Favorites smart filter with no search bar active, search across all assets;
        // otherwise honor `state.project_search_scope`.
        let effective_scope = if search_bar_active {
            state.project_search_scope
        } else {
            ProjectSearchScope::All
        };
        let cur_scope_prefix = if effective_scope == ProjectSearchScope::CurrentFolder {
            let folder = effective_search_folder(&state.project_current_folder);
            format!("{folder}/")
        } else {
            String::new()
        };

        for asset in &state.assets {
            if is_root_folder(&asset.path) {
                continue;
            }
            if !path_matches_scope(&asset.path, effective_scope, &cur_scope_prefix) {
                continue;
            }
            if !asset_matches_search(asset, &parsed_query, fav_filter, dropdown_type) {
                continue;
            }
            if seen_paths.insert(asset.path.clone()) {
                out.push(asset.clone());
            }
        }

        // Also check inferred subfolders from `folder_tree` so folders not explicitly listed
        // in `state.assets` are still searchable by leaf folder name or `t:Folder`.
        for subfolders in folder_tree.values() {
            for sf in subfolders {
                if seen_paths.contains(sf) || is_root_folder(sf) {
                    continue;
                }
                if !path_matches_scope(sf, effective_scope, &cur_scope_prefix) {
                    continue;
                }
                let entry = synthetic_folder_entry(sf);
                if !asset_matches_search(&entry, &parsed_query, fav_filter, dropdown_type) {
                    continue;
                }
                if seen_paths.insert(entry.path.clone()) {
                    out.push(entry);
                }
            }
        }
    } else {
        let cur = state.project_current_folder.as_str();
        // Include inferred subfolders first so empty or implicit directories are always browsable.
        if let Some(subfolders) = folder_tree.get(cur) {
            for sf in subfolders {
                if seen_paths.insert(sf.clone()) {
                    out.push(synthetic_folder_entry(sf));
                }
            }
        }
        for asset in &state.assets {
            if asset.parent_folder == cur && seen_paths.insert(asset.path.clone()) {
                out.push(asset.clone());
            }
        }
    }

    out.sort_by(|a, b| {
        b.is_folder.cmp(&a.is_folder).then_with(|| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then_with(|| a.path.cmp(&b.path))
        })
    });
    out
}

fn path_matches_scope(path: &str, scope: ProjectSearchScope, current_folder_prefix: &str) -> bool {
    match scope {
        ProjectSearchScope::All => true,
        ProjectSearchScope::Assets => path == "Assets" || path.starts_with("Assets/"),
        ProjectSearchScope::Packages => path == "Packages" || path.starts_with("Packages/"),
        ProjectSearchScope::CurrentFolder => path.starts_with(current_folder_prefix),
    }
}

/// Evaluates Unity 6000.0 Project Browser search rules:
/// - `t:<type>` tokens OR across multiple `t:` tokens (AND with any dropdown/favorite type filter)
/// - Name tokens ALL match ONLY against the leaf `asset.name` (never ancestor folder names in `asset.path`).
fn asset_matches_search(
    asset: &AssetEntry,
    query: &ParsedSearchQuery,
    fav_filter: Option<&str>,
    dropdown_type: Option<&str>,
) -> bool {
    if let Some(fav) = fav_filter
        && !asset_matches_type_token(asset, &fav.to_ascii_lowercase())
    {
        return false;
    }
    if let Some(dt) = dropdown_type
        && !asset_matches_type_token(asset, &dt.to_ascii_lowercase())
    {
        return false;
    }
    if !query.type_tokens.is_empty()
        && !query
            .type_tokens
            .iter()
            .any(|t| asset_matches_type_token(asset, t))
    {
        return false;
    }
    if !query.label_tokens.is_empty()
        && !query.label_tokens.iter().all(|lbl| {
            asset
                .labels
                .iter()
                .any(|al| al.to_ascii_lowercase().contains(lbl.as_str()))
        })
    {
        return false;
    }
    if !query.name_tokens.is_empty() {
        let lower_leaf = asset.name.to_ascii_lowercase();
        for tok in &query.name_tokens {
            if !lower_leaf.contains(tok.as_str()) {
                return false;
            }
        }
    }
    true
}

pub(super) fn asset_extension_lower(path: &str) -> String {
    let leaf = path.rsplit('/').next().unwrap_or(path);
    match leaf.rsplit_once('.') {
        Some((_, ext)) if !ext.is_empty() => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

fn asset_matches_type_token(asset: &AssetEntry, token_lower: &str) -> bool {
    if token_lower == "folder" || token_lower == "defaultasset" {
        return asset.is_folder;
    }
    if asset.is_folder {
        return false;
    }

    let ext = asset_extension_lower(&asset.path);
    let lower_type = asset.asset_type.to_ascii_lowercase();
    let lower_short = asset.short_type.to_ascii_lowercase();

    match token_lower {
        "scene" | "sceneasset" => {
            ext == "unity"
                || lower_type.contains("sceneasset")
                || lower_short == "sceneasset"
                || lower_short == "scene"
        }
        "prefab" => ext == "prefab" || lower_type.contains("prefab") || lower_short == "prefab",
        "material" | "mat" => {
            ext == "mat" || lower_type.contains("material") || lower_short == "material"
        }
        "script" | "monoscript" => {
            ext == "cs"
                || lower_type.contains("monoscript")
                || lower_short == "monoscript"
                || lower_short == "script"
        }
        "texture" | "texture2d" | "sprite" => {
            matches!(
                ext.as_str(),
                "png"
                    | "jpg"
                    | "jpeg"
                    | "tga"
                    | "psd"
                    | "exr"
                    | "bmp"
                    | "tif"
                    | "tiff"
                    | "hdr"
                    | "gif"
                    | "webp"
                    | "dds"
                    | "ktx"
            ) || lower_type.contains("texture")
                || lower_type.contains("sprite")
                || lower_short.contains("texture")
                || lower_short.contains("sprite")
        }
        "audio" | "audioclip" => {
            matches!(
                ext.as_str(),
                "wav" | "ogg" | "mp3" | "aif" | "aiff" | "flac" | "xm" | "mod" | "it" | "s3m"
            ) || lower_type.contains("audioclip")
                || lower_short.contains("audioclip")
                || lower_short == "audio"
        }
        "shader" => {
            matches!(
                ext.as_str(),
                "shader" | "hlsl" | "cginc" | "compute" | "shadergraph" | "shadersubgraph"
            ) || lower_type.contains("shader")
                || lower_short.contains("shader")
        }
        "mesh" | "model" => {
            matches!(
                ext.as_str(),
                "fbx" | "obj" | "glb" | "gltf" | "dae" | "3ds" | "blend" | "mesh"
            ) || lower_type.contains("mesh")
                || lower_type.contains("model")
                || lower_short == "mesh"
                || lower_short == "model"
        }
        "animationclip" => {
            ext == "anim" || lower_type.contains("animationclip") || lower_short == "animationclip"
        }
        "animatorcontroller" | "animator" => {
            ext == "controller"
                || ext == "overridecontroller"
                || lower_type.contains("animatorcontroller")
                || lower_short.contains("animatorcontroller")
        }
        "animation" => {
            ext == "anim"
                || ext == "controller"
                || ext == "overridecontroller"
                || lower_type.contains("animation")
                || lower_type.contains("animator")
        }
        "font" => {
            matches!(ext.as_str(), "ttf" | "otf" | "fnt" | "fontsettings")
                || lower_type.contains("font")
                || lower_short.contains("font")
        }
        "scriptableobject" => {
            ext == "asset"
                || lower_type.contains("scriptableobject")
                || lower_short.contains("scriptableobject")
        }
        other => lower_short == other || lower_short.contains(other) || lower_type.contains(other),
    }
}
