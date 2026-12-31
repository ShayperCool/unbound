//! UnityFS header, block table, directory node layout parsing, validation, and contiguous
//! block decompression.

use std::fs::File;

use anyhow::{Context, Result, bail};

use super::compression::{decompress, decompress_into};

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let s = self
            .data
            .get(self.at..self.at + n)
            .context("truncated bundle")?;
        self.at += n;
        Ok(s)
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.bytes(2)?.try_into()?))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.bytes(4)?.try_into()?))
    }
    fn i64(&mut self) -> Result<i64> {
        Ok(i64::from_be_bytes(self.bytes(8)?.try_into()?))
    }
    fn cstring(&mut self) -> Result<String> {
        let rest = self.data.get(self.at..).context("truncated bundle")?;
        let end = rest
            .iter()
            .position(|&b| b == 0)
            .context("unterminated string")?;
        let s = String::from_utf8_lossy(&rest[..end]).to_string();
        self.at += end + 1;
        Ok(s)
    }
    fn align(&mut self, to: usize) {
        self.at = self.at.div_ceil(to) * to;
    }
}

/// A block of an archive: its uncompressed and stored sizes and its flags (the low six bits are
/// the compression, 0x40 marks a streamed block).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    pub size: u32,
    pub stored: u32,
    pub flags: u16,
}

/// A file of an archive's directory: where it lies in the content, its flags and path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub offset: i64,
    pub size: i64,
    pub flags: u32,
    pub path: String,
}

/// A UnityFS archive as stored: its header strings, its block and directory information and
/// where its data blocks start.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct Layout {
    pub version: u32,
    pub player: String,
    pub unity_version: String,
    /// The header's bytes, aligned as the format aligns it.
    pub header_size: usize,
    pub blocks: Vec<Block>,
    pub nodes: Vec<Node>,
    pub data_start: usize,
}

/// A nonzero CRC that does not match an archive's uncompressed content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CrcMismatch {
    pub expected: u32,
    pub actual: u32,
}

impl std::fmt::Display for CrcMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "CRC mismatch: the AssetBundle's uncompressed content has CRC {}, not the expected {}",
            self.actual, self.expected
        )
    }
}

impl std::error::Error for CrcMismatch {}

struct ParsedHeader {
    version: u32,
    player: String,
    unity_version: String,
    compressed_info: usize,
    uncompressed_info: usize,
    flags: u32,
    header_size: usize,
    data_start: usize,
}

impl ParsedHeader {
    fn read(data: &[u8]) -> Result<Self> {
        let mut r = Reader { data, at: 0 };
        let signature = r.cstring()?;
        if signature != "UnityFS" {
            bail!(
                "not a UnityFS AssetBundle (signature {signature:?}; UnityWeb and UnityRaw bundles are not supported)"
            );
        }
        let version = r.u32()?;
        if !(6..=8).contains(&version) {
            bail!("UnityFS format {version} is not supported");
        }
        let player = r.cstring()?;
        let unity_version = r.cstring()?;
        let _size = r.i64()?;
        let compressed_info = r.u32()? as usize;
        let uncompressed_info = r.u32()? as usize;
        if compressed_info > MAX_BUNDLE_INFO_BYTES {
            bail!(
                "bundle compressed info size {compressed_info} exceeds maximum {MAX_BUNDLE_INFO_BYTES}"
            );
        }
        if uncompressed_info > MAX_BUNDLE_INFO_BYTES {
            bail!(
                "bundle uncompressed info size {uncompressed_info} exceeds maximum {MAX_BUNDLE_INFO_BYTES}"
            );
        }
        let flags = r.u32()?;
        if version >= 7 {
            r.align(16);
        }
        let header_size = r.at;
        let info_at_end = flags & 0x80 != 0;
        let mut data_start = if info_at_end {
            header_size
        } else {
            header_size
                .checked_add(compressed_info)
                .context("truncated bundle")?
        };
        if flags & 0x200 != 0 {
            data_start = data_start.div_ceil(16) * 16;
        }
        Ok(Self {
            version,
            player,
            unity_version,
            compressed_info,
            uncompressed_info,
            flags,
            header_size,
            data_start,
        })
    }
}

