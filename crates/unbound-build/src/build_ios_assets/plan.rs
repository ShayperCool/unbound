//! Read project inputs and plan deterministic batches of assets. Models can reveal
//! further dependencies, so each completed batch feeds references back into the plan.
//! Encoding, cache updates and filesystem writes stay in the packer.

use super::{PackedIosAssetEntry, PackedIosResourcesIndex, ScriptedIosAssetRequest};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use unbound_project::{AssetDb, Project};
use walkdir::WalkDir;

pub(super) struct QueuedIosAsset {
    pub(super) path: PathBuf,
    pub(super) rel_str: String,
    pub(super) ext: String,
    pub(super) guid: String,
    pub(super) meta_val: unbound_yaml::Value,
    pub(super) main_file_id: i64,
    pub(super) resource_path: Option<String>,
}

pub(super) struct PendingScriptedEntry {
    pub(super) req: ScriptedIosAssetRequest,
    pub(super) resource_path: Option<String>,
    pub(super) ext: String,
    pub(super) src_path: PathBuf,
}

#[derive(Default)]
pub(super) struct ScriptedImports {
    pending: Vec<PendingScriptedEntry>,
    seen: BTreeSet<String>,
}

/// The initial worklist is sorted with models first. Subsequent dependencies
/// enter the queue in discovery order, once per source file.
pub(super) struct PackagingPlan {
    pub(super) guid_map: BTreeMap<String, PathBuf>,
    pub(super) alias_to_primary_guid: HashMap<String, String>,
    pub(super) path_to_unity_rel: BTreeMap<PathBuf, String>,
    pub(super) discovered_scenes: Vec<(String, PathBuf)>,
    pub(super) discovered_shaders: Vec<PathBuf>,
    pub(super) merged_preloaded: Vec<(String, i64)>,
    pub(super) has_reachability: bool,
    pub(super) reachable_guids: BTreeSet<String>,
    pub(super) has_ui_toolkit_assets: bool,
    pub(super) texture_jobs: Vec<QueuedIosAsset>,
    pub(super) yaml_doc_jobs: Vec<QueuedIosAsset>,
    pub(super) raw_copy_jobs: Vec<QueuedIosAsset>,
    pub(super) scripted: ScriptedImports,
    unity_rel_to_path: HashMap<String, PathBuf>,
    project_settings_root: PathBuf,
    discovered_shaders_set: BTreeSet<PathBuf>,
    worklist: VecDeque<PathBuf>,
    seen_files: BTreeSet<PathBuf>,
}

