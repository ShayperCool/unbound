use super::*;

/// Byte budget for the in-memory `ImportedModel` LRU cache. Large 3D scenes can import
/// hundreds of megabytes of model geometry; bounding the cache and evicting models once their
/// meshes are uploaded or idle keeps steady-state and peak native RAM low while keeping
/// back-to-back queries for the same model hot. Evicted entries transparently reload from the
/// on-disk LZ4 `AssetCache`.
pub(super) const MODEL_CACHE_MAX_BYTES: usize = 32 * 1024 * 1024;
/// Idle duration after which unreferenced cached models are evicted from RAM.
pub(super) const MODEL_CACHE_IDLE_SECS: u64 = 2;

pub(super) struct CachedModel {
    model: Arc<unbound_assets::ImportedModel>,
    bytes: usize,
    last_used: u64,
    last_used_at: Instant,
    /// Mesh indices already uploaded via `upload-model-mesh`. Once every mesh in the model has
    /// been uploaded to the GPU, the entry is evicted immediately.
    uploaded_meshes: HashSet<usize>,
}

pub(crate) struct ModelCache {
    pub(super) entries: HashMap<Guid, CachedModel>,
    total_bytes: usize,
    clock: u64,
    max_bytes: usize,
    /// Models whose import warnings have already been logged in this session, so reloading an
    /// evicted model from disk never emits duplicate log lines.
    warned: HashSet<Guid>,
}