pub(super) fn read_exact_at_offset(file: &File, offset: u64, buf: &mut [u8]) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        file.read_exact_at(buf, offset).map_err(|e| {
            if e.kind() == std::io::ErrorKind::UnexpectedEof {
                anyhow::anyhow!("truncated bundle")
            } else {
                e.into()
            }
        })
    }
    #[cfg(not(unix))]
    {
        use std::io::{Read, Seek, SeekFrom};
        let mut handle = file.try_clone()?;
        handle.seek(SeekFrom::Start(offset))?;
        handle.read_exact(buf).map_err(|e| {
            if e.kind() == std::io::ErrorKind::UnexpectedEof {
                anyhow::anyhow!("truncated bundle")
            } else {
                e.into()
            }
        })
    }
}

/// Maximum compressed or uncompressed blocks-and-directory info table size (64 MiB).
/// AssetBundle info tables store only block headers and directory paths; bounding them prevents
/// multi-GiB OOM allocations from crafted or corrupt headers before decompression.
pub(super) const MAX_BUNDLE_INFO_BYTES: usize = 64 * 1024 * 1024;
/// Minimum total uncompressed size before `Archive` uses lazy chunked reading instead of eager
/// single-buffer decoding (for tiny archives eager decoding avoids holding an open file descriptor).
const LAZY_ARCHIVE_THRESHOLD: u64 = 256 * 1024;
/// Minimum blocks / uncompressed bytes before `Layout::content_from_blocks` fans out across rayon.
#[cfg(feature = "parallel")]
pub(super) const PARALLEL_BLOCK_THRESHOLD: usize = 4;
#[cfg(feature = "parallel")]
pub(super) const PARALLEL_BYTES_THRESHOLD: usize = 512 * 1024;

impl Layout {
    fn from_header_and_info(header: ParsedHeader, info_bytes: &[u8]) -> Result<Layout> {
        if header.uncompressed_info > MAX_BUNDLE_INFO_BYTES {
            bail!(
                "bundle uncompressed info size {} exceeds maximum {MAX_BUNDLE_INFO_BYTES}",
                header.uncompressed_info
            );
        }
        if header.uncompressed_info > 0 && info_bytes.is_empty() {
            bail!("truncated bundle");
        }
        let info = decompress(info_bytes, header.flags & 0x3f, header.uncompressed_info)?;
        let mut ir = Reader {
            data: &info,
            at: 16,
        };
        let block_count = ir.u32()? as usize;
        let mut blocks = Vec::with_capacity(block_count.min(info.len() / 10));
        for _ in 0..block_count {
            blocks.push(Block {
                size: ir.u32()?,
                stored: ir.u32()?,
                flags: ir.u16()?,
            });
        }
        let node_count = ir.u32()? as usize;
        let mut nodes = Vec::with_capacity(node_count.min(info.len() / 21));
        for _ in 0..node_count {
            nodes.push(Node {
                offset: ir.i64()?,
                size: ir.i64()?,
                flags: ir.u32()?,
                path: ir.cstring()?,
            });
        }
        Ok(Layout {
            version: header.version,
            player: header.player,
            unity_version: header.unity_version,
            header_size: header.header_size,
            blocks,
            nodes,
            data_start: header.data_start,
        })
    }

    pub fn read(data: &[u8]) -> Result<Layout> {
        let header = ParsedHeader::read(data)?;
        let info_at_end = header.flags & 0x80 != 0;
        let info_bytes = if info_at_end {
            data.len()
                .checked_sub(header.compressed_info)
                .and_then(|start| data.get(start..))
                .context("truncated bundle")?
        } else {
            header
                .header_size
                .checked_add(header.compressed_info)
                .and_then(|end| data.get(header.header_size..end))
                .context("truncated bundle")?
        };
        Self::from_header_and_info(header, info_bytes)
    }

    /// Reads only the UnityFS header and block/directory info table from an open file at `offset`.
    pub fn read_from_file(file: &File, offset: u64, file_len: u64) -> Result<Layout> {
        let archive_len = file_len
            .checked_sub(offset)
            .context("the offset lies past the file's end")?;
        Self::read_from_file_slice(file, offset, archive_len)
    }

