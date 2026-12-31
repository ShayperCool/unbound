use super::*;

pub(super) fn build_prefetched_doc_deps(
    s: &RuntimeState,
    deps: &[Guid],
) -> Option<Vec<crate::scene_prefetch::PrefetchedDocDep>> {
    use crate::scene_prefetch::PrefetchedDocDep;
    let db = s.db();
    let mut out = Vec::with_capacity(deps.len());
    for &guid in deps {
        if s.loader.is_prefab_missing(guid) {
            return None;
        }
        match db.by_guid(guid) {
            None => out.push(PrefetchedDocDep::Missing { guid }),
            Some(asset) => {
                if crate::imported_prefabs::postprocesses_file(&asset.file) {
                    return None;
                }
                let hash = s.imports.content_hash_of(&asset.file).ok()?;
                let meta_path = PathBuf::from(format!("{}.meta", asset.file.display()));
                let meta_hash = s.imports.effective_meta_hash(&meta_path);
                let was_scripted =
                    effective_scripted_importer(s, Some(&asset.path), &asset.file).is_some();
                out.push(PrefetchedDocDep::File {
                    guid,
                    path: asset.file.clone(),
                    hash,
                    meta_hash,
                    was_scripted,
                });
            }
        }
    }
    Some(out)
}

pub(super) fn prefetched_doc_deps_valid(
    s: &RuntimeState,
    deps: &[crate::scene_prefetch::PrefetchedDocDep],
) -> bool {
    use crate::scene_prefetch::PrefetchedDocDep;
    let db = s.db();
    for dep in deps {
        match dep {
            PrefetchedDocDep::File {
                guid,
                path,
                hash,
                meta_hash,
                was_scripted,
            } => {
                if crate::imported_prefabs::postprocesses_file(path) {
                    return false;
                }
                let Some(asset) = db.by_guid(*guid) else {
                    return false;
                };
                if asset.file != *path {
                    return false;
                }
                if effective_scripted_importer(s, Some(&asset.path), &asset.file).is_some()
                    != *was_scripted
                {
                    return false;
                }
                if s.imports.content_hash_of(path).ok().as_ref() != Some(hash) {
                    return false;
                }
                let meta_path = PathBuf::from(format!("{}.meta", path.display()));
                if s.imports.effective_meta_hash(&meta_path) != *meta_hash {
                    return false;
                }
            }
            PrefetchedDocDep::Missing { guid } => {
                if db.by_guid(*guid).is_some() {
                    return false;
                }
            }
        }
    }
    true
}

pub(super) fn can_expand_prefab_off_main(s: &RuntimeState, guid: Guid, file: &Path) -> bool {
    if crate::imported_prefabs::postprocesses_file(file) {
        return false;
    }
    if file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("prefab"))
        && crate::imported_prefabs::preprocesses_prefabs()
        && !crate::imported_prefabs::is_prefab_preprocessed(guid)
    {
        return false;
    }
    if file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("st") || e.eq_ignore_ascii_case("spm"))
    {
        return false;
    }
    let asset_path = s.db().by_guid(guid).map(|a| a.path.clone());
    if effective_scripted_importer(s, asset_path.as_deref(), file).is_some() {
        return false;
    }
    true
}

