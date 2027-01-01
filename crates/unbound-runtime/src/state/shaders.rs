use super::*;

/// The folders of the release's built-in shader sources (including generated UI Toolkit shaders),
/// none when they are not available: that is reported once, with its cause (an `UNBOUND_OFFLINE`
/// cache miss names how to provide them), since built-in shaders found by name then keep default
/// properties.
pub(super) fn builtin_shader_roots(
    found: Result<Vec<PathBuf>>,
    generated: impl FnOnce() -> Result<PathBuf>,
) -> Vec<PathBuf> {
    match found {
        Ok(mut roots) => {
            match generated() {
                Ok(dir) => roots.push(dir),
                Err(e) => tracing::warn!("UI Toolkit's built-in shaders are not available: {e:#}"),
            }
            roots
        }
        Err(e) => {
            tracing::warn!("{}", builtin_shaders_unavailable(&e));
            Vec::new()
        }
    }
}

pub(super) fn builtin_shaders_unavailable(e: &anyhow::Error) -> String {
    format!(
        "Unity's built-in shader sources are not available, so built-in shaders found by name \
         keep default properties: {e:#}"
    )
}

/// Configures lazy shader declarations for `project` and build `target` on the runtime state.
/// Reads nothing from disk until a query asks for it.
pub fn configure_shader_declarations(project: &Project, target: &str) {
    let decls = Arc::new(crate::shader_declarations::ShaderDeclarations::for_project(
        project, target,
    ));
    state().set_shader_declarations(Some(decls));
}

/// Records the active `Shader.globalRenderPipeline` tag submitted on the render command stream so
/// host-side `shader-passes` queries match the renderer without blocking on the render thread.
pub(crate) fn set_render_pipeline(tag: &str) {
    if let Some(s) = STATE.get() {
        s.set_render_pipeline_tag(tag);
    }
}

pub(super) fn dispatch_shader_passes(
    s: &RuntimeState,
    b: &dyn RenderBackend,
    request: &str,
) -> Result<String> {
    if !b.is_null()
        && let Some(decls) = s.shader_declarations()
    {
        let pipeline = s.render_pipeline_tag();
        Ok(decls.shader_passes(request, &pipeline))
    } else {
        b.shader_passes(request).map_err(|e| anyhow::anyhow!("{e}"))
    }
}

pub(super) fn dispatch_compute_kernel_threads(
    s: &RuntimeState,
    b: &dyn RenderBackend,
    file: &str,
    kernel: &str,
    keywords: &[String],
) -> Result<String> {
    let threads = if !b.is_null()
        && let Some(decls) = s.shader_declarations()
        && let Some(res) = decls.compute_kernel_threads(file, kernel, keywords)
    {
        res.map_err(|e| anyhow::anyhow!("{e}"))?
    } else {
        b.kernel_threads(file, kernel, keywords)
            .map_err(|e| anyhow::anyhow!("{e}"))?
    };
    Ok(json!({ "x": threads[0], "y": threads[1], "z": threads[2] }).to_string())
}

/// Installs the renderer that executes the managed side's render protocol.
pub fn set_backend(backend: Arc<dyn RenderBackend>) {
    let s = state();
    *s.backend.write_or_recover() = backend;
    s.set_render_pipeline_tag("");
}

pub fn backend() -> Arc<dyn RenderBackend> {
    match STATE.get() {
        Some(s) => s.backend.read_or_recover().clone(),
        None => Arc::new(NullBackend),
    }
}

impl RuntimeState {
    pub(super) fn set_shader_declarations(
        &self,
        decls: Option<Arc<crate::shader_declarations::ShaderDeclarations>>,
    ) {
        *self.shader_declarations.write_or_recover() = decls;
        self.set_render_pipeline_tag("");
    }

    pub(super) fn shader_declarations(
        &self,
    ) -> Option<Arc<crate::shader_declarations::ShaderDeclarations>> {
        self.shader_declarations.read_or_recover().clone()
    }

    pub(super) fn shader_declarations_req(
        &self,
    ) -> Result<Arc<crate::shader_declarations::ShaderDeclarations>> {
        self.shader_declarations()
            .ok_or_else(|| anyhow::anyhow!(crate::shader_declarations::UNAVAILABLE))
    }

    /// Drops project shader lookup, declaration, and renderer shader/material caches so newly
    /// imported, replaced, or deleted top-level shader files take effect
    /// immediately in a running session.
    pub(super) fn invalidate_shaders(&self) {
        *self.shaders.write_or_recover() = None;
        if let Some(decls) = self.shader_declarations() {
            decls.invalidate();
        }
        self.backend.read_or_recover().invalidate_shaders();
    }

