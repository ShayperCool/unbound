use alloc::{
    format,
    string::{String, ToString as _},
    sync::Arc,
    vec::Vec,
};
use core::{
    fmt,
    hash::{Hash, Hasher},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::{
    path::{Path, PathBuf},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use hashbrown::{Equivalent, HashMap};
use objc2::{
    available,
    rc::{autoreleasepool, Retained},
    runtime::ProtocolObject,
};
use objc2_foundation::{NSArray, NSError, NSProcessInfo, NSString, NSURL};
use objc2_metal::{
    MTLBinaryArchive, MTLBinaryArchiveDescriptor, MTLCompileOptions, MTLComputePipelineDescriptor,
    MTLComputePipelineState, MTLDevice, MTLLanguageVersion, MTLLibrary,
    MTLMeshRenderPipelineDescriptor, MTLPipelineOption, MTLRenderPipelineDescriptor,
    MTLRenderPipelineState,
};
use parking_lot::{Condvar, Mutex, RwLock};

/// Maximum number of compiled `MTLLibrary` objects retained in memory per device.
const MAX_CACHED_LIBRARIES: usize = 2048;
/// Number of least-recently-used `MTLLibrary` entries evicted when the cache reaches capacity.
const LIBRARY_EVICT_BATCH: usize = 256;
/// Quiet period after the last archive miss before the background thread serializes a shard.
const FLUSH_DEBOUNCE: Duration = Duration::from_secs(5);
/// Maximum number of read-only `.binarchive` shard files retained per cache key directory.
const MAX_SHARD_FILES: usize = 16;
/// Maximum total bytes of `.binarchive` shards retained per cache key directory (128 MiB).
const MAX_SHARD_BYTES: u64 = 128 * 1024 * 1024;
/// File extension for serialized Metal binary archive shards.
const SHARD_EXTENSION: &str = "binarchive";

static SHARD_SEQ: AtomicU64 = AtomicU64::new(0);

/// Snapshot of Metal pipeline & shader library cache activity for diagnostics and tests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MetalPipelineCacheStats {
    pub binary_archive_enabled: bool,
    pub binary_archive_loaded_shards: u64,
    pub render_pso_hits: u64,
    pub render_pso_misses: u64,
    pub compute_pso_hits: u64,
    pub compute_pso_misses: u64,
    pub archive_additions: u64,
    pub archive_add_errors: u64,
    pub archive_flushes: u64,
    pub library_hits: u64,
    pub library_misses: u64,
    pub render_pso_compile_ns: u64,
    pub compute_pso_compile_ns: u64,
    pub library_compile_ns: u64,
}

#[derive(Default)]
struct AtomicStats {
    binary_archive_enabled: AtomicBool,
    binary_archive_loaded_shards: AtomicU64,
    render_pso_hits: AtomicU64,
    render_pso_misses: AtomicU64,
    compute_pso_hits: AtomicU64,
    compute_pso_misses: AtomicU64,
    archive_additions: AtomicU64,
    archive_add_errors: AtomicU64,
    archive_flushes: AtomicU64,
    library_hits: AtomicU64,
    library_misses: AtomicU64,
    render_pso_compile_ns: AtomicU64,
    compute_pso_compile_ns: AtomicU64,
    library_compile_ns: AtomicU64,
}

impl AtomicStats {
    fn snapshot(&self) -> MetalPipelineCacheStats {
        MetalPipelineCacheStats {
            binary_archive_enabled: self.binary_archive_enabled.load(Ordering::Relaxed),
            binary_archive_loaded_shards: self.binary_archive_loaded_shards.load(Ordering::Relaxed),
            render_pso_hits: self.render_pso_hits.load(Ordering::Relaxed),
            render_pso_misses: self.render_pso_misses.load(Ordering::Relaxed),
            compute_pso_hits: self.compute_pso_hits.load(Ordering::Relaxed),
            compute_pso_misses: self.compute_pso_misses.load(Ordering::Relaxed),
            archive_additions: self.archive_additions.load(Ordering::Relaxed),
            archive_add_errors: self.archive_add_errors.load(Ordering::Relaxed),
            archive_flushes: self.archive_flushes.load(Ordering::Relaxed),
            library_hits: self.library_hits.load(Ordering::Relaxed),
            library_misses: self.library_misses.load(Ordering::Relaxed),
            render_pso_compile_ns: self.render_pso_compile_ns.load(Ordering::Relaxed),
            compute_pso_compile_ns: self.compute_pso_compile_ns.load(Ordering::Relaxed),
            library_compile_ns: self.library_compile_ns.load(Ordering::Relaxed),
        }
    }
}

#[derive(PartialEq, Eq)]
struct LibraryKey {
    msl_version: u64,
    preserve_invariance: bool,
    source: String,
}

impl Hash for LibraryKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.msl_version.hash(state);
        self.preserve_invariance.hash(state);
        self.source.as_str().hash(state);
    }
}

