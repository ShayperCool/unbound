//! On-demand chunked UnityFS reader, globally bounded LRU decoded-block cache, lazy streaming
//! LZMA block reader, and streaming / parallel CRC-32 verification helpers.

use std::collections::BTreeMap;
#[cfg(unix)]
use std::fs::File;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result};
use rustc_hash::FxHashMap;

use super::compression::{decompress_into, decompress_lzma_range, stream_lzma_from_reader};
#[cfg(unix)]
use super::layout::read_exact_at_offset;
use super::layout::{Block, CrcMismatch, Layout};
#[cfg(feature = "parallel")]
use super::layout::{PARALLEL_BLOCK_THRESHOLD, PARALLEL_BYTES_THRESHOLD};

/// Default maximum uncompressed bytes kept across ALL open lazy `Archive`s in the global bounded
/// LRU decoded-block cache (prevents O(N_bundles * 16 MiB) RAM blowup with hundreds of
/// Addressables).
pub(super) const GLOBAL_CHUNK_CACHE_MAX_BYTES: usize = 16 * 1024 * 1024;
/// Maximum uncompressed bytes kept across ALL open lazy `Archive`s in unlinked temporary spill
/// files for oversized LZMA blocks (`block.size > global_block_cache_budget()`). Eliminates
/// O(N * BlockSize) re-decompression from byte 0 while keeping heap RAM residency at 0 bytes and
/// bounding temporary disk space.
#[cfg(unix)]
const GLOBAL_LZMA_SPILL_MAX_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum uncompressed bytes decompressed per streaming batch during chunked CRC verification.
const CRC_VERIFY_BATCH_BYTES: usize = 4 * 1024 * 1024;
/// Maximum uncompressed bytes read per batch for large multi-block file range reads (`span >= 4`),
/// bounding temporary compressed I/O scratch buffers to ~4 MiB even for 50+ MiB `.resS` slices.
const READ_RANGE_BATCH_BYTES: usize = 4 * 1024 * 1024;

pub(super) enum ChunkSource {
    #[cfg(unix)]
    File {
        file: File,
        base_offset: u64,
    },
    Memory(Vec<u8>),
}

impl ChunkSource {
    pub(super) fn backing_bytes(&self) -> usize {
        match self {
            #[cfg(unix)]
            ChunkSource::File { .. } => 0,
            ChunkSource::Memory(bytes) => bytes.len(),
        }
    }

    #[cfg(unix)]
    fn read_exact_at(&self, rel_offset: u64, dst: &mut [u8]) -> Result<()> {
        match self {
            #[cfg(unix)]
            ChunkSource::File { file, base_offset } => {
                read_exact_at_offset(file, base_offset + rel_offset, dst)
            }
            ChunkSource::Memory(bytes) => {
                let start = usize::try_from(rel_offset).context("truncated bundle")?;
                let end = start.checked_add(dst.len()).context("truncated bundle")?;
                let src = bytes.get(start..end).context("truncated bundle")?;
                dst.copy_from_slice(src);
                Ok(())
            }
        }
    }

    fn reader_at(&self, rel_offset: u64, len: usize) -> ChunkSourceReader<'_> {
        ChunkSourceReader {
            source: self,
            cursor: rel_offset,
            remaining: len,
        }
    }
}

/// Sequential `std::io::Read` adapter over a byte span in a [`ChunkSource`], allowing streaming
/// LZMA decompression directly from a file descriptor without loading the full compressed block.
struct ChunkSourceReader<'a> {
    source: &'a ChunkSource,
    cursor: u64,
    remaining: usize,
}

impl Read for ChunkSourceReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.remaining == 0 || buf.is_empty() {
            return Ok(0);
        }
        let to_read = buf.len().min(self.remaining);
        match self.source {
            ChunkSource::Memory(bytes) => {
                let start = usize::try_from(self.cursor).map_err(|_| {
                    std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "truncated bundle")
                })?;
                let end = start.checked_add(to_read).ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "truncated bundle")
                })?;
                let src = bytes.get(start..end).ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "truncated bundle")
                })?;
                buf[..to_read].copy_from_slice(src);
                self.cursor += to_read as u64;
                self.remaining -= to_read;
                Ok(to_read)
            }
            #[cfg(unix)]
            ChunkSource::File { file, base_offset } => {
                use std::os::unix::fs::FileExt;
                let file_offset = base_offset.checked_add(self.cursor).ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "bundle offset overflow")
                })?;
                let n = loop {
                    match file.read_at(&mut buf[..to_read], file_offset) {
                        Ok(n) => break n,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(e) => return Err(e),
                    }
                };
                self.cursor += n as u64;
                self.remaining -= n;
                Ok(n)
            }
        }
    }
}