impl PackagingPlan {
    pub(super) fn discover(
        project: &Project,
        asset_db: &AssetDb,
        override_scenes: &[String],
        post_preprocess_preloaded_assets: &[(String, i64)],
    ) -> Result<Self> {
        let (walk, discovered_scenes, discovered_shaders) =
            collect_reachable_assets(project, asset_db, override_scenes);
        {
            let mut asset_sources: Vec<PathBuf> = discovered_scenes
                .iter()
                .map(|(_, p)| p.clone())
                .chain(discovered_shaders.iter().cloned())
                .collect();
            match &walk.reachable {
                Some(files) => asset_sources.extend(files.iter().cloned()),
                None => asset_sources.extend(walk.path_to_unity_rel.keys().cloned()),
            }
            crate::package_gate::verify_player_outputs(project, &asset_sources)?;
        }
        let discovered_shaders_set: BTreeSet<PathBuf> =
            discovered_shaders.iter().cloned().collect();

        let mut guid_map = walk.guid_to_path;
        let mut path_to_unity_rel = walk.path_to_unity_rel;
        let mut unity_rel_to_path: HashMap<String, PathBuf> = HashMap::new();
        for (disk_path, unity_path) in &path_to_unity_rel {
            unity_rel_to_path.insert(unity_path.to_ascii_lowercase(), disk_path.clone());
        }
        for asset in asset_db.iter() {
            if asset.is_folder || !asset.file.is_file() {
                continue;
            }
            let norm_rel = asset.path.replace('\\', "/");
            if crate::asset_discovery::has_test_segment(&norm_rel, false)
                || crate::asset_discovery::has_native_bundle_segment(&norm_rel)
            {
                continue;
            }
            let ext = asset
                .file
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if crate::asset_discovery::has_editor_segment(&norm_rel)
                && matches!(
                    ext.as_str(),
                    "shader"
                        | "shadergraph"
                        | "shadersubgraph"
                        | "compute"
                        | "urtshader"
                        | "raytrace"
                        | "cs"
                        | "dll"
                )
            {
                continue;
            }
            unity_rel_to_path
                .entry(norm_rel.to_ascii_lowercase())
                .or_insert_with(|| asset.file.clone());
            path_to_unity_rel
                .entry(asset.file.clone())
                .or_insert(norm_rel);
            let guid_key = asset.guid.to_string().to_ascii_lowercase();
            guid_map
                .entry(guid_key)
                .or_insert_with(|| asset.file.clone());
        }
        let alias_to_primary_guid: HashMap<String, String> = asset_db
            .guid_aliases()
            .map(|(alias, target)| {
                (
                    alias.to_string().to_ascii_lowercase(),
                    target.guid.to_string().to_ascii_lowercase(),
                )
            })
            .collect();

        // Merge post-preprocess `PlayerSettings.GetPreloadedAssets()` (captured in memory after
        // `IPreprocessBuildWithReport` callbacks such as `LocalizationBuildPlayer`) with the freshly
        // re-read `ProjectSettings/ProjectSettings.asset` so newly registered preloaded assets and
        // their transitive dependencies are packed into `Data/unbound/` and listed in `resources.json`.
        let mut merged_guids = project.settings.preloaded_assets.clone();
        crate::build_callbacks::merge_post_preprocess_preloaded_assets(
            &mut merged_guids,
            &project.root,
            post_preprocess_preloaded_assets
                .iter()
                .map(|(g, fid)| (g.as_str(), *fid)),
        );
        let merged_preloaded: Vec<(String, i64)> = merged_guids
            .into_iter()
            .filter(|&(_, fid)| fid != 0)
            .map(|(guid, fid)| (guid.to_string().to_ascii_lowercase(), fid))
            .collect();

        // Collect candidate files in deterministic order: all reachable files (across Assets/ and
        // Packages/) or all non-Editor files under Assets/ plus their transitive package references
        // when no build scenes are configured.
        // Models are packed before prefabs/scenes so `.umesh` containers exist when `doc_loader`
        // flattens `PrefabInstance` references to `.fbx`/`.obj` assets.
        let project_settings_root = project.root.join("ProjectSettings");
        let mut files: Vec<PathBuf> = if let Some(ref allow) = walk.reachable {
            allow
                .iter()
                .filter(|p| p.is_file() && !p.starts_with(&project_settings_root))
                .cloned()
                .collect()
        } else {
            let assets_root = project.root.join("Assets");
            if assets_root.is_dir() {
                WalkDir::new(&assets_root)
                    .into_iter()
                    .filter_entry(|e| {
                        e.depth() == 0
                            || !unbound_project::assetdb::is_hidden(
                                &e.file_name().to_string_lossy(),
                            )
                    })
                    .filter_map(|e| e.ok())
                    .filter(|e| e.file_type().is_file())
                    .filter(|e| {
                        let rel = e
                            .path()
                            .strip_prefix(&project.root)
                            .ok()
                            .map(|r| r.to_string_lossy().replace('\\', "/"))
                            .unwrap_or_default();
                        !crate::asset_discovery::has_editor_segment(&rel)
                            && !crate::asset_discovery::has_test_segment(&rel, false)
                            && !crate::asset_discovery::has_native_bundle_segment(&rel)
                            && !crate::asset_discovery::is_streaming_assets_unity_path(&rel)
                            && !has_hidden_unity_segment(&rel)
                    })
                    .map(|e| e.into_path())
                    .collect()
            } else {
                Vec::new()
            }
        };

        // Enqueue transitive GUID references for (a) post-preprocess `preloadedAssets` (e.g.
        // `LocalizationSettings` + locale/string table assets) and (b) when no build scenes are
        // configured, runtime `Packages/` assets referenced by `Assets/` scenes, prefabs, materials,
        // and `.asset` files (e.g. URP default `ParticlesUnlit.mat` / `Lit.mat`).
        let mut extra_seed_guids: Vec<String> =
            merged_preloaded.iter().map(|(g, _)| g.clone()).collect();
        if walk.reachable.is_none() {
            let mut scanned = Vec::new();
            let mut ps_assets = Vec::new();
            if let Ok(entries) = fs::read_dir(&project_settings_root) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    let is_asset = p
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("asset"));
                    let skip_build_settings = !override_scenes.is_empty()
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.eq_ignore_ascii_case("EditorBuildSettings.asset"));
                    if is_asset && !skip_build_settings && p.is_file() {
                        ps_assets.push(p);
                    }
                }
                ps_assets.sort();
            }
            for p in files
                .iter()
                .chain(discovered_scenes.iter().map(|(_, p)| p))
                .chain(ps_assets.iter())
            {
                let ext = p
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_lowercase())
                    .unwrap_or_default();
                if is_guid_scannable_ext(&ext)
                    && let Ok(bytes) = fs::read(p)
                {
                    scanned.clear();
                    crate::asset_discovery::scan_guid_references(&bytes, &mut scanned);
                    for g in &scanned {
                        extra_seed_guids.push(g.to_string().to_ascii_lowercase());
                    }
                }
                let meta_path = PathBuf::from(format!("{}.meta", p.display()));
                if meta_path.is_file()
                    && let Ok(meta_bytes) = fs::read(&meta_path)
                {
                    scanned.clear();
                    crate::asset_discovery::scan_guid_references(&meta_bytes, &mut scanned);
                    for g in &scanned {
                        extra_seed_guids.push(g.to_string().to_ascii_lowercase());
                    }
                }
            }
        }

        let mut plan = Self {
            guid_map,
            alias_to_primary_guid,
            path_to_unity_rel,
            unity_rel_to_path,
            discovered_scenes,
            discovered_shaders,
            discovered_shaders_set,
            project_settings_root,
            merged_preloaded,
            has_reachability: walk.reachable.is_some(),
            reachable_guids: walk.reachable_guids,
            has_ui_toolkit_assets: false,
            texture_jobs: Vec::new(),
            yaml_doc_jobs: Vec::new(),
            raw_copy_jobs: Vec::new(),
            scripted: ScriptedImports::default(),
            seen_files: files.iter().cloned().collect(),
            worklist: VecDeque::new(),
        };
        if !extra_seed_guids.is_empty() {
            plan.enqueue_dependencies(&extra_seed_guids);
            files.extend(plan.worklist.drain(..));
        }
        files.sort();
        files.dedup();
        files.sort_by(|a, b| {
            let is_model = |p: &Path| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| is_model_asset_ext(&e.to_ascii_lowercase()))
            };
            is_model(b).cmp(&is_model(a)).then_with(|| a.cmp(b))
        });
        plan.worklist = files.into();
        Ok(plan)
    }

    /// Queue the non-model jobs and return the models whose references are still unknown.
    pub(super) fn next_model_wave(&mut self, project: &Project) -> Result<Vec<QueuedIosAsset>> {
        let mut wave_models: Vec<QueuedIosAsset> = Vec::new();

        while let Some(path) = self.worklist.pop_front() {
            let path = &path;
            let rel_str = unity_path(project, &self.path_to_unity_rel, path);
            if rel_str.is_empty()
                || crate::asset_discovery::has_test_segment(&rel_str, false)
                || crate::asset_discovery::has_native_bundle_segment(&rel_str)
                || crate::asset_discovery::is_streaming_assets_unity_path(&rel_str)
                || has_hidden_unity_segment(&rel_str)
            {
                continue;
            }
            let Some(ext) = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
            else {
                continue;
            };
            if ext == "meta" || ext == "cs" || ext == "unity" || ext == "dll" {
                continue;
            }
            // Match `asset_discovery.rs`: keep explicitly referenced non-shader data assets under
            // `Editor/` (such as built-in 2D default sprites), while excluding Editor-only shaders,
            // compute/raytracing shaders, and scripts.
            if crate::asset_discovery::has_editor_segment(&rel_str)
                && matches!(
                    ext.as_str(),
                    "shader"
                        | "shadergraph"
                        | "shadersubgraph"
                        | "compute"
                        | "urtshader"
                        | "raytrace"
                )
            {
                continue;
            }

            if crate::desktop_pack_helpers::is_ui_toolkit_asset_path(&rel_str) {
                self.has_ui_toolkit_assets = true;
            }

            self.enqueue_ui_dependencies(project, path, &rel_str)?;

            let meta_path = PathBuf::from(format!("{}.meta", path.display()));
            if !is_packable_ios_asset_ext(&ext) && !meta_path.is_file() {
                continue;
            }
            let (guid, meta_val) = read_asset_guid_and_meta(path, &rel_str)?;
            let main_file_id = meta_val
                .get("mainObjectFileID")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let resource_path = extract_resources_subpath(&rel_str);

            // Bake reachable `.shadergraph` / `.shadersubgraph` assets through the Editor
            // `ScriptedImporter` (regardless of whether `.meta` uses `ScriptedImporter` or legacy
            // `DefaultImporter`) so `ShaderGraphImporter` writes compiled `.shader` sources into
            // `generated-shaders/` before `precompile_project_shaders` runs.
            if is_shadergraph_ext(&ext) {
                self.scripted
                    .queue_shadergraph(&guid, &rel_str, path, &ext, &meta_val);
                if ext == "shadersubgraph" {
                    continue;
                }
            }

            // Check if this asset uses a custom `ScriptedImporter` in its `.meta` (for example custom
            // certificate/key or data importers producing ScriptableObjects). UI Toolkit text assets
            // (`.tss`, `.uss`, `.uxml`) are parsed directly from raw text at runtime by `UiImporters`.
            if !unbound_assets::texture::EXTENSIONS.contains(&ext.as_str())
                && !is_model_asset_ext(&ext)
                && ext != "mat"
                && ext != "prefab"
                && !is_yaml_doc_asset_ext(&ext)
                && !is_font_asset_ext(&ext)
                && !is_audio_asset_ext(&ext)
                && !is_shader_asset_ext(&ext)
                && !is_compute_asset_ext(&ext)
                && !crate::desktop_pack_helpers::is_ui_toolkit_text_path(&rel_str)
                && let Some(si) = meta_val.get("ScriptedImporter")
                && let Some(script_ref) = si.get("script").and_then(|v| v.as_ref())
                && !script_ref.guid.is_zero()
            {
                if self.scripted.seen.insert(guid.clone()) {
                    self.scripted.pending.push(PendingScriptedEntry {
                        req: ScriptedIosAssetRequest {
                            guid,
                            path: rel_str,
                            file: path.to_string_lossy().into_owned(),
                            importer_guid: script_ref.guid.to_string().to_ascii_lowercase(),
                            importer_file_id: script_ref.file_id,
                        },
                        resource_path,
                        ext,
                        src_path: path.clone(),
                    });
                }
                continue;
            }

            let job = QueuedIosAsset {
                path: path.clone(),
                rel_str,
                ext,
                guid,
                meta_val,
                main_file_id,
                resource_path,
            };
            if unbound_assets::texture::EXTENSIONS.contains(&job.ext.as_str()) {
                self.texture_jobs.push(job);
            } else if is_model_asset_ext(&job.ext) {
                wave_models.push(job);
            } else if job.ext == "mat" || job.ext == "prefab" || is_yaml_doc_asset_ext(&job.ext) {
                self.yaml_doc_jobs.push(job);
            } else if is_text_asset_ext(&job.ext)
                || is_font_asset_ext(&job.ext)
                || is_audio_asset_ext(&job.ext)
                || is_shader_asset_ext(&job.ext)
                || is_compute_asset_ext(&job.ext)
            {
                self.raw_copy_jobs.push(job);
            }
        }

        Ok(wave_models)
    }

    fn enqueue_ui_dependencies(
        &mut self,
        project: &Project,
        path: &Path,
        rel_str: &str,
    ) -> Result<()> {
        // Scan `.tss`, `.uss`, and `.uxml` text files for `@import`, `url(...)`, and `src="..."`
        // asset references (including `project://database/...`, `/Assets/...`, relative paths, and
        // percent-encoded names) and transitively enqueue targets BEFORE checking ScriptedImporter
        // `.meta` entries so UI Toolkit theme/style/sprite dependencies are never dropped.
        if crate::desktop_pack_helpers::is_ui_toolkit_text_path(rel_str)
            && let Ok(text) = fs::read_to_string(path)
        {
            let mut ui_ref_guids: Vec<String> = Vec::new();
            let mut fallback_paths: Vec<PathBuf> = Vec::new();
            for target in
                crate::desktop_pack_helpers::scan_ui_toolkit_text_references(&text, rel_str)
            {
                let mut resolved: Option<PathBuf> = None;
                if let Some(ref g) = target.guid {
                    if let Some(p) = self.guid_map.get(g) {
                        resolved = Some(p.clone());
                    }
                }
                if resolved.is_none()
                    && let Some(ref upath) = target.unity_path
                {
                    resolved = self
                        .unity_rel_to_path
                        .get(&upath.to_ascii_lowercase())
                        .cloned();
                }
                let Some(disk_path) = resolved else {
                    continue;
                };
                if !disk_path.is_file() || disk_path.starts_with(&self.project_settings_root) {
                    continue;
                }
                let ref_rel = unity_path(project, &self.path_to_unity_rel, &disk_path);
                if !ref_rel.is_empty() {
                    let (ref_guid, _) = read_asset_guid_and_meta(&disk_path, &ref_rel)?;
                    self.reachable_guids.insert(ref_guid.clone());
                    if self.guid_map.contains_key(&ref_guid) {
                        ui_ref_guids.push(ref_guid);
                        continue;
                    }
                }
                fallback_paths.push(disk_path);
            }
            if !ui_ref_guids.is_empty() {
                self.enqueue_dependencies(&ui_ref_guids);
            }
            for disk_path in fallback_paths {
                if self.seen_files.insert(disk_path.clone()) {
                    self.worklist.push_back(disk_path);
                }
            }
        }

        Ok(())
    }

    pub(super) fn enqueue_dependencies(&mut self, seed_guids: &[String]) {
        let mut bfs: VecDeque<String> = seed_guids.iter().cloned().collect();
        let mut visited_guids: BTreeSet<String> = BTreeSet::new();
        let mut scanned = Vec::new();

        while let Some(raw_guid) = bfs.pop_front() {
            let g = raw_guid.to_ascii_lowercase();
            if !visited_guids.insert(g.clone()) {
                continue;
            }
            self.reachable_guids.insert(g.clone());
            let Some(ref_path) = self.guid_map.get(&g) else {
                continue;
            };
            if !ref_path.is_file() || ref_path.starts_with(&self.project_settings_root) {
                continue;
            }
            if !self.seen_files.insert(ref_path.clone()) {
                continue;
            }
            let ext = ref_path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default();
            if matches!(ext.as_str(), "shader" | "shadergraph")
                && self.discovered_shaders_set.insert(ref_path.clone())
            {
                self.discovered_shaders.push(ref_path.clone());
            }
            self.worklist.push_back(ref_path.clone());

            // Transitively follow GUID references inside newly discovered YAML/text assets (for
            // example legacy external `.mat` files found by `find_material` referencing textures or
            // custom shaders) as well as their `.meta` files.
            let is_scannable = is_guid_scannable_ext(&ext);
            if is_scannable && let Ok(bytes) = fs::read(ref_path) {
                scanned.clear();
                crate::asset_discovery::scan_guid_references(&bytes, &mut scanned);
                for next in &scanned {
                    bfs.push_back(next.to_string().to_ascii_lowercase());
                }
            }
            let meta_path = PathBuf::from(format!("{}.meta", ref_path.display()));
            if meta_path.is_file()
                && let Ok(meta_bytes) = fs::read(&meta_path)
            {
                scanned.clear();
                crate::asset_discovery::scan_guid_references(&meta_bytes, &mut scanned);
                for next in &scanned {
                    bfs.push_back(next.to_string().to_ascii_lowercase());
                }
            }
        }
    }
}