struct LibraryKeyRef<'a> {
    msl_version: u64,
    preserve_invariance: bool,
    source: &'a str,
}

impl Hash for LibraryKeyRef<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.msl_version.hash(state);
        self.preserve_invariance.hash(state);
        self.source.hash(state);
    }
}

impl Equivalent<LibraryKey> for LibraryKeyRef<'_> {
    fn equivalent(&self, key: &LibraryKey) -> bool {
        self.msl_version == key.msl_version
            && self.preserve_invariance == key.preserve_invariance
            && self.source == key.source.as_str()
    }
}

struct SendSyncLibrary(Retained<ProtocolObject<dyn MTLLibrary>>);

// SAFETY: `MTLLibrary` is immutable after creation and `newFunctionWithName:` is thread-safe.
unsafe impl Send for SendSyncLibrary {}
unsafe impl Sync for SendSyncLibrary {}

struct LibraryCacheEntry {
    library: SendSyncLibrary,
    last_used: u64,
}

#[derive(Default)]
struct LibraryCache {
    entries: HashMap<LibraryKey, LibraryCacheEntry>,
    tick: u64,
}

impl LibraryCache {
    fn get(
        &mut self,
        msl_version: u64,
        preserve_invariance: bool,
        source: &str,
    ) -> Option<Retained<ProtocolObject<dyn MTLLibrary>>> {
        let lookup = LibraryKeyRef {
            msl_version,
            preserve_invariance,
            source,
        };
        let entry = self.entries.get_mut(&lookup)?;
        self.tick = self.tick.wrapping_add(1);
        entry.last_used = self.tick;
        Some(entry.library.0.clone())
    }

    fn insert(
        &mut self,
        msl_version: u64,
        preserve_invariance: bool,
        source: String,
        library: Retained<ProtocolObject<dyn MTLLibrary>>,
    ) {
        if self.entries.len() >= MAX_CACHED_LIBRARIES {
            let mut ticks: Vec<u64> = self.entries.values().map(|e| e.last_used).collect();
            let target = LIBRARY_EVICT_BATCH.min(ticks.len().saturating_sub(1));
            let (_, threshold, _) = ticks.select_nth_unstable(target);
            let cutoff = *threshold;
            self.entries.retain(|_, v| v.last_used > cutoff);
        }
        self.tick = self.tick.wrapping_add(1);
        let key = LibraryKey {
            msl_version,
            preserve_invariance,
            source,
        };
        self.entries.insert(
            key,
            LibraryCacheEntry {
                library: SendSyncLibrary(library),
                last_used: self.tick,
            },
        );
    }
}

#[derive(Clone)]
struct SendSyncDevice(Retained<ProtocolObject<dyn MTLDevice>>);

// SAFETY: `MTLDevice` is thread-safe per Apple's Metal specification.
unsafe impl Send for SendSyncDevice {}
unsafe impl Sync for SendSyncDevice {}

#[derive(Clone)]
struct SendSyncBinaryArchive(Retained<ProtocolObject<dyn MTLBinaryArchive>>);

// SAFETY: Read-only shards are immutable after creation; the active write archive is synchronized
// by `RwLock<Option<WriteArchive>>` and swapped out exclusively before `serializeToURL:`.
unsafe impl Send for SendSyncBinaryArchive {}
unsafe impl Sync for SendSyncBinaryArchive {}

struct WriteArchive {
    device: SendSyncDevice,
    dir: PathBuf,
    archive: SendSyncBinaryArchive,
    entries_added: u64,
}

struct FlushSignal {
    dirty: bool,
    last_dirty: Instant,
    shutdown: bool,
}

struct ProfileSamples {
    enabled: bool,
    render_pso_ns: Vec<u64>,
    compute_pso_ns: Vec<u64>,
    library_ns: Vec<u64>,
}

impl ProfileSamples {
    fn from_env() -> Self {
        let enabled = std::env::var("UNBOUND_METAL_PSO_PROFILE")
            .map(|v| matches!(v.trim(), "1" | "true" | "TRUE"))
            .unwrap_or(false);
        Self {
            enabled,
            render_pso_ns: Vec::new(),
            compute_pso_ns: Vec::new(),
            library_ns: Vec::new(),
        }
    }
}

fn percentile_ms(samples: &mut [u64], pct: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.sort_unstable();
    let idx =
        (((pct / 100.0) * (samples.len() - 1) as f64).round() as usize).min(samples.len() - 1);
    samples[idx] as f64 / 1_000_000.0
}