type BlockCacheKey = (u64, usize);

/// Globally bounded LRU cache of decoded UnityFS data blocks shared across all open lazy
/// [`super::Archive`] instances.
pub(super) struct GlobalBlockCache {
    entries: FxHashMap<BlockCacheKey, (u64, Arc<[u8]>)>,
    lru: BTreeMap<u64, BlockCacheKey>,
    clock: u64,
    pub(super) bytes: usize,
    max_bytes: usize,
}

impl Default for GlobalBlockCache {
    fn default() -> Self {
        Self::with_max_bytes(GLOBAL_CHUNK_CACHE_MAX_BYTES)
    }
}

impl GlobalBlockCache {
    pub(super) fn with_max_bytes(max_bytes: usize) -> Self {
        Self {
            entries: FxHashMap::default(),
            lru: BTreeMap::new(),
            clock: 0,
            bytes: 0,
            max_bytes,
        }
    }

    pub(super) fn get(&mut self, key: BlockCacheKey) -> Option<Arc<[u8]>> {
        let (stamp, data) = self.entries.get_mut(&key)?;
        self.lru.remove(stamp);
        self.clock += 1;
        *stamp = self.clock;
        self.lru.insert(self.clock, key);
        Some(data.clone())
    }

    pub(super) fn insert(&mut self, key: BlockCacheKey, data: Arc<[u8]>) {
        if let Some((stamp, _)) = self.entries.get_mut(&key) {
            self.lru.remove(stamp);
            self.clock += 1;
            *stamp = self.clock;
            self.lru.insert(self.clock, key);
            return;
        }
        if data.len() > self.max_bytes {
            return;
        }
        while self.bytes.saturating_add(data.len()) > self.max_bytes {
            let Some((_, oldest)) = self.lru.pop_first() else {
                break;
            };
            if let Some((_, evicted)) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(evicted.len());
            }
        }
        self.clock += 1;
        self.bytes += data.len();
        self.entries.insert(key, (self.clock, data));
        self.lru.insert(self.clock, key);
    }

    pub(super) fn purge_archive(&mut self, archive_id: u64) -> usize {
        let mut reclaimed = 0usize;
        let lru = &mut self.lru;
        self.entries.retain(|&(id, _), (stamp, data)| {
            if id == archive_id {
                lru.remove(stamp);
                reclaimed += data.len();
                false
            } else {
                true
            }
        });
        self.bytes = self.bytes.saturating_sub(reclaimed);
        reclaimed
    }

    pub(super) fn evict_all(&mut self) -> usize {
        let reclaimed = self.bytes;
        self.entries.clear();
        self.lru.clear();
        self.bytes = 0;
        reclaimed
    }

    pub(super) fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    pub(super) fn set_max_bytes(&mut self, max_bytes: usize) {
        self.max_bytes = max_bytes;
        while self.bytes > self.max_bytes {
            let Some((_, oldest)) = self.lru.pop_first() else {
                break;
            };
            if let Some((_, evicted)) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(evicted.len());
            }
        }
    }

    pub(super) fn archive_bytes(&self, archive_id: u64) -> usize {
        self.entries
            .iter()
            .filter(|&(&(id, _), _)| id == archive_id)
            .map(|(_, (_, data))| data.len())
            .sum()
    }
}

fn global_block_cache() -> &'static Mutex<GlobalBlockCache> {
    static CACHE: OnceLock<Mutex<GlobalBlockCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(GlobalBlockCache::default()))
}

#[cfg(test)]
static OVERSIZED_LZMA_DECOMPRESS_COUNT: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
pub(super) fn oversized_lzma_decompress_count() -> u64 {
    OVERSIZED_LZMA_DECOMPRESS_COUNT.load(Ordering::Relaxed)
}

#[cfg(unix)]
pub(super) struct GlobalLzmaSpillCache {
    entries: FxHashMap<BlockCacheKey, (u64, u64, Arc<File>)>,
    lru: BTreeMap<u64, BlockCacheKey>,
    clock: u64,
    bytes: u64,
    max_bytes: u64,
}

#[cfg(unix)]
impl GlobalLzmaSpillCache {
    pub(super) fn new(max_bytes: u64) -> Self {
        Self {
            entries: FxHashMap::default(),
            lru: BTreeMap::new(),
            clock: 0,
            bytes: 0,
            max_bytes,
        }
    }