    pub(super) fn refresh_shader_includes(
        &self,
        dirty: Option<&HashSet<PathBuf>>,
        watched_roots: &[PathBuf],
    ) -> bool {
        let rendered = self
            .backend
            .read_or_recover()
            .refresh_shader_includes(dirty, watched_roots);
        #[cfg(feature = "runtime-shader-compile")]
        if let Some(decls) = self.shader_declarations() {
            return decls.refresh_includes(dirty, watched_roots) || rendered;
        }
        rendered
    }

    /// Detect content-only edits with an unchanged .meta. A top-level reload already retires
    /// all include consumers. Otherwise use the compiler indices, including for non-assets.
    pub(super) fn sync_shader_sources_after_refresh(
        &self,
        already_invalidated: bool,
        dirty_files: Option<&HashSet<PathBuf>>,
    ) -> bool {
        let changed = self.sync_shader_roots(dirty_files);
        if already_invalidated {
            return true;
        }
        if changed {
            self.invalidate_shaders();
            return true;
        }
        self.refresh_shader_includes(dirty_files, &self.scan_roots)
    }

    fn sync_shader_roots(&self, dirty_files: Option<&HashSet<PathBuf>>) -> bool {
        if dirty_files.is_some_and(HashSet::is_empty)
            && self.shader_file_cache.read_or_recover().is_some()
        {
            return false;
        }

        let scan_started_ns = unbound_project::assetdb::now_unix_ns();
        let db = self.db();

        // Incremental dirty-only path when watcher gave exact dirty shader paths and cache exists.
        if let Some(dirty) = dirty_files {
            let mut guard = self.shader_file_cache.write_or_recover();
            if let Some(cache) = guard.as_mut() {
                let mut changed = false;
                for file in dirty {
                    let Some(path) = self.asset_path_of(file) else {
                        continue;
                    };
                    if shader_source(&path) != Some(ShaderSource::Root) {
                        continue;
                    }
                    let live = db.by_path(&path).filter(|a| {
                        !a.is_folder && self.scan_roots.iter().any(|root| a.file.starts_with(root))
                    });
                    if let Some(asset) = live {
                        let (mtime_ns, len, ino) = file_stamp(&asset.file).unwrap_or((0, 0, 0));
                        let digest = std::fs::read(&asset.file)
                            .map(|bytes| *blake3::hash(&bytes).as_bytes())
                            .unwrap_or([0u8; 32]);
                        let prev = cache.insert(
                            asset.path.clone(),
                            CachedShaderDigest {
                                mtime_ns,
                                len,
                                ino,
                                verified_at_ns: scan_started_ns,
                                digest,
                            },
                        );
                        if prev.is_none_or(|p| p.digest != digest) {
                            changed = true;
                        }
                    } else if cache.remove(&path).is_some() {
                        changed = true;
                    }
                }
                return changed;
            }
        }

        // Full incremental scan (first refresh seeding, or Tier 2 fallback): skip reading shader
        // files whose `(mtime_ns, len, ino)` stamp matches and is outside the racy window.
        let cutoff = self
            .startup_time
            .checked_sub(std::time::Duration::from_secs(1))
            .unwrap_or(std::time::UNIX_EPOCH);
        let mut guard = self.shader_file_cache.write_or_recover();
        let is_initial = guard.is_none();
        let cache = guard.get_or_insert_with(HashMap::new);
        let mut seen: HashSet<String> = HashSet::new();
        let mut changed = false;
        let mut modified_since_startup = false;

        for asset in db.iter() {
            if asset.is_folder
                || shader_source(&asset.path) != Some(ShaderSource::Root)
                || !self
                    .scan_roots
                    .iter()
                    .any(|root| asset.file.starts_with(root))
            {
                continue;
            }
            seen.insert(asset.path.clone());
            let meta = std::fs::metadata(&asset.file).ok();
            if is_initial
                && meta
                    .as_ref()
                    .and_then(|m| m.modified().ok())
                    .is_some_and(|t| t >= cutoff)
            {
                modified_since_startup = true;
            }
            let stamp = meta.as_ref().map(metadata_stamp);
            if !is_initial
                && let Some((mtime_ns, len, ino)) = stamp
                && mtime_ns != 0
                && let Some(entry) = cache.get(&asset.path)
                && entry.mtime_ns == mtime_ns
                && entry.len == len
                && entry.ino == ino
                && entry.verified_at_ns.saturating_sub(entry.mtime_ns)
                    >= unbound_project::assetdb::RACY_MTIME_MARGIN_NS
            {
                continue;
            }
            let (mtime_ns, len, ino) = stamp.unwrap_or((0, 0, 0));
            let digest = std::fs::read(&asset.file)
                .map(|bytes| *blake3::hash(&bytes).as_bytes())
                .unwrap_or([0u8; 32]);
            let prev = cache.insert(
                asset.path.clone(),
                CachedShaderDigest {
                    mtime_ns,
                    len,
                    ino,
                    verified_at_ns: scan_started_ns,
                    digest,
                },
            );
            if !is_initial && prev.is_none_or(|p| p.digest != digest) {
                changed = true;
            }
        }
        let prev_len = cache.len();
        cache.retain(|k, _| seen.contains(k));
        if !is_initial && cache.len() != prev_len {
            changed = true;
        }
        if is_initial {
            modified_since_startup
        } else {
            changed
        }
    }

