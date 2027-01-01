//! Scene and asset prefetch. The queue, dispatch sets, cancellation boundary and handoff
//! budgets share one mutex. File reads and decodes run outside that critical section.
use super::{
    ImportedTextureInfo, IndexedAsset, ensure_extracted_asset, extracted_assets,
    prepare_imported_android_texture, read_asset_bytes, read_udoc_raw_bytes, read_umesh_docs_fast,
    resolve_document_candidate,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

/// Bounded handoff budget for prefetched Android GPU textures waiting to be consumed by
/// `unbound_android_import_texture`. Sized to cover large initial scenes while immediately
/// draining as `ReadAndBuildInto` consumes each entry and freeing on `scene-prefetch-clear`.
const ANDROID_PREFETCH_TEXTURE_MAX_BYTES: usize = 128 * 1024 * 1024;
/// Bounded handoff budget for prefetched decoded `.udoc` (`UYB2`/`UYB3`) payloads waiting to be
/// consumed by `unbound_android_load_documents`.
const ANDROID_PREFETCH_DOCS_MAX_BYTES: usize = 32 * 1024 * 1024;
/// Cap on how many `.udoc` / `.umesh` documents a single `scene-prefetch` / `assets-prefetch`
/// walks and pre-reads to keep memory and latency bounded on large packs.
const ANDROID_PREFETCH_MAX_DOCS: usize = 1024;
/// Maximum dependency hop depth walked by Android background prefetch (`Scene -> Prefab ->
/// Nested Prefab / Config ScriptableObject / .umesh -> Material -> Texture/Audio`), bounded by
/// `ANDROID_PREFETCH_MAX_DOCS`, `ANDROID_PREFETCH_DOCS_MAX_BYTES`, and
/// `ANDROID_PREFETCH_TEXTURE_MAX_BYTES`.
const ANDROID_PREFETCH_FOLLOW_DEPTH: u8 = 6;
/// Cap on how many leaf-first preload GUIDs `scene-prefetch` reports back to managed preload.
const ANDROID_PREFETCH_MAX_REPORTED_GUIDS: usize = 1024;

type AndroidPrefetchedTexture = (
    u64,
    usize,
    unbound_render::protocol::owned::Texture,
    ImportedTextureInfo,
);

#[derive(Default)]
struct AndroidPrefetchState {
    next_generation: u64,
    scene_request: u64,
    scene_generation: u64,
    queue: VecDeque<AndroidPrefetchTask>,
    cleared_through: u64,
    textures: HashMap<String, AndroidPrefetchedTexture>,
    texture_bytes: usize,
    /// Textures already imported on the main thread during an active prefetch generation (`guid ->
    /// active generation`), so background workers skip redundant decodes and avoid retaining
    /// already-loaded textures in `textures`. Cleared with the corresponding generation.
    consumed_textures: HashMap<String, u64>,
    docs: HashMap<String, (u64, Vec<u8>)>,
    doc_bytes: usize,
    /// Per-generation set of dispatched `.udoc`/`.umesh` paths so transitive prefab/material/model
    /// discovery stays bounded by `ANDROID_PREFETCH_MAX_DOCS`.
    dispatched_docs: HashMap<u64, HashSet<String>>,
    /// Per-generation set of dispatched texture/audio GUIDs so deep multi-hop graphs never enqueue
    /// or decode the same asset concurrently across worker threads.
    dispatched_assets: HashMap<u64, HashSet<String>>,
}

impl AndroidPrefetchState {
    fn advance_generation(&mut self) -> u64 {
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        self.next_generation
    }

    fn reserve_doc(&mut self, generation: u64, pack_path: &str) -> bool {
        if self.docs.contains_key(pack_path) {
            return false;
        }
        let seen = self.dispatched_docs.entry(generation).or_default();
        seen.len() < ANDROID_PREFETCH_MAX_DOCS && seen.insert(pack_path.to_owned())
    }

    fn reserve_asset(&mut self, generation: u64, guid: &str) -> bool {
        self.dispatched_assets
            .entry(generation)
            .or_default()
            .insert(guid.to_owned())
    }
}

enum AndroidPrefetchTask {
    Texture {
        generation: u64,
        asset: Arc<IndexedAsset>,
    },
    Audio {
        generation: u64,
        asset: Arc<IndexedAsset>,
    },
    Doc {
        generation: u64,
        pack_path: String,
        local_file: PathBuf,
        follow_depth: u8,
    },
    UmeshDocs {
        generation: u64,
        pack_path: String,
        local_file: PathBuf,
        follow_depth: u8,
    },
}

impl AndroidPrefetchTask {
    fn generation(&self) -> u64 {
        match self {
            Self::Texture { generation, .. }
            | Self::Audio { generation, .. }
            | Self::Doc { generation, .. }
            | Self::UmeshDocs { generation, .. } => *generation,
        }
    }
}

#[derive(Default)]
pub(super) struct Prefetch {
    state: Mutex<AndroidPrefetchState>,
    // Fast worker checks between expensive operations. Publication always rechecks under the lock.
    cancelled_through: AtomicU64,
    workers: OnceLock<()>,
    ready: Condvar,
}

pub(super) fn prefetch() -> &'static Prefetch {
    static OWNER: OnceLock<Prefetch> = OnceLock::new();
    OWNER.get_or_init(Prefetch::default)
}