pub(super) fn prefetch_yaml_document(
    s: &RuntimeState,
    generation: u64,
    cancel: &crate::scene_prefetch::CancelToken,
    file: &Path,
) {
    use crate::scene_prefetch::{PrefetchedDocDep, PrefetchedDocs};
    if cancel.is_cancelled() {
        return;
    }
    if file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("asset"))
        && is_binary_asset_file(file).unwrap_or(false)
    {
        let _ = load_binary_asset_documents(&s.imports, file);
        return;
    }
    let Ok(root_hash) = s.imports.content_hash_of(file) else {
        return;
    };
    let cache_key = may_cache_yaml_file(file).then(|| yaml_docs_cache_key(file, &root_hash));
    if let Some(key) = &cache_key
        && let Some(meta) = s
            .imports
            .read_header::<CachedYamlMeta>(YAML_DOCS_CACHE_KIND, key)
        && cached_yaml_meta_valid(s, &meta, &root_hash)
        && let Ok(encoded) = s.imports.get_blob::<RawBytes>(YAML_DOCS_CACHE_KIND, key)
        && encoded.0.starts_with(unbound_scene::BINARY_MAGIC)
    {
        let mut deps = Vec::with_capacity(meta.deps.len());
        let mut deps_ok = true;
        for dep in meta.deps {
            match dep {
                CachedYamlDep::Prefab { guid, path, hash } => {
                    let meta_path = PathBuf::from(format!("{}.meta", path.display()));
                    let meta_hash = s.imports.effective_meta_hash(&meta_path);
                    deps.push(PrefetchedDocDep::File {
                        guid: Guid(guid),
                        path,
                        hash,
                        meta_hash,
                        was_scripted: false,
                    });
                }
                CachedYamlDep::Model { guid, path, .. } => {
                    let Ok(hash) = s.imports.content_hash_of(&path) else {
                        deps_ok = false;
                        break;
                    };
                    let meta_path = PathBuf::from(format!("{}.meta", path.display()));
                    let meta_hash = s.imports.effective_meta_hash(&meta_path);
                    deps.push(PrefetchedDocDep::File {
                        guid: Guid(guid),
                        path,
                        hash,
                        meta_hash,
                        was_scripted: false,
                    });
                }
                CachedYamlDep::SessionFile {
                    guid,
                    path,
                    hash,
                    meta_hash,
                    scripted_importer,
                    ..
                } => deps.push(PrefetchedDocDep::File {
                    guid: Guid(guid),
                    path,
                    hash,
                    meta_hash,
                    was_scripted: scripted_importer.is_some(),
                }),
                CachedYamlDep::Missing { guid } => {
                    deps.push(PrefetchedDocDep::Missing { guid: Guid(guid) });
                }
            }
        }
        if deps_ok {
            s.scene_prefetch.lock_or_recover().insert_documents(
                generation,
                file.to_path_buf(),
                root_hash,
                PrefetchedDocs {
                    bytes: encoded.0,
                    deps,
                },
            );
            return;
        }
    }
    let Ok(Some((docs, deps))) = s
        .loader
        .try_load_with_deps_off_main(file, &|dep_guid, dep_file| {
            can_expand_prefab_off_main(s, dep_guid, dep_file)
        })
    else {
        return;
    };
    if cancel.is_cancelled() {
        return;
    }
    let encoded = unbound_scene::encode_documents(&docs);
    if let Some(key) = &cache_key
        && !docs.is_empty()
    {
        write_cached_yaml_docs(s, file, key, root_hash, &deps, &encoded);
    }
    if let Some(prefetched_deps) = build_prefetched_doc_deps(s, &deps) {
        s.scene_prefetch.lock_or_recover().insert_documents(
            generation,
            file.to_path_buf(),
            root_hash,
            PrefetchedDocs {
                bytes: encoded,
                deps: prefetched_deps,
            },
        );
    }
}

pub(super) fn prefetch_audio_clip(
    s: &RuntimeState,
    generation: u64,
    cancel: &crate::scene_prefetch::CancelToken,
    importer: &AudioImporter,
    file: &Path,
    meta: &Path,
) {
    if cancel.is_cancelled() {
        return;
    }
    // Check the compact UAI2 cache header first so `CompressedInMemory`, `Streaming`, and
    // `preloadAudioData: false` clips populate `audio_meta` without ever reading or decompressing
    // full PCM into RAM.
    if let Ok(entry_key) = s.imports.entry_key(importer, file, meta)
        && let Some(header) = s
            .imports
            .read_header::<unbound_assets::audio::AudioCacheHeader>(
                <AudioImporter as unbound_assets::Importer>::KIND,
                &entry_key,
            )
    {
        let info = audio_clip_info_from_header(&header);
        s.audio_meta.lock_or_recover().insert(entry_key, info);
        if info.load_type != 0 || info.preload == 0 {
            return;
        }
    }
    let Ok(Some((entry_key, imported))) =
        s.imports
            .get_or_import_if_absent(importer, file, meta, true, |key| {
                s.scene_prefetch.lock_or_recover().contains_audio_pcm(key)
            })
    else {
        return;
    };
    if cancel.is_cancelled() {
        return;
    }
    let info = audio_clip_info_from_imported(&imported);
    s.audio_meta
        .lock_or_recover()
        .insert(entry_key.clone(), info);
    // Only retain prefetched PCM in RAM for `DecompressOnLoad` clips that actually preload.
    if info.load_type != 0 || info.preload == 0 {
        return;
    }
    let samples = match Arc::try_unwrap(imported) {
        Ok(owned) => owned.samples,
        Err(shared) => shared.samples.clone(),
    };
    let pcm = crate::audio::mixer::prepare_clip_pcm_compact(samples);
    s.scene_prefetch
        .lock_or_recover()
        .insert_audio_pcm(generation, entry_key, pcm);
}