impl ModelCache {
    pub(crate) fn new(max_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            total_bytes: 0,
            clock: 0,
            max_bytes,
            warned: HashSet::new(),
        }
    }

    pub(crate) fn get(&mut self, guid: Guid) -> Option<Arc<unbound_assets::ImportedModel>> {
        let entry = self.entries.get_mut(&guid)?;
        self.clock += 1;
        entry.last_used = self.clock;
        entry.last_used_at = Instant::now();
        Some(entry.model.clone())
    }

    pub(crate) fn insert(&mut self, guid: Guid, model: Arc<unbound_assets::ImportedModel>) {
        let bytes = estimate_model_bytes(&model);
        if let Some(old) = self.entries.remove(&guid) {
            self.total_bytes = self.total_bytes.saturating_sub(old.bytes);
        }
        self.clock += 1;
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        self.entries.insert(
            guid,
            CachedModel {
                model,
                bytes,
                last_used: self.clock,
                last_used_at: Instant::now(),
                uploaded_meshes: HashSet::new(),
            },
        );
        self.evict_over_budget(Some(guid));
    }

    fn evict_over_budget(&mut self, keep: Option<Guid>) {
        while self.total_bytes > self.max_bytes {
            let victim = self
                .entries
                .iter()
                .filter(|(g, _)| Some(**g) != keep)
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(g, _)| *g);
            let Some(victim) = victim else {
                break;
            };
            if let Some(removed) = self.entries.remove(&victim) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
            }
        }
    }

    pub(super) fn mark_mesh_uploaded(&mut self, guid: Guid, index: usize) -> bool {
        let should_evict = if let Some(entry) = self.entries.get_mut(&guid) {
            entry.last_used_at = Instant::now();
            if index < entry.model.meshes.len() {
                entry.uploaded_meshes.insert(index);
            }
            !entry.model.meshes.is_empty()
                && entry.uploaded_meshes.len() >= entry.model.meshes.len()
        } else {
            false
        };
        if should_evict && let Some(removed) = self.entries.remove(&guid) {
            self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
            return true;
        }
        false
    }

    pub(super) fn invalidate(&mut self, guid: Guid) {
        if let Some(removed) = self.entries.remove(&guid) {
            self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
        }
        self.warned.remove(&guid);
    }

    pub(super) fn mark_warned(&mut self, guid: Guid) -> bool {
        self.warned.insert(guid)
    }

    pub(super) fn trim_if_idle(&mut self, idle_after: Duration) -> usize {
        if self.entries.is_empty() {
            return 0;
        }
        let now = Instant::now();
        let before = self.total_bytes;
        self.entries.retain(|_, entry| {
            let keep = now.saturating_duration_since(entry.last_used_at) < idle_after;
            if !keep {
                self.total_bytes = self.total_bytes.saturating_sub(entry.bytes);
            }
            keep
        });
        before.saturating_sub(self.total_bytes)
    }

    pub(super) fn stats(&self) -> (usize, usize) {
        (self.entries.len(), self.total_bytes)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

pub(super) fn estimate_model_bytes(model: &unbound_assets::ImportedModel) -> usize {
    use std::mem::size_of;
    let mut bytes = size_of::<unbound_assets::ImportedModel>()
        + model.name.capacity()
        + model.nodes.capacity() * size_of::<unbound_assets::model::ModelNode>()
        + model.file_order.capacity() * size_of::<u32>()
        + model.meshes.capacity() * size_of::<unbound_assets::model::ModelMesh>()
        + model.materials.capacity() * size_of::<unbound_assets::model::ModelMaterial>()
        + model.clips.capacity() * size_of::<unbound_assets::model::ModelClip>();
    for mesh in &model.meshes {
        bytes += mesh.name.capacity()
            + mesh.positions.capacity() * size_of::<[f32; 3]>()
            + mesh.normals.capacity() * size_of::<[f32; 3]>()
            + mesh.tangents.capacity() * size_of::<[f32; 4]>()
            + mesh.colors.capacity() * size_of::<[f32; 4]>()
            + mesh.bone_weights.capacity() * size_of::<unbound_assets::model::BoneWeight>()
            + mesh.bind_poses.capacity() * size_of::<[f32; 16]>();
        for uv in &mesh.uvs {
            bytes += uv.capacity() * size_of::<[f32; 2]>();
        }
        for sub in &mesh.submeshes {
            bytes += sub.capacity() * size_of::<u32>();
        }
        for bs in &mesh.blend_shapes {
            bytes += bs.name.capacity()
                + bs.frames.capacity() * size_of::<unbound_assets::model::ModelBlendFrame>();
            for frame in &bs.frames {
                bytes += (frame.vertices.capacity()
                    + frame.normals.capacity()
                    + frame.tangents.capacity())
                    * size_of::<[f32; 3]>();
            }
        }
    }
    for clip in &model.clips {
        bytes += clip.name.capacity();
        for nc in &clip.curves {
            bytes += nc.path.capacity()
                + nc.positions.capacity() * size_of::<(f32, [f32; 3])>()
                + nc.rotations.capacity() * size_of::<(f32, [f32; 4])>()
                + nc.scales.capacity() * size_of::<(f32, [f32; 3])>()
                + nc.position_slopes.capacity() * size_of::<([f32; 3], [f32; 3])>()
                + nc.rotation_slopes.capacity() * size_of::<([f32; 4], [f32; 4])>()
                + nc.scale_slopes.capacity() * size_of::<([f32; 3], [f32; 3])>();
        }
        for fc in &clip.floats {
            bytes += fc.path.capacity()
                + fc.attribute.capacity()
                + fc.keys.capacity() * size_of::<(f32, [f32; 1])>();
        }
    }
    bytes
}

/// Evicts idle cached `ImportedModel` entries when no model has been accessed recently.
/// Fast-paths with a single acquire atomic load when the cache is already empty.
pub(crate) fn maybe_trim_idle_models() {
    let Some(s) = STATE.get() else {
        return;
    };
    if !s.models_non_empty.load(Ordering::Acquire) {
        return;
    }
    if let Ok(mut cache) = s.models.try_lock() {
        cache.trim_if_idle(Duration::from_secs(MODEL_CACHE_IDLE_SECS));
        if cache.is_empty() {
            s.models_non_empty.store(false, Ordering::Release);
        }
    }
}

pub(super) const AUDIO_META_CACHE_VERSION: u32 = 1;
pub(super) const AUDIO_META_CACHE_FILE: &str = "audio-meta-v1.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct CachedAudioMeta {
    frames: i32,
    channels: i32,
    frequency: i32,
    load_type: i32,
    preload: i32,
    load_in_background: i32,
    ambisonic: i32,
    compression_format: i32,
    is_tracker: i32,
}

impl From<crate::audio::protocol::AudioClipInfo> for CachedAudioMeta {
    fn from(v: crate::audio::protocol::AudioClipInfo) -> Self {
        Self {
            frames: v.frames,
            channels: v.channels,
            frequency: v.frequency,
            load_type: v.load_type,
            preload: v.preload,
            load_in_background: v.load_in_background,
            ambisonic: v.ambisonic,
            compression_format: v.compression_format,
            is_tracker: v.is_tracker,
        }
    }
}