    pub(super) fn get(&mut self, key: BlockCacheKey) -> Option<Arc<File>> {
        let (stamp, _, file) = self.entries.get_mut(&key)?;
        self.lru.remove(stamp);
        self.clock += 1;
        *stamp = self.clock;
        self.lru.insert(self.clock, key);
        Some(file.clone())
    }

    pub(super) fn insert(&mut self, key: BlockCacheKey, size: u64, file: Arc<File>) {
        if let Some((stamp, _, _)) = self.entries.get_mut(&key) {
            self.lru.remove(stamp);
            self.clock += 1;
            *stamp = self.clock;
            self.lru.insert(self.clock, key);
            return;
        }
        if size > self.max_bytes {
            return;
        }
        while self.bytes.saturating_add(size) > self.max_bytes {
            let Some((_, oldest)) = self.lru.pop_first() else {
                break;
            };
            if let Some((_, evicted_size, _)) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(evicted_size);
            }
        }
        self.clock += 1;
        self.bytes += size;
        self.entries.insert(key, (self.clock, size, file));
        self.lru.insert(self.clock, key);
    }

    pub(super) fn purge_archive(&mut self, archive_id: u64) {
        let mut reclaimed = 0u64;
        let lru = &mut self.lru;
        self.entries.retain(|&(id, _), (stamp, size, _)| {
            if id == archive_id {
                lru.remove(stamp);
                reclaimed += *size;
                false
            } else {
                true
            }
        });
        self.bytes = self.bytes.saturating_sub(reclaimed);
    }

    pub(super) fn evict_all(&mut self) {
        self.entries.clear();
        self.lru.clear();
        self.bytes = 0;
    }

    #[cfg(test)]
    pub(super) fn cached_bytes(&self) -> u64 {
        self.bytes
    }
}

#[cfg(all(test, unix))]
pub(super) fn global_lzma_spill_cached_bytes() -> u64 {
    global_lzma_spill_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .cached_bytes()
}

#[cfg(unix)]
fn global_lzma_spill_cache() -> &'static Mutex<GlobalLzmaSpillCache> {
    static SPILL: OnceLock<Mutex<GlobalLzmaSpillCache>> = OnceLock::new();
    SPILL.get_or_init(|| Mutex::new(GlobalLzmaSpillCache::new(GLOBAL_LZMA_SPILL_MAX_BYTES)))
}

#[cfg(unix)]
pub(super) fn create_unlinked_spill_file() -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    static NEXT_SPILL_ID: AtomicU64 = AtomicU64::new(1);
    let dir = std::env::temp_dir();
    let pid = std::process::id();
    for _ in 0..16 {
        let seq = NEXT_SPILL_ID.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("unbound-lzma-spill-{pid}-{seq}.tmp"));
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => {
                let _ = std::fs::remove_file(&path);
                return Ok(file);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "failed to create unique LZMA spill file",
    ))
}

#[cfg(unix)]
struct SpillWriter<'a> {
    inner: std::io::BufWriter<&'a File>,
    io_failed: bool,
}

#[cfg(unix)]
impl Write for SpillWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self.inner.write(buf) {
            Ok(n) => Ok(n),
            Err(e) => {
                self.io_failed = true;
                Err(e)
            }
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self.inner.flush() {
            Ok(()) => Ok(()),
            Err(e) => {
                self.io_failed = true;
                Err(e)
            }
        }
    }
}

/// Returns the total uncompressed bytes currently retained in the global UnityFS decoded-block
/// LRU cache across all open lazy archives.
pub fn global_block_cache_bytes() -> usize {
    global_block_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .bytes
}

/// Returns the current maximum byte budget of the global UnityFS decoded-block LRU cache.
pub fn global_block_cache_budget() -> usize {
    global_block_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .max_bytes()
}

/// Updates the maximum byte budget of the global UnityFS decoded-block LRU cache, immediately
/// evicting least-recently-used blocks if the current residency exceeds `max_bytes`.
pub fn set_global_block_cache_budget(max_bytes: usize) {
    global_block_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .set_max_bytes(max_bytes);
}

/// Evicts all decoded blocks from the global UnityFS block cache, returning the number of bytes
/// released. Open lazy archives remain readable and re-decode blocks on demand if accessed again.
pub fn evict_global_block_cache() -> usize {
    #[cfg(unix)]
    global_lzma_spill_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .evict_all();
    global_block_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .evict_all()
}

fn next_chunked_archive_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub(super) struct ChunkedArchive {
    archive_id: u64,
    blocks: Vec<Block>,
    block_stored_offsets: Vec<u64>,
    block_uncompressed_offsets: Vec<u64>,
    total_uncompressed: u64,
    source: ChunkSource,
    #[cfg(unix)]
    lzma_spill_locks: Mutex<FxHashMap<usize, Arc<Mutex<()>>>>,
}

