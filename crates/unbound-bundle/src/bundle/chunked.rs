//! On-demand chunked UnityFS reader, globally bounded decoded-block cache, and streaming /
//! parallel CRC-32 verification helpers.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
#[cfg(unix)]
use std::fs::File;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result};

use super::compression::decompress_into;
#[cfg(unix)]
use super::layout::read_exact_at_offset;
use super::layout::{Block, CrcMismatch, Layout};
#[cfg(feature = "parallel")]
use super::layout::{PARALLEL_BLOCK_THRESHOLD, PARALLEL_BYTES_THRESHOLD};

/// Maximum uncompressed bytes kept across ALL open chunked `Archive`s in the global bounded
/// decoded-block cache (prevents O(N_bundles * 16 MiB) RAM blowup with hundreds of Addressables).
pub(super) const GLOBAL_CHUNK_CACHE_MAX_BYTES: usize = 16 * 1024 * 1024;
/// Maximum uncompressed bytes decompressed per streaming batch during chunked CRC verification.
const CRC_VERIFY_BATCH_BYTES: usize = 4 * 1024 * 1024;

pub(super) enum ChunkSource {
    #[cfg(unix)]
    File {
        file: File,
        base_offset: u64,
    },
    Memory(Vec<u8>),
}

impl ChunkSource {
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
}

type BlockCacheKey = (u64, usize);

#[derive(Default)]
pub(super) struct GlobalBlockCache {
    entries: HashMap<BlockCacheKey, Arc<[u8]>>,
    order: VecDeque<BlockCacheKey>,
    pub(super) bytes: usize,
}

impl GlobalBlockCache {
    pub(super) fn get(&self, key: BlockCacheKey) -> Option<Arc<[u8]>> {
        self.entries.get(&key).cloned()
    }

    pub(super) fn insert(&mut self, key: BlockCacheKey, data: Arc<[u8]>) {
        if self.entries.contains_key(&key) || data.len() > GLOBAL_CHUNK_CACHE_MAX_BYTES {
            return;
        }
        while self.bytes + data.len() > GLOBAL_CHUNK_CACHE_MAX_BYTES {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(evicted) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(evicted.len());
            }
        }
        self.bytes += data.len();
        self.entries.insert(key, data);
        self.order.push_back(key);
    }

    pub(super) fn purge_archive(&mut self, archive_id: u64) {
        let mut removed = false;
        self.entries.retain(|&(id, _), data| {
            if id == archive_id {
                self.bytes = self.bytes.saturating_sub(data.len());
                removed = true;
                false
            } else {
                true
            }
        });
        if removed {
            self.order.retain(|&(id, _)| id != archive_id);
        }
    }
}

fn global_block_cache() -> &'static Mutex<GlobalBlockCache> {
    static CACHE: OnceLock<Mutex<GlobalBlockCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(GlobalBlockCache::default()))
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
}