/// Pure-native background prefetching of a scene's flattened YAML documents and transitively
/// referenced textures (including uncompressed mips), sprite atlas pages, large YAML assets, and
/// audio clips. Returns `(generation, preload_guids, warm_prefabs)`:
/// - `preload_guids`: leaf-first ordered list of referenced asset GUIDs for main-thread preload
///   (excluding scene-only `PrefabInstance` prefabs that are expanded inline by `unbound-scene`).
/// - `warm_prefabs`: uncached `m_SourcePrefab` GUIDs requiring a main-thread callback before the
///   scene can be expanded off the main thread.
struct AsyncFinishGuard {
    state: &'static RuntimeState,
    generation: u64,
    armed: bool,
}

impl Drop for AsyncFinishGuard {
    fn drop(&mut self) {
        if self.armed {
            self.state
                .scene_prefetch
                .lock_or_recover()
                .finish_generation(self.generation);
        }
    }
}

pub(super) struct ScenePrefetchPlan {
    scene_file: PathBuf,
    discovered_all: Vec<Guid>,
    discovered_direct: HashSet<Guid>,
    pub(super) preload_guids: Vec<String>,
    pub(super) warm_prefabs: Vec<String>,
}

/// Fast synchronous discovery step for `scene-prefetch`: scans cached GUID references from the
/// scene root to compute `preload_guids` and `warm_prefabs` without blocking on asset decoding,
/// texture/model cache locking, or atlas indexing.
pub(super) fn plan_scene_prefetch(s: &RuntimeState, key: &str) -> Option<ScenePrefetchPlan> {
    if key.starts_with("meta:") || key.starts_with("bundle:") || key.starts_with("raw:") {
        return None;
    }
    let db = s.db();
    let (scene_file, _) = resolve_document_key(&db, key)?;
    if !scene_file.exists() {
        return None;
    }
    let discovered = crate::scene_prefetch::discover_referenced_guids_from_roots_cached(
        std::slice::from_ref(&scene_file),
        Some(&s.yaml_guid_cache),
        true,
        |g| db.by_guid(g).map(|a| a.file.clone()),
    );

    let mut preload_entries: Vec<(u8, String)> = Vec::new();
    let mut warm_prefab_entries: Vec<(u8, String)> = Vec::new();

    for &guid in &discovered.all {
        let Some(asset) = db.by_guid(guid) else {
            continue;
        };
        let kind = asset_kind(&asset.path);
        let is_scripted = effective_scripted_importer(s, Some(&asset.path), &asset.file).is_some();
        if discovered.source_prefabs.contains(&guid)
            && !s.loader.is_prefab_cached(guid)
            && !can_expand_prefab_off_main(s, guid, &asset.file)
        {
            let order = if kind == "prefab" { 1u8 } else { 0u8 };
            warm_prefab_entries.push((order, format!("{guid}")));
        }
        if asset.file != scene_file && asset.file.is_file() {
            let ext = path_extension(&asset.path);
            let tier = if is_scripted {
                Some(if ext == "shadersubgraph" { 1u8 } else { 2u8 })
            } else {
                match kind {
                    "texture" | "audio" | "font" | "text" | "model" | "compute" | "video"
                    | "raytrace" | "speedtree" => Some(0u8),
                    "shader" => Some(1u8),
                    "vfx" => Some(2u8),
                    "uss" | "tss" | "uxml" => Some(3u8),
                    "yaml" => Some(if ext == "mat" { 3u8 } else { 4u8 }),
                    // Scene-embedded PrefabInstance sources are expanded inline by unbound-scene
                    // and never loaded as standalone managed LoadedFile assets unless also
                    // referenced by a direct asset/component field.
                    "prefab" if discovered.direct.contains(&guid) => Some(5u8),
                    _ => None,
                }
            };
            if let Some(tier) = tier {
                preload_entries.push((tier, format!("{guid}")));
            }
        }
    }
    preload_entries.sort_by_key(|(tier, _)| *tier);
    let preload_guids: Vec<String> = preload_entries.into_iter().map(|(_, g)| g).collect();
    warm_prefab_entries.sort_by_key(|(order, _)| *order);
    let warm_prefabs: Vec<String> = warm_prefab_entries.into_iter().map(|(_, g)| g).collect();

    Some(ScenePrefetchPlan {
        scene_file,
        discovered_all: discovered.all,
        discovered_direct: discovered.direct,
        preload_guids,
        warm_prefabs,
    })
}

