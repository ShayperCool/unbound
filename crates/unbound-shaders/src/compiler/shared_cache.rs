//! Thread-safe cache shared across [`crate::ShaderCompiler`] instances during parallel builds
//! (and used internally by every single-threaded compiler instance).
//!
//! All maps use non-blocking [`RwLock`] check-before-compute / insert-after-compute (never
//! holding a lock across `shaderc` or `naga`, and never blocking on a `Condvar`), which makes
//! nested `rayon::join` + outer `rayon::par_iter` work-stealing impossible to deadlock.

use std::{
    collections::HashMap,
    sync::{
        Arc, RwLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use crate::{Compiled, Pragmas, Settings, compute, precache};

/// Upper bound on cached SPIR-V stage binaries so long-lived editor sessions cannot grow
/// unboundedly while easily fitting every unique stage of a commercial project precompile.
const MAX_STAGE_SPV_ENTRIES: usize = 16_384;

/// Key identifying a single glslang stage compilation (preprocessed HLSL source + entry + stage
/// kind + OpenGL vs Vulkan SPIR-V target).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct StageSpvKey {
    kind: u8,
    opengl_spv: bool,
    hash: [u8; 32],
}

impl StageSpvKey {
    pub(crate) fn new(
        kind: shaderc::ShaderKind,
        opengl_spv: bool,
        entry: &str,
        source: &str,
    ) -> Self {
        let kind_byte = match kind {
            shaderc::ShaderKind::Vertex => 0,
            shaderc::ShaderKind::Fragment => 1,
            shaderc::ShaderKind::Compute => 2,
            shaderc::ShaderKind::TessControl => 3,
            shaderc::ShaderKind::TessEvaluation => 4,
            shaderc::ShaderKind::Geometry => 5,
            _ => 255,
        };
        let mut h = blake3::Hasher::new();
        h.update(&(entry.len() as u64).to_le_bytes());
        h.update(entry.as_bytes());
        h.update(&(source.len() as u64).to_le_bytes());
        h.update(source.as_bytes());
        Self {
            kind: kind_byte,
            opengl_spv,
            hash: *h.finalize().as_bytes(),
        }
    }
}

/// 128-bit fingerprint of all [`Settings`] fields that affect pragma discovery or include
/// resolution, preventing cross-contamination if one [`SharedShaderCache`] is reused across
/// compilers with different settings.
pub(crate) fn settings_fingerprint(settings: &Settings) -> [u8; 16] {
    let mut h = blake3::Hasher::new();
    h.update(&settings.unity_version.to_le_bytes());
    let dev = settings.device.name().as_bytes();
    h.update(&(dev.len() as u64).to_le_bytes());
    h.update(dev);
    h.update(&[u8::from(settings.opengl_shading_language)]);
    h.update(&(settings.platform_defines.len() as u64).to_le_bytes());
    for d in &settings.platform_defines {
        h.update(&(d.len() as u64).to_le_bytes());
        h.update(d.as_bytes());
    }
    let proj = settings.includes.project.as_os_str().as_encoded_bytes();
    h.update(&(proj.len() as u64).to_le_bytes());
    h.update(proj);
    match &settings.includes.cg_includes {
        Some(p) => {
            h.update(&[1]);
            let b = p.as_os_str().as_encoded_bytes();
            h.update(&(b.len() as u64).to_le_bytes());
            h.update(b);
        }
        None => {
            h.update(&[0]);
        }
    }
    h.update(&(settings.includes.packages.len() as u64).to_le_bytes());
    for (name, path) in &settings.includes.packages {
        h.update(&(name.len() as u64).to_le_bytes());
        h.update(name.as_bytes());
        let b = path.as_os_str().as_encoded_bytes();
        h.update(&(b.len() as u64).to_le_bytes());
        h.update(b);
    }
    let mut out = [0u8; 16];
    out.copy_from_slice(&h.finalize().as_bytes()[..16]);
    out
}

#[derive(Default)]
struct SharedShaderCacheInner {
    includes: precache::IncludeCache,
    /// Stage-level glslang SPIR-V cache so variants sharing identical preprocessed vertex or
    /// fragment HLSL never invoke `shaderc` more than once for that stage.
    stage_spv: RwLock<HashMap<StageSpvKey, Arc<Vec<u32>>>>,
    /// Content-addressed compiled graphics programs keyed by 256-bit preprocessed-content hash
    /// (independent of unused keyword names).
    graphics_compiled: RwLock<HashMap<[u8; 32], Arc<Compiled>>>,
    /// Content-addressed compiled compute kernels keyed by 256-bit preprocessed-content hash
    /// (independent of unused keyword names).
    compute_compiled: RwLock<HashMap<[u8; 32], Arc<compute::CompiledKernel>>>,
    /// Shared pass pragmas keyed by `(settings_fingerprint, program.content_hash(), linear)`.
    pragmas: RwLock<HashMap<([u8; 16], [u8; 16], bool), Pragmas>>,
    /// Shared compute pragmas keyed by `(settings_fingerprint, ComputeProgram)`.
    compute_pragmas: RwLock<
        HashMap<([u8; 16], compute::ComputeProgram), (compute::ComputePragmas, precache::Deps)>,
    >,
    /// Number of actual `shaderc` (glslang) stage compilations performed.
    glslang_runs: AtomicUsize,
    /// Number of actual `naga` fit passes performed (graphics or compute).
    fit_runs: AtomicUsize,
}

/// Thread-safe cache of parsed `#include` files, discovered pragmas, stage SPIR-V binaries, and
/// content-addressed compiled graphics/compute variants.
///
/// Clone and pass to [`crate::ShaderCompiler::with_shared_cache`] across worker threads in a
/// parallel precompile pass so every `#include`, shared vertex/fragment stage, and identical
/// preprocessed keyword variant is compiled at most once across the entire build.
#[derive(Clone, Default)]
pub struct SharedShaderCache {
    inner: Arc<SharedShaderCacheInner>,
}

impl SharedShaderCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of `shaderc` (glslang) stage compilations executed on cache misses.
    pub fn glslang_runs(&self) -> usize {
        self.inner.glslang_runs.load(Ordering::Relaxed)
    }

    /// Number of `naga` fit passes executed on content-cache misses.
    pub fn fit_runs(&self) -> usize {
        self.inner.fit_runs.load(Ordering::Relaxed)
    }

    /// Clears every cached include, pragma, stage SPIR-V, and compiled shader entry.
    pub fn clear(&self) {
        self.inner.includes.clear();
        self.inner
            .stage_spv
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.inner
            .graphics_compiled
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.inner
            .compute_compiled
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.inner
            .pragmas
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.inner
            .compute_pragmas
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    pub(crate) fn includes(&self) -> &precache::IncludeCache {
        &self.inner.includes
    }

    pub(crate) fn record_glslang_run(&self) {
        self.inner.glslang_runs.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn record_fit_run(&self) {
        self.inner.fit_runs.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn get_stage_spv(&self, key: &StageSpvKey) -> Option<Arc<Vec<u32>>> {
        self.inner
            .stage_spv
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(key)
            .cloned()
    }

    pub(crate) fn insert_stage_spv(&self, key: StageSpvKey, spv: Arc<Vec<u32>>) {
        let mut map = self
            .inner
            .stage_spv
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if map.len() < MAX_STAGE_SPV_ENTRIES {
            map.entry(key).or_insert(spv);
        }
    }

    pub(crate) fn get_graphics(&self, hash: &[u8; 32]) -> Option<Arc<Compiled>> {
        self.inner
            .graphics_compiled
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(hash)
            .cloned()
    }

    pub(crate) fn insert_graphics(&self, hash: [u8; 32], compiled: Arc<Compiled>) {
        self.inner
            .graphics_compiled
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(hash)
            .or_insert(compiled);
    }

    pub(crate) fn get_compute(&self, hash: &[u8; 32]) -> Option<Arc<compute::CompiledKernel>> {
        self.inner
            .compute_compiled
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(hash)
            .cloned()
    }

    pub(crate) fn insert_compute(&self, hash: [u8; 32], compiled: Arc<compute::CompiledKernel>) {
        self.inner
            .compute_compiled
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(hash)
            .or_insert(compiled);
    }

    pub(crate) fn get_pragmas(
        &self,
        settings_fp: [u8; 16],
        prog_hash: [u8; 16],
        linear: bool,
    ) -> Option<Pragmas> {
        self.inner
            .pragmas
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(settings_fp, prog_hash, linear))
            .cloned()
    }

    pub(crate) fn insert_pragmas(
        &self,
        settings_fp: [u8; 16],
        prog_hash: [u8; 16],
        linear: bool,
        pragmas: Pragmas,
    ) {
        self.inner
            .pragmas
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry((settings_fp, prog_hash, linear))
            .or_insert(pragmas);
    }

    pub(crate) fn get_compute_pragmas(
        &self,
        settings_fp: [u8; 16],
        program: &compute::ComputeProgram,
    ) -> Option<(compute::ComputePragmas, precache::Deps)> {
        self.inner
            .compute_pragmas
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(settings_fp, program.clone()))
            .cloned()
    }

    pub(crate) fn insert_compute_pragmas(
        &self,
        settings_fp: [u8; 16],
        program: compute::ComputeProgram,
        entry: (compute::ComputePragmas, precache::Deps),
    ) {
        self.inner
            .compute_pragmas
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry((settings_fp, program))
            .or_insert(entry);
    }
}