impl Drop for ChunkedArchive {
    fn drop(&mut self) {
        #[cfg(unix)]
        global_lzma_spill_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .purge_archive(self.archive_id);
        global_block_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .purge_archive(self.archive_id);
    }
}

impl ChunkedArchive {
    pub(super) fn new(layout: &Layout, total_uncompressed: u64, source: ChunkSource) -> Self {
        let mut stored_offsets = Vec::with_capacity(layout.blocks.len());
        let mut unpacked_offsets = Vec::with_capacity(layout.blocks.len());
        let mut stored_cursor = layout.data_start as u64;
        let mut unpacked_cursor = 0u64;
        for block in &layout.blocks {
            stored_offsets.push(stored_cursor);
            unpacked_offsets.push(unpacked_cursor);
            stored_cursor += u64::from(block.stored);
            unpacked_cursor += u64::from(block.size);
        }
        Self {
            archive_id: next_chunked_archive_id(),
            blocks: layout.blocks.clone(),
            block_stored_offsets: stored_offsets,
            block_uncompressed_offsets: unpacked_offsets,
            total_uncompressed,
            source,
            #[cfg(unix)]
            lzma_spill_locks: Mutex::new(FxHashMap::default()),
        }
    }

    pub(super) fn backing_bytes(&self) -> usize {
        self.source.backing_bytes()
    }

    pub(super) fn cached_block_bytes(&self) -> usize {
        global_block_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .archive_bytes(self.archive_id)
    }

    pub(super) fn evict_cached_blocks(&self) -> usize {
        #[cfg(unix)]
        global_lzma_spill_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .purge_archive(self.archive_id);
        global_block_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .purge_archive(self.archive_id)
    }

    #[cfg(unix)]
    fn get_or_spill_lzma_block(&self, idx: usize) -> Result<Option<Arc<File>>> {
        let key = (self.archive_id, idx);
        if let Some(hit) = global_lzma_spill_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
        {
            return Ok(Some(hit));
        }
        let block = self.blocks[idx];
        let unpacked_size = u64::from(block.size);
        if unpacked_size > GLOBAL_LZMA_SPILL_MAX_BYTES {
            return Ok(None);
        }

        let block_lock = {
            let mut locks = self
                .lzma_spill_locks
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            locks
                .entry(idx)
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let _guard = block_lock.lock().unwrap_or_else(|e| e.into_inner());

        if let Some(hit) = global_lzma_spill_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
        {
            return Ok(Some(hit));
        }

        let Ok(file) = create_unlinked_spill_file() else {
            return Ok(None);
        };
        #[cfg(test)]
        OVERSIZED_LZMA_DECOMPRESS_COUNT.fetch_add(1, Ordering::Relaxed);
        {
            let mut reader = self
                .source
                .reader_at(self.block_stored_offsets[idx], block.stored as usize);
            let mut writer = SpillWriter {
                inner: std::io::BufWriter::with_capacity(64 * 1024, &file),
                io_failed: false,
            };
            let res = stream_lzma_from_reader(&mut reader, block.size as usize, &mut writer);
            if writer.io_failed {
                return Ok(None);
            }
            res?;
            if writer.flush().is_err() {
                return Ok(None);
            }
        }
        let shared = Arc::new(file);
        global_lzma_spill_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, unpacked_size, shared.clone());
        Ok(Some(shared))
    }