/// Runs the asset classification and parallel warming phase for a [`ScenePrefetchPlan`].
/// Always finishes `generation` in `s.scene_prefetch` when finished (or immediately if cancelled).
pub(super) fn execute_scene_prefetch_plan(
    s: &RuntimeState,
    generation: u64,
    cancel: &crate::scene_prefetch::CancelToken,
    plan: ScenePrefetchPlan,
    pack_atlases: bool,
) {
    if cancel.is_cancelled() {
        s.scene_prefetch
            .lock_or_recover()
            .finish_generation(generation);
        return;
    }
    let db = s.db();
    let mut cand_textures = Vec::new();
    let mut cand_audio = Vec::new();
    let mut cand_models = Vec::new();
    let mut large_yaml_files = Vec::new();
    let mut seen_yaml = HashSet::new();
    seen_yaml.insert(plan.scene_file.clone());

    for &guid in &plan.discovered_all {
        let Some(asset) = db.by_guid(guid) else {
            continue;
        };
        match asset_kind(&asset.path) {
            "texture" => cand_textures.push(guid),
            "audio" => cand_audio.push(guid),
            "model" => cand_models.push(guid),
            "yaml" => {
                if large_yaml_files.len() < 64
                    && seen_yaml.insert(asset.file.clone())
                    && should_cache_yaml_file(&asset.file)
                {
                    large_yaml_files.push(asset.file.clone());
                }
            }
            "prefab" if plan.discovered_direct.contains(&guid) => {
                if large_yaml_files.len() < 64
                    && seen_yaml.insert(asset.file.clone())
                    && should_cache_yaml_file(&asset.file)
                {
                    large_yaml_files.push(asset.file.clone());
                }
            }
            _ => {}
        }
    }

    let mut texture_assets = Vec::new();
    if !cand_textures.is_empty() {
        let unloaded: Vec<Guid> = {
            let loaded = s.textures.read_or_recover();
            cand_textures
                .into_iter()
                .filter(|g| !loaded.contains_key(g))
                .collect()
        };
        for guid in unloaded {
            if let Some(asset) = db.by_guid(guid)
                && effective_scripted_importer(s, Some(&asset.path), &asset.file).is_none()
            {
                let meta = PathBuf::from(format!("{}.meta", asset.file.display()));
                texture_assets.push((asset.file.clone(), meta));
            }
        }
    }

    let mut audio_assets = Vec::new();
    if !cand_audio.is_empty() {
        let unloaded: Vec<Guid> = {
            let loaded = s.loaded_audio_guids.lock_or_recover();
            cand_audio
                .into_iter()
                .filter(|g| !loaded.contains(g))
                .collect()
        };
        for guid in unloaded {
            if let Some(asset) = db.by_guid(guid) {
                let meta = PathBuf::from(format!("{}.meta", asset.file.display()));
                audio_assets.push((asset.file.clone(), meta));
            }
        }
    }

    let mut model_assets = Vec::new();
    if !cand_models.is_empty() {
        let unloaded: Vec<Guid> = {
            let loaded = s.models.lock_or_recover();
            cand_models
                .into_iter()
                .filter(|g| !loaded.entries.contains_key(g))
                .collect()
        };
        for guid in unloaded {
            if let Some(asset) = db.by_guid(guid)
                && effective_scripted_importer(s, Some(&asset.path), &asset.file).is_none()
            {
                let meta = PathBuf::from(format!("{}.meta", asset.file.display()));
                model_assets.push((asset.file.clone(), meta));
            }
        }
    }

    let discovered_set: HashSet<Guid> = plan.discovered_all.into_iter().collect();
    let referenced_atlases: Vec<Guid> = if (pack_atlases || s.atlases.read_or_recover().is_some())
        && has_any_play_mode_atlases(s)
    {
        with_atlas_index(s, |idx| idx.referenced_by(&discovered_set))
    } else {
        Vec::new()
    };

    if cancel.is_cancelled() {
        s.scene_prefetch
            .lock_or_recover()
            .finish_generation(generation);
        return;
    }

    prefetch_discovered_batch(
        s,
        generation,
        cancel,
        Some(&plan.scene_file),
        &large_yaml_files,
        &texture_assets,
        &audio_assets,
        &model_assets,
        &referenced_atlases,
        &discovered_set,
        pack_atlases,
    );
}