impl ScriptedImports {
    fn queue_shadergraph(
        &mut self,
        guid: &str,
        rel_str: &str,
        path: &Path,
        ext: &str,
        meta_val: &unbound_yaml::Value,
    ) {
        if !self.seen.insert(guid.to_string()) {
            return;
        }
        let script_ref = meta_val
            .get("ScriptedImporter")
            .and_then(|si| si.get("script"))
            .and_then(|v| v.as_ref());
        self.pending.push(PendingScriptedEntry {
            req: ScriptedIosAssetRequest {
                guid: guid.to_string(),
                path: rel_str.to_string(),
                file: path.to_string_lossy().into_owned(),
                importer_guid: script_ref
                    .filter(|r| !r.guid.is_zero())
                    .map(|r| r.guid.to_string().to_ascii_lowercase())
                    .unwrap_or_default(),
                importer_file_id: script_ref.map(|r| r.file_id).unwrap_or(0),
            },
            resource_path: None,
            ext: ext.to_string(),
            src_path: path.to_path_buf(),
        });
    }

    pub(super) fn finish(
        mut self,
        project: &Project,
        discovered_shaders: &[PathBuf],
        guid_map: &BTreeMap<String, PathBuf>,
        path_to_unity_rel: &BTreeMap<PathBuf, String>,
        res_index: &mut PackedIosResourcesIndex,
    ) -> Result<Vec<PendingScriptedEntry>> {
        // Ensure every non-Editor/non-Tests `.shadergraph` and `.shadersubgraph` asset across the
        // project and packages is baked into `generated-shaders/` before `precompile_project_shaders`
        // runs — even when referenced solely from Addressables bundles rather than `EditorBuildSettings`
        // scenes.
        let mut extra_shadergraphs: BTreeSet<PathBuf> = BTreeSet::new();
        for p in discovered_shaders.iter().chain(guid_map.values()) {
            if p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| is_shadergraph_ext(&e.to_ascii_lowercase()))
            {
                extra_shadergraphs.insert(p.clone());
            }
        }
        for sg_path in extra_shadergraphs {
            if !sg_path.is_file() {
                continue;
            }
            let rel_str = unity_path(project, path_to_unity_rel, &sg_path);
            if rel_str.is_empty()
                || crate::asset_discovery::has_editor_segment(&rel_str)
                || crate::asset_discovery::has_test_segment(&rel_str, false)
                || rel_str.split('/').any(|seg| seg.ends_with('~'))
            {
                continue;
            }
            let Some(ext) = sg_path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
            else {
                continue;
            };
            let (guid, meta_val) = read_asset_guid_and_meta(&sg_path, &rel_str)?;
            self.queue_shadergraph(&guid, &rel_str, &sg_path, &ext, &meta_val);
            if ext == "shadergraph" && !res_index.assets.contains_key(&guid) {
                res_index.assets.insert(
                    guid.clone(),
                    PackedIosAssetEntry {
                        guid,
                        path: rel_str,
                        kind: "shader".to_string(),
                        main_file_id: 4_800_000,
                        main_name: None,
                        doc_path: String::new(),
                        raw_path: String::new(),
                    },
                );
            }
        }