struct PrefetchBatch {
    generation: u64,
    docs: Vec<AndroidPrefetchTask>,
    meshes: Vec<AndroidPrefetchTask>,
    audio: Vec<AndroidPrefetchTask>,
    textures: Vec<AndroidPrefetchTask>,
}

impl PrefetchBatch {
    fn new(generation: u64) -> Self {
        Self {
            generation,
            docs: Vec::new(),
            meshes: Vec::new(),
            audio: Vec::new(),
            textures: Vec::new(),
        }
    }

    fn is_empty(&self) -> bool {
        self.docs.is_empty()
            && self.meshes.is_empty()
            && self.audio.is_empty()
            && self.textures.is_empty()
    }

    fn push(&mut self, task: AndroidPrefetchTask) {
        debug_assert_eq!(task.generation(), self.generation);
        match task {
            AndroidPrefetchTask::Doc { .. } => self.docs.push(task),
            AndroidPrefetchTask::UmeshDocs { .. } => self.meshes.push(task),
            AndroidPrefetchTask::Audio { .. } => self.audio.push(task),
            AndroidPrefetchTask::Texture { .. } => self.textures.push(task),
        }
    }

    /// Keep discovery ahead of heavy work while prioritizing synchronous `ReadAndBuildInto`
    /// critical-path assets (meshes and textures) ahead of lazily loaded audio clips.
    fn enqueue_into(self, queue: &mut VecDeque<AndroidPrefetchTask>) {
        for doc in self.docs.into_iter().rev() {
            queue.push_front(doc);
        }
        queue.extend(self.meshes);
        queue.extend(self.textures);
        queue.extend(self.audio);
    }
}

fn is_android_texture_consumed(st: &AndroidPrefetchState, generation: u64, guid: &str) -> bool {
    st.consumed_textures
        .get(guid)
        .is_some_and(|&consumed_gen| consumed_gen >= generation)
}

impl Prefetch {
    fn next_asset_generation(&self) -> u64 {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.advance_generation()
    }

    // Reserve before looking up the path. Both lookup and decoding can race a replacement
    // scene or a full clear. A failed read must not evict the current scene's cache.
    fn load_scene_root(
        &self,
        lookup: impl FnOnce() -> Option<(String, Vec<u8>)>,
    ) -> Option<(u64, Vec<[u8; 16]>)> {
        let request = self.request_scene();
        let (pack_path, decoded) = lookup()?;
        let guids = unbound_scene::extract_uyb_guids(&decoded).unwrap_or_default();
        let generation = self.begin_scene(request)?;
        self.insert_doc(generation, pack_path, decoded);
        Some((generation, guids))
    }

    fn request_scene(&self) -> u64 {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.scene_request = st.scene_request.wrapping_add(1);
        st.scene_request
    }