    fn decode_cached_block(&self, idx: usize) -> Result<Arc<[u8]>> {
        let key = (self.archive_id, idx);
        if let Some(hit) = global_block_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
        {
            return Ok(hit);
        }
        let block = self.blocks[idx];
        // Allocate the shared `Arc<[u8]>` directly so decompressing into it avoids a redundant
        // full-block `Vec<u8> -> Arc<[u8]>` allocation and memcpy on every cache miss.
        // SAFETY: `Arc::new_zeroed_slice` zero-initializes every byte, which is valid for `u8`.
        let mut arc: Arc<[u8]> =
            unsafe { Arc::new_zeroed_slice(block.size as usize).assume_init() };
        let decoded = Arc::get_mut(&mut arc).expect("newly allocated Arc is unique");
        let compression = (block.flags & 0x3f) as u32;
        if compression == 1 {
            let mut reader = self
                .source
                .reader_at(self.block_stored_offsets[idx], block.stored as usize);
            let mut cursor = std::io::Cursor::new(decoded);
            stream_lzma_from_reader(&mut reader, block.size as usize, &mut cursor)?;
        } else {
            match &self.source {
                ChunkSource::Memory(bytes) => {
                    let start = self.block_stored_offsets[idx] as usize;
                    let end = start + block.stored as usize;
                    let src = bytes.get(start..end).context("truncated bundle")?;
                    decompress_into(src, compression, decoded)?;
                }
                #[cfg(unix)]
                ChunkSource::File { .. } => {
                    if compression == 0 {
                        self.source
                            .read_exact_at(self.block_stored_offsets[idx], decoded)?;
                    } else {
                        let mut raw = vec![0u8; block.stored as usize];
                        self.source
                            .read_exact_at(self.block_stored_offsets[idx], &mut raw)?;
                        decompress_into(&raw, compression, decoded)?;
                    }
                }
            }
        }
        global_block_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, arc.clone());
        Ok(arc)
    }

    fn read_large_non_lzma_span(
        &self,
        first: usize,
        last: usize,
        offset: u64,
        end: u64,
        size: usize,
    ) -> Result<Vec<u8>> {
        let mut out = vec![0u8; size];
        let mut out_pos = 0usize;
        let mut raw_batch: Vec<u8> = Vec::new();
        let mut idx = first;

        while idx <= last {
            let batch_start = idx;
            let mut batch_stored = 0usize;
            let mut batch_unpacked = 0usize;
            while idx <= last {
                let b = self.blocks[idx];
                let next_unpacked = batch_unpacked.saturating_add(b.size as usize);
                if idx > batch_start && next_unpacked > READ_RANGE_BATCH_BYTES {
                    break;
                }
                batch_stored = batch_stored
                    .checked_add(b.stored as usize)
                    .context("bundle read size overflow")?;
                batch_unpacked = next_unpacked;
                idx += 1;
            }
            let batch_end = idx - 1;
            let stored_start = self.block_stored_offsets[batch_start];
            let raw_slice: &[u8] = match &self.source {
                ChunkSource::Memory(bytes) => {
                    let start = usize::try_from(stored_start).context("truncated bundle")?;
                    let stop = start
                        .checked_add(batch_stored)
                        .context("truncated bundle")?;
                    bytes.get(start..stop).context("truncated bundle")?
                }
                #[cfg(unix)]
                ChunkSource::File { .. } => {
                    if raw_batch.len() < batch_stored {
                        raw_batch.resize(batch_stored, 0);
                    }
                    if batch_stored > 0 {
                        self.source
                            .read_exact_at(stored_start, &mut raw_batch[..batch_stored])?;
                    }
                    &raw_batch[..batch_stored]
                }
            };

            let first_skip = if batch_start == first {
                (offset - self.block_uncompressed_offsets[first]) as usize
            } else {
                0
            };
            let last_take = if batch_end == last {
                (end - self.block_uncompressed_offsets[last]) as usize
            } else {
                self.blocks[batch_end].size as usize
            };

            // Decompress partial leading block (if any), full interior blocks (parallelized when
            // rayon is enabled), and partial trailing block (if any).
            let mut cursor = 0usize;
            let mut full_start = batch_start;
            let first_partial = first_skip > 0
                || (batch_start == batch_end && last_take < self.blocks[batch_start].size as usize);
            if first_partial {
                let b = self.blocks[batch_start];
                let src = &raw_slice[cursor..cursor + b.stored as usize];
                cursor += b.stored as usize;
                let comp = (b.flags & 0x3f) as u32;
                let block_take_end = if batch_start == batch_end {
                    last_take
                } else {
                    b.size as usize
                };
                let take = block_take_end - first_skip;
                if comp == 0 && src.len() == b.size as usize {
                    out[out_pos..out_pos + take].copy_from_slice(&src[first_skip..block_take_end]);
                } else if first_skip == 0 && take == b.size as usize {
                    decompress_into(src, comp, &mut out[out_pos..out_pos + take])?;
                } else {
                    let mut tmp = vec![0u8; b.size as usize];
                    decompress_into(src, comp, &mut tmp)?;
                    out[out_pos..out_pos + take].copy_from_slice(&tmp[first_skip..block_take_end]);
                }
                out_pos += take;
                full_start = batch_start + 1;
            }

            let last_partial =
                full_start <= batch_end && last_take < self.blocks[batch_end].size as usize;
            let full_end_excl = if last_partial {
                batch_end
            } else {
                batch_end + 1
            };

            if full_start < full_end_excl {
                let full_bytes: usize = self.blocks[full_start..full_end_excl]
                    .iter()
                    .map(|b| b.size as usize)
                    .sum();
                let full_dst = &mut out[out_pos..out_pos + full_bytes];
                #[cfg(feature = "parallel")]
                let use_parallel = (full_end_excl - full_start) >= PARALLEL_BLOCK_THRESHOLD
                    && full_bytes >= PARALLEL_BYTES_THRESHOLD;
                #[cfg(not(feature = "parallel"))]
                let use_parallel = false;

                if use_parallel {
                    #[cfg(feature = "parallel")]
                    {
                        use rayon::prelude::*;
                        let mut tasks: Vec<(&[u8], u32, &mut [u8])> =
                            Vec::with_capacity(full_end_excl - full_start);
                        let mut rest = full_dst;
                        for b in &self.blocks[full_start..full_end_excl] {
                            let src = &raw_slice[cursor..cursor + b.stored as usize];
                            cursor += b.stored as usize;
                            let (dst, tail) = rest.split_at_mut(b.size as usize);
                            rest = tail;
                            tasks.push((src, (b.flags & 0x3f) as u32, dst));
                        }
                        tasks
                            .into_par_iter()
                            .try_for_each(|(src, comp, dst)| decompress_into(src, comp, dst))?;
                    }
                } else {
                    let mut rest = full_dst;
                    for b in &self.blocks[full_start..full_end_excl] {
                        let src = &raw_slice[cursor..cursor + b.stored as usize];
                        cursor += b.stored as usize;
                        let (dst, tail) = rest.split_at_mut(b.size as usize);
                        rest = tail;
                        decompress_into(src, (b.flags & 0x3f) as u32, dst)?;
                    }
                }
                out_pos += full_bytes;
            }

            if last_partial {
                let b = self.blocks[batch_end];
                let src = &raw_slice[cursor..cursor + b.stored as usize];
                let comp = (b.flags & 0x3f) as u32;
                if comp == 0 && src.len() == b.size as usize {
                    out[out_pos..out_pos + last_take].copy_from_slice(&src[..last_take]);
                } else {
                    let mut tmp = vec![0u8; b.size as usize];
                    decompress_into(src, comp, &mut tmp)?;
                    out[out_pos..out_pos + last_take].copy_from_slice(&tmp[..last_take]);
                }
                out_pos += last_take;
            }
        }
        debug_assert_eq!(out_pos, size);
        Ok(out)
    }

    pub(super) fn read_range(&self, offset: u64, size: usize) -> Result<Vec<u8>> {
        if size == 0 {
            return Ok(Vec::new());
        }
        let end = offset
            .checked_add(size as u64)
            .filter(|&e| e <= self.total_uncompressed)
            .context("bundle slice lies past the data")?;
        let first = self
            .block_uncompressed_offsets
            .partition_point(|&start| start <= offset)
            .saturating_sub(1);
        let last = self
            .block_uncompressed_offsets
            .partition_point(|&start| start < end)
            .saturating_sub(1);

        let span = last - first + 1;
        let has_lzma = self.blocks[first..=last]
            .iter()
            .any(|b| (b.flags & 0x3f) == 1);
        // Large contiguous non-LZ4-thrashed reads (e.g. a multi-MB serialized CAB file or texture
        // stream) read and decompress in bounded 4 MiB batches without thrashing the LRU cache.
        if span >= 4 && !has_lzma {
            return self.read_large_non_lzma_span(first, last, offset, end, size);
        }

        // Small chunked reads (1..3 blocks) or LZMA blocks: use zero-copy for uncompressed memory
        // blocks, bounded LRU cache when blocks fit in budget, and direct prefix/range streaming
        // for oversized LZMA blocks that exceed the global cache budget.
        let mut out = Vec::with_capacity(size);
        let mut remaining = size;
        let mut cur_offset = offset;
        for idx in first..=last {
            let block = self.blocks[idx];
            if block.size == 0 {
                continue;
            }
            let block_start = self.block_uncompressed_offsets[idx];
            let in_block = (cur_offset - block_start) as usize;
            let take = remaining.min(block.size as usize - in_block);
            let compression = (block.flags & 0x3f) as u32;

            // Uncompressed blocks already in an owned memory buffer need no copy or block cache slot.
            if compression == 0
                && let ChunkSource::Memory(bytes) = &self.source
            {
                let start = self.block_stored_offsets[idx] as usize + in_block;
                let src = bytes.get(start..start + take).context("truncated bundle")?;
                out.extend_from_slice(src);
                cur_offset += take as u64;
                remaining -= take;
                continue;
            }

            // Oversized LZMA block (> global cache budget): neither `insert` nor `set_max_bytes`
            // ever retains oversized blocks in RAM. Decompress once into a bounded unlinked
            // temporary spill file so subsequent sequential/random reads use O(1) `pread` with
            // zero heap residency; fall back to direct prefix streaming if spilling is unavailable.
            if compression == 1 && (block.size as usize) > global_block_cache_budget() {
                let old_len = out.len();
                out.resize(old_len + take, 0);
                #[cfg(unix)]
                if let Some(spilled) = self.get_or_spill_lzma_block(idx)? {
                    read_exact_at_offset(
                        &spilled,
                        in_block as u64,
                        &mut out[old_len..old_len + take],
                    )?;
                    cur_offset += take as u64;
                    remaining -= take;
                    continue;
                }
                #[cfg(test)]
                OVERSIZED_LZMA_DECOMPRESS_COUNT.fetch_add(1, Ordering::Relaxed);
                let mut reader = self
                    .source
                    .reader_at(self.block_stored_offsets[idx], block.stored as usize);
                decompress_lzma_range(
                    &mut reader,
                    block.size as usize,
                    in_block,
                    &mut out[old_len..old_len + take],
                )?;
                cur_offset += take as u64;
                remaining -= take;
                continue;
            }

            let block_data = self.decode_cached_block(idx)?;
            out.extend_from_slice(&block_data[in_block..in_block + take]);
            cur_offset += take as u64;
            remaining -= take;
        }
        Ok(out)
    }
}