        Ok(self.pending)
    }
}

fn unity_path(
    project: &Project,
    path_to_unity_rel: &BTreeMap<PathBuf, String>,
    path: &Path,
) -> String {
    path_to_unity_rel
        .get(path)
        .cloned()
        .or_else(|| {
            path.strip_prefix(&project.root)
                .ok()
                .map(|r| r.to_string_lossy().replace('\\', "/"))
        })
        .unwrap_or_default()
}

fn has_hidden_unity_segment(unity_rel: &str) -> bool {
    unity_rel
        .split('/')
        .any(|seg| !seg.is_empty() && unbound_project::assetdb::is_hidden(seg))
}

pub(super) fn is_model_asset_ext(ext: &str) -> bool {
    matches!(
        ext,
        "obj" | "fbx" | "dae" | "3ds" | "blend" | "glb" | "gltf"
    )
}

struct ReachableAssetWalk {
    guid_to_path: BTreeMap<String, PathBuf>,
    path_to_unity_rel: BTreeMap<PathBuf, String>,
    reachable: Option<BTreeSet<PathBuf>>,
    reachable_guids: BTreeSet<String>,
}

pub(super) fn extract_resources_subpath(unity_rel_path: &str) -> Option<String> {
    let norm = unity_rel_path.replace('\\', "/");
    let segs: Vec<&str> = norm.split('/').collect();
    let res_idx = segs
        .iter()
        .rposition(|s| s.eq_ignore_ascii_case("Resources"))?;
    if res_idx + 1 >= segs.len() {
        return None;
    }
    let tail = segs[res_idx + 1..].join("/");
    let p = Path::new(&tail);
    let stem = match p.extension() {
        Some(_) => p.with_extension(""),
        None => p.to_path_buf(),
    };
    let s = stem.to_string_lossy().replace('\\', "/");
    let trimmed = s.trim_matches('/').to_string();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn is_yaml_doc_asset_ext(ext: &str) -> bool {
    matches!(
        ext,
        "prefab"
            | "asset"
            | "mat"
            | "controller"
            | "overridecontroller"
            | "anim"
            | "playable"
            | "spriteatlas"
            | "spriteatlasv2"
            | "fontsettings"
            | "rendertexture"
            | "mixer"
            | "mask"
            | "cubemap"
            | "guiskin"
            | "flare"
            | "lighting"
            | "terrainlayer"
            | "physicmaterial"
            | "physicsmaterial"
            | "physicsmaterial2d"
            | "signal"
            | "brush"
            | "shadervariants"
            | "giparams"
    )
}

pub(super) fn is_text_asset_ext(ext: &str) -> bool {
    const EXTS: &[&str] = &[
        "txt", "json", "bytes", "xml", "csv", "yaml", "yml", "html", "htm", "fnt", "md", "crt",
        "key", "pem", "cer", "der", "csr", "ini", "cfg", "conf", "plist", "tsv", "svg", "uss",
        "tss", "uxml", "cginc", "hlsl", "glsl", "lua",
    ];
    EXTS.iter().any(|e| ext.eq_ignore_ascii_case(e))
}

pub(super) fn text_asset_kind(ext: &str) -> &'static str {
    if ext.eq_ignore_ascii_case("uxml") {
        "uxml"
    } else if ext.eq_ignore_ascii_case("uss") {
        "uss"
    } else if ext.eq_ignore_ascii_case("tss") {
        "tss"
    } else {
        "text"
    }
}