    fn begin_scene(&self, request: u64) -> Option<u64> {
        let mut st = self.state.lock().ok()?;
        if request != st.scene_request {
            return None;
        }
        // Asset preloads and the first scene intentionally overlap. Supersede the prior
        // scene, leaving newer independent asset batches live until their own clear.
        let previous = st.scene_generation;
        if previous > st.cleared_through {
            self.clear_locked(&mut st, previous);
        }
        st.scene_generation = st.advance_generation();
        Some(st.scene_generation)
    }

    #[inline]
    fn cancelled(&self, generation: u64) -> bool {
        self.cancelled_through.load(Ordering::Acquire) >= generation
    }

    pub(super) fn clear(&self, generation: u64) -> usize {
        let Ok(mut st) = self.state.lock() else {
            return 0;
        };
        self.clear_locked(&mut st, generation)
    }

    fn clear_locked(&self, st: &mut AndroidPrefetchState, generation: u64) -> usize {
        let mut freed = 0usize;
        if generation == 0 {
            st.scene_request = st.scene_request.wrapping_add(1);
            st.cleared_through = st.next_generation;
            self.cancelled_through
                .store(st.cleared_through, Ordering::Release);
            freed = freed
                .saturating_add(st.texture_bytes)
                .saturating_add(st.doc_bytes);
            st.textures.clear();
            st.textures.shrink_to_fit();
            st.texture_bytes = 0;
            st.consumed_textures.clear();
            st.docs.clear();
            st.docs.shrink_to_fit();
            st.doc_bytes = 0;
            st.dispatched_docs.clear();
            st.dispatched_assets.clear();
            st.queue.clear();
            return freed;
        }
        if generation <= st.cleared_through {
            return 0;
        }
        st.cleared_through = generation;
        self.cancelled_through.store(generation, Ordering::Release);
        st.dispatched_docs.retain(|&g, _| g > generation);
        st.dispatched_assets.retain(|&g, _| g > generation);
        st.consumed_textures.retain(|_, g| *g > generation);
        st.textures.retain(|_, (g, byte_len, _, _)| {
            if *g <= generation {
                freed = freed.saturating_add(*byte_len);
                false
            } else {
                true
            }
        });
        st.texture_bytes = st.textures.values().map(|(_, len, _, _)| *len).sum();
        st.docs.retain(|_, (g, bytes)| {
            if *g <= generation {
                freed = freed.saturating_add(bytes.len());
                false
            } else {
                true
            }
        });
        st.doc_bytes = st.docs.values().map(|(_, bytes)| bytes.len()).sum();
        st.queue.retain(|task| task.generation() > generation);
        freed
    }

    fn enqueue(
        &self,
        batch: PrefetchBatch,
        paths: HashSet<String>,
        assets: HashSet<String>,
    ) -> bool {
        let Ok(mut st) = self.state.lock() else {
            return false;
        };
        // A scene switch can race both root discovery and follow-up work after a decode.
        if batch.generation <= st.cleared_through {
            return false;
        }
        if !paths.is_empty() {
            st.dispatched_docs
                .entry(batch.generation)
                .or_default()
                .extend(paths);
        }
        if !assets.is_empty() {
            st.dispatched_assets
                .entry(batch.generation)
                .or_default()
                .extend(assets);
        }
        batch.enqueue_into(&mut st.queue);
        self.ready.notify_all();
        true
    }

    fn submit(
        &'static self,
        batch: PrefetchBatch,
        paths: HashSet<String>,
        assets: HashSet<String>,
    ) -> bool {
        if batch.is_empty() {
            return !self.cancelled(batch.generation);
        }
        self.workers.get_or_init(|| {
            let count = std::thread::available_parallelism()
                .map(|n| n.get().saturating_sub(2))
                .unwrap_or(4)
                .clamp(2, 6);
            for wi in 0..count {
                let _ = std::thread::Builder::new()
                    .name(format!("unbound-aprefetch-{wi}"))
                    .spawn(move || self.worker_loop());
            }
        });
        self.enqueue(batch, paths, assets)
    }

