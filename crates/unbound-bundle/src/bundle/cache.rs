//! Rewriting downloaded AssetBundle archives into their on-disk AssetBundle cache form
//! (LZ4 chunked or uncompressed streamed blocks).

use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result};

use super::compression::{decompress_into, stream_lzma_from_reader};
use super::layout::{Block, Layout};

/// The uncompressed size of each block of a rewritten AssetBundle cache archive.
const CACHE_BLOCK_SIZE: usize = 128 * 1024;
/// Block flags: compression (low six bits) and streamed block bit.
const CACHE_COMPRESSION_MASK: u16 = 0x3f;
const CACHE_LZ4: u16 = 2;
const CACHE_STREAMED: u16 = 0x40;
/// Header flags of a rewritten archive with pure-Rust LZ4 block/directory info:
/// LZ4 (2), stored together (0x40), after the blocks (0x80).
pub const CACHE_REWRITTEN_FLAGS_LZ4: u32 = 0x2 | 0x40 | 0x80;
/// Header flags of a rewritten archive with reference LZ4HC block/directory info:
/// LZ4HC (3), stored together (0x40), after the blocks (0x80).
pub const CACHE_REWRITTEN_FLAGS_LZ4HC: u32 = 0x3 | 0x40 | 0x80;
/// The LZ4HC level of a rewritten archive's block/directory information: the highest.
#[cfg(feature = "lz4-hc")]
const CACHE_INFO_LEVEL: i32 = 12;
/// The hash bytes preceding the block count in UnityFS block information.
const CACHE_INFO_HASH: usize = 16;

/// Compression backend for rewritten AssetBundle cache archives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheCompression {
    /// Pure-Rust LZ4 (`lz4_flex`) for both content blocks and block/directory info
    /// (header flags [`CACHE_REWRITTEN_FLAGS_LZ4`]). Used by lightweight/mobile players.
    Lz4Flex,
    /// Reference `liblz4` default compression for content blocks and LZ4HC level 12 for
    /// block/directory info (header flags [`CACHE_REWRITTEN_FLAGS_LZ4HC`]), matching the
    /// Unity 6000.0.71f1 Editor (`tests/projects/networkcaching`).
    #[cfg(feature = "lz4-hc")]
    ReferenceLz4Hc,
}

/// An archive prepared for the AssetBundle cache.
pub struct CacheForm {
    /// The archive the cache stores.
    pub data: Vec<u8>,
    /// Whether it was rewritten (else it is the download itself).
    pub rewritten: bool,
    /// The room the cache must have free for it.
    pub required_space: u64,
}

/// Whether an archive with these blocks must be rewritten to be kept LZ4 (`compress`) or
/// uncompressed.
fn cache_needs_rewrite(blocks: &[Block], compress: bool) -> bool {
    // LZ4 (2) and LZ4HC (3).
    let lz4 = |flags: u16| flags & (CACHE_COMPRESSION_MASK & !1) == CACHE_LZ4;
    if compress && blocks.iter().any(|b| lz4(b.flags)) {
        return false;
    }
    blocks.iter().any(|b| {
        let compression = b.flags & CACHE_COMPRESSION_MASK;
        if b.flags & CACHE_STREAMED != 0 && compression != 0 {
            return true;
        }
        if compress {
            !lz4(b.flags)
        } else {
            compression != 0
        }
    })
}

/// The size of an archive with this layout uncompressed.
fn cache_uncompressed_size(layout: &Layout) -> u64 {
    let blocks_info = CACHE_INFO_HASH + 4 + 10 * layout.blocks.len();
    let directory: usize = 4 + layout
        .nodes
        .iter()
        .map(|n| 8 + 8 + 4 + n.path.len() + 1)
        .sum::<usize>();
    let content: u64 = layout.blocks.iter().map(|b| u64::from(b.size)).sum();
    (layout.header_size + blocks_info + directory) as u64 + content
}

#[cfg(feature = "lz4-hc")]
fn lz4_sys_bound(len: usize) -> Result<(i32, usize)> {
    let len = i32::try_from(len).context("an archive block is too large for LZ4")?;
    let bound = unsafe { lz4_sys::LZ4_compressBound(len) };
    anyhow::ensure!(bound > 0, "an archive block is too large for LZ4");
    Ok((len, bound as usize))
}