fn new_empty_archive(
    device: &ProtocolObject<dyn MTLDevice>,
) -> Result<SendSyncBinaryArchive, String> {
    autoreleasepool(|_| {
        let desc = MTLBinaryArchiveDescriptor::new();
        desc.setUrl(None);
        device
            .newBinaryArchiveWithDescriptor_error(&desc)
            .map(SendSyncBinaryArchive)
            .map_err(|err| format!("creating empty Metal binary archive: {err}"))
    })
}

fn open_readonly_archive(
    device: &ProtocolObject<dyn MTLDevice>,
    path: &Path,
) -> Result<SendSyncBinaryArchive, String> {
    autoreleasepool(|_| {
        let desc = MTLBinaryArchiveDescriptor::new();
        let path_str = path.to_string_lossy();
        let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&path_str), false);
        desc.setUrl(Some(&url));
        device
            .newBinaryArchiveWithDescriptor_error(&desc)
            .map(SendSyncBinaryArchive)
            .map_err(|err| format!("{err}"))
    })
}

fn next_shard_paths(dir: &Path) -> (PathBuf, PathBuf) {
    let seq = SHARD_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let final_name = format!("shard-{millis:016x}-{pid}-{seq}.{SHARD_EXTENSION}");
    let tmp_name = format!(".{final_name}.tmp");
    (dir.join(tmp_name), dir.join(final_name))
}

fn prune_excess_shards(dir: &Path) {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };
    let mut shards: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some(SHARD_EXTENSION) {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            if !meta.is_file() {
                continue;
            }
            let modified = meta.modified().unwrap_or(UNIX_EPOCH);
            shards.push((modified, meta.len(), path));
        }
    }
    // Keep newest shards first (tie-broken by path descending); remove oldest once cap is exceeded.
    shards.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.2.cmp(&a.2)));
    let mut kept_bytes: u64 = 0;
    for (idx, (_, size, path)) in shards.into_iter().enumerate() {
        if idx >= MAX_SHARD_FILES || kept_bytes.saturating_add(size) > MAX_SHARD_BYTES {
            let _ = std::fs::remove_file(&path);
        } else {
            kept_bytes = kept_bytes.saturating_add(size);
        }
    }
}

struct MetalPipelineCacheInner {
    libraries: Mutex<LibraryCache>,
    library_cache_enabled: AtomicBool,
    /// Immutable read-only `MTLBinaryArchive` shards loaded from disk (or freshly flushed).
    /// Swapped as a whole `Arc<Vec<_>>` so PSO lookups never block on disk serialization.
    read_archives: RwLock<Arc<Vec<SendSyncBinaryArchive>>>,
    /// Current session's fresh write archive (created with `url = None`). Swapped out under a
    /// brief lock before `serializeToURL:` so disk serialization never blocks frame compilation.
    write_archive: RwLock<Option<WriteArchive>>,
    /// Serializes concurrent callers of `flush_if_dirty` without blocking PSO lookups/compiles.
    flush_mutex: Mutex<()>,
    flush_signal: (Mutex<FlushSignal>, Condvar),
    stats: AtomicStats,
    profile: Mutex<ProfileSamples>,
}

impl MetalPipelineCacheInner {
    fn new() -> Self {
        Self {
            libraries: Mutex::new(LibraryCache::default()),
            library_cache_enabled: AtomicBool::new(true),
            read_archives: RwLock::new(Arc::new(Vec::new())),
            write_archive: RwLock::new(None),
            flush_mutex: Mutex::new(()),
            flush_signal: (
                Mutex::new(FlushSignal {
                    dirty: false,
                    last_dirty: Instant::now(),
                    shutdown: false,
                }),
                Condvar::new(),
            ),
            stats: AtomicStats::default(),
            profile: Mutex::new(ProfileSamples::from_env()),
        }
    }

    fn record_render_pso_ns(&self, ns: u64) {
        self.stats
            .render_pso_compile_ns
            .fetch_add(ns, Ordering::Relaxed);
        let mut p = self.profile.lock();
        if p.enabled {
            p.render_pso_ns.push(ns);
        }
    }

    fn record_compute_pso_ns(&self, ns: u64) {
        self.stats
            .compute_pso_compile_ns
            .fetch_add(ns, Ordering::Relaxed);
        let mut p = self.profile.lock();
        if p.enabled {
            p.compute_pso_ns.push(ns);
        }
    }

    fn record_library_ns(&self, ns: u64) {
        self.stats
            .library_compile_ns
            .fetch_add(ns, Ordering::Relaxed);
        let mut p = self.profile.lock();
        if p.enabled {
            p.library_ns.push(ns);
        }
    }

    fn signal_dirty(&self) {
        let (lock, cvar) = &self.flush_signal;
        let mut sig = lock.lock();
        sig.dirty = true;
        sig.last_dirty = Instant::now();
        cvar.notify_one();
    }

