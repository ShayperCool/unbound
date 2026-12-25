//! Unity's AssetBundle archives (UnityFS, formats 6 to 8): the header, the blocks (uncompressed,
//! LZMA, LZ4) and the files they hold (serialized files, `.resS` and `.resource` streams), and the
//! documents of a serialized file in it as Unbound reads assets: references by pseudo GUID
//! (`bundle:CAB-…` for another bundle file, the built-in files' GUIDs), textures with their pixels
//! inline and block-compressed formats decoded to RGBA32.

mod archive;
mod cache;
mod chunked;
mod compression;
mod documents;
mod layout;
mod texture;

#[cfg(test)]
mod tests_archive;
#[cfg(test)]
mod tests_storage;
#[cfg(test)]
mod tests_texture;

use std::borrow::Cow;

use anyhow::{Context, Result, bail};

use crate::serialized::SerializedFile;

use self::documents::{external_reference, prepare_documents_with};

pub use self::archive::{Archive, DocumentsRequest, OpenBundle, parse_documents_key};
pub use self::cache::{
    CACHE_REWRITTEN_FLAGS_LZ4, CACHE_REWRITTEN_FLAGS_LZ4HC, CacheCompression, CacheForm,
    cache_form, cache_form_with,
};
pub(crate) use self::compression::compress_lz4_chunk;
pub use self::documents::TextureInlineMode;
pub use self::layout::{Block, CrcMismatch, Layout, Node};
pub use self::texture::{
    decode_bc6h_to_rgba_f32, decode_eac_norm_rgba_f32, decode_unity_blocks_to_rgba_f32,
    decode_unity_blocks_to_rgba8,
};

/// A file of an archive: its path (`CAB-…`, `CAB-….resS`, `BuildPlayer-Scene`, …) and bytes.
#[derive(Debug, Clone)]
pub struct BundleFile {
    pub path: String,
    pub flags: u32,
    pub data: Vec<u8>,
}

/// An AssetBundle archive, decompressed.
#[derive(Debug, Clone)]
pub struct Bundle {
    pub unity_version: String,
    pub files: Vec<BundleFile>,
}

/// A node flag: the file is a serialized file (not a stream).
pub const NODE_SERIALIZED: u32 = 4;

/// Source of raw bytes for a stream inside a bundle (`.resS` / `.resource`).
trait StreamSource {
    fn stream_bytes(&self, path: &str, offset: usize, size: usize) -> Option<Cow<'_, [u8]>>;
}

impl StreamSource for Bundle {
    fn stream_bytes(&self, path: &str, offset: usize, size: usize) -> Option<Cow<'_, [u8]>> {
        self.stream(path, offset, size).map(Cow::Borrowed)
    }
}

impl Bundle {
    pub fn parse(data: &[u8]) -> Result<Bundle> {
        Bundle::parse_with_crc(data, 0)
    }