pub(super) enum CrcSpanSource<'a> {
    Memory {
        data: &'a [u8],
        base: usize,
    },
    #[cfg(unix)]
    File {
        file: &'a File,
        blocks_base: u64,
    },
}

struct CrcSourceReader<'a> {
    source: &'a CrcSpanSource<'a>,
    cursor: u64,
    remaining: usize,
}

impl Read for CrcSourceReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.remaining == 0 || buf.is_empty() {
            return Ok(0);
        }
        let to_read = buf.len().min(self.remaining);
        match self.source {
            CrcSpanSource::Memory { data, base } => {
                let cursor_usize = usize::try_from(self.cursor).map_err(|_| {
                    std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "truncated bundle")
                })?;
                let start = base.checked_add(cursor_usize).ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "truncated bundle")
                })?;
                let end = start.checked_add(to_read).ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "truncated bundle")
                })?;
                let src = data.get(start..end).ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "truncated bundle")
                })?;
                buf[..to_read].copy_from_slice(src);
                self.cursor += to_read as u64;
                self.remaining -= to_read;
                Ok(to_read)
            }
            #[cfg(unix)]
            CrcSpanSource::File { file, blocks_base } => {
                use std::os::unix::fs::FileExt;
                let file_offset = blocks_base.checked_add(self.cursor).ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "bundle offset overflow")
                })?;
                let n = loop {
                    match file.read_at(&mut buf[..to_read], file_offset) {
                        Ok(n) => break n,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(e) => return Err(e),
                    }
                };
                self.cursor += n as u64;
                self.remaining -= n;
                Ok(n)
            }
        }
    }
}