/// Appends `src` compressed as one LZ4 block (the reference library's default compression).
#[cfg(feature = "lz4-hc")]
fn lz4_sys_block(src: &[u8], out: &mut Vec<u8>) -> Result<()> {
    let (len, bound) = lz4_sys_bound(src.len())?;
    let start = out.len();
    out.resize(start + bound, 0);
    // SAFETY: `src` has `len` readable bytes and `out[start..]` has `bound` writable bytes.
    let written = unsafe {
        lz4_sys::LZ4_compress_default(
            src.as_ptr().cast(),
            out[start..].as_mut_ptr().cast(),
            len,
            bound as i32,
        )
    };
    anyhow::ensure!(written > 0 || src.is_empty(), "LZ4 compression failed");
    out.truncate(start + written.max(0) as usize);
    Ok(())
}

/// Appends `src` compressed as one LZ4HC block at [`CACHE_INFO_LEVEL`].
#[cfg(feature = "lz4-hc")]
fn lz4_sys_hc_block(src: &[u8], out: &mut Vec<u8>) -> Result<()> {
    let (len, bound) = lz4_sys_bound(src.len())?;
    let start = out.len();
    out.resize(start + bound, 0);
    // SAFETY: `src` has `len` readable bytes and `out[start..]` has `bound` writable bytes.
    let written = unsafe {
        lz4_sys::LZ4_compress_HC(
            src.as_ptr().cast(),
            out[start..].as_mut_ptr().cast(),
            len,
            bound as i32,
            CACHE_INFO_LEVEL,
        )
    };
    anyhow::ensure!(written > 0 || src.is_empty(), "LZ4HC compression failed");
    out.truncate(start + written.max(0) as usize);
    Ok(())
}

/// Result of [`cache_form_file_with`]: space reserved in the cache and whether the archive had to
/// be rewritten (versus copied directly from `source` to `dest`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheFormFile {
    pub rewritten: bool,
    pub required_space: u64,
}

/// Pure-Rust file-to-file cache-form conversion (LZ4 when `compress` is true, uncompressed
/// streamed blocks otherwise), using [`CacheCompression::Lz4Flex`] for lightweight/mobile players.
pub fn cache_form_file(source: &Path, dest: &Path, compress: bool) -> Result<CacheFormFile> {
    cache_form_file_with(source, dest, compress, CacheCompression::Lz4Flex)
}

/// Prepares the AssetBundle archive at `source` into `dest` for the AssetBundle cache using the
/// selected [`CacheCompression`] backend. When the archive is already in cache form (for example,
/// LZ4 blocks while `compress` is true), validates only the header/directory via
/// [`Layout::read_from_file`] and copies `source` to `dest` directly on disk without loading the
/// archive into heap memory.
pub fn cache_form_file_with(
    source: &Path,
    dest: &Path,
    compress: bool,
    compression: CacheCompression,
) -> Result<CacheFormFile> {
    let file = std::fs::File::open(source)
        .with_context(|| format!("opening downloaded bundle {}", source.display()))?;
    let file_len = file
        .metadata()
        .with_context(|| format!("reading bundle metadata {}", source.display()))?
        .len();
    let layout = Layout::read_from_file(&file, 0, file_len)?;
    if !cache_needs_rewrite(&layout.blocks, compress) {
        if let Some(parent) = dest.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(source, dest).with_context(|| {
            format!(
                "copying cached bundle {} -> {}",
                source.display(),
                dest.display()
            )
        })?;
        return Ok(CacheFormFile {
            rewritten: false,
            required_space: file_len,
        });
    }
    drop(file);
    let data = std::fs::read(source)
        .with_context(|| format!("reading downloaded bundle {}", source.display()))?;
    let form = cache_form_with(&data, compress, compression)?;
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(dest, &form.data)
        .with_context(|| format!("writing cached bundle {}", dest.display()))?;
    Ok(CacheFormFile {
        rewritten: form.rewritten,
        required_space: form.required_space,
    })
}

