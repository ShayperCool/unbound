//! Chunked solid `.udocpack` archive (`UDP1`) for standalone builds.
//!
//! Packs baked `.udoc` (`UYB3`/`UYB2`) scenes and YAML assets into a single `Stored` archive
//! with an O(1) path-indexed directory and bounded-size solid chunks. Grouping similar assets
//! and multi-scene payloads into shared chunks eliminates per-file ZIP DEFLATE 32 KiB window
//! isolation and deduplicates shared flattened prefabs across scenes while keeping mobile Peak
//! PSS bounded via on-demand random chunk reads (`pread` on Unix/Android) and a small LRU cache.
//!
//! Wire layout (`UDP1`):
//! - Header (24 bytes):
//!   - `[0..4]`   magic `b"UDP1"`
//!   - `[4..6]`   format version (`u16` LE, currently `2`)
//!   - `[6..8]`   flags (`u16` LE, reserved `0`)
//!   - `[8..16]`  `dir_offset` (`u64` LE)
//!   - `[16..20]` `dir_compressed_len` (`u32` LE)
//!   - `[20..24]` `dir_uncompressed_len` (`u32` LE)
//! - Payload chunks (`[24..dir_offset]`): concatenated compressed chunk payloads
//! - Compressed directory (`[dir_offset..dir_offset + dir_compressed_len]`): raw Deflate stream of:
//!   - `chunk_count: u32 LE`
//!   - `chunks[chunk_count]`: `offset: u64 LE`, `compressed_len: u32 LE`,
//!     `uncompressed_len: u32 LE`, `codec: u8` (0=Raw, 1=LZ4, 2=Deflate, 3=LZMA1, 4=Zstd),
//!     `flags: u8` (0), `reserved: u16 LE` (0)
//!   - `entry_count: u32 LE`
//!   - `entries[entry_count]`: `path_len: u16 LE`, `path_utf8`, `chunk_index: u32 LE`,
//!     `offset_in_chunk: u32 LE`, `uncompressed_len: u32 LE`