/// Non-blocking native prefetch for a scene load (`scene-prefetch`): runs fast cached GUID
/// discovery to compute `(generation, preload_guids, warm_prefabs)` synchronously, then spawns
/// asset classification and parallel warming (textures, sprite atlas pages, large YAML assets,
/// models, and audio clips) onto `prefetch_pool()` so scene deserialization, `ObjectGraphBuilder`,
/// and managed boot overlap with native asset decoding.
pub(super) fn prefetch_scene_assets_async(
    s: &'static RuntimeState,
    key: &str,
    pack_atlases: bool,
) -> Result<(u64, Vec<String>, Vec<String>)> {
    let Some(mut plan) = plan_scene_prefetch(s, key) else {
        return Ok((0, Vec::new(), Vec::new()));
    };
    let preload_guids = std::mem::take(&mut plan.preload_guids);
    let warm_prefabs = std::mem::take(&mut plan.warm_prefabs);
    let (generation, cancel) = s
        .scene_prefetch
        .lock_or_recover()
        .begin_generation_with_token();
    crate::scene_prefetch::prefetch_pool().spawn(move || {
        // Keep the finish guard armed across the entire execution (finish_generation is idempotent)
        // so any panic before prefetch_discovered_batch still clears `in_flight` cleanly.
        let _guard = AsyncFinishGuard {
            state: s,
            generation,
            armed: true,
        };
        if cancel.is_cancelled() {
            return;
        }
        execute_scene_prefetch_plan(s, generation, &cancel, plan, pack_atlases);
    });
    Ok((generation, preload_guids, warm_prefabs))
}

pub(super) fn has_any_play_mode_atlases(s: &RuntimeState) -> bool {
    s.play_mode_atlases
        .as_ref()
        .is_some_and(|a| !a.paths.is_empty())
        || s.atlas_index
            .read_or_recover()
            .as_ref()
            .is_some_and(|idx| !idx.atlases.is_empty())
}

pub(super) struct CollectedPrefetchBatch {
    texture_assets: Vec<(PathBuf, PathBuf)>,
    audio_assets: Vec<(PathBuf, PathBuf)>,
    model_assets: Vec<(PathBuf, PathBuf)>,
    referenced_atlases: Vec<Guid>,
    all_guids: HashSet<Guid>,
}