    pub(super) fn set_render_pipeline_tag(&self, tag: &str) {
        let mut guard = self.render_pipeline.write_or_recover();
        if guard.as_str() != tag {
            guard.clear();
            guard.push_str(tag);
        }
    }

    pub(super) fn render_pipeline_tag(&self) -> String {
        self.render_pipeline.read_or_recover().clone()
    }
    /// The project shader declaring `Shader "name"`, found by scanning `.shader` files once.
    /// The source of the built-in shader with this declared name.
    pub(super) fn builtin_shader_file(&self, name: &str) -> Option<PathBuf> {
        if let Some(map) = self.builtin_shaders.read_or_recover().as_ref() {
            return map.get(name).cloned();
        }
        let mut index = self.builtin_shaders.write_or_recover();
        let map = index.get_or_insert_with(|| {
            use rayon::prelude::*;
            let mut paths = Vec::new();
            for root in &self.builtin_shader_roots {
                for entry in walkdir::WalkDir::new(root).into_iter().flatten() {
                    let path = entry.path();
                    if path.extension().is_some_and(|e| e == "shader") {
                        paths.push(path.to_path_buf());
                    }
                }
            }
            let names: Vec<Option<String>> = paths
                .par_iter()
                .map(|path| read_declared_shader_name_prefix(path))
                .collect();
            let mut map = HashMap::with_capacity(paths.len());
            for (path, declared) in paths.into_iter().zip(names) {
                if let Some(declared) = declared {
                    map.entry(declared).or_insert(path);
                }
            }
            map
        });
        map.get(name).cloned()
    }

    /// The project shader `Shader.Find` answers for a name: of several files declaring it, the
    /// first by asset path (matches the Unity 6000.0.71f1 Editor, tests/projects/shadernames:
    /// `Assets/Shaders/A` of A, B, C and Z, whose GUIDs sort otherwise; Assets against Packages
    /// is not measured).
    pub(super) fn shader_guid(&self, name: &str) -> Option<Guid> {
        if let Some(map) = self.shaders.read_or_recover().as_ref() {
            return map.get(name).copied();
        }
        let mut index = self.shaders.write_or_recover();
        if index.is_none() {
            let mut first: HashMap<String, (String, Guid)> = HashMap::new();
            for asset in self.db().iter() {
                if !asset.path.ends_with(".shader") {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&asset.file) else {
                    continue;
                };
                if let Some(declared) = declared_shader_name(&text) {
                    match first.get(declared) {
                        Some((path, _)) if path.as_str() <= asset.path.as_str() => {}
                        _ => {
                            first.insert(declared.to_string(), (asset.path.clone(), asset.guid));
                        }
                    }
                }
            }
            *index = Some(
                first
                    .into_iter()
                    .map(|(name, (_, guid))| (name, guid))
                    .collect(),
            );
        }
        index.as_ref().and_then(|m| m.get(name).copied())
    }
}

/// Deterministic content fingerprint of all non-folder `(path, guid)` entries in `db`.
pub(crate) fn compute_db_fingerprint(db: &AssetDb) -> [u8; 32] {
    let mut entries: Vec<(&str, u128)> = db
        .iter()
        .filter(|a| !a.is_folder)
        .map(|a| (a.path.as_str(), a.guid.0))
        .collect();
    entries.sort_unstable_by(|a, b| a.0.cmp(b.0).then_with(|| a.1.cmp(&b.1)));
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unbound-db-fp-v1\0");
    for (path, guid) in entries {
        hasher.update(&(path.len() as u32).to_le_bytes());
        hasher.update(path.as_bytes());
        hasher.update(&guid.to_le_bytes());
    }
    *hasher.finalize().as_bytes()
}

/// Keep the source suffixes in sync with AssetDatabase.IsShaderSourcePath. Only roots
/// participate in shader discovery. Includes are tracked by actual reads, whatever their suffix.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ShaderSource {
    Root,
    Include,
}

pub(super) fn shader_source(path: &str) -> Option<ShaderSource> {
    match path_extension(path).as_str() {
        "shader" | "compute" | "shadergraph" | "shadersubgraph" | "raytrace" => {
            Some(ShaderSource::Root)
        }
        "cginc" | "hlsl" | "glslinc" | "inc" | "h" | "hlslinc" => Some(ShaderSource::Include),
        _ => None,
    }
}