    /// Reads only the UnityFS header and block/directory info table from an open file slice
    /// `[offset .. offset + archive_len)` (for example a `Stored` APK entry opened via fd).
    pub fn read_from_file_slice(file: &File, offset: u64, archive_len: u64) -> Result<Layout> {
        let head_len = (archive_len.min(4096)) as usize;
        let mut head_buf = [0u8; 4096];
        let head = &mut head_buf[..head_len];
        if head_len > 0 {
            read_exact_at_offset(file, offset, head)?;
        }
        let header = ParsedHeader::read(head)?;
        let info_at_end = header.flags & 0x80 != 0;
        let compressed_info = header.compressed_info as u64;
        if info_at_end {
            let rel_start = archive_len
                .checked_sub(compressed_info)
                .context("truncated bundle")?;
            let abs_start = offset
                .checked_add(rel_start)
                .context("archive offset overflow")?;
            let mut info_buf = vec![0u8; header.compressed_info];
            if !info_buf.is_empty() {
                read_exact_at_offset(file, abs_start, &mut info_buf)?;
            }
            Self::from_header_and_info(header, &info_buf)
        } else {
            let rel_start = header.header_size as u64;
            let rel_end = rel_start
                .checked_add(compressed_info)
                .filter(|&end| end <= archive_len)
                .context("truncated bundle")?;
            if rel_end <= head.len() as u64 {
                let start = header.header_size;
                Self::from_header_and_info(header, &head[start..rel_end as usize])
            } else {
                let abs_start = offset
                    .checked_add(rel_start)
                    .context("archive offset overflow")?;
                let mut info_buf = vec![0u8; header.compressed_info];
                if !info_buf.is_empty() {
                    read_exact_at_offset(file, abs_start, &mut info_buf)?;
                }
                Self::from_header_and_info(header, &info_buf)
            }
        }
    }

    /// Whether the blocks can be read on demand by offset (LZ4/uncompressed blocks larger than
    /// [`LAZY_ARCHIVE_THRESHOLD`]). Nonzero CRC is verified via bounded streaming batches before
    /// constructing a chunked archive so CRC-checked Addressables stay lazy without retaining full
    /// uncompressed buffers in RAM.
    pub(super) fn is_chunk_seekable(&self, total_uncompressed: u64) -> bool {
        total_uncompressed > LAZY_ARCHIVE_THRESHOLD
            && self
                .blocks
                .iter()
                .all(|b| matches!(b.flags & 0x3f, 0 | 2 | 3))
    }

    /// Whether a non-chunk-seekable archive containing LZMA blocks is large enough to benefit from
    /// lazy streaming / bounded-LRU storage rather than keeping its full uncompressed stream
    /// permanently pinned in RAM.
    pub(super) fn is_lazy_lzma(&self, total_uncompressed: u64) -> bool {
        total_uncompressed > LAZY_ARCHIVE_THRESHOLD
            && self.blocks.iter().any(|b| (b.flags & 0x3f) == 1)
    }

    /// Validates block compression methods, stored byte bounds against `archive_len`, and
    /// directory node ranges, returning `(total_stored_bytes, total_uncompressed_bytes)`.
    pub fn validate(&self, archive_len: u64) -> Result<(u64, u64)> {
        let mut total_stored = 0u64;
        let mut total_uncompressed = 0u64;
        for block in &self.blocks {
            let compression = (block.flags & 0x3f) as u32;
            match compression {
                0 => {
                    if block.stored != block.size {
                        bail!(
                            "an uncompressed block has {} stored bytes, expected {}",
                            block.stored,
                            block.size
                        );
                    }
                }
                1..=3 => {}
                other => bail!("blocks compressed with method {other} are not supported"),
            }
            total_stored = total_stored
                .checked_add(u64::from(block.stored))
                .context("bundle size overflow")?;
            total_uncompressed = total_uncompressed
                .checked_add(u64::from(block.size))
                .context("bundle size overflow")?;
        }
        let blocks_end = (self.data_start as u64)
            .checked_add(total_stored)
            .context("truncated bundle")?;
        if blocks_end > archive_len {
            bail!("truncated bundle");
        }
        for node in &self.nodes {
            if node.offset < 0 || node.size < 0 {
                bail!("bundle file {} lies past the data", node.path);
            }
            let end = (node.offset as u64)
                .checked_add(node.size as u64)
                .with_context(|| format!("bundle file {} lies past the data", node.path))?;
            if end > total_uncompressed {
                bail!("bundle file {} lies past the data", node.path);
            }
        }
        Ok((total_stored, total_uncompressed))
    }