/// Pure-Rust cache-form conversion (LZ4 when `compress` is true, uncompressed streamed blocks
/// otherwise), using [`CacheCompression::Lz4Flex`] for lightweight/mobile players.
pub fn cache_form(data: &[u8], compress: bool) -> Result<CacheForm> {
    cache_form_with(data, compress, CacheCompression::Lz4Flex)
}

/// Streams uncompressed bytes into fixed 128 KiB cache blocks written directly to `out`,
/// avoiding materializing the entire uncompressed content and intermediate block buffer in RAM.
struct CacheBlockWriter<'a> {
    out: &'a mut Vec<u8>,
    blocks: &'a mut Vec<Block>,
    pending: Vec<u8>,
    compress: bool,
    compression: CacheCompression,
}

impl<'a> CacheBlockWriter<'a> {
    fn new(
        out: &'a mut Vec<u8>,
        blocks: &'a mut Vec<Block>,
        compress: bool,
        compression: CacheCompression,
    ) -> Self {
        Self {
            out,
            blocks,
            pending: Vec::with_capacity(CACHE_BLOCK_SIZE),
            compress,
            compression,
        }
    }

    fn emit_chunk(&mut self, chunk: &[u8]) -> Result<()> {
        let start = self.out.len();
        if self.compress {
            match self.compression {
                CacheCompression::Lz4Flex => {
                    let bound = lz4_flex::block::get_maximum_output_size(chunk.len());
                    self.out.resize(start + bound, 0);
                    let written = lz4_flex::block::compress_into(chunk, &mut self.out[start..])
                        .context("LZ4 compression failed")?;
                    self.out.truncate(start + written);
                }
                #[cfg(feature = "lz4-hc")]
                CacheCompression::ReferenceLz4Hc => {
                    lz4_sys_block(chunk, self.out)?;
                }
            }
        } else {
            self.out.extend_from_slice(chunk);
        }
        self.blocks.push(Block {
            size: chunk.len() as u32,
            stored: (self.out.len() - start) as u32,
            flags: if self.compress {
                CACHE_LZ4
            } else {
                CACHE_STREAMED
            },
        });
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if !self.pending.is_empty() {
            let tail = std::mem::take(&mut self.pending);
            self.emit_chunk(&tail)?;
        }
        Ok(())
    }
}

