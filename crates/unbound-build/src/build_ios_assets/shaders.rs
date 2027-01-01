//! Build the iOS shader lookup tables and reconcile them with the compiled bundle.

use super::PackedIosResourcesIndex;
#[cfg(test)]
use crate::ios_incremental::write_str_if_changed;
use crate::pack::parse_meta_guid;
use crate::pack::shaders::{
    compact_shaderlab_header, merge_precompiled_shader_headers, synthesize_shadergraph_header,
};
#[cfg(test)]
use anyhow::Context;
use anyhow::Result;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

fn extract_meta_guid(text: &str) -> Option<String> {
    parse_meta_guid(text).map(|g| g.to_string())
}

pub(super) fn index_shaders(
    res_index: &mut PackedIosResourcesIndex,
    discovered_shaders: &[PathBuf],
    asset_db: &unbound_project::AssetDb,
) {
    // Record declared `Shader "<name>"` names, `.shader.meta` GUIDs, and stripped ShaderLab pass
    // headers from project and package `.shader` files discovered via `AssetDb`.
    let parsed_shaders: Vec<Option<(String, Option<String>, Option<String>)>> = discovered_shaders
        .par_iter()
        .map(|shader_path| {
            let ext_lower = shader_path
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if ext_lower == "shadergraph" {
                let text_opt = fs::read_to_string(shader_path).ok();
                let name = crate::shader_precompile::declared_shadergraph_name_from_text(
                    shader_path,
                    text_opt.as_deref(),
                )
                .unwrap_or_else(|| "Shader Graphs/Graph".to_string());
                let header = text_opt
                    .as_deref()
                    .map(|text| synthesize_shadergraph_header(&name, text));
                let meta_path = PathBuf::from(format!("{}.meta", shader_path.display()));
                let guid = fs::read_to_string(&meta_path)
                    .ok()
                    .and_then(|meta_text| extract_meta_guid(&meta_text));
                return Some((name, header, guid));
            }
            if ext_lower != "shader" {
                return None;
            }
            let text = fs::read_to_string(shader_path).ok()?;
            let name = unbound_shaders::shader_tags::declared_shader_name(&text)?;
            let name = name.trim();
            if name.is_empty() {
                return None;
            }
            let header = Some(compact_shaderlab_header(&text));
            let meta_path = PathBuf::from(format!("{}.meta", shader_path.display()));
            let guid = fs::read_to_string(&meta_path)
                .ok()
                .and_then(|meta_text| extract_meta_guid(&meta_text));
            Some((name.to_string(), header, guid))
        })
        .collect();
    let mut shader_names: BTreeSet<String> = BTreeSet::new();
    let mut shader_guids: BTreeMap<String, String> = BTreeMap::new();
    let mut shader_headers: BTreeMap<String, String> = BTreeMap::new();
    for entry in parsed_shaders.into_iter().flatten() {
        let (name, header, guid) = entry;
        shader_names.insert(name.clone());
        if let Some(hdr) = header {
            shader_headers.entry(name.clone()).or_insert(hdr);
        }
        if let Some(g) = guid {
            shader_guids.insert(g, name);
        }
    }
    for (alias_guid, target_asset) in asset_db.guid_aliases() {
        let orig_key = target_asset.guid.to_string().to_ascii_lowercase();
        let alias_key = alias_guid.to_string().to_ascii_lowercase();
        if let Some(name) = shader_guids.get(&orig_key).cloned() {
            shader_guids.entry(alias_key).or_insert(name);
        }
    }
    res_index.shader_names = shader_names.into_iter().collect();
    res_index.shader_guids = shader_guids;
    res_index.shader_headers = shader_headers;
}

/// Reconciles an in-memory `PackedIosResourcesIndex` against the precompiled `shaders.ushader`
/// bundle so callers can write `Data/unbound/resources.json` once without clobbering its mtime.
pub(crate) fn reconcile_ios_shader_bundle_in_memory(
    res_index: &mut PackedIosResourcesIndex,
    shader_bundle_path: &Path,
) -> Result<()> {
    merge_precompiled_shader_headers(shader_bundle_path, &mut res_index.shader_headers)?;

    let base_to_hashed = crate::desktop_pack_helpers::build_hashed_shader_name_map(
        res_index.shader_headers.keys().map(String::as_str),
    );
    if !base_to_hashed.is_empty() {
        let mut stubs_to_remove: BTreeSet<String> = BTreeSet::new();
        for (guid, shader_name) in res_index.shader_guids.iter_mut() {
            if let Some(compiled_name) = base_to_hashed.get(shader_name.as_str()) {
                let is_shadergraph = res_index
                    .assets
                    .get(guid)
                    .is_some_and(|a| a.path.to_ascii_lowercase().ends_with(".shadergraph"));
                if is_shadergraph {
                    stubs_to_remove.insert(shader_name.clone());
                    *shader_name = compiled_name.clone();
                    if let Some(asset) = res_index.assets.get_mut(guid) {
                        asset.main_name = Some(compiled_name.clone());
                    }
                }
            }
        }
        for stub in &stubs_to_remove {
            res_index.shader_headers.remove(stub);
        }
        let mut names: BTreeSet<String> = std::mem::take(&mut res_index.shader_names)
            .into_iter()
            .filter(|n| !stubs_to_remove.contains(n))
            .collect();
        for name in res_index.shader_headers.keys() {
            names.insert(name.clone());
        }
        for name in res_index.shader_guids.values() {
            names.insert(name.clone());
        }
        res_index.shader_names = names.into_iter().collect();
    } else {
        let mut names: BTreeSet<String> = std::mem::take(&mut res_index.shader_names)
            .into_iter()
            .collect();
        for name in res_index.shader_headers.keys() {
            names.insert(name.clone());
        }
        res_index.shader_names = names.into_iter().collect();
    }
    Ok(())
}

/// Reconciles `Data/unbound/resources.json` against the precompiled `shaders.ushader` bundle after
/// `precompile_project_shaders` completes:
/// - merges stripped ShaderLab headers for built-in Unity shaders (e.g. `Hidden/TextCore/Distance
///   Field SSD`, `Hidden/Internal-UIRDefault`) and compiled ShaderGraphs so offline `Shader.Find`
///   and material property metadata (such as `_GradientScale`) match the precompiled bundle;
/// - rewrites `.shadergraph` `shader_guids` / `shader_names` / `assets` entries to their compiled
///   content-hashed shader names (`Name#<16hex>`) and removes unhashed stub headers that would
///   shadow the compiled shader at runtime.
#[cfg(test)]
pub(crate) fn reconcile_ios_shader_bundle_into_resources(
    unbound_data_dir: &Path,
    shader_bundle_path: &Path,
) -> Result<()> {
    let resources_path = unbound_data_dir.join("resources.json");
    let raw = fs::read_to_string(&resources_path)
        .with_context(|| format!("reading {}", resources_path.display()))?;
    let mut res_index: PackedIosResourcesIndex = serde_json::from_str(&raw)
        .with_context(|| format!("parsing {}", resources_path.display()))?;
    reconcile_ios_shader_bundle_in_memory(&mut res_index, shader_bundle_path)?;
    let _ = write_str_if_changed(&resources_path, &serde_json::to_string_pretty(&res_index)?)
        .with_context(|| format!("writing {}", resources_path.display()))?;
    Ok(())
}