impl Drop for ChunkedArchive {
    fn drop(&mut self) {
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
        }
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
        let mut decoded = vec![0u8; block.size as usize];
        let compression = (block.flags & 0x3f) as u32;
        match &self.source {
            ChunkSource::Memory(bytes) => {
                let start = self.block_stored_offsets[idx] as usize;
                let end = start + block.stored as usize;
                let src = bytes.get(start..end).context("truncated bundle")?;
                decompress_into(src, compression, &mut decoded)?;
            }
            #[cfg(unix)]
            ChunkSource::File { .. } => {
                if compression == 0 {
                    self.source
                        .read_exact_at(self.block_stored_offsets[idx], &mut decoded)?;
                } else {
                    let mut raw = vec![0u8; block.stored as usize];
                    self.source
                        .read_exact_at(self.block_stored_offsets[idx], &mut raw)?;
                    decompress_into(&raw, compression, &mut decoded)?;
                }
            }
        }
        let arc: Arc<[u8]> = Arc::from(decoded);
        global_block_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, arc.clone());
        Ok(arc)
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
        // Large contiguous reads (e.g. a multi-MB serialized CAB file or texture stream) read the
        // stored block span in one I/O and decompress across rayon without thrashing the block cache.
        if span >= 4 {
            let stored_start = self.block_stored_offsets[first];
            let stored_end = self.block_stored_offsets[last] + u64::from(self.blocks[last].stored);
            let raw_storage: Cow<'_, [u8]> = match &self.source {
                ChunkSource::Memory(bytes) => Cow::Borrowed(
                    bytes
                        .get(stored_start as usize..stored_end as usize)
                        .context("truncated bundle")?,
                ),
                #[cfg(unix)]
                ChunkSource::File { .. } => {
                    let stored_len = usize::try_from(stored_end - stored_start)
                        .context("bundle read size overflow")?;
                    let mut buf = vec![0u8; stored_len];
                    self.source.read_exact_at(stored_start, &mut buf)?;
                    Cow::Owned(buf)
                }
            };
            let raw_slice: &[u8] = &raw_storage;

            let mut out = vec![0u8; size];
            let first_block_start = self.block_uncompressed_offsets[first];
            let first_skip = (offset - first_block_start) as usize;
            let last_block_start = self.block_uncompressed_offsets[last];
            let last_take = (end - last_block_start) as usize;

            let first_len = self.blocks[first].size as usize - first_skip;
            let (first_dst, after_first) = out.split_at_mut(first_len);
            let last_is_full = last_take == self.blocks[last].size as usize;
            let (mid_dst, last_dst) = if last_is_full {
                (after_first, &mut [][..])
            } else {
                after_first.split_at_mut(after_first.len() - last_take)
            };

            // First block (possibly partial prefix).
            let mut cursor = 0usize;
            {
                let b = self.blocks[first];
                let src = &raw_slice[cursor..cursor + b.stored as usize];
                cursor += b.stored as usize;
                let comp = (b.flags & 0x3f) as u32;
                if first_skip == 0 {
                    decompress_into(src, comp, first_dst)?;
                } else {
                    let mut tmp = vec![0u8; b.size as usize];
                    decompress_into(src, comp, &mut tmp)?;
                    first_dst.copy_from_slice(&tmp[first_skip..]);
                }
            }

            // Full interior blocks (plus last block when it ends on a block boundary).
            let mid_end = if last_is_full { last + 1 } else { last };
            #[cfg(feature = "parallel")]
            {
                use rayon::prelude::*;
                let mut tasks: Vec<(&[u8], u32, &mut [u8])> =
                    Vec::with_capacity(mid_end - (first + 1));
                let mut rest = mid_dst;
                for b in &self.blocks[first + 1..mid_end] {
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
            #[cfg(not(feature = "parallel"))]
            {
                let mut rest = mid_dst;
                for b in &self.blocks[first + 1..mid_end] {
                    let src = &raw_slice[cursor..cursor + b.stored as usize];
                    cursor += b.stored as usize;
                    let (dst, tail) = rest.split_at_mut(b.size as usize);
                    rest = tail;
                    decompress_into(src, (b.flags & 0x3f) as u32, dst)?;
                }
            }

            // Partial trailing block, if any.
            if !last_is_full {
                let b = self.blocks[last];
                let src = &raw_slice[cursor..cursor + b.stored as usize];
                let mut tmp = vec![0u8; b.size as usize];
                decompress_into(src, (b.flags & 0x3f) as u32, &mut tmp)?;
                last_dst.copy_from_slice(&tmp[..last_take]);
            }
            return Ok(out);
        }

        // Small read (1..3 blocks): use bounded FIFO block cache so neighboring stream slices reuse
        // already-decompressed 128 KiB blocks.
        let mut out = Vec::with_capacity(size);
        let mut remaining = size;
        let mut cur_offset = offset;
        for idx in first..=last {
            let block_start = self.block_uncompressed_offsets[idx];
            let block_data = self.decode_cached_block(idx)?;
            let in_block = (cur_offset - block_start) as usize;
            let take = remaining.min(block_data.len() - in_block);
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
        let batch_start = idx;
        let batch_stored_start = stored_cursor;
        let mut batch_stored = 0usize;
        let mut batch_unpacked = 0usize;
        while idx < blocks.len() {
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