impl From<CachedAudioMeta> for crate::audio::protocol::AudioClipInfo {
    fn from(v: CachedAudioMeta) -> Self {
        Self {
            frames: v.frames,
            channels: v.channels,
            frequency: v.frequency,
            load_type: v.load_type,
            preload: v.preload,
            load_in_background: v.load_in_background,
            ambisonic: v.ambisonic,
            compression_format: v.compression_format,
            is_tracker: v.is_tracker,
        }
    }
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(super) struct AudioMetaIndex {
    version: u32,
    entries: HashMap<String, CachedAudioMeta>,
}

pub(crate) struct AudioMetaCache {
    path: PathBuf,
    entries: HashMap<String, CachedAudioMeta>,
    dirty: bool,
    dirty_updates: usize,
}

impl AudioMetaCache {
    pub(crate) fn empty() -> Self {
        Self {
            path: PathBuf::new(),
            entries: HashMap::new(),
            dirty: false,
            dirty_updates: 0,
        }
    }

    pub(crate) fn load(imports_dir: &Path) -> Self {
        let path = imports_dir.join(AUDIO_META_CACHE_FILE);
        let entries = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<AudioMetaIndex>(&bytes).ok())
            .filter(|idx| idx.version == AUDIO_META_CACHE_VERSION)
            .map(|idx| idx.entries)
            .unwrap_or_default();
        Self {
            path,
            entries,
            dirty: false,
            dirty_updates: 0,
        }
    }

    pub(crate) fn get(&self, key: &str) -> Option<crate::audio::protocol::AudioClipInfo> {
        self.entries.get(key).copied().map(Into::into)
    }

    pub(crate) fn contains(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    pub(crate) fn dirty_updates(&self) -> usize {
        self.dirty_updates
    }

    pub(crate) fn insert(&mut self, key: String, info: crate::audio::protocol::AudioClipInfo) {
        let meta = CachedAudioMeta::from(info);
        if self.entries.get(&key) != Some(&meta) {
            self.entries.insert(key, meta);
            self.dirty = true;
            self.dirty_updates += 1;
        }
    }

    pub(crate) fn save(&mut self) -> Result<()> {
        static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);
        static AUDIO_META_SAVE_LOCK: Mutex<()> = Mutex::new(());
        if !self.dirty {
            return Ok(());
        }
        let _save_guard = AUDIO_META_SAVE_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut entries = std::fs::read(&self.path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<AudioMetaIndex>(&bytes).ok())
            .filter(|idx| idx.version == AUDIO_META_CACHE_VERSION)
            .map(|idx| idx.entries)
            .unwrap_or_default();
        entries.extend(self.entries.iter().map(|(k, v)| (k.clone(), *v)));
        let index = AudioMetaIndex {
            version: AUDIO_META_CACHE_VERSION,
            entries,
        };
        let bytes = serde_json::to_vec(&index)?;
        let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = self
            .path
            .with_extension(format!("json.tmp.{}.{seq}", std::process::id()));
        if let Err(err) =
            std::fs::write(&tmp, &bytes).and_then(|()| std::fs::rename(&tmp, &self.path))
        {
            let _ = std::fs::remove_file(&tmp);
            return Err(err.into());
        }
        self.dirty = false;
        self.dirty_updates = 0;
        Ok(())
    }
}

pub(crate) fn audio_clip_info_from_imported(
    imported: &unbound_assets::ImportedAudio,
) -> crate::audio::protocol::AudioClipInfo {
    use unbound_assets::audio::LoadType;
    let settings = &imported.settings;
    crate::audio::protocol::AudioClipInfo {
        frames: imported.frames() as i32,
        channels: imported.channels as i32,
        frequency: imported.sample_rate as i32,
        load_type: match settings.sample.load_type {
            LoadType::DecompressOnLoad => 0,
            LoadType::CompressedInMemory => 1,
            LoadType::Streaming => 2,
        },
        preload: settings.sample.preload_audio_data as i32,
        load_in_background: settings.load_in_background as i32,
        ambisonic: settings.ambisonic as i32,
        compression_format: settings.sample.compression_format,
        is_tracker: imported.is_tracker as i32,
    }
}