pub(super) fn is_font_asset_ext(ext: &str) -> bool {
    matches!(ext, "ttf" | "otf")
}

pub(super) fn is_audio_asset_ext(ext: &str) -> bool {
    matches!(ext, "wav" | "mp3" | "ogg" | "aif" | "aiff")
}

pub(super) fn is_shader_asset_ext(ext: &str) -> bool {
    matches!(ext, "shader" | "shadergraph")
}

pub(super) fn is_shadergraph_ext(ext: &str) -> bool {
    matches!(ext, "shadergraph" | "shadersubgraph")
}

pub(super) fn is_compute_asset_ext(ext: &str) -> bool {
    ext.eq_ignore_ascii_case("compute")
}

fn is_packable_ios_asset_ext(ext: &str) -> bool {
    unbound_assets::texture::EXTENSIONS.contains(&ext)
        || is_model_asset_ext(ext)
        || is_yaml_doc_asset_ext(ext)
        || is_text_asset_ext(ext)
        || is_font_asset_ext(ext)
        || is_audio_asset_ext(ext)
        || is_shader_asset_ext(ext)
        || is_shadergraph_ext(ext)
        || is_compute_asset_ext(ext)
}

/// Computes the GUID index across `Assets/` and resolved packages using `Project::asset_db()`,
/// plus the set of asset files reachable from enabled build scenes in `EditorBuildSettings.asset`,
/// `Resources/` folders (outside `Editor/`/`Tests/`), and `ProjectSettings/`.
fn collect_reachable_assets(
    project: &Project,
    asset_db: &unbound_project::AssetDb,
    override_scenes: &[String],
) -> (ReachableAssetWalk, Vec<(String, PathBuf)>, Vec<PathBuf>) {
    let resolved_override_scenes =
        crate::asset_discovery::resolve_override_scenes(project, override_scenes);
    let discovered = crate::asset_discovery::discover_mobile_assets_with_scenes(
        project,
        asset_db,
        crate::asset_discovery::AssetDiscoveryOptions {
            exclude_builtin_packages: false,
            exclude_samples: false,
            seed_shaders: false,
            seed_streaming_assets: false,
            seed_project_settings: true,
        },
        (!resolved_override_scenes.is_empty()).then_some(resolved_override_scenes.as_slice()),
    );

    let guid_to_path: BTreeMap<String, PathBuf> = discovered
        .guid_to_path
        .into_iter()
        .map(|(g, p)| (g.to_string().to_ascii_lowercase(), p))
        .collect();

    // Only enforce reachability filter if enabled scenes exist and at least one packable asset
    // is reachable; otherwise fall back to packing all Assets/ files for synthetic test projects.
    let reachable = discovered.reachable_files.and_then(|visited| {
        let has_packable = visited.iter().any(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .is_some_and(|ext| {
                    unbound_assets::texture::EXTENSIONS.contains(&ext.as_str())
                        || matches!(
                            ext.as_str(),
                            "obj"
                                | "fbx"
                                | "dae"
                                | "3ds"
                                | "blend"
                                | "glb"
                                | "gltf"
                                | "mat"
                                | "prefab"
                                | "asset"
                                | "compute"
                        )
                })
        });
        has_packable.then_some(visited)
    });

    let walk = ReachableAssetWalk {
        guid_to_path,
        path_to_unity_rel: discovered.path_to_unity,
        reachable,
        reachable_guids: discovered.reachable_guids,
    };
    (walk, discovered.scenes, discovered.shader_files)
}