    fn next_task(&self) -> AndroidPrefetchTask {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(task) = st.queue.pop_front() {
                return task;
            }
            st = self.ready.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn worker_loop(&'static self) {
        loop {
            let task = self.next_task();
            match task {
                AndroidPrefetchTask::Texture { generation, asset } => {
                    if self.cancelled(generation) {
                        continue;
                    }
                    if let Ok(st) = self.state.lock() {
                        if st.cleared_through >= generation
                            || st.texture_bytes >= ANDROID_PREFETCH_TEXTURE_MAX_BYTES
                            || st.textures.contains_key(&asset.guid)
                            || is_android_texture_consumed(&st, generation, &asset.guid)
                        {
                            continue;
                        }
                    }
                    let Some(file_bytes) = read_asset_bytes(&asset.pack_path, &asset.local_file)
                    else {
                        continue;
                    };
                    if self.cancelled(generation) {
                        continue;
                    }
                    let Some((gpu_texture, info)) =
                        prepare_imported_android_texture(&asset, file_bytes)
                    else {
                        continue;
                    };
                    if self.cancelled(generation) {
                        continue;
                    }
                    self.insert_texture(generation, asset.guid.clone(), gpu_texture, info);
                }
                AndroidPrefetchTask::Audio { generation, asset } => {
                    if self.cancelled(generation) {
                        continue;
                    }
                    let _ = ensure_extracted_asset(&asset.pack_path, &asset.local_file);
                    if self.cancelled(generation) {
                        continue;
                    }
                    unbound_mobile_runtime::audio::prefetch_project_clip_by_guid(&asset.guid);
                }
                AndroidPrefetchTask::Doc {
                    generation,
                    pack_path,
                    local_file,
                    follow_depth,
                } => {
                    if self.cancelled(generation) {
                        continue;
                    }
                    let already_cached = self
                        .state
                        .lock()
                        .ok()
                        .is_some_and(|st| st.docs.contains_key(&pack_path));
                    if already_cached {
                        continue;
                    }
                    let Some(Ok(decoded)) = read_udoc_raw_bytes(&pack_path, &local_file) else {
                        continue;
                    };
                    self.finish_doc(generation, pack_path, follow_depth, decoded);
                }
                AndroidPrefetchTask::UmeshDocs {
                    generation,
                    pack_path,
                    local_file,
                    follow_depth,
                } => {
                    if self.cancelled(generation) {
                        continue;
                    }
                    let skip = self.state.lock().ok().is_some_and(|st| {
                        st.cleared_through >= generation
                            || st.doc_bytes >= ANDROID_PREFETCH_DOCS_MAX_BYTES
                            || st.docs.contains_key(&pack_path)
                    });
                    if skip {
                        continue;
                    }
                    let Ok(decoded) = read_umesh_docs_fast(&pack_path, &local_file) else {
                        continue;
                    };
                    self.finish_doc(generation, pack_path, follow_depth, decoded);
                }
            }
        }
    }

    fn finish_doc(
        &'static self,
        generation: u64,
        pack_path: String,
        follow_depth: u8,
        decoded: Vec<u8>,
    ) {
        if self.cancelled(generation) {
            return;
        }
        if follow_depth > 0
            && let Ok(guids) = unbound_scene::extract_uyb_guids(&decoded)
        {
            let follow_tasks =
                self.collect_follow_tasks(generation, &guids, follow_depth.saturating_sub(1));
            self.submit(follow_tasks, HashSet::new(), HashSet::new());
        }
        self.insert_doc(generation, pack_path, decoded);
    }

    fn collect_follow_tasks(
        &self,
        generation: u64,
        guids: &[[u8; 16]],
        next_follow_depth: u8,
    ) -> PrefetchBatch {
        let mut batch = PrefetchBatch::new(generation);
        if guids.is_empty() || self.cancelled(generation) {
            return batch;
        }
        let mut candidate_hex: Vec<String> = guids
            .iter()
            .map(unbound_scene::format_guid16_lower)
            .collect();
        candidate_hex.sort();
        candidate_hex.dedup();

        let Ok(table) = extracted_assets().lock() else {
            return batch;
        };
        let mut st = self.state.lock().ok();
        if st.as_ref().is_some_and(|s| s.cleared_through >= generation) {
            return batch;
        }
        for hex in candidate_hex {
            let Some(asset) = table.by_guid.get(&hex) else {
                continue;
            };
            if asset.kind.eq_ignore_ascii_case("texture") {
                if st.as_mut().is_none_or(|s| {
                    s.textures.contains_key(&asset.guid)
                        || is_android_texture_consumed(s, generation, &asset.guid)
                        || !s.reserve_asset(generation, &asset.guid)
                }) {
                    continue;
                }
                batch.push(AndroidPrefetchTask::Texture {
                    generation,
                    asset: Arc::clone(asset),
                });
            } else if asset.kind.eq_ignore_ascii_case("audio") {
                if st
                    .as_mut()
                    .is_some_and(|s| s.reserve_asset(generation, &asset.guid))
                {
                    batch.push(AndroidPrefetchTask::Audio {
                        generation,
                        asset: Arc::clone(asset),
                    });
                }
            } else if asset
                .local_file
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("udoc"))
            {
                if st
                    .as_mut()
                    .is_some_and(|s| s.reserve_doc(generation, &asset.pack_path))
                {
                    batch.push(AndroidPrefetchTask::Doc {
                        generation,
                        pack_path: asset.pack_path.clone(),
                        local_file: asset.local_file.clone(),
                        follow_depth: next_follow_depth,
                    });
                }
            } else if asset
                .local_file
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("umesh"))
            {
                if st
                    .as_mut()
                    .is_some_and(|s| s.reserve_doc(generation, &asset.pack_path))
                {
                    batch.push(AndroidPrefetchTask::UmeshDocs {
                        generation,
                        pack_path: asset.pack_path.clone(),
                        local_file: asset.local_file.clone(),
                        follow_depth: next_follow_depth,
                    });
                }
            }
        }
        batch
    }

    pub(super) fn mark_texture_consumed(&self, guid: &str) {
        if let Ok(mut st) = self.state.lock() {
            let active_gen = st.next_generation;
            if active_gen > st.cleared_through {
                st.consumed_textures.insert(guid.to_string(), active_gen);
            }
        }
    }

    fn insert_texture(
        &self,
        generation: u64,
        guid: String,
        gpu_texture: unbound_render::protocol::owned::Texture,
        info: ImportedTextureInfo,
    ) {
        let byte_len = gpu_texture.data.len();
        if byte_len > ANDROID_PREFETCH_TEXTURE_MAX_BYTES {
            return;
        }
        let Ok(mut st) = self.state.lock() else {
            return;
        };
        if st.cleared_through >= generation
            || st
                .textures
                .get(&guid)
                .is_some_and(|(g, ..)| *g > generation)
            || is_android_texture_consumed(&st, generation, &guid)
            || st.texture_bytes.saturating_add(byte_len) > ANDROID_PREFETCH_TEXTURE_MAX_BYTES
        {
            return;
        }
        if let Some((_, old_len, _, _)) = st
            .textures
            .insert(guid, (generation, byte_len, gpu_texture, info))
        {
            st.texture_bytes = st.texture_bytes.saturating_sub(old_len);
        }
        st.texture_bytes = st.texture_bytes.saturating_add(byte_len);
    }

    pub(super) fn take_texture(
        &self,
        guid: &str,
    ) -> Option<(
        unbound_render::protocol::owned::Texture,
        ImportedTextureInfo,
    )> {
        let mut st = self.state.lock().ok()?;
        let (_, byte_len, tex, info) = st.textures.remove(guid)?;
        st.texture_bytes = st.texture_bytes.saturating_sub(byte_len);
        Some((tex, info))
    }

    fn insert_doc(&self, generation: u64, pack_path: String, decoded: Vec<u8>) {
        let byte_len = decoded.len();
        if byte_len > ANDROID_PREFETCH_DOCS_MAX_BYTES {
            return;
        }
        let Ok(mut st) = self.state.lock() else {
            return;
        };
        if st.cleared_through >= generation
            || st
                .docs
                .get(&pack_path)
                .is_some_and(|(g, _)| *g > generation)
            || st.doc_bytes.saturating_add(byte_len) > ANDROID_PREFETCH_DOCS_MAX_BYTES
        {
            return;
        }
        if let Some((_, old)) = st.docs.insert(pack_path, (generation, decoded)) {
            st.doc_bytes = st.doc_bytes.saturating_sub(old.len());
        }
        st.doc_bytes = st.doc_bytes.saturating_add(byte_len);
    }

    pub(super) fn take_doc(&self, pack_path: &str) -> Option<Vec<u8>> {
        let mut st = self.state.lock().ok()?;
        let (_, decoded) = st.docs.remove(pack_path)?;
        st.doc_bytes = st.doc_bytes.saturating_sub(decoded.len());
        Some(decoded)
    }
}