struct CrcWriter<'a>(&'a mut crc32fast::Hasher);

impl Write for CrcWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.update(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl CrcSpanSource<'_> {
    fn read_span<'s>(&'s self, rel: u64, len: usize, scratch: &'s mut Vec<u8>) -> Result<&'s [u8]> {
        match self {
            Self::Memory { data, base } => {
                let start = *base + usize::try_from(rel).context("truncated bundle")?;
                let end = start.checked_add(len).context("truncated bundle")?;
                data.get(start..end).context("truncated bundle")
            }
            #[cfg(unix)]
            Self::File { file, blocks_base } => {
                if scratch.len() < len {
                    scratch.resize(len, 0);
                }
                if len > 0 {
                    read_exact_at_offset(file, *blocks_base + rel, &mut scratch[..len])?;
                }
                Ok(&scratch[..len])
            }
        }
    }
}

pub(super) fn verify_crc_chunked_blocks(
    blocks: &[Block],
    source: &CrcSpanSource<'_>,
    crc: u32,
) -> Result<()> {
    if crc == 0 {
        return Ok(());
    }
    let mut combined = crc32fast::Hasher::new();
    let mut idx = 0usize;
    let mut stored_cursor = 0u64;
    let mut stored_scratch: Vec<u8> = Vec::new();
    let mut unpacked_scratch: Vec<u8> = Vec::new();
    while idx < blocks.len() {
        // Stream LZMA blocks directly into the CRC hasher using a bounded 64 KiB scratch buffer
        // so verifying CRC on a 100 MiB LZMA archive never materializes its uncompressed stream.
        if (blocks[idx].flags & 0x3f) == 1 {
            let b = blocks[idx];
            let mut reader = CrcSourceReader {
                source,
                cursor: stored_cursor,
                remaining: b.stored as usize,
            };
            let mut crc_writer = CrcWriter(&mut combined);
            stream_lzma_from_reader(&mut reader, b.size as usize, &mut crc_writer)?;
            stored_cursor += u64::from(b.stored);
            idx += 1;
            continue;
        }

        let batch_start = idx;
        let batch_stored_start = stored_cursor;
        let mut batch_stored = 0usize;
        let mut batch_unpacked = 0usize;
        while idx < blocks.len() && (blocks[idx].flags & 0x3f) != 1 {
            let b = blocks[idx];
            let next_unpacked = batch_unpacked.saturating_add(b.size as usize);
            if idx > batch_start && next_unpacked > CRC_VERIFY_BATCH_BYTES {
                break;
            }
            batch_stored = batch_stored
                .checked_add(b.stored as usize)
                .context("bundle size overflow")?;
            batch_unpacked = next_unpacked;
            stored_cursor += u64::from(b.stored);
            idx += 1;
        }
        let batch = &blocks[batch_start..idx];
        let raw_span = source.read_span(batch_stored_start, batch_stored, &mut stored_scratch)?;
        let all_uncompressed = batch.iter().all(|b| (b.flags & 0x3f) == 0);
        if all_uncompressed {
            combined.update(raw_span);
            continue;
        }
        if unpacked_scratch.len() < batch_unpacked {
            unpacked_scratch.resize(batch_unpacked, 0);
        }
        let dst_slice = &mut unpacked_scratch[..batch_unpacked];

        #[cfg(feature = "parallel")]
        let use_parallel =
            batch.len() >= PARALLEL_BLOCK_THRESHOLD && batch_unpacked >= PARALLEL_BYTES_THRESHOLD;
        #[cfg(not(feature = "parallel"))]
        let use_parallel = false;

        if use_parallel {
            #[cfg(feature = "parallel")]
            {
                use rayon::prelude::*;
                let mut tasks: Vec<(&[u8], u32, &mut [u8])> = Vec::with_capacity(batch.len());
                let mut s_at = 0usize;
                let mut rest = dst_slice;
                for b in batch {
                    let s_len = b.stored as usize;
                    let src = &raw_span[s_at..s_at + s_len];
                    s_at += s_len;
                    let (dst, tail) = rest.split_at_mut(b.size as usize);
                    rest = tail;
                    tasks.push((src, (b.flags & 0x3f) as u32, dst));
                }
                let hashers: Vec<crc32fast::Hasher> = tasks
                    .into_par_iter()
                    .map(|(src, comp, dst)| -> Result<crc32fast::Hasher> {
                        decompress_into(src, comp, dst)?;
                        let mut h = crc32fast::Hasher::new();
                        h.update(dst);
                        Ok(h)
                    })
                    .collect::<Result<Vec<_>>>()?;
                for h in &hashers {
                    combined.combine(h);
                }
            }
        } else {
            let mut s_at = 0usize;
            let mut u_at = 0usize;
            for b in batch {
                let s_len = b.stored as usize;
                let u_len = b.size as usize;
                let src = &raw_span[s_at..s_at + s_len];
                s_at += s_len;
                let dst = &mut dst_slice[u_at..u_at + u_len];
                decompress_into(src, (b.flags & 0x3f) as u32, dst)?;
                combined.update(dst);
                u_at += u_len;
            }
        }
    }
    let actual = combined.finalize();
    if actual != crc {
        return Err(CrcMismatch {
            expected: crc,
            actual,
        }
        .into());
    }
    Ok(())
}

pub(super) fn verify_crc_slice(content: &[u8], crc: u32) -> Result<()> {
    if crc == 0 {
        return Ok(());
    }
    #[cfg(feature = "parallel")]
    let actual = if content.len() >= 1024 * 1024 {
        use rayon::prelude::*;
        let chunk_size = (content.len() / rayon::current_num_threads().max(1)).max(256 * 1024);
        let hashers: Vec<crc32fast::Hasher> = content
            .par_chunks(chunk_size)
            .map(|chunk| {
                let mut h = crc32fast::Hasher::new();
                h.update(chunk);
                h
            })
            .collect();
        let mut combined = crc32fast::Hasher::new();
        for h in &hashers {
            combined.combine(h);
        }
        combined.finalize()
    } else {
        crc32fast::hash(content)
    };
    #[cfg(not(feature = "parallel"))]
    let actual = crc32fast::hash(content);
    if actual != crc {
        return Err(CrcMismatch {
            expected: crc,
            actual,
        }
        .into());
    }
    Ok(())
}