    fn read_archives_snapshot(&self) -> Arc<Vec<SendSyncBinaryArchive>> {
        Arc::clone(&self.read_archives.read())
    }

    fn prepend_read_archive(&self, archive: SendSyncBinaryArchive) {
        let mut guard = self.read_archives.write();
        let mut next = (**guard).clone();
        next.insert(0, archive);
        next.truncate(MAX_SHARD_FILES);
        *guard = Arc::new(next);
    }

    /// Atomically swaps out the current dirty write archive (holding the write lock for only
    /// microseconds) and serializes it to a brand-new shard file completely outside any PSO lock.
    fn flush_if_dirty(&self) -> Result<bool, String> {
        let flush_guard = self.flush_mutex.lock();
        self.flush_if_dirty_locked(&flush_guard)
    }

    fn flush_if_dirty_locked(
        &self,
        _flush_guard: &parking_lot::MutexGuard<'_, ()>,
    ) -> Result<bool, String> {
        autoreleasepool(|_| {
            // Check quickly if there is anything to flush before creating a replacement archive.
            let (device_clone, dir_clone) = {
                let guard = self.write_archive.read();
                let Some(ref active) = *guard else {
                    return Ok(false);
                };
                if active.entries_added == 0 {
                    return Ok(false);
                }
                (active.device.clone(), active.dir.clone())
            };

            // Pre-allocate the fresh replacement archive outside any lock.
            let replacement = new_empty_archive(&device_clone.0)?;

            // Swap out the dirty write archive under a brief write lock.
            let old_archive = {
                let mut guard = self.write_archive.write();
                let Some(ref mut active) = *guard else {
                    return Ok(false);
                };
                if active.entries_added == 0 {
                    return Ok(false);
                }
                active.entries_added = 0;
                core::mem::replace(&mut active.archive, replacement)
            };

            // Serialize the exclusively-owned archive completely outside `write_archive` / `read_archives`!
            std::fs::create_dir_all(&dir_clone).map_err(|e| {
                format!(
                    "creating Metal binary archive directory {}: {e}",
                    dir_clone.display()
                )
            })?;
            let (tmp_path, final_path) = next_shard_paths(&dir_clone);
            let tmp_str = tmp_path.to_string_lossy();
            let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&tmp_str), false);
            let serialize_res: Result<(), String> = old_archive
                .0
                .serializeToURL_error(&url)
                .map_err(|err| format!("{err}"));
            if let Err(err) = serialize_res {
                let _ = std::fs::remove_file(&tmp_path);
                log::warn!(
                    "failed to serialize Metal binary archive shard to {}: {err}",
                    tmp_path.display()
                );
                return Err(err);
            }
            if let Err(err) = std::fs::rename(&tmp_path, &final_path) {
                let _ = std::fs::remove_file(&tmp_path);
                log::warn!(
                    "failed to atomically replace Metal binary archive shard at {}: {err}",
                    final_path.display()
                );
                return Err(format!("{err}"));
            }

            // Reopen the newly persisted shard as a read-only archive for subsequent lookups in this run.
            if let Ok(reopened) = open_readonly_archive(&device_clone.0, &final_path) {
                self.prepend_read_archive(reopened);
            }
            prune_excess_shards(&dir_clone);
            self.stats.archive_flushes.fetch_add(1, Ordering::Relaxed);
            Ok(true)
        })
    }

    fn run_flusher_loop(self: Arc<Self>) {
        let (lock, cvar) = &self.flush_signal;
        loop {
            let should_flush = {
                let mut sig = lock.lock();
                while !sig.dirty && !sig.shutdown {
                    cvar.wait(&mut sig);
                }
                if sig.shutdown {
                    let dirty = sig.dirty;
                    sig.dirty = false;
                    if dirty {
                        drop(sig);
                        let _ = self.flush_if_dirty();
                    }
                    return;
                }
                let elapsed = sig.last_dirty.elapsed();
                if elapsed < FLUSH_DEBOUNCE {
                    cvar.wait_for(&mut sig, FLUSH_DEBOUNCE - elapsed);
                    false
                } else {
                    sig.dirty = false;
                    true
                }
            };
            if should_flush {
                let _ = self.flush_if_dirty();
            }
        }
    }
}

/// Per-device Metal shader library deduplication cache and persistent sharded `MTLBinaryArchive`.
pub(crate) struct MetalPipelineCache {
    inner: Arc<MetalPipelineCacheInner>,
    flusher: Mutex<Option<JoinHandle<()>>>,
}

impl fmt::Debug for MetalPipelineCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MetalPipelineCache")
            .field("stats", &self.inner.stats.snapshot())
            .finish()
    }
}