fn is_valid_unity_guid(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn read_asset_guid_and_meta(
    path: &Path,
    rel_str: &str,
) -> Result<(String, unbound_yaml::Value)> {
    let meta_path = PathBuf::from(format!("{}.meta", path.display()));
    let text = fs::read_to_string(&meta_path).with_context(|| {
        format!(
            "iOS asset packing requires a readable Unity .meta file for '{rel_str}' (expected {})",
            meta_path.display()
        )
    })?;
    let val = unbound_yaml::parse_meta_value(&text).with_context(|| {
        format!(
            "failed to parse corrupt Unity .meta YAML for '{rel_str}' ({})",
            meta_path.display()
        )
    })?;
    let guid = val
        .get("guid")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| is_valid_unity_guid(s))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Unity .meta for '{rel_str}' ({}) is missing a valid 32-hex guid",
                meta_path.display()
            )
        })?;
    Ok((guid.to_ascii_lowercase(), val))
}

fn is_guid_scannable_ext(ext: &str) -> bool {
    matches!(
        ext,
        "mat"
            | "prefab"
            | "asset"
            | "unity"
            | "controller"
            | "overridecontroller"
            | "anim"
            | "playable"
            | "spriteatlas"
            | "spriteatlasv2"
            | "shader"
            | "shadergraph"
            | "shadersubgraph"
            | "rendertexture"
            | "mixer"
            | "terrainlayer"
            | "guiskin"
            | "fontsettings"
            | "physicmaterial"
            | "physicsmaterial2d"
            | "flare"
            | "lighting"
            | "cubemap"
            | "mask"
            | "uss"
            | "tss"
            | "uxml"
    )
}