    /// The data blocks decompressed, in order. A nonzero `crc` is checked against them (CRC-32,
    /// IEEE, zlib's), as they decompress: no second pass, no extra copy.
    pub fn content(&self, data: &[u8], crc: u32) -> Result<Vec<u8>> {
        let blocks_slice = data.get(self.data_start..).context("truncated bundle")?;
        self.content_from_blocks(blocks_slice, crc)
    }

    /// Decompresses all blocks starting at offset 0 of `blocks_data` into one contiguous buffer,
    /// validating `crc` when nonzero. Multi-block archives parallelize decompression and per-block
    /// CRC-32 hashing (combined in block order via [`crc32fast::Hasher::combine`]) when the
    /// `parallel` feature is enabled.
    pub fn content_from_blocks(&self, blocks_data: &[u8], crc: u32) -> Result<Vec<u8>> {
        let mut total_uncompressed = 0usize;
        let mut total_stored = 0usize;
        for block in &self.blocks {
            total_uncompressed = total_uncompressed
                .checked_add(block.size as usize)
                .context("bundle size overflow")?;
            total_stored = total_stored
                .checked_add(block.stored as usize)
                .context("bundle size overflow")?;
        }
        if total_stored > blocks_data.len() {
            bail!("truncated bundle");
        }
        let mut stream = vec![0u8; total_uncompressed];

        #[cfg(feature = "parallel")]
        let use_parallel = self.blocks.len() >= PARALLEL_BLOCK_THRESHOLD
            && total_uncompressed >= PARALLEL_BYTES_THRESHOLD;
        #[cfg(not(feature = "parallel"))]
        let use_parallel = false;

        if use_parallel {
            #[cfg(feature = "parallel")]
            {
                use rayon::prelude::*;

                let mut tasks: Vec<(&[u8], u32, &mut [u8])> = Vec::with_capacity(self.blocks.len());
                let mut stored_at = 0usize;
                let mut rest = stream.as_mut_slice();
                for block in &self.blocks {
                    let stored_len = block.stored as usize;
                    let src = &blocks_data[stored_at..stored_at + stored_len];
                    stored_at += stored_len;
                    let (dst, tail) = rest.split_at_mut(block.size as usize);
                    rest = tail;
                    tasks.push((src, (block.flags & 0x3f) as u32, dst));
                }

                if crc == 0 {
                    tasks
                        .into_par_iter()
                        .try_for_each(|(src, comp, dst)| decompress_into(src, comp, dst))?;
                } else {
                    let hashers: Vec<crc32fast::Hasher> = tasks
                        .into_par_iter()
                        .map(|(src, comp, dst)| -> Result<crc32fast::Hasher> {
                            decompress_into(src, comp, dst)?;
                            let mut h = crc32fast::Hasher::new();
                            h.update(dst);
                            Ok(h)
                        })
                        .collect::<Result<Vec<_>>>()?;
                    let mut combined = crc32fast::Hasher::new();
                    for h in &hashers {
                        combined.combine(h);
                    }
                    let actual = combined.finalize();
                    if actual != crc {
                        return Err(CrcMismatch {
                            expected: crc,
                            actual,
                        }
                        .into());
                    }
                }
                return Ok(stream);
            }
        }

        let mut hasher = (crc != 0).then(crc32fast::Hasher::new);
        let mut stored_at = 0usize;
        let mut out_at = 0usize;
        for block in &self.blocks {
            let stored_len = block.stored as usize;
            let unpacked_len = block.size as usize;
            let bytes = blocks_data
                .get(stored_at..stored_at + stored_len)
                .context("truncated bundle")?;
            stored_at += stored_len;
            let dst = &mut stream[out_at..out_at + unpacked_len];
            decompress_into(bytes, (block.flags & 0x3f) as u32, dst)?;
            if let Some(hasher) = &mut hasher {
                hasher.update(dst);
            }
            out_at += unpacked_len;
        }
        if let Some(hasher) = hasher {
            let actual = hasher.finalize();
            if actual != crc {
                return Err(CrcMismatch {
                    expected: crc,
                    actual,
                }
                .into());
            }
        }
        Ok(stream)
    }
}