pub(super) fn handle_android_scene_prefetch(req_str: &str) -> anyhow::Result<String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Request {
        key: String,
        #[serde(default)]
        #[allow(dead_code)]
        pack_atlases: bool,
    }
    let req: Request = serde_json::from_str(req_str)?;
    const SKIPPED: &str = r#"{"generation":0,"guids":[],"warmPrefabs":[]}"#;
    let Some((generation, raw_guids)) = prefetch().load_scene_root(|| {
        let (pack_path, local_file) = resolve_document_candidate(&req.key)?;
        if !local_file
            .extension()?
            .to_str()?
            .eq_ignore_ascii_case("udoc")
        {
            return None;
        }
        let decoded = read_udoc_raw_bytes(&pack_path, &local_file)?.ok()?;
        Some((pack_path, decoded))
    }) else {
        return Ok(SKIPPED.to_owned());
    };

    let mut batch = PrefetchBatch::new(generation);
    let mut tex_guids: Vec<String> = Vec::new();
    let mut other_guids: Vec<String> = Vec::new();
    let mut seen_doc_paths: HashSet<String> = HashSet::new();
    let mut seen_asset_guids: HashSet<String> = HashSet::new();
    if let Ok(table) = extracted_assets().lock() {
        for raw in &raw_guids {
            let hex = unbound_scene::format_guid16_lower(raw);
            let Some(asset) = table.by_guid.get(&hex) else {
                continue;
            };
            if asset.kind.eq_ignore_ascii_case("texture") {
                if seen_asset_guids.insert(asset.guid.clone()) {
                    tex_guids.push(hex);
                    batch.push(AndroidPrefetchTask::Texture {
                        generation,
                        asset: Arc::clone(asset),
                    });
                }
            } else if asset.kind.eq_ignore_ascii_case("audio") {
                if seen_asset_guids.insert(asset.guid.clone()) {
                    batch.push(AndroidPrefetchTask::Audio {
                        generation,
                        asset: Arc::clone(asset),
                    });
                }
            } else if asset
                .local_file
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("udoc"))
            {
                other_guids.push(hex);
                if seen_doc_paths.len() < ANDROID_PREFETCH_MAX_DOCS
                    && seen_doc_paths.insert(asset.pack_path.clone())
                {
                    batch.push(AndroidPrefetchTask::Doc {
                        generation,
                        pack_path: asset.pack_path.clone(),
                        local_file: asset.local_file.clone(),
                        follow_depth: ANDROID_PREFETCH_FOLLOW_DEPTH,
                    });
                }
            } else if asset
                .local_file
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("umesh"))
            {
                if seen_doc_paths.len() < ANDROID_PREFETCH_MAX_DOCS
                    && seen_doc_paths.insert(asset.pack_path.clone())
                {
                    batch.push(AndroidPrefetchTask::UmeshDocs {
                        generation,
                        pack_path: asset.pack_path.clone(),
                        local_file: asset.local_file.clone(),
                        follow_depth: ANDROID_PREFETCH_FOLLOW_DEPTH,
                    });
                }
            }
        }
    }

    // Leaf-first ordering: textures first so materials/prefabs find them already loaded.
    let mut reported: Vec<String> = Vec::with_capacity(
        (tex_guids.len() + other_guids.len()).min(ANDROID_PREFETCH_MAX_REPORTED_GUIDS),
    );
    for g in tex_guids.into_iter().chain(other_guids) {
        if reported.len() >= ANDROID_PREFETCH_MAX_REPORTED_GUIDS {
            break;
        }
        reported.push(g);
    }

    // Reverse worker texture order relative to `reported` so background workers decode from the
    // tail while managed `stepPreload` imports from the head, avoiding simultaneous duplicate
    // decode collisions on the first textures.
    batch.textures.reverse();

    if !prefetch().submit(batch, seen_doc_paths, seen_asset_guids) {
        return Ok(SKIPPED.to_owned());
    }

    Ok(serde_json::json!({
        "generation": generation,
        "guids": reported,
        "warmPrefabs": Vec::<String>::new(),
    })
    .to_string())
}