/// Discovers unloaded textures, audio clips, models, and sprite atlases transitively reachable
/// from `raw_guids`. Returns `None` when fewer than two assets and no unpacked atlases need work.
pub(super) fn collect_prefetch_assets(
    s: &RuntimeState,
    raw_guids: &[String],
) -> Option<CollectedPrefetchBatch> {
    if raw_guids.is_empty() {
        return None;
    }
    let db = s.db();
    let check_atlases = has_any_play_mode_atlases(s);
    let mut yaml_roots: Vec<PathBuf> = Vec::new();
    let mut cand_textures: Vec<Guid> = Vec::new();
    let mut cand_audio: Vec<Guid> = Vec::new();
    let mut cand_models: Vec<Guid> = Vec::new();
    let mut seen_candidates: rustc_hash::FxHashSet<Guid> = rustc_hash::FxHashSet::default();
    let mut all_guids: HashSet<Guid> = if check_atlases {
        HashSet::with_capacity(raw_guids.len())
    } else {
        HashSet::new()
    };

    // Pure in-memory classification by extension: no `stat()`, no `.meta` reads, and no cloning of
    // `s.textures`/`s.loaded_audio_guids`/`s.models`.
    let mut classify_candidate = |guid: Guid, mut collect_yaml_roots: Option<&mut Vec<PathBuf>>| {
        if check_atlases {
            all_guids.insert(guid);
        }
        let Some(asset) = db.by_guid(guid) else {
            return;
        };
        if asset.is_folder {
            return;
        }
        match asset_kind(&asset.path) {
            "texture" => {
                if seen_candidates.insert(guid) {
                    cand_textures.push(guid);
                }
            }
            "audio" => {
                if seen_candidates.insert(guid) {
                    cand_audio.push(guid);
                }
            }
            "model" => {
                if seen_candidates.insert(guid) {
                    cand_models.push(guid);
                }
            }
            _ => {
                if let Some(roots) = collect_yaml_roots.as_deref_mut()
                    && crate::scene_prefetch::is_scannable_yaml_extension(&asset.file)
                {
                    roots.push(asset.file.clone());
                }
            }
        }
    };

    for raw in raw_guids {
        if let Some(guid) = Guid::parse(raw) {
            classify_candidate(guid, Some(&mut yaml_roots));
        }
    }

    if !yaml_roots.is_empty() {
        let discovered = crate::scene_prefetch::discover_referenced_guids_from_roots_cached(
            &yaml_roots,
            Some(&s.yaml_guid_cache),
            false,
            |g| db.by_guid(g).map(|a| a.file.clone()),
        );
        for guid in discovered.all {
            classify_candidate(guid, None);
        }
    }

    // Filter out already-loaded assets under a single short lock per category (no HashSet cloning),
    // and only stat / check `effective_scripted_importer` on actually unloaded texture/model/audio files.
    let mut texture_assets: Vec<(PathBuf, PathBuf)> = Vec::new();
    if !cand_textures.is_empty() {
        let unloaded: Vec<Guid> = {
            let loaded = s.textures.read_or_recover();
            cand_textures
                .into_iter()
                .filter(|g| !loaded.contains_key(g))
                .collect()
        };
        for guid in unloaded {
            if let Some(asset) = db.by_guid(guid)
                && asset.file.is_file()
                && effective_scripted_importer(s, Some(&asset.path), &asset.file).is_none()
            {
                let meta = PathBuf::from(format!("{}.meta", asset.file.display()));
                texture_assets.push((asset.file.clone(), meta));
            }
        }
    }

    let mut audio_assets: Vec<(PathBuf, PathBuf)> = Vec::new();
    if !cand_audio.is_empty() {
        let unloaded: Vec<Guid> = {
            let loaded = s.loaded_audio_guids.lock_or_recover();
            cand_audio
                .into_iter()
                .filter(|g| !loaded.contains(g))
                .collect()
        };
        for guid in unloaded {
            if let Some(asset) = db.by_guid(guid)
                && asset.file.is_file()
            {
                let meta = PathBuf::from(format!("{}.meta", asset.file.display()));
                audio_assets.push((asset.file.clone(), meta));
            }
        }
    }

    let mut model_assets: Vec<(PathBuf, PathBuf)> = Vec::new();
    if !cand_models.is_empty() {
        let unloaded: Vec<Guid> = {
            let loaded = s.models.lock_or_recover();
            cand_models
                .into_iter()
                .filter(|g| !loaded.entries.contains_key(g))
                .collect()
        };
        for guid in unloaded {
            if let Some(asset) = db.by_guid(guid)
                && asset.file.is_file()
                && effective_scripted_importer(s, Some(&asset.path), &asset.file).is_none()
            {
                let meta = PathBuf::from(format!("{}.meta", asset.file.display()));
                model_assets.push((asset.file.clone(), meta));
            }
        }
    }

    let referenced_atlases: Vec<Guid> = if check_atlases && !all_guids.is_empty() {
        with_atlas_index(s, |idx| idx.referenced_by(&all_guids))
    } else {
        Vec::new()
    };
    let has_unpacked_atlas = if referenced_atlases.is_empty() {
        false
    } else {
        let guard = s.atlases.read_or_recover();
        let cancelled = guard.as_ref().is_some_and(|set| set.cancelled.is_some());
        !cancelled
            && referenced_atlases
                .iter()
                .any(|g| !guard.as_ref().is_some_and(|set| set.is_resolved(*g)))
    };

    if texture_assets.len() + audio_assets.len() + model_assets.len() <= 1 && !has_unpacked_atlas {
        return None;
    }

    Some(CollectedPrefetchBatch {
        texture_assets,
        audio_assets,
        model_assets,
        referenced_atlases,
        all_guids,
    })
}

/// Pure-native parallel prefetch of transitively referenced textures, audio clips, and sprite
/// atlases reachable from one or more root asset GUIDs (`Resources.Load`, `Resources.LoadAll`,
/// or top-level prefab / ScriptableObject loads). Returns `0` immediately when fewer than two
/// textures/audio assets and no unpacked atlases are discovered, avoiding thread-pool overhead on
/// small or already-loaded assets.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn prefetch_assets_by_guids(s: &RuntimeState, raw_guids: &[String]) -> Result<u64> {
    let Some(batch) = collect_prefetch_assets(s, raw_guids) else {
        return Ok(0);
    };

    let (generation, cancel) = s
        .scene_prefetch
        .lock_or_recover()
        .begin_generation_with_token();
    prefetch_discovered_batch(
        s,
        generation,
        &cancel,
        None,
        &[],
        &batch.texture_assets,
        &batch.audio_assets,
        &batch.model_assets,
        &batch.referenced_atlases,
        &batch.all_guids,
        true,
    );
    Ok(generation)
}