    /// [`Bundle::parse`], checking the archive's uncompressed content against `crc` first when it
    /// is not 0 (the `crc` of AssetBundle.LoadFromFile, LoadFromMemory and LoadFromStream). The
    /// content is the data blocks decompressed, in order, without the header and the block and
    /// directory information: its CRC-32 (IEEE, zlib's) is the `CRC:` the Editor writes to the
    /// bundle's `.manifest`, the same for every compression. A mismatch fails with a
    /// [`CrcMismatch`] before any file of the archive is made.
    pub fn parse_with_crc(data: &[u8], crc: u32) -> Result<Bundle> {
        let layout = Layout::read(data)?;
        let stream = layout.content(data, crc)?;
        let files = layout
            .nodes
            .into_iter()
            .map(|node| {
                let (offset, size) = (node.offset as usize, node.size as usize);
                let data = offset
                    .checked_add(size)
                    .and_then(|end| stream.get(offset..end))
                    .with_context(|| format!("bundle file {} lies past the data", node.path))?
                    .to_vec();
                Ok(BundleFile {
                    path: node.path,
                    flags: node.flags,
                    data,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Bundle {
            unity_version: layout.unity_version,
            files,
        })
    }

    pub fn file(&self, path: &str) -> Option<&BundleFile> {
        self.files.iter().find(|f| f.path == path)
    }

    /// Serializes this archive as a UnityFS format 8 bundle (128 KiB LZ4 blocks, LZ4-compressed
    /// block and directory table at the end), readable by [`Bundle::parse`] and Unity 6000.0.
    pub fn write(&self) -> Vec<u8> {
        self.write_with_compression(2, false)
            .expect("LZ4 bundle serialization cannot fail")
            .0
    }

    /// Serializes this archive as a UnityFS format 8 bundle using the requested Unity
    /// `CompressionType` (`0` = None, `1` = LZMA, `2` = LZ4, `3` = LZ4HC) and optional
    /// `strip_unity_version` (`0.0.0`). Returns `(archive_bytes, uncompressed_content_crc32)`.
    pub fn write_with_compression(
        &self,
        compression_type: u32,
        strip_unity_version: bool,
    ) -> Result<(Vec<u8>, u32)> {
        const VERSION: u32 = 8;
        const CHUNK: usize = 128 * 1024;
        const COMP_NONE: u16 = 0;
        const COMP_LZMA: u16 = 1;
        const COMP_LZ4: u16 = 2;
        const COMP_LZ4HC: u16 = 3;
        const FLAGS_INFO_AT_END_NONE: u32 = 0x40 | 0x80;
        const FLAGS_INFO_AT_END_LZ4: u32 = 0x02 | 0x40 | 0x80;

        // Concatenate all files into a contiguous uncompressed stream and record directory nodes.
        let mut nodes = Vec::with_capacity(self.files.len());
        let mut stream = Vec::new();
        for f in &self.files {
            let offset = stream.len() as i64;
            let size = f.data.len() as i64;
            stream.extend_from_slice(&f.data);
            nodes.push((offset, size, f.flags, f.path.as_str()));
        }
        let crc = crc32fast::hash(&stream);

        let mut blocks = Vec::new();
        let mut body = Vec::new();
        match compression_type {
            0 => {
                // Uncompressed (single block or 128 KiB chunks).
                if stream.is_empty() {
                    blocks.push((0u32, 0u32, COMP_NONE));
                } else {
                    for chunk in stream.chunks(CHUNK) {
                        blocks.push((chunk.len() as u32, chunk.len() as u32, COMP_NONE));
                        body.extend_from_slice(chunk);
                    }
                }
            }
            1 => {
                // LZMA1 UnityFS single block: [5-byte props][raw LZMA1 stream] (no 8-byte size).
                if stream.is_empty() {
                    blocks.push((0u32, 0u32, COMP_NONE));
                } else {
                    let mut lzma_out = Vec::new();
                    lzma_rs::lzma_compress(&mut std::io::Cursor::new(&stream), &mut lzma_out)
                        .map_err(|e| anyhow::anyhow!("LZMA bundle compression failed: {e}"))?;
                    if lzma_out.len() >= 13 && (lzma_out.len() - 8) < stream.len() {
                        let mut unity_lzma = Vec::with_capacity(lzma_out.len() - 8);
                        unity_lzma.extend_from_slice(&lzma_out[..5]);
                        unity_lzma.extend_from_slice(&lzma_out[13..]);
                        blocks.push((stream.len() as u32, unity_lzma.len() as u32, COMP_LZMA));
                        body.extend_from_slice(&unity_lzma);
                    } else {
                        blocks.push((stream.len() as u32, stream.len() as u32, COMP_NONE));
                        body.extend_from_slice(&stream);
                    }
                }
            }
            2 | 3 => {
                // Chunked 128 KiB LZ4 / LZ4HC blocks.
                let comp_flag = if compression_type == 3 {
                    COMP_LZ4HC
                } else {
                    COMP_LZ4
                };
                if stream.is_empty() {
                    blocks.push((0u32, 0u32, COMP_NONE));
                } else {
                    for chunk in stream.chunks(CHUNK) {
                        let compressed = compress_lz4_chunk(chunk, compression_type == 3);
                        if compressed.len() < chunk.len() {
                            blocks.push((chunk.len() as u32, compressed.len() as u32, comp_flag));
                            body.extend_from_slice(&compressed);
                        } else {
                            blocks.push((chunk.len() as u32, chunk.len() as u32, COMP_NONE));
                            body.extend_from_slice(chunk);
                        }
                    }
                }
            }
            other => bail!("unsupported bundle compression type {other}"),
        }

        // Build block and directory info table.
        let mut info = Vec::new();
        info.extend_from_slice(&[0u8; 16]);
        info.extend_from_slice(&(blocks.len() as u32).to_be_bytes());
        for &(size, stored, flags) in &blocks {
            info.extend_from_slice(&size.to_be_bytes());
            info.extend_from_slice(&stored.to_be_bytes());
            info.extend_from_slice(&flags.to_be_bytes());
        }
        info.extend_from_slice(&(nodes.len() as u32).to_be_bytes());
        for &(offset, size, flags, path) in &nodes {
            info.extend_from_slice(&offset.to_be_bytes());
            info.extend_from_slice(&size.to_be_bytes());
            info.extend_from_slice(&flags.to_be_bytes());
            info.extend_from_slice(path.as_bytes());
            info.push(0);
        }
        let (stored_info, header_flags) = if compression_type == 0 {
            (info.clone(), FLAGS_INFO_AT_END_NONE)
        } else {
            let compressed_info = lz4_flex::block::compress(&info);
            if compressed_info.len() < info.len() {
                (compressed_info, FLAGS_INFO_AT_END_LZ4)
            } else {
                (info.clone(), FLAGS_INFO_AT_END_NONE)
            }
        };

        // Write header, 16-byte align, data blocks, then info table at end.
        let unity_ver = if strip_unity_version {
            "0.0.0"
        } else {
            self.unity_version.as_str()
        };
        let mut out = Vec::new();
        out.extend_from_slice(b"UnityFS\0");
        out.extend_from_slice(&VERSION.to_be_bytes());
        out.extend_from_slice(b"5.x.x\0");
        out.extend_from_slice(unity_ver.as_bytes());
        out.push(0);
        let size_at = out.len();
        out.extend_from_slice(&[0u8; 8]);
        out.extend_from_slice(&(stored_info.len() as u32).to_be_bytes());
        out.extend_from_slice(&(info.len() as u32).to_be_bytes());
        out.extend_from_slice(&header_flags.to_be_bytes());
        out.resize(out.len().next_multiple_of(16), 0);
        out.extend_from_slice(&body);
        out.extend_from_slice(&stored_info);
        let total = out.len() as i64;
        out[size_at..size_at + 8].copy_from_slice(&total.to_be_bytes());
        Ok((out, crc))
    }

    /// The serialized files (CAB files and built scenes).
    pub fn serialized_files(&self) -> impl Iterator<Item = &BundleFile> {
        self.files
            .iter()
            .filter(|f| f.flags & NODE_SERIALIZED != 0 || SerializedFile::parse(&f.data).is_ok())
    }

    /// The bytes a stream reference (`archive:/CAB-…/CAB-….resS`) names in this bundle.
    pub fn stream(&self, path: &str, offset: usize, size: usize) -> Option<&[u8]> {
        let name = path.rsplit('/').next().unwrap_or(path);
        self.file(name)?.data.get(offset..offset + size)
    }

    /// A serialized file's objects as documents (see the module's documentation).
    pub fn documents(&self, path: &str) -> Result<Vec<unbound_yaml::Document>> {
        let mut docs = self.raw_documents(path)?;
        self.prepare_documents(&mut docs)?;
        Ok(docs)
    }

    /// Decoded serialized input, before stream data is inlined. Diagnostics use these paths
    /// while capturing reads from the same conversion used by `documents`.
    pub fn raw_documents(&self, path: &str) -> Result<Vec<unbound_yaml::Document>> {
        let file = self
            .file(path)
            .with_context(|| format!("the bundle has no file {path}"))?;
        crate::serialized::documents_with(&file.data, external_reference)
    }

    /// Apply the bundle's texture, mesh and shader conversions to decoded documents.
    pub fn prepare_documents(&self, docs: &mut [unbound_yaml::Document]) -> Result<()> {
        prepare_documents_with(self, docs)
    }
}