impl Default for MetalPipelineCache {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for MetalPipelineCache {
    fn drop(&mut self) {
        {
            let (lock, cvar) = &self.inner.flush_signal;
            let mut sig = lock.lock();
            sig.shutdown = true;
            cvar.notify_all();
        }
        if let Some(handle) = self.flusher.lock().take() {
            let _ = handle.join();
        }
        let _ = self.inner.flush_if_dirty();
    }
}

impl MetalPipelineCache {
    pub(crate) fn new() -> Self {
        Self {
            inner: Arc::new(MetalPipelineCacheInner::new()),
            flusher: Mutex::new(None),
        }
    }

    pub(crate) fn stats(&self) -> MetalPipelineCacheStats {
        self.inner.stats.snapshot()
    }

    pub(crate) fn set_library_cache_enabled(&self, enabled: bool) {
        self.inner
            .library_cache_enabled
            .store(enabled, Ordering::Relaxed);
    }

    pub(crate) fn profile_summary(&self) -> Option<String> {
        let mut p = self.inner.profile.lock();
        if !p.enabled {
            return None;
        }
        let s = self.inner.stats.snapshot();
        let r_n = p.render_pso_ns.len();
        let r_p50 = percentile_ms(&mut p.render_pso_ns, 50.0);
        let r_p95 = percentile_ms(&mut p.render_pso_ns, 95.0);
        let r_max = percentile_ms(&mut p.render_pso_ns, 100.0);
        let c_n = p.compute_pso_ns.len();
        let c_p50 = percentile_ms(&mut p.compute_pso_ns, 50.0);
        let c_p95 = percentile_ms(&mut p.compute_pso_ns, 95.0);
        let c_max = percentile_ms(&mut p.compute_pso_ns, 100.0);
        let l_n = p.library_ns.len();
        let l_p50 = percentile_ms(&mut p.library_ns, 50.0);
        let l_p95 = percentile_ms(&mut p.library_ns, 95.0);
        let l_max = percentile_ms(&mut p.library_ns, 100.0);
        Some(format!(
            "Metal PSO profile: render(n={r_n} p50={r_p50:.2}ms p95={r_p95:.2}ms max={r_max:.2}ms total={:.1}ms) compute(n={c_n} p50={c_p50:.2}ms p95={c_p95:.2}ms max={c_max:.2}ms total={:.1}ms) msl_lib(n={l_n} p50={l_p50:.2}ms p95={l_p95:.2}ms max={l_max:.2}ms total={:.1}ms)",
            s.render_pso_compile_ns as f64 / 1_000_000.0,
            s.compute_pso_compile_ns as f64 / 1_000_000.0,
            s.library_compile_ns as f64 / 1_000_000.0,
        ))
    }

    /// Returns the host macOS/Apple OS version string (including build number) for cache keying.
    pub(crate) fn os_version_string() -> String {
        autoreleasepool(|_| {
            NSProcessInfo::processInfo()
                .operatingSystemVersionString()
                .to_string()
        })
    }

    /// Attaches a persistent disk-backed sharded `MTLBinaryArchive` store rooted at `dir`.
    /// Loads any valid existing `.binarchive` shard files as immutable read-only archives,
    /// removes corrupt/incompatible shards gracefully, and opens a fresh write archive for new
    /// PSOs compiled in this session. Returns the number of persisted shards loaded from disk.
    pub(crate) fn configure_binary_archive(
        &self,
        device: &Retained<ProtocolObject<dyn MTLDevice>>,
        dir: PathBuf,
    ) -> Result<usize, String> {
        if !available!(macos = 11.0, ios = 14.0, tvos = 14.0, visionos = 1.0) {
            return Ok(0);
        }

        // Hold `flush_mutex` across the pre-switch flush and directory swap so the background
        // flusher cannot race and prepend an old directory's shard into the new `read_archives`.
        let flush_guard = self.inner.flush_mutex.lock();
        let _ = self.inner.flush_if_dirty_locked(&flush_guard);

        std::fs::create_dir_all(&dir).map_err(|err| {
            format!(
                "creating Metal binary archive directory {}: {err}",
                dir.display()
            )
        })?;
        prune_excess_shards(&dir);

        // Collect existing shard files newest-first so most recently written archives match first.
        let mut shard_paths: Vec<(SystemTime, PathBuf)> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some(SHARD_EXTENSION) {
                    continue;
                }
                if let Ok(meta) = entry.metadata() {
                    if meta.is_file() {
                        shard_paths.push((meta.modified().unwrap_or(UNIX_EPOCH), path));
                    }
                }
            }
        }
        shard_paths.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