impl Write for CacheBlockWriter<'_> {
    fn write(&mut self, mut buf: &[u8]) -> std::io::Result<usize> {
        let total = buf.len();
        while !buf.is_empty() {
            if self.pending.is_empty() && buf.len() >= CACHE_BLOCK_SIZE {
                let (chunk, rest) = buf.split_at(CACHE_BLOCK_SIZE);
                self.emit_chunk(chunk).map_err(std::io::Error::other)?;
                buf = rest;
                continue;
            }
            let need = CACHE_BLOCK_SIZE - self.pending.len();
            let take = need.min(buf.len());
            self.pending.extend_from_slice(&buf[..take]);
            buf = &buf[take..];
            if self.pending.len() == CACHE_BLOCK_SIZE {
                let full = std::mem::take(&mut self.pending);
                let result = self.emit_chunk(&full);
                self.pending = full;
                self.pending.clear();
                result.map_err(std::io::Error::other)?;
            }
        }
        Ok(total)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Prepares a downloaded AssetBundle archive for the AssetBundle cache using the selected
/// [`CacheCompression`] backend, keeping LZ4 archives when `compress` is true and uncompressed
/// archives otherwise. Streams source blocks in 128 KiB chunks directly into the output archive
/// so rewriting large LZMA downloads does not materialize full uncompressed copies in RAM.
pub fn cache_form_with(
    data: &[u8],
    compress: bool,
    compression: CacheCompression,
) -> Result<CacheForm> {
    let layout = Layout::read(data)?;
    if !cache_needs_rewrite(&layout.blocks, compress) {
        return Ok(CacheForm {
            data: data.to_vec(),
            rewritten: false,
            required_space: data.len() as u64,
        });
    }

    let (total_stored, total_uncompressed) = layout.validate(data.len() as u64)?;
    let _ = total_stored;
    let rewritten_flags = match compression {
        CacheCompression::Lz4Flex => CACHE_REWRITTEN_FLAGS_LZ4,
        #[cfg(feature = "lz4-hc")]
        CacheCompression::ReferenceLz4Hc => CACHE_REWRITTEN_FLAGS_LZ4HC,
    };

    let estimated_out = if compress {
        (total_uncompressed as usize / 2).saturating_add(4096)
    } else {
        (total_uncompressed as usize).saturating_add(4096)
    };
    let mut out = Vec::with_capacity(estimated_out);
    out.extend_from_slice(b"UnityFS\0");
    out.extend(layout.version.to_be_bytes());
    out.extend(layout.player.as_bytes());
    out.push(0);
    out.extend(layout.unity_version.as_bytes());
    out.push(0);
    let size_at = out.len();
    out.extend(0i64.to_be_bytes());
    let packed_info_len_at = out.len();
    out.extend(0u32.to_be_bytes());
    let info_len_at = out.len();
    out.extend(0u32.to_be_bytes());
    out.extend(rewritten_flags.to_be_bytes());
    if layout.version >= 7 {
        out.resize(out.len().div_ceil(16) * 16, 0);
    }

    let blocks_data = data.get(layout.data_start..).context("truncated bundle")?;
    let mut blocks = Vec::new();
    {
        let mut writer = CacheBlockWriter::new(&mut out, &mut blocks, compress, compression);
        let mut stored_at = 0usize;
        let mut scratch = Vec::new();
        for block in &layout.blocks {
            let stored_len = block.stored as usize;
            let unpacked_len = block.size as usize;
            let src = blocks_data
                .get(stored_at..stored_at + stored_len)
                .context("truncated bundle")?;
            stored_at += stored_len;
            let comp = (block.flags & 0x3f) as u32;
            match comp {
                0 => writer.write_all(src)?,
                1 => {
                    let mut reader = std::io::Cursor::new(src);
                    stream_lzma_from_reader(&mut reader, unpacked_len, &mut writer)?;
                }
                _ => {
                    if scratch.len() < unpacked_len {
                        scratch.resize(unpacked_len, 0);
                    }
                    decompress_into(src, comp, &mut scratch[..unpacked_len])?;
                    writer.write_all(&scratch[..unpacked_len])?;
                }
            }
        }
        writer.finish()?;
    }

    let mut info = vec![0u8; CACHE_INFO_HASH];
    info.extend((blocks.len() as u32).to_be_bytes());
    for block in &blocks {
        info.extend(block.size.to_be_bytes());
        info.extend(block.stored.to_be_bytes());
        info.extend(block.flags.to_be_bytes());
    }
    info.extend((layout.nodes.len() as u32).to_be_bytes());
    for node in &layout.nodes {
        info.extend(node.offset.to_be_bytes());
        info.extend(node.size.to_be_bytes());
        info.extend(node.flags.to_be_bytes());
        info.extend(node.path.as_bytes());
        info.push(0);
    }
    let packed_info_start = out.len();
    match compression {
        CacheCompression::Lz4Flex => {
            let bound = lz4_flex::block::get_maximum_output_size(info.len());
            out.resize(packed_info_start + bound, 0);
            let written = lz4_flex::block::compress_into(&info, &mut out[packed_info_start..])
                .context("LZ4 info compression failed")?;
            out.truncate(packed_info_start + written);
        }
        #[cfg(feature = "lz4-hc")]
        CacheCompression::ReferenceLz4Hc => {
            lz4_sys_hc_block(&info, &mut out)?;
        }
    }
    let packed_info_len = out.len() - packed_info_start;

    let total = out.len() as i64;
    out[size_at..size_at + 8].copy_from_slice(&total.to_be_bytes());
    out[packed_info_len_at..packed_info_len_at + 4]
        .copy_from_slice(&(packed_info_len as u32).to_be_bytes());
    out[info_len_at..info_len_at + 4].copy_from_slice(&(info.len() as u32).to_be_bytes());

    Ok(CacheForm {
        data: out,
        rewritten: true,
        required_space: cache_uncompressed_size(&layout),
    })
}