pub(super) fn handle_android_assets_prefetch(req_str: &str) -> anyhow::Result<String> {
    #[derive(serde::Deserialize)]
    struct Request {
        guids: Vec<String>,
    }
    let req: Request = serde_json::from_str(req_str)?;
    if req.guids.is_empty() {
        return Ok(r#"{"generation":0}"#.to_string());
    }
    let generation = prefetch().next_asset_generation();
    let mut batch = PrefetchBatch::new(generation);
    let mut seen: HashSet<String> = HashSet::with_capacity(req.guids.len());
    let mut seen_doc_paths: HashSet<String> = HashSet::new();
    let mut seen_asset_guids: HashSet<String> = HashSet::new();
    if let Ok(table) = extracted_assets().lock() {
        for guid in &req.guids {
            let lower = guid.to_ascii_lowercase();
            if !seen.insert(lower.clone()) {
                continue;
            }
            let Some(asset) = table.by_guid.get(&lower) else {
                continue;
            };
            if asset.kind.eq_ignore_ascii_case("texture") {
                if seen_asset_guids.insert(asset.guid.clone()) {
                    batch.push(AndroidPrefetchTask::Texture {
                        generation,
                        asset: Arc::clone(asset),
                    });
                }
            } else if asset.kind.eq_ignore_ascii_case("audio") {
                if seen_asset_guids.insert(asset.guid.clone()) {
                    batch.push(AndroidPrefetchTask::Audio {
                        generation,
                        asset: Arc::clone(asset),
                    });
                }
            } else if seen_doc_paths.len() < ANDROID_PREFETCH_MAX_DOCS
                && asset
                    .local_file
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("udoc"))
                && seen_doc_paths.insert(asset.pack_path.clone())
            {
                batch.push(AndroidPrefetchTask::Doc {
                    generation,
                    pack_path: asset.pack_path.clone(),
                    local_file: asset.local_file.clone(),
                    follow_depth: ANDROID_PREFETCH_FOLLOW_DEPTH,
                });
            } else if seen_doc_paths.len() < ANDROID_PREFETCH_MAX_DOCS
                && asset
                    .local_file
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("umesh"))
                && seen_doc_paths.insert(asset.pack_path.clone())
            {
                batch.push(AndroidPrefetchTask::UmeshDocs {
                    generation,
                    pack_path: asset.pack_path.clone(),
                    local_file: asset.local_file.clone(),
                    follow_depth: ANDROID_PREFETCH_FOLLOW_DEPTH,
                });
            }
        }
    }
    if batch.is_empty() || !prefetch().submit(batch, seen_doc_paths, seen_asset_guids) {
        return Ok(r#"{"generation":0}"#.to_string());
    }
    Ok(serde_json::json!({ "generation": generation }).to_string())
}

pub(super) fn handle_android_scene_prefetch_clear(req_str: &str) -> anyhow::Result<String> {
    #[derive(serde::Deserialize)]
    struct Request {
        #[serde(default)]
        generation: u64,
    }
    let req: Request = if req_str.trim().is_empty() {
        Request { generation: 0 }
    } else {
        serde_json::from_str(req_str)?
    };
    let _ = prefetch().clear(req.generation);
    Ok("true".to_string())
}

#[cfg(test)]
mod tests;