        let mut loaded: Vec<SendSyncBinaryArchive> = Vec::new();
        for (_, path) in shard_paths.into_iter().take(MAX_SHARD_FILES) {
            match open_readonly_archive(device, &path) {
                Ok(archive) => loaded.push(archive),
                Err(err) => {
                    log::warn!(
                        "failed to load Metal binary archive shard at {}: {err}; removing corrupt shard",
                        path.display()
                    );
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
        let loaded_count = loaded.len();

        let write = new_empty_archive(device)?;
        autoreleasepool(|_| {
            *self.inner.read_archives.write() = Arc::new(loaded);
            *self.inner.write_archive.write() = Some(WriteArchive {
                device: SendSyncDevice(device.clone()),
                dir,
                archive: write,
                entries_added: 0,
            });
        });
        drop(flush_guard);

        self.inner
            .stats
            .binary_archive_enabled
            .store(true, Ordering::Relaxed);
        self.inner
            .stats
            .binary_archive_loaded_shards
            .store(loaded_count as u64, Ordering::Relaxed);

        let mut flusher = self.flusher.lock();
        if flusher.is_none() {
            let inner = Arc::clone(&self.inner);
            match thread::Builder::new()
                .name("unbound-metal-pso-flush".into())
                .spawn(move || inner.run_flusher_loop())
            {
                Ok(handle) => *flusher = Some(handle),
                Err(err) => {
                    log::warn!("failed to spawn Metal binary archive flush thread: {err}");
                }
            }
        }

        Ok(loaded_count)
    }

    /// Synchronously serializes any newly compiled PSOs in the active write archive to a new
    /// atomic shard file on disk.
    pub(crate) fn flush_binary_archive(&self) -> Result<bool, String> {
        self.inner.flush_if_dirty()
    }

    /// Returns a cached `MTLLibrary` for `(msl_version, preserve_invariance, source)` or compiles
    /// and caches it via `newLibraryWithSource:options:error:`.
    pub(crate) fn get_or_compile_library(
        &self,
        device: &ProtocolObject<dyn MTLDevice>,
        msl_version: MTLLanguageVersion,
        preserve_invariance: bool,
        source: &str,
    ) -> Result<Retained<ProtocolObject<dyn MTLLibrary>>, Retained<NSError>> {
        let version_raw = msl_version.0 as u64;
        let cache_enabled = self.inner.library_cache_enabled.load(Ordering::Relaxed);
        if cache_enabled {
            if let Some(cached) =
                self.inner
                    .libraries
                    .lock()
                    .get(version_raw, preserve_invariance, source)
            {
                self.inner
                    .stats
                    .library_hits
                    .fetch_add(1, Ordering::Relaxed);
                return Ok(cached);
            }
        }

        let start = Instant::now();
        let options = MTLCompileOptions::new();
        options.setLanguageVersion(msl_version);
        if preserve_invariance && available!(macos = 11.0, ios = 13.0, tvos = 14.0, visionos = 1.0)
        {
            options.setPreserveInvariance(true);
        }

        let library =
            device.newLibraryWithSource_options_error(&NSString::from_str(source), Some(&options));
        let elapsed_ns = start.elapsed().as_nanos() as u64;
        self.inner.record_library_ns(elapsed_ns);

        let library = library?;
        self.inner
            .stats
            .library_misses
            .fetch_add(1, Ordering::Relaxed);
        if cache_enabled {
            self.inner.libraries.lock().insert(
                version_raw,
                preserve_invariance,
                alloc::borrow::ToOwned::to_owned(source),
                library.clone(),
            );
        }
        Ok(library)
    }

    /// Creates a standard `MTLRenderPipelineState`, consulting read-only shards first (lock-free),
    /// then the active write archive, and adding misses to the fresh session write archive.
    pub(crate) fn create_render_pipeline_state(
        &self,
        device: &ProtocolObject<dyn MTLDevice>,
        descriptor: &MTLRenderPipelineDescriptor,
    ) -> Result<Retained<ProtocolObject<dyn MTLRenderPipelineState>>, Retained<NSError>> {
        let start = Instant::now();
        let archive_enabled = self
            .inner
            .stats
            .binary_archive_enabled
            .load(Ordering::Relaxed);

        if archive_enabled {
            // Phase 1: Lock-free lookup across immutable read-only shards.
            let readonly = self.inner.read_archives_snapshot();
            if !readonly.is_empty() {
                let refs: Vec<&ProtocolObject<dyn MTLBinaryArchive>> =
                    readonly.iter().map(|a| a.0.as_ref()).collect();
                let archives = NSArray::from_slice(&refs);
                descriptor.setBinaryArchives(Some(&archives));
                if let Ok(pso) = device
                    .newRenderPipelineStateWithDescriptor_options_reflection_error(
                        descriptor,
                        MTLPipelineOption::FailOnBinaryArchiveMiss,
                        None,
                    )
                {
                    let elapsed_ns = start.elapsed().as_nanos() as u64;
                    self.inner
                        .stats
                        .render_pso_hits
                        .fetch_add(1, Ordering::Relaxed);
                    self.inner.record_render_pso_ns(elapsed_ns);
                    return Ok(pso);
                }
                descriptor.setBinaryArchives(None);
            }

            // Phase 2: Check the current session's write archive (never locked by disk I/O).
            {
                let guard = self.inner.write_archive.read();
                if let Some(ref active) = *guard {
                    if active.entries_added > 0 {
                        let archives = NSArray::from_slice(&[active.archive.0.as_ref()]);
                        descriptor.setBinaryArchives(Some(&archives));
                        if let Ok(pso) = device
                            .newRenderPipelineStateWithDescriptor_options_reflection_error(
                                descriptor,
                                MTLPipelineOption::FailOnBinaryArchiveMiss,
                                None,
                            )
                        {
                            let elapsed_ns = start.elapsed().as_nanos() as u64;
                            self.inner
                                .stats
                                .render_pso_hits
                                .fetch_add(1, Ordering::Relaxed);
                            self.inner.record_render_pso_ns(elapsed_ns);
                            return Ok(pso);
                        }
                        descriptor.setBinaryArchives(None);
                    }
                }
            }
        }

        // Phase 3: Compile normally with NO locks held.
        let pso = device.newRenderPipelineStateWithDescriptor_error(descriptor)?;
        self.inner
            .stats
            .render_pso_misses
            .fetch_add(1, Ordering::Relaxed);

        if archive_enabled {
            let mut guard = self.inner.write_archive.write();
            if let Some(ref mut active) = *guard {
                match active
                    .archive
                    .0
                    .addRenderPipelineFunctionsWithDescriptor_error(descriptor)
                {
                    Ok(()) => {
                        active.entries_added += 1;
                        self.inner
                            .stats
                            .archive_additions
                            .fetch_add(1, Ordering::Relaxed);
                        self.inner.signal_dirty();
                    }
                    Err(err) => {
                        self.inner
                            .stats
                            .archive_add_errors
                            .fetch_add(1, Ordering::Relaxed);
                        log::debug!(
                            "MTLBinaryArchive addRenderPipelineFunctionsWithDescriptor failed: {err}"
                        );
                    }
                }
            }
        }

        let elapsed_ns = start.elapsed().as_nanos() as u64;
        self.inner.record_render_pso_ns(elapsed_ns);
        Ok(pso)
    }

    /// Creates a mesh `MTLRenderPipelineState`, consulting and populating the binary archive.
    pub(crate) fn create_mesh_render_pipeline_state(
        &self,
        device: &ProtocolObject<dyn MTLDevice>,
        descriptor: &MTLMeshRenderPipelineDescriptor,
    ) -> Result<Retained<ProtocolObject<dyn MTLRenderPipelineState>>, Retained<NSError>> {
        let start = Instant::now();
        let archive_enabled = self
            .inner
            .stats
            .binary_archive_enabled
            .load(Ordering::Relaxed);

        if archive_enabled {
            let readonly = self.inner.read_archives_snapshot();
            if !readonly.is_empty() {
                let refs: Vec<&ProtocolObject<dyn MTLBinaryArchive>> =
                    readonly.iter().map(|a| a.0.as_ref()).collect();
                let archives = NSArray::from_slice(&refs);
                descriptor.setBinaryArchives(Some(&archives));
                if let Ok(pso) = device
                    .newRenderPipelineStateWithMeshDescriptor_options_reflection_error(
                        descriptor,
                        MTLPipelineOption::FailOnBinaryArchiveMiss,
                        None,
                    )
                {
                    let elapsed_ns = start.elapsed().as_nanos() as u64;
                    self.inner
                        .stats
                        .render_pso_hits
                        .fetch_add(1, Ordering::Relaxed);
                    self.inner.record_render_pso_ns(elapsed_ns);
                    return Ok(pso);
                }
                descriptor.setBinaryArchives(None);
            }

            {
                let guard = self.inner.write_archive.read();
                if let Some(ref active) = *guard {
                    if active.entries_added > 0 {
                        let archives = NSArray::from_slice(&[active.archive.0.as_ref()]);
                        descriptor.setBinaryArchives(Some(&archives));
                        if let Ok(pso) = device
                            .newRenderPipelineStateWithMeshDescriptor_options_reflection_error(
                                descriptor,
                                MTLPipelineOption::FailOnBinaryArchiveMiss,
                                None,
                            )
                        {
                            let elapsed_ns = start.elapsed().as_nanos() as u64;
                            self.inner
                                .stats
                                .render_pso_hits
                                .fetch_add(1, Ordering::Relaxed);
                            self.inner.record_render_pso_ns(elapsed_ns);
                            return Ok(pso);
                        }
                        descriptor.setBinaryArchives(None);
                    }
                }
            }
        }

        let pso = device.newRenderPipelineStateWithMeshDescriptor_options_reflection_error(
            descriptor,
            MTLPipelineOption::empty(),
            None,
        )?;
        self.inner
            .stats
            .render_pso_misses
            .fetch_add(1, Ordering::Relaxed);

        if archive_enabled {
            let mut guard = self.inner.write_archive.write();
            if let Some(ref mut active) = *guard {
                match active
                    .archive
                    .0
                    .addMeshRenderPipelineFunctionsWithDescriptor_error(descriptor)
                {
                    Ok(()) => {
                        active.entries_added += 1;
                        self.inner
                            .stats
                            .archive_additions
                            .fetch_add(1, Ordering::Relaxed);
                        self.inner.signal_dirty();
                    }
                    Err(err) => {
                        self.inner
                            .stats
                            .archive_add_errors
                            .fetch_add(1, Ordering::Relaxed);
                        log::debug!(
                            "MTLBinaryArchive addMeshRenderPipelineFunctionsWithDescriptor failed: {err}"
                        );
                    }
                }
            }
        }

        let elapsed_ns = start.elapsed().as_nanos() as u64;
        self.inner.record_render_pso_ns(elapsed_ns);
        Ok(pso)
    }

    /// Creates a `MTLComputePipelineState`, consulting read-only shards first (lock-free),
    /// then the active write archive, and adding misses to the fresh session write archive.
    pub(crate) fn create_compute_pipeline_state(
        &self,
        device: &ProtocolObject<dyn MTLDevice>,
        descriptor: &MTLComputePipelineDescriptor,
    ) -> Result<Retained<ProtocolObject<dyn MTLComputePipelineState>>, Retained<NSError>> {
        let start = Instant::now();
        let archive_enabled = self
            .inner
            .stats
            .binary_archive_enabled
            .load(Ordering::Relaxed);

        if archive_enabled {
            let readonly = self.inner.read_archives_snapshot();
            if !readonly.is_empty() {
                let refs: Vec<&ProtocolObject<dyn MTLBinaryArchive>> =
                    readonly.iter().map(|a| a.0.as_ref()).collect();
                let archives = NSArray::from_slice(&refs);
                descriptor.setBinaryArchives(Some(&archives));
                if let Ok(pso) = device
                    .newComputePipelineStateWithDescriptor_options_reflection_error(
                        descriptor,
                        MTLPipelineOption::FailOnBinaryArchiveMiss,
                        None,
                    )
                {
                    let elapsed_ns = start.elapsed().as_nanos() as u64;
                    self.inner
                        .stats
                        .compute_pso_hits
                        .fetch_add(1, Ordering::Relaxed);
                    self.inner.record_compute_pso_ns(elapsed_ns);
                    return Ok(pso);
                }
                descriptor.setBinaryArchives(None);
            }

            {
                let guard = self.inner.write_archive.read();
                if let Some(ref active) = *guard {
                    if active.entries_added > 0 {
                        let archives = NSArray::from_slice(&[active.archive.0.as_ref()]);
                        descriptor.setBinaryArchives(Some(&archives));
                        if let Ok(pso) = device
                            .newComputePipelineStateWithDescriptor_options_reflection_error(
                                descriptor,
                                MTLPipelineOption::FailOnBinaryArchiveMiss,
                                None,
                            )
                        {
                            let elapsed_ns = start.elapsed().as_nanos() as u64;
                            self.inner
                                .stats
                                .compute_pso_hits
                                .fetch_add(1, Ordering::Relaxed);
                            self.inner.record_compute_pso_ns(elapsed_ns);
                            return Ok(pso);
                        }
                        descriptor.setBinaryArchives(None);
                    }
                }
            }
        }

        let pso = device.newComputePipelineStateWithDescriptor_options_reflection_error(
            descriptor,
            MTLPipelineOption::empty(),
            None,
        )?;
        self.inner
            .stats
            .compute_pso_misses
            .fetch_add(1, Ordering::Relaxed);

        if archive_enabled {
            let mut guard = self.inner.write_archive.write();
            if let Some(ref mut active) = *guard {
                match active
                    .archive
                    .0
                    .addComputePipelineFunctionsWithDescriptor_error(descriptor)
                {
                    Ok(()) => {
                        active.entries_added += 1;
                        self.inner
                            .stats
                            .archive_additions
                            .fetch_add(1, Ordering::Relaxed);
                        self.inner.signal_dirty();
                    }
                    Err(err) => {
                        self.inner
                            .stats
                            .archive_add_errors
                            .fetch_add(1, Ordering::Relaxed);
                        log::debug!(
                            "MTLBinaryArchive addComputePipelineFunctionsWithDescriptor failed: {err}"
                        );
                    }
                }
            }
        }

        let elapsed_ns = start.elapsed().as_nanos() as u64;
        self.inner.record_compute_pso_ns(elapsed_ns);
        Ok(pso)
    }
}