/// The name a ShaderLab file declares: `Shader "Group/Name"` (case-insensitive, after any BOM,
/// comments, or leading include blocks).
pub(super) fn declared_shader_name(text: &str) -> Option<&str> {
    unbound_shaders::shader_tags::declared_shader_name(text)
}

pub(super) fn read_declared_shader_name_prefix(path: &Path) -> Option<String> {
    use std::io::Read;
    const PREFIX_BYTES: usize = 4096;
    let mut file = std::fs::File::open(path).ok()?;
    let mut buf = [0u8; PREFIX_BYTES];
    let mut len = 0;
    while len < buf.len() {
        let n = file.read(&mut buf[len..]).ok()?;
        if n == 0 {
            break;
        }
        len += n;
    }
    if let Ok(prefix) = std::str::from_utf8(&buf[..len])
        && let Some(name) = declared_shader_name(prefix)
    {
        return Some(name.to_string());
    }
    if len < buf.len() {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    declared_shader_name(&text).map(str::to_string)
}

/// Whether the project renders in gamma color space (ProjectSettings' m_ActiveColorSpace 0, the
/// default when it is missing).
pub(crate) fn project_in_gamma_space(project: &Project) -> bool {
    let text = std::fs::read_to_string(project.root.join("ProjectSettings/ProjectSettings.asset"))
        .unwrap_or_default();
    let space = unbound_yaml::parse_documents(&text)
        .ok()
        .and_then(|docs| {
            docs.iter().find_map(|d| {
                d.body
                    .get("m_ActiveColorSpace")
                    .and_then(unbound_yaml::Value::as_i64)
            })
        })
        .unwrap_or(0);
    space == 0
}

/// Whether the GPU samples BC1-BC7 textures (set once the render device exists): imported
/// textures then upload their blocks, else what the blocks decode to.
pub(super) static GPU_BC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The render device can sample BC-compressed textures (`UNBOUND_NO_TEXTURE_COMPRESSION` turns
/// that off): imports upload their blocks, and textures whose target format Unbound does not
/// produce are given BC7 blocks for the GPU.
pub fn set_gpu_bc7(supported: bool) {
    let compress = supported && std::env::var_os("UNBOUND_NO_TEXTURE_COMPRESSION").is_none();
    GPU_BC.store(compress, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the active render device samples BC1-BC7 block-compressed textures.
pub fn gpu_bc7() -> bool {
    GPU_BC.load(std::sync::atomic::Ordering::Relaxed)
}

/// Bitmask flags for optional GPU shader-stage and rasterizer capabilities reported by the active
/// renderer (`NativeApi::gpu_shader_caps`).
pub const GPU_CAP_GEOMETRY: u32 = 1 << 0;
pub const GPU_CAP_TESSELLATION: u32 = 1 << 1;
pub const GPU_CAP_CONSERVATIVE_RASTER: u32 = 1 << 2;
pub const GPU_CAP_COMPUTE: u32 = 1 << 3;
/// Set once the renderer has published the live device's capabilities (unset in headless tests).
pub const GPU_CAP_READY: u32 = 1 << 31;

pub(super) static GPU_SHADER_CAPS: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0);

/// Publishes the live GPU's geometry shader, tessellation shader, conservative raster, compute
/// shader support, effective simultaneous color render target count (`1..=8`, packed in bits
/// `16..=19`), and supported MSAA sample mask (`1 | 2 | 4 | 8`, packed in bits `20..=23`).
pub fn set_gpu_shader_caps(
    geometry: bool,
    tessellation: bool,
    conservative_raster: bool,
    compute: bool,
    max_color_targets: u32,
    msaa_sample_mask: u8,
) {
    let mut bits = GPU_CAP_READY;
    if geometry {
        bits |= GPU_CAP_GEOMETRY;
    }
    if tessellation {
        bits |= GPU_CAP_TESSELLATION;
    }
    if conservative_raster {
        bits |= GPU_CAP_CONSERVATIVE_RASTER;
    }
    if compute {
        bits |= GPU_CAP_COMPUTE;
    }
    bits |= (max_color_targets.clamp(1, 8) & 0xF) << 16;
    bits |= u32::from(msaa_sample_mask & 0xF) << 20;
    GPU_SHADER_CAPS.store(bits, std::sync::atomic::Ordering::Relaxed);
}

/// Live GPU shader/rasterizer capability flags (`0` before a renderer initializes).
pub fn gpu_shader_caps() -> u32 {
    GPU_SHADER_CAPS.load(std::sync::atomic::Ordering::Relaxed)
}