/// Non-blocking variant of [`prefetch_assets_by_guids`] for runtime `assets-prefetch` calls:
/// returns a generation handle immediately while discovery and parallel asset pre-warming run on
/// `prefetch_pool()` concurrently with main-thread YAML decoding and `ObjectGraphBuilder`.
pub(super) fn prefetch_assets_by_guids_async(
    s: &'static RuntimeState,
    raw_guids: Vec<String>,
) -> u64 {
    if raw_guids.is_empty() {
        return 0;
    }
    let (generation, cancel) = s
        .scene_prefetch
        .lock_or_recover()
        .begin_generation_with_token();
    crate::scene_prefetch::prefetch_pool().spawn(move || {
        let mut guard = AsyncFinishGuard {
            state: s,
            generation,
            armed: true,
        };
        if cancel.is_cancelled() {
            return;
        }
        let Some(batch) = collect_prefetch_assets(s, &raw_guids) else {
            return;
        };
        if cancel.is_cancelled() {
            return;
        }
        guard.armed = false;
        prefetch_discovered_batch(
            s,
            generation,
            &cancel,
            None,
            &[],
            &batch.texture_assets,
            &batch.audio_assets,
            &batch.model_assets,
            &batch.referenced_atlases,
            &batch.all_guids,
            true,
        );
    });
    generation
}