use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Write};
#[cfg(not(unix))]
use std::io::{Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use rustc_hash::FxHashMap;

use crate::bundle::compression::{
    compress_lz4_chunk, compress_lzma_with_dict, decompress_lzma_into, decompress_lzma_range,
};
use crate::udoc;

pub const UDOCPACK_MAGIC: &[u8; 4] = b"UDP1";
/// Bump whenever the `UDP1` container layout or default chunking/compression format changes so
/// cached `docs.udocpack` build artifacts invalidate cleanly.
pub const UDOCPACK_FORMAT_VERSION: u16 = 2;
const HEADER_LEN: usize = 24;
const MAX_DIRECTORY_BYTES: usize = 64 * 1024 * 1024;
const MAX_DECOMPRESSED_CHUNK_BYTES: usize = 256 * 1024 * 1024;
const DEFLATE_PREALLOC_MULTIPLIER: usize = 16;
const DEFLATE_PREALLOC_MIN: usize = 4096;

/// Default bounded LRU chunk cache limits on runtime readers (up to 16 chunks / 8 MiB total RAM,
/// and never caching individual chunks larger than 1 MiB so oversized standalone chunks and
/// multi-megabyte scene chunks stay transient while <= 1 MiB asset chunks cache cleanly).
pub const DEFAULT_MAX_CACHED_CHUNKS: usize = 16;
pub const DEFAULT_MAX_CACHED_BYTES: usize = 8 * 1024 * 1024;
const MAX_SINGLE_CACHED_CHUNK_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ChunkCodec {
    Raw = 0,
    Lz4 = 1,
    Deflate = 2,
    Lzma1 = 3,
    Zstd = 4,
}

impl ChunkCodec {
    fn from_u8(v: u8) -> Result<Self> {
        match v {
            0 => Ok(Self::Raw),
            1 => Ok(Self::Lz4),
            2 => Ok(Self::Deflate),
            3 => Ok(Self::Lzma1),
            4 => Ok(Self::Zstd),
            other => bail!("unsupported UDP1 chunk codec {other}"),
        }
    }
}

/// Packing strategy for [`UdocPackBuilder`].
#[derive(Debug, Clone, Copy)]
pub struct UdocPackConfig {
    /// Target uncompressed chunk size for non-scene YAML assets (prefabs, materials, anims, etc.).
    pub asset_chunk_target_bytes: usize,
    /// Target uncompressed chunk size for scene `.udoc` entries.
    pub scene_chunk_target_bytes: usize,
    /// Codec for non-scene asset chunks.
    pub asset_codec: ChunkCodec,
    /// Codec for scene chunks.
    pub scene_codec: ChunkCodec,
    /// Use LZ4-HC (`lz4-sys` level 9 when compiled with `lz4-hc`, else standard LZ4) for `Lz4` chunks.
    pub lz4_hc: bool,
    /// Maximum LZMA1 dictionary size (bytes) when `Lzma1` is selected.
    pub lzma_dict_bytes: u32,
    /// LZMA1 preset (`0..=9`) when `native-lzma` is enabled.
    pub lzma_preset: u32,
    /// Deflate level (`1..=9`) when `Deflate` is selected.
    pub deflate_level: u32,
    /// Zstandard compression level (`1..=22`) when `Zstd` is selected.
    pub zstd_level: i32,
}

impl UdocPackConfig {
    /// Mobile-optimized preset: Zstandard level 18 with 1 MiB asset chunks and 8 MiB scene chunks.
    /// Keeps cross-scene prefab deduplication and compact APK sizes close to LZMA1 while decoding
    /// at ~500+ MB/s on arm64 (streaming range reads for >1 MiB scene chunks avoid full-chunk RAM
    /// spikes, and <=1 MiB asset chunks stay warm inside the 16-chunk / 8 MiB runtime LRU cache).
    pub fn mobile() -> Self {
        Self {
            asset_chunk_target_bytes: 1024 * 1024,
            scene_chunk_target_bytes: 8 * 1024 * 1024,
            asset_codec: ChunkCodec::Zstd,
            scene_codec: ChunkCodec::Zstd,
            zstd_level: 18,
            ..Self::default()
        }
    }
}

impl Default for UdocPackConfig {
    fn default() -> Self {
        // Use LZMA1 when native C `liblzma` is compiled in (desktop/mobile host builders) for
        // cross-scene multi-megabyte dictionary deduplication; fall back to `Deflate` (`zlib-rs`)
        // otherwise because pure-Rust `lzma-rs` only encodes literals without LZ77 match finding.
        #[cfg(feature = "native-lzma")]
        let default_codec = ChunkCodec::Lzma1;
        #[cfg(not(feature = "native-lzma"))]
        let default_codec = ChunkCodec::Deflate;

        Self {
            asset_chunk_target_bytes: 1024 * 1024,
            scene_chunk_target_bytes: 8 * 1024 * 1024,
            asset_codec: default_codec,
            scene_codec: default_codec,
            lz4_hc: false,
            lzma_dict_bytes: 4 * 1024 * 1024,
            lzma_preset: 6,
            deflate_level: 6,
            zstd_level: 18,
        }
    }
}

/// Statistics returned after building a `UDP1` archive.
#[derive(Debug, Clone, Copy, Default)]
pub struct UdocPackStats {
    pub entry_count: usize,
    pub chunk_count: usize,
    pub total_uncompressed_bytes: u64,
    pub total_archive_bytes: u64,
}

struct PendingEntry {
    pack_path: String,
    payload: Vec<u8>,
}

/// Builder for `UDP1` chunked solid `.udocpack` archives.
pub struct UdocPackBuilder {
    config: UdocPackConfig,
    entries: Vec<PendingEntry>,
}

impl UdocPackBuilder {
    pub fn new(config: UdocPackConfig) -> Self {
        Self {
            config,
            entries: Vec::new(),
        }
    }

    /// Adds a `.udoc` entry (`pack_path` is the logical manifest path such as
    /// `"scenes/Level1.unity.udoc"` or `"assets/abc123.mat.udoc"`). Transparently unwraps `UDZ1` /
    /// `UDZ2` wrappers so chunks always compress raw `UYB3`/`UYB2` bytes once without
    /// double-compression.
    pub fn add_entry(&mut self, pack_path: impl Into<String>, udoc_bytes: Vec<u8>) -> Result<()> {
        let pack_path = pack_path.into();
        if pack_path.len() > u16::MAX as usize {
            bail!("UDP1 entry path exceeds u16::MAX bytes: {pack_path}");
        }
        let raw = udoc::decode_owned(udoc_bytes)
            .with_context(|| format!("validating .udoc entry {pack_path} for UDP1 pack"))?;
        self.entries.push(PendingEntry {
            pack_path,
            payload: raw,
        });
        Ok(())
    }

    /// Builds the `UDP1` archive into memory.
    pub fn finish_bytes(self) -> Result<(Vec<u8>, UdocPackStats)> {
        let mut out = Vec::new();
        let stats = self.write_to(&mut out)?;
        Ok((out, stats))
    }

    /// Builds and writes the `UDP1` archive to `path` atomically (via unique sibling temp file).
    pub fn write_to_file(self, path: &Path) -> Result<UdocPackStats> {
        static TMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let (bytes, stats) = self.finish_bytes()?;
        let seq = TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("docs.udocpack");
        let tmp = path.with_file_name(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));
        if let Err(err) = std::fs::write(&tmp, &bytes)
            .with_context(|| format!("writing temp UDP1 archive {}", tmp.display()))
        {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
        if let Err(err) = std::fs::rename(&tmp, path)
            .with_context(|| format!("renaming UDP1 archive to {}", path.display()))
        {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
        Ok(stats)
    }

    /// Builds and writes the `UDP1` archive to `writer`.
    pub fn write_to(mut self, writer: &mut impl Write) -> Result<UdocPackStats> {
        // Deduplicate by pack_path (last write wins) and sort into locality-friendly groups:
        // non-scene assets grouped by (extension, parent_dir, path), followed by scenes grouped
        // by (parent_dir, path) so repeated prefabs across scenes share one chunk dictionary.
        let mut dedup: FxHashMap<String, Vec<u8>> =
            FxHashMap::with_capacity_and_hasher(self.entries.len(), Default::default());
        for entry in self.entries.drain(..) {
            dedup.insert(entry.pack_path, entry.payload);
        }
        let mut ordered: Vec<(String, Vec<u8>)> = dedup.into_iter().collect();
        ordered.sort_by(|(a, _), (b, _)| entry_sort_key(a).cmp(&entry_sort_key(b)));

        struct ChunkPlan {
            codec: ChunkCodec,
            entries: Vec<(String, u32, u32)>,
            raw: Vec<u8>,
        }

        let mut plans: Vec<ChunkPlan> = Vec::new();
        let mut cur_is_scene: Option<bool> = None;
        let mut cur_raw = Vec::new();
        let mut cur_entries: Vec<(String, u32, u32)> = Vec::new();

        let flush_current = |plans: &mut Vec<ChunkPlan>,
                             cur_is_scene: &mut Option<bool>,
                             cur_raw: &mut Vec<u8>,
                             cur_entries: &mut Vec<(String, u32, u32)>,
                             cfg: &UdocPackConfig| {
            if cur_entries.is_empty() {
                return;
            }
            let codec = if cur_is_scene.unwrap_or(false) {
                cfg.scene_codec
            } else {
                cfg.asset_codec
            };
            plans.push(ChunkPlan {
                codec,
                entries: std::mem::take(cur_entries),
                raw: std::mem::take(cur_raw),
            });
            *cur_is_scene = None;
        };

        let mut total_uncompressed_bytes = 0u64;
        for (path, payload) in ordered {
            let is_scene = is_scene_pack_path(&path);
            let target = if is_scene {
                self.config.scene_chunk_target_bytes.max(1)
            } else {
                self.config.asset_chunk_target_bytes.max(1)
            };
            let payload_len_u32: u32 = payload
                .len()
                .try_into()
                .with_context(|| format!("UDP1 entry {path} exceeds 4 GiB"))?;
            total_uncompressed_bytes =
                total_uncompressed_bytes.saturating_add(payload.len() as u64);

            // Large entries get their own chunk so they never pollute shared chunks or the LRU cache.
            if payload.len() >= target {
                flush_current(
                    &mut plans,
                    &mut cur_is_scene,
                    &mut cur_raw,
                    &mut cur_entries,
                    &self.config,
                );
                plans.push(ChunkPlan {
                    codec: if is_scene {
                        self.config.scene_codec
                    } else {
                        self.config.asset_codec
                    },
                    entries: vec![(path, 0, payload_len_u32)],
                    raw: payload,
                });
                continue;
            }

            if cur_is_scene.is_some_and(|prev| prev != is_scene)
                || (!cur_entries.is_empty() && cur_raw.len() + payload.len() > target)
            {
                flush_current(
                    &mut plans,
                    &mut cur_is_scene,
                    &mut cur_raw,
                    &mut cur_entries,
                    &self.config,
                );
            }

            cur_is_scene = Some(is_scene);
            let offset_in_chunk: u32 = cur_raw
                .len()
                .try_into()
                .context("UDP1 chunk exceeds 4 GiB")?;
            cur_raw.extend_from_slice(&payload);
            cur_entries.push((path, offset_in_chunk, payload_len_u32));
        }
        flush_current(
            &mut plans,
            &mut cur_is_scene,
            &mut cur_raw,
            &mut cur_entries,
            &self.config,
        );

        let config = self.config;
        let compress_one =
            |plan: ChunkPlan| -> Result<(ChunkCodec, u32, Vec<u8>, Vec<(String, u32, u32)>)> {
                let raw_len: u32 = plan
                    .raw
                    .len()
                    .try_into()
                    .context("UDP1 chunk exceeds 4 GiB")?;
                let (codec, compressed) = compress_chunk(&plan.raw, plan.codec, &config)?;
                Ok((codec, raw_len, compressed, plan.entries))
            };

        #[cfg(feature = "parallel")]
        let compressed_chunks: Vec<_> = {
            use rayon::prelude::*;
            plans
                .into_par_iter()
                .map(compress_one)
                .collect::<Result<Vec<_>>>()?
        };
        #[cfg(not(feature = "parallel"))]
        let compressed_chunks: Vec<_> = plans
            .into_iter()
            .map(compress_one)
            .collect::<Result<Vec<_>>>()?;

        // Assemble directory & compute exact chunk file offsets.
        let mut dir_raw = Vec::new();
        let chunk_count_u32: u32 = compressed_chunks
            .len()
            .try_into()
            .context("too many UDP1 chunks")?;
        dir_raw.extend_from_slice(&chunk_count_u32.to_le_bytes());

        let mut offset = HEADER_LEN as u64;
        let mut total_entries = 0usize;
        for (codec, uncompressed_len, compressed, entries) in &compressed_chunks {
            let compressed_len: u32 = compressed
                .len()
                .try_into()
                .context("UDP1 compressed chunk exceeds 4 GiB")?;
            dir_raw.extend_from_slice(&offset.to_le_bytes());
            dir_raw.extend_from_slice(&compressed_len.to_le_bytes());
            dir_raw.extend_from_slice(&uncompressed_len.to_le_bytes());
            dir_raw.push(*codec as u8);
            dir_raw.push(0u8); // flags
            dir_raw.extend_from_slice(&0u16.to_le_bytes()); // reserved
            offset = offset
                .checked_add(u64::from(compressed_len))
                .context("UDP1 archive size overflow")?;
            total_entries += entries.len();
        }
        let entry_count_u32: u32 = total_entries.try_into().context("too many UDP1 entries")?;
        dir_raw.extend_from_slice(&entry_count_u32.to_le_bytes());
        for (chunk_idx, (_, _, _, entries)) in compressed_chunks.iter().enumerate() {
            let chunk_idx_u32 = chunk_idx as u32;
            for (path, off_in_chunk, len) in entries {
                let pb = path.as_bytes();
                let path_len_u16: u16 = pb
                    .len()
                    .try_into()
                    .context("UDP1 entry path exceeds u16::MAX bytes")?;
                dir_raw.extend_from_slice(&path_len_u16.to_le_bytes());
                dir_raw.extend_from_slice(pb);
                dir_raw.extend_from_slice(&chunk_idx_u32.to_le_bytes());
                dir_raw.extend_from_slice(&off_in_chunk.to_le_bytes());
                dir_raw.extend_from_slice(&len.to_le_bytes());
            }
        }

        let dir_compressed = deflate_compress(&dir_raw, 6)?;
        let dir_offset = offset;
        let dir_compressed_len: u32 = dir_compressed
            .len()
            .try_into()
            .context("UDP1 directory exceeds 4 GiB")?;
        let dir_uncompressed_len: u32 = dir_raw
            .len()
            .try_into()
            .context("UDP1 directory exceeds 4 GiB")?;

        let mut header = [0u8; HEADER_LEN];
        header[0..4].copy_from_slice(UDOCPACK_MAGIC);
        header[4..6].copy_from_slice(&UDOCPACK_FORMAT_VERSION.to_le_bytes());
        header[6..8].copy_from_slice(&0u16.to_le_bytes());
        header[8..16].copy_from_slice(&dir_offset.to_le_bytes());
        header[16..20].copy_from_slice(&dir_compressed_len.to_le_bytes());
        header[20..24].copy_from_slice(&dir_uncompressed_len.to_le_bytes());

        writer.write_all(&header)?;
        for (_, _, compressed, _) in &compressed_chunks {
            writer.write_all(compressed)?;
        }
        writer.write_all(&dir_compressed)?;

        let total_archive_bytes = dir_offset
            .checked_add(u64::from(dir_compressed_len))
            .context("UDP1 archive size overflow")?;
        Ok(UdocPackStats {
            entry_count: total_entries,
            chunk_count: compressed_chunks.len(),
            total_uncompressed_bytes,
            total_archive_bytes,
        })
    }
}

fn is_scene_pack_path(path: &str) -> bool {
    path.starts_with("scenes/") || path.ends_with(".unity.udoc") || path.ends_with(".unity")
}

fn entry_sort_key(path: &str) -> (u8, &str, &str, &str) {
    let is_scene = u8::from(is_scene_pack_path(path));
    let trimmed = path.strip_suffix(".udoc").unwrap_or(path);
    let (dir, file) = trimmed.rsplit_once('/').unwrap_or(("", trimmed));
    let ext = file.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    (is_scene, ext, dir, path)
}

fn deflate_compress(raw: &[u8], level: u32) -> Result<Vec<u8>> {
    let mut enc = flate2::write::DeflateEncoder::new(
        Vec::with_capacity(raw.len() / 2),
        flate2::Compression::new(level),
    );
    enc.write_all(raw)?;
    Ok(enc.finish()?)
}

fn deflate_decompress_exact(body: &[u8], expected_len: usize, label: &str) -> Result<Vec<u8>> {
    let init_cap = expected_len.min(
        body.len()
            .saturating_mul(DEFLATE_PREALLOC_MULTIPLIER)
            .max(DEFLATE_PREALLOC_MIN),
    );
    let mut out = Vec::with_capacity(init_cap);
    let mut dec =
        flate2::read::DeflateDecoder::new(body).take((expected_len as u64).saturating_add(1));
    dec.read_to_end(&mut out)
        .with_context(|| format!("decompressing {label}"))?;
    if out.len() != expected_len {
        bail!(
            "{label} length mismatch (expected {expected_len}, got {})",
            out.len()
        );
    }
    Ok(out)
}

fn zstd_compress(raw: &[u8], level: i32) -> Result<Vec<u8>> {
    zstd::bulk::compress(raw, level).context("compressing UDP1 Zstd chunk")
}

fn zstd_decompress_exact(body: &[u8], expected_len: usize, label: &str) -> Result<Vec<u8>> {
    thread_local! {
        static ZSTD_DCTX: std::cell::RefCell<zstd::zstd_safe::DCtx<'static>> =
            std::cell::RefCell::new(zstd::zstd_safe::DCtx::create());
    }

    // `zstd::bulk::compress` writes a single frame with exact uncompressed content size in the
    // header, allowing single-shot `ZSTD_decompressDCtx` directly into uninitialized spare
    // capacity of `Vec::with_capacity(expected_len)` using a thread-local `DCtx` (no 128 KiB
    // per-call decoder/buffer allocation and no redundant zero-fill). Multi-frame / unknown-size
    // payloads fall through to the streaming decoder below.
    match zstd::zstd_safe::get_frame_content_size(body) {
        Ok(Some(frame_len))
            if zstd::zstd_safe::find_frame_compressed_size(body) == Ok(body.len()) =>
        {
            if frame_len != expected_len as u64 {
                bail!("{label} length mismatch (expected {expected_len}, got {frame_len})");
            }
            let mut out = Vec::with_capacity(expected_len);
            let written = ZSTD_DCTX
                .with(|cell| cell.borrow_mut().decompress(&mut out, body))
                .map_err(|code| {
                    anyhow::anyhow!(
                        "decompressing {label}: {}",
                        zstd::zstd_safe::get_error_name(code)
                    )
                })?;
            if written != expected_len || out.len() != expected_len {
                bail!("{label} length mismatch (expected {expected_len}, got {written})");
            }
            return Ok(out);
        }
        Ok(Some(_)) | Ok(None) => {}
        Err(_) => bail!("invalid Zstd frame header while decompressing {label}"),
    }

    let init_cap = expected_len.min(
        body.len()
            .saturating_mul(DEFLATE_PREALLOC_MULTIPLIER)
            .max(DEFLATE_PREALLOC_MIN),
    );
    let mut out = Vec::with_capacity(init_cap);
    let dec = zstd::stream::read::Decoder::with_buffer(body)
        .with_context(|| format!("initializing decoder for {label}"))?;
    dec.take((expected_len as u64).saturating_add(1))
        .read_to_end(&mut out)
        .with_context(|| format!("decompressing {label}"))?;
    if out.len() != expected_len {
        bail!(
            "{label} length mismatch (expected {expected_len}, got {})",
            out.len()
        );
    }
    Ok(out)
}

/// Streams `[start .. start + dst.len())` from a compressed Zstd chunk without allocating the full
/// uncompressed chunk buffer, stopping immediately once `dst` is filled.
fn zstd_decompress_range(compressed: &[u8], start: usize, dst: &mut [u8]) -> Result<()> {
    let mut dec = zstd::stream::read::Decoder::with_buffer(compressed)
        .context("initializing decoder for UDP1 Zstd range")?;
    let mut remaining_skip = start;
    if remaining_skip > 0 {
        let mut scratch = [0u8; 16 * 1024];
        while remaining_skip > 0 {
            let to_read = remaining_skip.min(scratch.len());
            let n = dec
                .read(&mut scratch[..to_read])
                .context("skipping prefix in UDP1 Zstd range")?;
            if n == 0 {
                bail!("unexpected EOF skipping {start} bytes in UDP1 Zstd chunk");
            }
            remaining_skip -= n;
        }
    }
    dec.read_exact(dst)
        .context("reading entry slice in UDP1 Zstd range")?;
    Ok(())
}

fn compress_chunk(
    raw: &[u8],
    requested: ChunkCodec,
    config: &UdocPackConfig,
) -> Result<(ChunkCodec, Vec<u8>)> {
    if raw.len() < 64 || requested == ChunkCodec::Raw {
        return Ok((ChunkCodec::Raw, raw.to_vec()));
    }
    let compressed = match requested {
        ChunkCodec::Raw => return Ok((ChunkCodec::Raw, raw.to_vec())),
        ChunkCodec::Lz4 => compress_lz4_chunk(raw, config.lz4_hc),
        ChunkCodec::Deflate => deflate_compress(raw, config.deflate_level)?,
        ChunkCodec::Lzma1 => {
            compress_lzma_with_dict(raw, config.lzma_dict_bytes, config.lzma_preset)?
        }
        ChunkCodec::Zstd => zstd_compress(raw, config.zstd_level)?,
    };
    if compressed.len() < raw.len() {
        Ok((requested, compressed))
    } else {
        Ok((ChunkCodec::Raw, raw.to_vec()))
    }
}

fn decompress_chunk(
    compressed: &[u8],
    codec: ChunkCodec,
    uncompressed_len: usize,
) -> Result<Vec<u8>> {
    if uncompressed_len > MAX_DECOMPRESSED_CHUNK_BYTES {
        bail!(
            "UDP1 chunk uncompressed size {uncompressed_len} exceeds limit {MAX_DECOMPRESSED_CHUNK_BYTES}"
        );
    }
    match codec {
        ChunkCodec::Raw => {
            if compressed.len() != uncompressed_len {
                bail!(
                    "UDP1 raw chunk length mismatch (expected {uncompressed_len}, got {})",
                    compressed.len()
                );
            }
            Ok(compressed.to_vec())
        }
        ChunkCodec::Lz4 => {
            udoc::check_lz4_expansion_bound(compressed.len(), uncompressed_len, "UDP1 LZ4 chunk")?;
            lz4_flex::block::decompress(compressed, uncompressed_len)
                .map_err(|e| anyhow::anyhow!("decompressing UDP1 LZ4 chunk: {e}"))
        }
        ChunkCodec::Deflate => {
            deflate_decompress_exact(compressed, uncompressed_len, "UDP1 Deflate chunk")
        }
        ChunkCodec::Lzma1 => {
            let mut out = vec![0u8; uncompressed_len];
            decompress_lzma_into(compressed, &mut out).context("decompressing UDP1 LZMA1 chunk")?;
            Ok(out)
        }
        ChunkCodec::Zstd => zstd_decompress_exact(compressed, uncompressed_len, "UDP1 Zstd chunk"),
    }
}

#[derive(Debug, Clone, Copy)]
struct ChunkMeta {
    offset: u64,
    compressed_len: u32,
    uncompressed_len: u32,
    codec: ChunkCodec,
    entry_count: u32,
}

#[derive(Debug, Clone, Copy)]
struct EntryMeta {
    chunk_index: u32,
    offset_in_chunk: u32,
    uncompressed_len: u32,
}

enum PackSource {
    Memory(Arc<[u8]>),
    #[cfg(unix)]
    FileSlice {
        file: File,
        base_offset: u64,
        size: u64,
    },
    #[cfg(not(unix))]
    FileSlice {
        file: Mutex<File>,
        base_offset: u64,
        size: u64,
    },
}

impl PackSource {
    fn size(&self) -> u64 {
        match self {
            Self::Memory(b) => b.len() as u64,
            Self::FileSlice { size, .. } => *size,
        }
    }

    fn read_exact_at(&self, offset: u64, len: usize) -> Result<Vec<u8>> {
        let end = offset
            .checked_add(len as u64)
            .context("UDP1 read offset overflow")?;
        if end > self.size() {
            bail!(
                "UDP1 read out of bounds ({offset}..{end} > {})",
                self.size()
            );
        }
        match self {
            Self::Memory(b) => Ok(b[offset as usize..end as usize].to_vec()),
            #[cfg(unix)]
            Self::FileSlice {
                file, base_offset, ..
            } => {
                use std::os::unix::fs::FileExt as _;
                let mut buf = vec![0u8; len];
                file.read_exact_at(
                    &mut buf,
                    base_offset
                        .checked_add(offset)
                        .context("UDP1 fd offset overflow")?,
                )?;
                Ok(buf)
            }
            #[cfg(not(unix))]
            Self::FileSlice {
                file, base_offset, ..
            } => {
                let mut guard = file.lock().unwrap_or_else(|e| e.into_inner());
                guard.seek(SeekFrom::Start(
                    base_offset
                        .checked_add(offset)
                        .context("UDP1 file offset overflow")?,
                ))?;
                let mut buf = vec![0u8; len];
                guard.read_exact(&mut buf)?;
                Ok(buf)
            }
        }
    }
}

struct ChunkLruCache {
    max_chunks: usize,
    max_bytes: usize,
    total_bytes: usize,
    order: VecDeque<u32>,
    chunks: FxHashMap<u32, Arc<[u8]>>,
}

impl ChunkLruCache {
    fn new(max_chunks: usize, max_bytes: usize) -> Self {
        Self {
            max_chunks,
            max_bytes,
            total_bytes: 0,
            order: VecDeque::with_capacity(max_chunks.min(16)),
            chunks: FxHashMap::default(),
        }
    }

    fn get(&mut self, chunk_idx: u32) -> Option<Arc<[u8]>> {
        let hit = self.chunks.get(&chunk_idx)?.clone();
        if let Some(pos) = self.order.iter().position(|&id| id == chunk_idx) {
            self.order.remove(pos);
            self.order.push_back(chunk_idx);
        }
        Some(hit)
    }

    fn insert(&mut self, chunk_idx: u32, data: Arc<[u8]>) {
        if self.max_chunks == 0 || self.max_bytes == 0 || data.len() > self.max_bytes {
            return;
        }
        if let Some(prev) = self.chunks.remove(&chunk_idx) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.len());
            if let Some(pos) = self.order.iter().position(|&id| id == chunk_idx) {
                self.order.remove(pos);
            }
        }
        while !self.order.is_empty()
            && (self.chunks.len() >= self.max_chunks
                || self.total_bytes.saturating_add(data.len()) > self.max_bytes)
        {
            if let Some(evict) = self.order.pop_front()
                && let Some(old) = self.chunks.remove(&evict)
            {
                self.total_bytes = self.total_bytes.saturating_sub(old.len());
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(data.len());
        self.order.push_back(chunk_idx);
        self.chunks.insert(chunk_idx, data);
    }

    fn clear(&mut self) -> usize {
        let freed = self.total_bytes;
        self.chunks.clear();
        self.order.clear();
        self.total_bytes = 0;
        freed
    }

    fn trim_to(&mut self, max_chunks: usize, max_bytes: usize) -> usize {
        let before = self.total_bytes;
        while !self.order.is_empty()
            && (self.chunks.len() > max_chunks || self.total_bytes > max_bytes)
        {
            if let Some(evict) = self.order.pop_front()
                && let Some(old) = self.chunks.remove(&evict)
            {
                self.total_bytes = self.total_bytes.saturating_sub(old.len());
            }
        }
        before.saturating_sub(self.total_bytes)
    }
}

/// Cumulative zero-overhead telemetry counters collected by [`UdocPackReader`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct UdocPackCounters {
    pub reads: u64,
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub uncached_range_reads: u64,
    pub decompress_us: u64,
    pub bytes_decompressed: u64,
}

/// Random-access reader for `UDP1` `.udocpack` archives with a bounded LRU chunk cache.
pub struct UdocPackReader {
    source: PackSource,
    chunks: Vec<ChunkMeta>,
    entries: FxHashMap<String, EntryMeta>,
    cache: Mutex<ChunkLruCache>,
    reads: AtomicU64,
    cache_hits: AtomicU64,
    cache_misses: AtomicU64,
    uncached_range_reads: AtomicU64,
    decompress_us: AtomicU64,
    bytes_decompressed: AtomicU64,
}

impl UdocPackReader {
    /// Opens a `.udocpack` file on disk.
    pub fn open_file(path: &Path) -> Result<Self> {
        let file =
            File::open(path).with_context(|| format!("opening UDP1 archive {}", path.display()))?;
        let size = file
            .metadata()
            .with_context(|| format!("stating UDP1 archive {}", path.display()))?
            .len();
        Self::open_file_slice(file, 0, size)
    }

    /// Opens a `.udocpack` located at `[base_offset .. base_offset + size)` inside `file` (for
    /// example, an uncompressed `Stored` entry opened via Android `AAsset_openFileDescriptor64`).
    pub fn open_file_slice(file: File, base_offset: u64, size: u64) -> Result<Self> {
        #[cfg(unix)]
        let source = PackSource::FileSlice {
            file,
            base_offset,
            size,
        };
        #[cfg(not(unix))]
        let source = PackSource::FileSlice {
            file: Mutex::new(file),
            base_offset,
            size,
        };
        Self::from_source(source, DEFAULT_MAX_CACHED_CHUNKS, DEFAULT_MAX_CACHED_BYTES)
    }

    /// Opens a `.udocpack` from an in-memory buffer.
    pub fn from_bytes(bytes: impl Into<Arc<[u8]>>) -> Result<Self> {
        Self::from_source(
            PackSource::Memory(bytes.into()),
            DEFAULT_MAX_CACHED_CHUNKS,
            DEFAULT_MAX_CACHED_BYTES,
        )
    }

    /// Configures the bounded LRU chunk cache limits (primarily for tests or tight-RAM targets).
    pub fn set_cache_limits(&self, max_chunks: usize, max_bytes: usize) {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.max_chunks = max_chunks;
        cache.max_bytes = max_bytes;
        while !cache.order.is_empty()
            && (cache.chunks.len() > max_chunks || cache.total_bytes > max_bytes)
        {
            if let Some(evict) = cache.order.pop_front()
                && let Some(old) = cache.chunks.remove(&evict)
            {
                cache.total_bytes = cache.total_bytes.saturating_sub(old.len());
            }
        }
    }

    fn from_source(source: PackSource, max_chunks: usize, max_bytes: usize) -> Result<Self> {
        let size = source.size();
        if size < HEADER_LEN as u64 {
            bail!("truncated UDP1 header ({size} bytes)");
        }
        let header = source.read_exact_at(0, HEADER_LEN)?;
        if &header[0..4] != UDOCPACK_MAGIC {
            bail!("invalid UDP1 magic");
        }
        let version = u16::from_le_bytes(header[4..6].try_into()?);
        if version != UDOCPACK_FORMAT_VERSION {
            bail!("unsupported UDP1 format version {version}");
        }
        let dir_offset = u64::from_le_bytes(header[8..16].try_into()?);
        let dir_compressed_len = u32::from_le_bytes(header[16..20].try_into()?) as usize;
        let dir_uncompressed_len = u32::from_le_bytes(header[20..24].try_into()?) as usize;

        if dir_offset < HEADER_LEN as u64 {
            bail!("invalid UDP1 directory offset {dir_offset}");
        }
        if dir_uncompressed_len > MAX_DIRECTORY_BYTES {
            bail!("UDP1 directory size {dir_uncompressed_len} exceeds limit {MAX_DIRECTORY_BYTES}");
        }
        let dir_end = dir_offset
            .checked_add(dir_compressed_len as u64)
            .context("UDP1 directory end overflow")?;
        if dir_end > size {
            bail!("UDP1 directory out of bounds ({dir_offset}..{dir_end} > {size})");
        }

        let dir_compressed = source.read_exact_at(dir_offset, dir_compressed_len)?;
        let dir_raw =
            deflate_decompress_exact(&dir_compressed, dir_uncompressed_len, "UDP1 directory")?;
        let mut pos = 0usize;

        let read_u32 = |buf: &[u8], p: &mut usize| -> Result<u32> {
            let slice = buf
                .get(*p..*p + 4)
                .context("truncated UDP1 directory u32")?;
            *p += 4;
            Ok(u32::from_le_bytes(slice.try_into()?))
        };
        let read_u64 = |buf: &[u8], p: &mut usize| -> Result<u64> {
            let slice = buf
                .get(*p..*p + 8)
                .context("truncated UDP1 directory u64")?;
            *p += 8;
            Ok(u64::from_le_bytes(slice.try_into()?))
        };
        let read_u16 = |buf: &[u8], p: &mut usize| -> Result<u16> {
            let slice = buf
                .get(*p..*p + 2)
                .context("truncated UDP1 directory u16")?;
            *p += 2;
            Ok(u16::from_le_bytes(slice.try_into()?))
        };

        let chunk_count = read_u32(&dir_raw, &mut pos)? as usize;
        if chunk_count.saturating_mul(20) > dir_raw.len().saturating_sub(pos) {
            bail!("invalid UDP1 chunk count {chunk_count}");
        }
        let mut chunks = Vec::with_capacity(chunk_count);
        for _ in 0..chunk_count {
            let offset = read_u64(&dir_raw, &mut pos)?;
            let compressed_len = read_u32(&dir_raw, &mut pos)?;
            let uncompressed_len = read_u32(&dir_raw, &mut pos)?;
            let codec_byte = *dir_raw.get(pos).context("truncated UDP1 chunk codec")?;
            pos += 4; // codec + flags + reserved(2)
            let codec = ChunkCodec::from_u8(codec_byte)?;
            if offset < HEADER_LEN as u64 {
                bail!("UDP1 chunk offset {offset} overlaps header");
            }
            let chunk_end = offset
                .checked_add(u64::from(compressed_len))
                .context("UDP1 chunk end overflow")?;
            if chunk_end > dir_offset {
                bail!("UDP1 chunk ({offset}..{chunk_end}) extends past directory ({dir_offset})");
            }
            if uncompressed_len as usize > MAX_DECOMPRESSED_CHUNK_BYTES {
                bail!(
                    "UDP1 chunk uncompressed size {uncompressed_len} exceeds limit {MAX_DECOMPRESSED_CHUNK_BYTES}"
                );
            }
            chunks.push(ChunkMeta {
                offset,
                compressed_len,
                uncompressed_len,
                codec,
                entry_count: 0,
            });
        }

        let entry_count = read_u32(&dir_raw, &mut pos)? as usize;
        if entry_count.saturating_mul(14) > dir_raw.len().saturating_sub(pos) {
            bail!("invalid UDP1 entry count {entry_count}");
        }
        let mut entries = FxHashMap::with_capacity_and_hasher(entry_count, Default::default());
        for _ in 0..entry_count {
            let path_len = read_u16(&dir_raw, &mut pos)? as usize;
            let path_bytes = dir_raw
                .get(pos..pos + path_len)
                .context("truncated UDP1 entry path")?;
            pos += path_len;
            let path = std::str::from_utf8(path_bytes)
                .context("invalid UTF-8 in UDP1 entry path")?
                .to_string();
            let chunk_index = read_u32(&dir_raw, &mut pos)?;
            let offset_in_chunk = read_u32(&dir_raw, &mut pos)?;
            let uncompressed_len = read_u32(&dir_raw, &mut pos)?;
            let Some(chunk) = chunks.get_mut(chunk_index as usize) else {
                bail!("UDP1 entry {path} references out-of-range chunk {chunk_index}");
            };
            let entry_end = offset_in_chunk
                .checked_add(uncompressed_len)
                .context("UDP1 entry end overflow")?;
            if entry_end > chunk.uncompressed_len {
                bail!(
                    "UDP1 entry {path} slice ({offset_in_chunk}..{entry_end}) exceeds chunk size {}",
                    chunk.uncompressed_len
                );
            }
            chunk.entry_count = chunk.entry_count.saturating_add(1);
            entries.insert(
                path,
                EntryMeta {
                    chunk_index,
                    offset_in_chunk,
                    uncompressed_len,
                },
            );
        }

        Ok(Self {
            source,
            chunks,
            entries,
            cache: Mutex::new(ChunkLruCache::new(max_chunks, max_bytes)),
            reads: AtomicU64::new(0),
            cache_hits: AtomicU64::new(0),
            cache_misses: AtomicU64::new(0),
            uncached_range_reads: AtomicU64::new(0),
            decompress_us: AtomicU64::new(0),
            bytes_decompressed: AtomicU64::new(0),
        })
    }

    pub fn contains(&self, pack_path: &str) -> bool {
        self.entries.contains_key(pack_path)
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    pub fn chunk_codec(&self, chunk_index: usize) -> Option<ChunkCodec> {
        self.chunks.get(chunk_index).map(|chunk| chunk.codec)
    }

    /// Returns a lock-free snapshot of cumulative read, cache, and decompression telemetry.
    pub fn counters(&self) -> UdocPackCounters {
        UdocPackCounters {
            reads: self.reads.load(Ordering::Relaxed),
            cache_hits: self.cache_hits.load(Ordering::Relaxed),
            cache_misses: self.cache_misses.load(Ordering::Relaxed),
            uncached_range_reads: self.uncached_range_reads.load(Ordering::Relaxed),
            decompress_us: self.decompress_us.load(Ordering::Relaxed),
            bytes_decompressed: self.bytes_decompressed.load(Ordering::Relaxed),
        }
    }

    /// Reads and returns the raw `UYB3`/`UYB2` bytes for `pack_path`, or `Ok(None)` if not present.
    pub fn read_entry(&self, pack_path: &str) -> Result<Option<Vec<u8>>> {
        let Some(&entry) = self.entries.get(pack_path) else {
            return Ok(None);
        };
        self.reads.fetch_add(1, Ordering::Relaxed);
        let chunk = self.chunks[entry.chunk_index as usize];
        let start = entry.offset_in_chunk as usize;
        let len = entry.uncompressed_len as usize;
        let end = start + len;

        // Single-entry chunks and large multi-scene chunks (> 1 MiB) bypass the LRU cache so
        // multi-megabyte scene payloads never pin RAM after `YBinary` decoding completes.
        // For large LZMA1 and Zstd chunks, stream directly into the exact entry slice so the full
        // uncompressed chunk buffer is never allocated, stopping immediately once `end` is read.
        let uncached_chunk = chunk.entry_count <= 1
            || (chunk.uncompressed_len as usize) > MAX_SINGLE_CACHED_CHUNK_BYTES;
        if uncached_chunk {
            self.uncached_range_reads.fetch_add(1, Ordering::Relaxed);
            let compressed = self
                .source
                .read_exact_at(chunk.offset, chunk.compressed_len as usize)?;
            let t0 = Instant::now();
            let (payload, decompressed_bytes) = if chunk.codec == ChunkCodec::Lzma1 {
                let mut dst = vec![0u8; len];
                let mut cursor = std::io::Cursor::new(compressed.as_slice());
                decompress_lzma_range(
                    &mut cursor,
                    chunk.uncompressed_len as usize,
                    start,
                    &mut dst,
                )
                .context("streaming UDP1 LZMA1 entry slice")?;
                (dst, end as u64)
            } else if chunk.codec == ChunkCodec::Zstd {
                let mut dst = vec![0u8; len];
                zstd_decompress_range(&compressed, start, &mut dst)
                    .context("streaming UDP1 Zstd entry slice")?;
                (dst, end as u64)
            } else {
                let mut decoded =
                    decompress_chunk(&compressed, chunk.codec, chunk.uncompressed_len as usize)?;
                let n = decoded.len() as u64;
                let out = if start == 0 && end == decoded.len() {
                    decoded
                } else {
                    decoded.drain(start..end).collect()
                };
                (out, n)
            };
            self.decompress_us
                .fetch_add(t0.elapsed().as_micros() as u64, Ordering::Relaxed);
            self.bytes_decompressed
                .fetch_add(decompressed_bytes, Ordering::Relaxed);
            if !udoc::is_raw_uyb(&payload) {
                bail!("UDP1 entry {pack_path} is not valid UYB3/UYB2");
            }
            return Ok(Some(payload));
        }

        if let Some(hit) = self
            .cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(entry.chunk_index)
        {
            self.cache_hits.fetch_add(1, Ordering::Relaxed);
            let slice = &hit[start..end];
            if !udoc::is_raw_uyb(slice) {
                bail!("UDP1 cached entry {pack_path} is not valid UYB3/UYB2");
            }
            return Ok(Some(slice.to_vec()));
        }

        self.cache_misses.fetch_add(1, Ordering::Relaxed);
        let compressed = self
            .source
            .read_exact_at(chunk.offset, chunk.compressed_len as usize)?;
        let t0 = Instant::now();
        let decoded: Arc<[u8]> =
            decompress_chunk(&compressed, chunk.codec, chunk.uncompressed_len as usize)?.into();
        self.decompress_us
            .fetch_add(t0.elapsed().as_micros() as u64, Ordering::Relaxed);
        self.bytes_decompressed
            .fetch_add(decoded.len() as u64, Ordering::Relaxed);
        let slice = &decoded[start..end];
        if !udoc::is_raw_uyb(slice) {
            bail!("UDP1 entry {pack_path} is not valid UYB3/UYB2");
        }
        let result = slice.to_vec();
        self.cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(entry.chunk_index, decoded);
        Ok(Some(result))
    }

    /// Evicts all cached decompressed chunks (e.g., during Android `LowMemory` / `TrimMemory`)
    /// and returns the number of bytes freed.
    pub fn clear_cache(&self) -> usize {
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).clear()
    }

    /// Trims the LRU cache down to at most `max_chunks` chunks and `max_bytes` bytes without
    /// altering the steady-state cache limits (e.g., during routine `UnloadUnusedAssets` between
    /// scenes so hot prefab/material chunks stay warm). Returns the number of bytes freed.
    pub fn trim_cache_to(&self, max_chunks: usize, max_bytes: usize) -> usize {
        self.cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .trim_to(max_chunks, max_bytes)
    }

    /// Returns the total uncompressed bytes currently pinned in the chunk LRU cache.
    pub fn cached_bytes(&self) -> usize {
        self.cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .total_bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_uyb3_doc(seed: usize, body_repeat: usize) -> Vec<u8> {
        let mut buf = b"UYB3".to_vec();
        buf.extend_from_slice(format!("seed={seed:04};").as_bytes());
        for i in 0..body_repeat {
            buf.extend_from_slice(
                format!("Transform:m_LocalPosition:{i:03},GameObject:PrefabRoot;").as_bytes(),
            );
        }
        buf
    }

    #[test]
    fn udocpack_round_trips_across_all_codecs_and_file_slice() {
        for codec in [
            ChunkCodec::Raw,
            ChunkCodec::Lz4,
            ChunkCodec::Deflate,
            ChunkCodec::Lzma1,
            ChunkCodec::Zstd,
        ] {
            let cfg = UdocPackConfig {
                asset_chunk_target_bytes: 16 * 1024,
                scene_chunk_target_bytes: 32 * 1024,
                asset_codec: codec,
                scene_codec: codec,
                ..Default::default()
            };
            let mut builder = UdocPackBuilder::new(cfg);
            let mut expected = Vec::new();
            for i in 0..40 {
                let path = if i < 10 {
                    format!("scenes/Level{i:02}.unity.udoc")
                } else {
                    format!("assets/mat/Mat{i:03}.mat.udoc")
                };
                let raw = fake_uyb3_doc(i, if i < 10 { 80 } else { 20 });
                let udoc_in = if i % 2 == 0 {
                    udoc::encode(&raw).unwrap()
                } else {
                    raw.clone()
                };
                builder.add_entry(path.clone(), udoc_in).unwrap();
                expected.push((path, raw));
            }
            let (archive, stats) = builder.finish_bytes().unwrap();
            assert_eq!(stats.entry_count, 40);
            assert_eq!(stats.total_archive_bytes as usize, archive.len());

            // Test in-memory reader.
            let reader = UdocPackReader::from_bytes(archive.clone()).unwrap();
            assert_eq!(reader.entry_count(), 40);
            for (path, raw) in &expected {
                assert!(reader.contains(path));
                assert_eq!(
                    reader.read_entry(path).unwrap().as_deref(),
                    Some(raw.as_slice())
                );
            }
            assert_eq!(reader.read_entry("missing.udoc").unwrap(), None);

            // Test FileSlice reader with a non-zero base offset (simulating Stored APK entry).
            let tmp = std::env::temp_dir().join(format!(
                "unbound-udp1-slice-{}-{codec:?}.bin",
                std::process::id()
            ));
            let prefix = b"FAKE_ZIP_LOCAL_HEADER_PADDING_1234567890";
            let mut framed = Vec::with_capacity(prefix.len() + archive.len() + 16);
            framed.extend_from_slice(prefix);
            framed.extend_from_slice(&archive);
            framed.extend_from_slice(b"TRAILING_ZIP_CDR");
            std::fs::write(&tmp, &framed).unwrap();
            let file = File::open(&tmp).unwrap();
            let slice_reader =
                UdocPackReader::open_file_slice(file, prefix.len() as u64, archive.len() as u64)
                    .unwrap();
            for (path, raw) in &expected {
                assert_eq!(
                    slice_reader.read_entry(path).unwrap().as_deref(),
                    Some(raw.as_slice())
                );
            }
            let _ = std::fs::remove_file(&tmp);
        }
    }

    #[test]
    fn udocpack_lru_cache_bounds_memory_and_bypasses_single_entry_chunks() {
        let cfg = UdocPackConfig {
            asset_chunk_target_bytes: 8 * 1024,
            scene_chunk_target_bytes: 8 * 1024,
            asset_codec: ChunkCodec::Deflate,
            scene_codec: ChunkCodec::Deflate,
            ..Default::default()
        };
        let mut builder = UdocPackBuilder::new(cfg);
        // Many small assets across several multi-entry chunks.
        for i in 0..30 {
            builder
                .add_entry(format!("assets/a{i:02}.asset.udoc"), fake_uyb3_doc(i, 20))
                .unwrap();
        }
        // One oversized standalone scene chunk (> 8 KiB) that must bypass LRU caching.
        let big_scene = fake_uyb3_doc(999, 220);
        assert!(big_scene.len() > 8 * 1024);
        builder
            .add_entry("scenes/Big.unity.udoc", big_scene.clone())
            .unwrap();

        let (archive, _) = builder.finish_bytes().unwrap();
        let reader = UdocPackReader::from_bytes(archive).unwrap();
        reader.set_cache_limits(2, 16 * 1024);

        // Reading the oversized single-entry scene must NOT populate the LRU cache.
        assert_eq!(
            reader
                .read_entry("scenes/Big.unity.udoc")
                .unwrap()
                .as_deref(),
            Some(big_scene.as_slice())
        );
        assert_eq!(reader.cached_bytes(), 0);

        // Reading across all small asset chunks must respect the 16 KiB cache ceiling.
        for i in 0..30 {
            let got = reader
                .read_entry(&format!("assets/a{i:02}.asset.udoc"))
                .unwrap()
                .unwrap();
            assert!(got.starts_with(b"UYB3"));
            assert!(
                reader.cached_bytes() <= 16 * 1024,
                "cached bytes {} exceeded limit",
                reader.cached_bytes()
            );
        }
        let freed = reader.clear_cache();
        assert!(freed > 0);
        assert_eq!(reader.cached_bytes(), 0);
    }

    #[test]
    fn udocpack_rejects_corrupt_headers_and_out_of_bounds_directories() {
        assert!(UdocPackReader::from_bytes(b"UDP1".to_vec()).is_err());
        assert!(UdocPackReader::from_bytes(vec![0u8; 32]).is_err());

        let mut bad_ver = vec![0u8; HEADER_LEN];
        bad_ver[0..4].copy_from_slice(UDOCPACK_MAGIC);
        bad_ver[4..6].copy_from_slice(&99u16.to_le_bytes());
        assert!(UdocPackReader::from_bytes(bad_ver).is_err());

        let mut bad_dir = vec![0u8; HEADER_LEN + 8];
        bad_dir[0..4].copy_from_slice(UDOCPACK_MAGIC);
        bad_dir[4..6].copy_from_slice(&UDOCPACK_FORMAT_VERSION.to_le_bytes());
        bad_dir[8..16].copy_from_slice(&9999u64.to_le_bytes());
        bad_dir[16..20].copy_from_slice(&16u32.to_le_bytes());
        bad_dir[20..24].copy_from_slice(&32u32.to_le_bytes());
        assert!(UdocPackReader::from_bytes(bad_dir).is_err());

        // Corrupt and truncated Zstd payloads must fail cleanly in both full and streaming paths.
        let valid_raw = vec![0x5Au8; 64 * 1024];
        let valid_zstd = zstd_compress(&valid_raw, 3).unwrap();
        assert_eq!(
            zstd_decompress_exact(&valid_zstd, valid_raw.len(), "valid zstd").unwrap(),
            valid_raw
        );
        // Streaming Zstd frame without content-size header must still round-trip via fallback.
        let mut streamed_zstd = Vec::new();
        {
            let mut enc = zstd::stream::write::Encoder::new(&mut streamed_zstd, 3).unwrap();
            enc.write_all(&valid_raw).unwrap();
            enc.finish().unwrap();
        }
        assert_eq!(
            zstd_decompress_exact(&streamed_zstd, valid_raw.len(), "streamed zstd").unwrap(),
            valid_raw
        );
        // Concatenated Zstd frames (each with its own content size) must fall back to streaming
        // decode rather than rejecting on the first frame's length.
        let mid = valid_raw.len() / 2;
        let mut concat_zstd = zstd_compress(&valid_raw[..mid], 3).unwrap();
        concat_zstd.extend_from_slice(&zstd_compress(&valid_raw[mid..], 3).unwrap());
        assert_eq!(
            zstd_decompress_exact(&concat_zstd, valid_raw.len(), "concat zstd").unwrap(),
            valid_raw
        );
        let truncated_zstd = &valid_zstd[..valid_zstd.len() / 2];
        assert!(zstd_decompress_exact(b"not-a-zstd-frame", valid_raw.len(), "bad zstd").is_err());
        assert!(zstd_decompress_exact(truncated_zstd, valid_raw.len(), "truncated zstd").is_err());
        assert!(zstd_decompress_exact(&valid_zstd, valid_raw.len() + 1, "short zstd").is_err());
        assert!(zstd_decompress_exact(&valid_zstd, valid_raw.len() - 1, "long zstd").is_err());
        // Corrupt directory claiming a huge expected_len for a small Zstd frame must fail fast
        // on the frame content-size check without allocating the bogus length.
        assert!(
            zstd_decompress_exact(&valid_zstd, MAX_DECOMPRESSED_CHUNK_BYTES, "huge zstd").is_err()
        );

        let mut dst = vec![0u8; 256];
        assert!(zstd_decompress_range(b"not-a-zstd-frame", 0, &mut dst).is_err());
        assert!(zstd_decompress_range(truncated_zstd, 32 * 1024, &mut dst).is_err());
        assert!(zstd_decompress_range(&valid_zstd, valid_raw.len() - 16, &mut dst).is_err());
    }

    #[test]
    fn default_config_uses_tuned_chunk_targets_and_deduplicates_scenes() {
        let cfg = UdocPackConfig::default();
        assert_eq!(cfg.asset_chunk_target_bytes, 1024 * 1024);
        assert_eq!(cfg.scene_chunk_target_bytes, 8 * 1024 * 1024);
        assert_eq!(cfg.lzma_dict_bytes, 4 * 1024 * 1024);
        assert_eq!(cfg.lzma_preset, 6);

        let mut builder = UdocPackBuilder::new(cfg);
        let mut expected = Vec::new();
        for i in 0..8 {
            let path = format!("scenes/Stage{i:02}.unity.udoc");
            let raw = fake_uyb3_doc(i, 400);
            builder.add_entry(path.clone(), raw.clone()).unwrap();
            expected.push((path, raw));
        }
        let (archive, stats) = builder.finish_bytes().unwrap();
        assert_eq!(stats.entry_count, 8);
        assert_eq!(
            stats.chunk_count, 1,
            "8 small scenes fit in one 8 MiB solid scene chunk for cross-scene deduplication"
        );
        assert!(
            stats.total_archive_bytes * 10 < stats.total_uncompressed_bytes,
            "expected >10x solid compression across repeated scenes: {} vs {}",
            stats.total_archive_bytes,
            stats.total_uncompressed_bytes
        );

        let reader = UdocPackReader::from_bytes(archive).unwrap();
        for (path, raw) in &expected {
            assert_eq!(
                reader.read_entry(path).unwrap().as_deref(),
                Some(raw.as_slice())
            );
        }
    }

    #[test]
    fn mobile_zstd_config_caches_asset_chunks_deduplicates_scenes_and_streams_large_ranges() {
        let cfg = UdocPackConfig::mobile();
        assert_eq!(cfg.asset_codec, ChunkCodec::Zstd);
        assert_eq!(cfg.scene_codec, ChunkCodec::Zstd);
        assert_eq!(cfg.zstd_level, 18);
        assert_eq!(cfg.asset_chunk_target_bytes, 1024 * 1024);
        assert_eq!(cfg.scene_chunk_target_bytes, 8 * 1024 * 1024);
        assert_eq!(DEFAULT_MAX_CACHED_CHUNKS, 16);
        assert_eq!(DEFAULT_MAX_CACHED_BYTES, 8 * 1024 * 1024);

        let mut builder = UdocPackBuilder::new(cfg);
        let mut asset_entries = Vec::new();
        let mut scene_entries = Vec::new();

        // Build 6 multi-entry asset chunks (~600 KiB each across 4 entries -> 24 entries, <= 1 MiB
        // so every asset chunk enters the 16-chunk / 8 MiB LRU) and 8 repetitive scenes (~200 KiB
        // each -> ~1.6 MiB total, packed into 1 solid 8 MiB Zstd scene chunk > 1 MiB so range
        // reads stream directly without pinning multi-MB scene chunks in the LRU).
        for i in 0..24 {
            let path = format!("assets/prefabs/Stage{i:02}.prefab.udoc");
            let raw = fake_uyb3_doc(i, 2600); // ~150 KiB each -> 4-6 entries per <=1 MiB chunk
            builder.add_entry(path.clone(), raw.clone()).unwrap();
            asset_entries.push((path, raw));
        }
        for i in 0..8 {
            let path = format!("scenes/Level{i:02}.unity.udoc");
            let raw = fake_uyb3_doc(100 + i, 3600); // ~209 KiB each -> ~1.67 MiB solid scene chunk
            builder.add_entry(path.clone(), raw.clone()).unwrap();
            scene_entries.push((path, raw));
        }

        let (archive, stats) = builder.finish_bytes().unwrap();
        assert_eq!(stats.entry_count, 32);
        assert!(
            stats.chunk_count >= 5 && stats.chunk_count <= 9,
            "expected ~5-9 mobile chunks (1 MiB assets / 8 MiB scenes), got {}",
            stats.chunk_count
        );
        assert!(
            stats.total_archive_bytes * 20 < stats.total_uncompressed_bytes,
            "expected high solid Zstd compression: {} vs {}",
            stats.total_archive_bytes,
            stats.total_uncompressed_bytes
        );

        let reader = UdocPackReader::from_bytes(archive).unwrap();
        assert_eq!(reader.counters(), UdocPackCounters::default());

        // First pass across all 24 asset entries: every <=1 MiB multi-entry asset chunk enters LRU
        // with 0 uncached range reads.
        for (path, raw) in &asset_entries {
            assert_eq!(
                reader.read_entry(path).unwrap().as_deref(),
                Some(raw.as_slice())
            );
        }
        let after_assets = reader.counters();
        assert_eq!(after_assets.reads, 24);
        assert_eq!(after_assets.uncached_range_reads, 0);
        assert!(after_assets.cache_misses >= 4);
        assert_eq!(after_assets.cache_hits, 24 - after_assets.cache_misses);
        assert!(reader.cached_bytes() > 0 && reader.cached_bytes() <= DEFAULT_MAX_CACHED_BYTES);

        // Second pass across all 24 asset entries: 100% cache hits (0 new misses).
        for (path, raw) in &asset_entries {
            assert_eq!(
                reader.read_entry(path).unwrap().as_deref(),
                Some(raw.as_slice())
            );
        }
        let after_assets_2 = reader.counters();
        assert_eq!(after_assets_2.cache_misses, after_assets.cache_misses);
        assert_eq!(after_assets_2.cache_hits, after_assets.cache_hits + 24);

        // Reading first, middle, and last scenes from the >1 MiB solid Zstd scene chunk uses
        // streaming range reads (uncached_range_reads increments, LRU cached_bytes unchanged) and
        // stops early for earlier entries (bytes_decompressed for scene 0 < full chunk size).
        let cached_before_scenes = reader.cached_bytes();
        let bytes_before_scene0 = reader.counters().bytes_decompressed;
        assert_eq!(
            reader.read_entry(&scene_entries[0].0).unwrap().as_deref(),
            Some(scene_entries[0].1.as_slice())
        );
        let bytes_scene0 = reader.counters().bytes_decompressed - bytes_before_scene0;
        assert_eq!(
            bytes_scene0 as usize,
            scene_entries[0].1.len(),
            "streaming Zstd range read for first scene in solid chunk must stop right after entry 0"
        );
        for idx in [3usize, 7usize] {
            assert_eq!(
                reader.read_entry(&scene_entries[idx].0).unwrap().as_deref(),
                Some(scene_entries[idx].1.as_slice())
            );
        }
        assert_eq!(reader.cached_bytes(), cached_before_scenes);
        assert_eq!(reader.counters().uncached_range_reads, 3);

        // `trim_cache_to(2, 2 MiB)` trims asset LRU cleanly while preserving the hottest chunk.
        let freed = reader.trim_cache_to(2, 2 * 1024 * 1024);
        assert!(freed > 0);
        assert!(reader.cached_bytes() > 0 && reader.cached_bytes() <= 2 * 1024 * 1024);
        let last_asset = &asset_entries[asset_entries.len() - 1];
        let misses_before = reader.counters().cache_misses;
        assert_eq!(
            reader.read_entry(&last_asset.0).unwrap().as_deref(),
            Some(last_asset.1.as_slice())
        );
        assert_eq!(reader.counters().cache_misses, misses_before);
    }
}