/// A model asset, imported through the import cache and held in a bounded in-memory LRU cache.
pub(super) fn imported_model(guid: Guid) -> Result<Arc<unbound_assets::ImportedModel>> {
    let s = state();
    if let Some(model) = s.models.lock_or_recover().get(guid) {
        return Ok(model);
    }
    let db = s.db();
    let asset = db.by_guid(guid).context("no such asset")?;
    let meta = PathBuf::from(format!("{}.meta", asset.file.display()));
    let model = s
        .imports
        .get_or_import(&s.model_importer, &asset.file, &meta)?;
    let should_warn = s.models.lock_or_recover().mark_warned(guid);
    if should_warn {
        for warning in &model.warnings {
            tracing::warn!("{}: {warning}", asset.path);
        }
        // A model whose .meta names no importer: the Editor imports it with the model importer's
        // oldest settings, a legacy import that also writes its materials into a Materials folder
        // (tests/projects/guidonlymetas open.files, model.*), which Unbound does not do.
        if s.new_meta_measured
            && std::fs::read_to_string(&meta)
                .ok()
                .and_then(|text| unbound_yaml::parse_meta_value(&text).ok())
                .is_some_and(|value| unbound_assets::new_meta::names_no_importer(&value))
        {
            tracing::warn!(
                "{}: its .meta holds its GUID alone; the Editor imports such a model with its oldest settings (a legacy import that writes its materials into a Materials folder, a Legacy animation), which Unbound does not support: it imports the model with a new model's settings",
                asset.path
            );
        }
    }
    {
        let mut cache = s.models.lock_or_recover();
        cache.insert(guid, model.clone());
        s.models_non_empty.store(true, Ordering::Release);
    }
    Ok(model)
}

/// The `model-mesh` answer: a model mesh's geometry ([`crate::models::mesh_json`], unchanged) plus
/// `readable`, the model's Read/Write Enabled import setting. Unity 6000.0 `Mesh.isReadable`: "You
/// can set this value using the Read/Write Enabled checkbox when importing a model to Unity."
/// The flag comes from the imported model's settings, which the import cache keys by the meta's
/// content hash; the managed Mesh adopts it after it has filled the geometry.
pub(super) fn model_mesh_json(
    model: &unbound_assets::ImportedModel,
    index: usize,
) -> Result<serde_json::Value> {
    let mesh = model.meshes.get(index).context("no such mesh")?;
    let mut answer = crate::models::mesh_json(mesh);
    answer["readable"] = serde_json::Value::Bool(model.settings.is_readable);
    Ok(answer)
}

/// Reads the main `MonoBehaviour`'s `m_Script` `(guid, fileID)` from a YAML asset file via
/// [`unbound_assets::meta::peek_main_object`], returning `None` on binary, non-MonoBehaviour,
/// missing-script, or malformed files.
pub(super) fn read_asset_script_ref(file: &Path) -> Option<(String, i64)> {
    match unbound_assets::meta::peek_main_object(file) {
        unbound_assets::meta::MainObjectPeek::Found(h)
            if h.class_id == 114 && h.script_file_id != 0 =>
        {
            h.script_guid
                .filter(|g| !g.is_empty())
                .map(|g| (g, h.script_file_id))
        }
        _ => None,
    }
}

/// The documents of a model's prefab.
pub(crate) fn model_documents_for_guid(guid: Guid) -> Result<Vec<unbound_yaml::Document>> {
    model_documents(guid)
}

/// Self-contained documents of a model's prefab for AssetBundle serialization (serialized `Mesh`
/// vertex streams written into `res_s_buf` and eager `AnimationClip` curves). When `needed_ids`
/// is `Some`, only model sub-assets whose `file_id` is in `needed_ids` are materialized into
/// `res_s_buf` or expanded into curve arrays so unreferenced meshes cannot leave orphaned bytes
/// in `.resS`.
pub(crate) fn model_documents_for_bundle(
    guid: Guid,
    res_s_internal: &str,
    res_s_buf: &mut Vec<u8>,
    needed_ids: Option<&std::collections::HashSet<i64>>,
) -> Result<Vec<unbound_yaml::Document>> {
    let model = imported_model(guid)?;
    let s = state();
    let db = s.db();
    let path = db.by_guid(guid).map_or("", |a| a.path.as_str());
    Ok(crate::models::documents_for_bundle(
        guid,
        path,
        &model,
        &db,
        res_s_internal,
        res_s_buf,
        needed_ids,
    ))
}

pub(super) fn model_documents(guid: Guid) -> Result<Vec<unbound_yaml::Document>> {
    let model = imported_model(guid)?;
    let s = state();
    let db = s.db();
    let path = db.by_guid(guid).map_or("", |a| a.path.as_str());
    Ok(crate::models::documents_for_runtime(
        guid, path, &model, &db,
    ))
}