/// Runs parallel native pre-warming for a scene or asset load batch on `prefetch_pool()`.
#[allow(clippy::too_many_arguments)]
pub(super) fn prefetch_discovered_batch(
    s: &RuntimeState,
    generation: u64,
    cancel: &crate::scene_prefetch::CancelToken,
    scene_file: Option<&Path>,
    large_yaml_files: &[PathBuf],
    texture_assets: &[(PathBuf, PathBuf)],
    audio_assets: &[(PathBuf, PathBuf)],
    model_assets: &[(PathBuf, PathBuf)],
    referenced_atlases: &[Guid],
    discovered_set: &HashSet<Guid>,
    pack_atlases: bool,
) {
    use rayon::prelude::*;
    struct FinishGuard<'a> {
        state: &'a RuntimeState,
        generation: u64,
    }
    impl Drop for FinishGuard<'_> {
        fn drop(&mut self) {
            self.state
                .scene_prefetch
                .lock_or_recover()
                .finish_generation(self.generation);
        }
    }
    let _finish_guard = FinishGuard {
        state: s,
        generation,
    };

    let tex_importer = texture_importer(s);
    let aud_importer = s.audio_importer.read_or_recover().clone();
    let gpu_bc = GPU_BC.load(std::sync::atomic::Ordering::Relaxed);

    crate::scene_prefetch::prefetch_pool().install(|| {
        rayon::scope(|scope| {
            if let Some(scene_file) = scene_file {
                scope.spawn(|_| {
                    prefetch_yaml_document(s, generation, cancel, scene_file);
                });
            }
            if !audio_assets.is_empty() {
                scope.spawn(|_| {
                    audio_assets.par_iter().for_each(|(file, meta)| {
                        prefetch_audio_clip(s, generation, cancel, &aud_importer, file, meta);
                    });
                });
            }
            if !model_assets.is_empty() {
                scope.spawn(|_| {
                    model_assets.par_iter().for_each(|(file, meta)| {
                        if cancel.is_cancelled() {
                            return;
                        }
                        let _ = s.imports.warm_disk_cache(&s.model_importer, file, meta);
                    });
                });
            }
            if !large_yaml_files.is_empty() {
                scope.spawn(|_| {
                    large_yaml_files.par_iter().for_each(|file| {
                        prefetch_yaml_document(s, generation, cancel, file);
                    });
                });
            }
            if !referenced_atlases.is_empty() {
                scope.spawn(|_| {
                    if cancel.is_cancelled() {
                        return;
                    }
                    if pack_atlases {
                        ensure_play_mode_atlases_inner(s, referenced_atlases, false);
                        if cancel.is_cancelled() {
                            return;
                        }
                    }
                    let mut atlas_page_blobs = Vec::new();
                    {
                        let atlas_guard = s.atlases.read_or_recover();
                        let loaded_blobs = s.loaded_atlas_blobs.read_or_recover();
                        if let Some(set) = atlas_guard.as_ref() {
                            let discovered_u128: HashSet<u128> =
                                discovered_set.iter().map(|g| g.0).collect();
                            let ref_set: HashSet<Guid> =
                                referenced_atlases.iter().copied().collect();
                            let mut seen_blobs = HashSet::new();
                            for (atlas_guid, atlas) in &set.atlases {
                                if !ref_set.contains(atlas_guid) {
                                    continue;
                                }
                                let whole_atlas = discovered_u128.contains(&atlas_guid.0);
                                if whole_atlas {
                                    for page in &atlas.pages {
                                        if !loaded_blobs.contains(&page.blob)
                                            && seen_blobs.insert(page.blob.clone())
                                        {
                                            atlas_page_blobs.push(page.blob.clone());
                                        }
                                        for sec in &page.secondary {
                                            if !loaded_blobs.contains(&sec.blob)
                                                && seen_blobs.insert(sec.blob.clone())
                                            {
                                                atlas_page_blobs.push(sec.blob.clone());
                                            }
                                        }
                                    }
                                } else {
                                    for sprite in &atlas.sprites {
                                        if !discovered_u128.contains(&sprite.texture) {
                                            continue;
                                        }
                                        if let Some(page) = atlas.pages.get(sprite.page as usize) {
                                            if !loaded_blobs.contains(&page.blob)
                                                && seen_blobs.insert(page.blob.clone())
                                            {
                                                atlas_page_blobs.push(page.blob.clone());
                                            }
                                            for prop in &sprite.secondary {
                                                if let Some(sec) = page
                                                    .secondary
                                                    .iter()
                                                    .find(|sec| &sec.property == prop)
                                                    && !loaded_blobs.contains(&sec.blob)
                                                    && seen_blobs.insert(sec.blob.clone())
                                                {
                                                    atlas_page_blobs.push(sec.blob.clone());
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    atlas_page_blobs.par_iter().for_each(|blob| {
                        if cancel.is_cancelled() {
                            return;
                        }
                        if s.scene_prefetch.lock_or_recover().contains_atlas_page(blob) {
                            return;
                        }
                        if let Ok(mut tex) = crate::sprite_atlases::load_page(&s.imports, blob) {
                            if texture_needs_cpu_mips(&tex, gpu_bc) {
                                let _ = tex.ensure_mips(&s.imports);
                            }
                            s.scene_prefetch.lock_or_recover().insert_atlas_page(
                                generation,
                                blob.clone(),
                                tex,
                            );
                        }
                    });
                });
            }
            if !texture_assets.is_empty() {
                scope.spawn(|_| {
                    texture_assets.par_iter().for_each(|(file, meta)| {
                        if cancel.is_cancelled() {
                            return;
                        }
                        let Ok(Some((entry_key, texture))) = s.imports.get_or_import_if_absent(
                            &tex_importer,
                            file,
                            meta,
                            false,
                            |key| s.scene_prefetch.lock_or_recover().contains_texture(key),
                        ) else {
                            return;
                        };
                        if cancel.is_cancelled() {
                            return;
                        }
                        let mut owned =
                            Arc::try_unwrap(texture).unwrap_or_else(|shared| (*shared).clone());
                        if texture_needs_cpu_mips(&owned, gpu_bc) {
                            let _ = owned.ensure_mips(&s.imports);
                        }
                        s.scene_prefetch
                            .lock_or_recover()
                            .insert_texture(generation, entry_key, owned);
                    });
                });
            }
        });
    });

    if !cancel.is_cancelled() {
        const ASSET_BATCH_SAVE_THRESHOLD: usize = 64;
        if scene_file.is_some() || s.imports.dirty_updates() >= ASSET_BATCH_SAVE_THRESHOLD {
            if let Err(e) = s.imports.save() {
                tracing::warn!("cannot save the import cache index after prefetch: {e:#}");
            }
        }
        let mut audio_meta = s.audio_meta.lock_or_recover();
        if scene_file.is_some() || audio_meta.dirty_updates() >= ASSET_BATCH_SAVE_THRESHOLD {
            if let Err(e) = audio_meta.save() {
                tracing::warn!("cannot save the audio metadata cache after prefetch: {e:#}");
            }
        }
    }
}

/// Whether `upload_imported` will require CPU mip pixel buffers (`ensure_mips`) for `texture`.
pub(super) fn texture_needs_cpu_mips(
    texture: &unbound_assets::texture::ImportedTexture,
    gpu_bc: bool,
) -> bool {
    if let Some(blocks) = &texture.blocks {
        if blocks.format.is_eac() {
            return true;
        }
        if blocks.format.is_bc()
            || blocks.format.is_astc()
            || (blocks.format.is_etc()
                && blocks.format != unbound_assets::texture::BlockFormat::Etc2Rgba1)
        {
            return false;
        }
    }
    !(gpu_bc && texture.bc7.is_some())
}
