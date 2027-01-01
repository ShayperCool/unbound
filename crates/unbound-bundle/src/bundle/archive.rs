//! Runtime-opened UnityFS `Archive`, selective serialized-file document loading
//! (`header_documents`, `documents_for_ids`, `documents_for_closure`), document request key
//! parsing, and `OpenBundle` incremental closure tracking.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};

use anyhow::{Context, Result};

use crate::serialized::SerializedFileIndex;

use super::chunked::{
    ChunkSource, ChunkedArchive, CrcSpanSource, verify_crc_chunked_blocks, verify_crc_slice,
};
use super::documents::{TextureInlineMode, external_reference, prepare_documents_with_mode};
use super::layout::{Layout, Node, read_exact_at_offset};
use super::{Bundle, StreamSource};

pub(super) enum ArchiveStorage {
    /// Single contiguous decompressed stream shared across all nodes with zero per-file copies
    /// (used only for tiny `<= 256 KiB` archives or non-Unix file loads).
    Eager(Vec<u8>),
    /// On-demand chunked UnityFS reader (LZ4/uncompressed, with streaming CRC verification when
    /// `crc != 0`) backed by the globally bounded LRU decoded-block cache.
    Chunked(ChunkedArchive),
    /// Lazy streaming LZMA reader for large (`> 256 KiB`) LZMA UnityFS archives: verifies nonzero
    /// CRC via bounded 64 KiB streaming, retains zero uncompressed RAM at open time, caches blocks
    /// fitting the global LRU budget for fast repeat reads, and streams prefix/range slices when a
    /// single LZMA block exceeds the global budget.
    LazyLzma(ChunkedArchive),
}

/// A runtime-opened UnityFS AssetBundle archive.
///
/// For chunk-based archives (uncompressed / LZ4 / LZ4HC) and large LZMA archives (`> 256 KiB`),
/// only the header and block/directory info table are read at open time (with nonzero `crc`
/// verified via bounded streaming); data blocks decompress on demand through the globally bounded
/// LRU decoded-block cache and can be evicted at any time via [`Archive::evict_caches`] or
/// [`super::evict_global_block_cache`]. Tiny archives (`<= 256 KiB`) decompress once into a single
/// contiguous buffer so they do not hold open file descriptors.
pub struct Archive {
    pub unity_version: String,
    pub nodes: Vec<Node>,
    pub(super) storage: ArchiveStorage,
    pub(super) serialized_indices: Mutex<HashMap<String, Arc<SerializedFileIndex>>>,
}

impl Archive {
    fn with_storage(unity_version: String, nodes: Vec<Node>, storage: ArchiveStorage) -> Self {
        Self {
            unity_version,
            nodes,
            storage,
            serialized_indices: Mutex::new(HashMap::new()),
        }
    }

    /// Opens a UnityFS archive from an owned byte buffer (`LoadFromMemory` / `LoadFromStream`).
    pub fn open_bytes(data: Vec<u8>, crc: u32) -> Result<Self> {
        let layout = Layout::read(&data)?;
        let (_, total_uncompressed) = layout.validate(data.len() as u64)?;
        let can_chunked = layout.is_chunk_seekable(total_uncompressed);
        let can_lazy_lzma = !can_chunked && layout.is_lazy_lzma(total_uncompressed);
        if can_chunked || can_lazy_lzma {
            if crc != 0 {
                let source = CrcSpanSource::Memory {
                    data: &data,
                    base: layout.data_start,
                };
                verify_crc_chunked_blocks(&layout.blocks, &source, crc)?;
            }
            let chunked =
                ChunkedArchive::new(&layout, total_uncompressed, ChunkSource::Memory(data));
            let storage = if can_chunked {
                ArchiveStorage::Chunked(chunked)
            } else {
                ArchiveStorage::LazyLzma(chunked)
            };
            return Ok(Self::with_storage(
                layout.unity_version,
                layout.nodes,
                storage,
            ));
        }
        let stream = layout.content(&data, crc)?;
        Ok(Self::with_storage(
            layout.unity_version,
            layout.nodes,
            ArchiveStorage::Eager(stream),
        ))
    }

    /// Opens a UnityFS archive from a borrowed byte slice.
    pub fn open_slice(data: &[u8], crc: u32) -> Result<Self> {
        let layout = Layout::read(data)?;
        let (_, total_uncompressed) = layout.validate(data.len() as u64)?;
        let can_chunked = layout.is_chunk_seekable(total_uncompressed);
        let can_lazy_lzma = !can_chunked && layout.is_lazy_lzma(total_uncompressed);
        if can_chunked || can_lazy_lzma {
            if crc != 0 {
                let source = CrcSpanSource::Memory {
                    data,
                    base: layout.data_start,
                };
                verify_crc_chunked_blocks(&layout.blocks, &source, crc)?;
            }
            let owned: Vec<u8> = data.to_vec();
            let chunked =
                ChunkedArchive::new(&layout, total_uncompressed, ChunkSource::Memory(owned));
            let storage = if can_chunked {
                ArchiveStorage::Chunked(chunked)
            } else {
                ArchiveStorage::LazyLzma(chunked)
            };
            return Ok(Self::with_storage(
                layout.unity_version,
                layout.nodes,
                storage,
            ));
        }
        let stream = layout.content(data, crc)?;
        Ok(Self::with_storage(
            layout.unity_version,
            layout.nodes,
            ArchiveStorage::Eager(stream),
        ))
    }

    /// Opens a UnityFS archive from a file on disk starting at byte `offset`.
    pub fn open_file(path: &Path, offset: u64, crc: u32) -> Result<Self> {
        let file = File::open(path)
            .with_context(|| format!("Unable to open archive file: {}", path.display()))?;
        let file_len = file
            .metadata()
            .with_context(|| format!("Unable to open archive file: {}", path.display()))?
            .len();
        let archive_len = file_len
            .checked_sub(offset)
            .context("the offset lies past the file's end")?;
        Self::open_file_slice(file, offset, archive_len, crc)
    }

    /// Opens a UnityFS archive embedded in `[offset .. offset + archive_len)` of an already-open
    /// file descriptor (such as a `Stored` Android APK entry via `AAsset_openFileDescriptor64`),
    /// using zero-copy lazy chunked `pread` when supported.
    pub fn open_file_slice(file: File, offset: u64, archive_len: u64, crc: u32) -> Result<Self> {
        let file_len = file
            .metadata()
            .context("Unable to inspect archive file")?
            .len();
        let slice_end = offset
            .checked_add(archive_len)
            .context("archive slice overflows file bounds")?;
        if slice_end > file_len {
            anyhow::bail!("the archive slice lies past the file's end");
        }
        let layout = Layout::read_from_file_slice(&file, offset, archive_len)?;
        let (total_stored, total_uncompressed) = layout.validate(archive_len)?;

        #[cfg(unix)]
        let can_chunked = layout.is_chunk_seekable(total_uncompressed);
        #[cfg(unix)]
        let can_lazy_lzma = !can_chunked && layout.is_lazy_lzma(total_uncompressed);
        #[cfg(not(unix))]
        let (can_chunked, can_lazy_lzma) = {
            let _ = total_uncompressed;
            (false, false)
        };

        if can_chunked || can_lazy_lzma {
            #[cfg(unix)]
            {
                if crc != 0 {
                    let source = CrcSpanSource::File {
                        file: &file,
                        blocks_base: offset + layout.data_start as u64,
                    };
                    verify_crc_chunked_blocks(&layout.blocks, &source, crc)?;
                }
                let chunked = ChunkedArchive::new(
                    &layout,
                    total_uncompressed,
                    ChunkSource::File {
                        file,
                        base_offset: offset,
                    },
                );
                let storage = if can_chunked {
                    ArchiveStorage::Chunked(chunked)
                } else {
                    ArchiveStorage::LazyLzma(chunked)
                };
                return Ok(Self::with_storage(
                    layout.unity_version,
                    layout.nodes,
                    storage,
                ));
            }
        }

        // Eager path (LZMA or tiny <=256 KiB archive): read only the stored blocks starting at
        // `offset + layout.data_start` directly into one buffer.
        let stored_len = usize::try_from(total_stored).context("bundle size overflow")?;
        let mut raw_blocks = vec![0u8; stored_len];
        if stored_len > 0 {
            read_exact_at_offset(&file, offset + layout.data_start as u64, &mut raw_blocks)?;
        }
        let all_uncompressed = layout.blocks.iter().all(|b| (b.flags & 0x3f) == 0);
        let stream = if all_uncompressed {
            verify_crc_slice(&raw_blocks, crc)?;
            raw_blocks
        } else {
            layout.content_from_blocks(&raw_blocks, crc)?
        };
        Ok(Self::with_storage(
            layout.unity_version,
            layout.nodes,
            ArchiveStorage::Eager(stream),
        ))
    }

    /// Wraps an already-constructed in-memory [`Bundle`] as an [`Archive`].
    pub fn from_bundle(bundle: Bundle) -> Self {
        let total: usize = bundle.files.iter().map(|f| f.data.len()).sum();
        let mut content = Vec::with_capacity(total);
        let mut nodes = Vec::with_capacity(bundle.files.len());
        for f in bundle.files {
            let offset = content.len() as i64;
            let size = f.data.len() as i64;
            content.extend_from_slice(&f.data);
            nodes.push(Node {
                offset,
                size,
                flags: f.flags,
                path: f.path,
            });
        }
        Self::with_storage(bundle.unity_version, nodes, ArchiveStorage::Eager(content))
    }

    fn node(&self, path: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.path == path)
    }

    /// Reads the bytes of a file entry inside this archive.
    pub fn file_bytes(&self, path: &str) -> Result<Cow<'_, [u8]>> {
        let node = self
            .node(path)
            .with_context(|| format!("the bundle has no file {path}"))?;
        let offset = node.offset as u64;
        let size = node.size as usize;
        self.slice_bytes(offset, size)
    }

    /// Reads a byte slice from a stream file (`archive:/CAB-…/CAB-….resS` or basename).
    pub fn stream(&self, path: &str, offset: usize, size: usize) -> Option<Cow<'_, [u8]>> {
        let name = path.rsplit('/').next().unwrap_or(path);
        let node = self.node(name)?;
        let node_size = node.size as usize;
        if offset.checked_add(size)? > node_size {
            return None;
        }
        let abs_offset = (node.offset as u64).checked_add(offset as u64)?;
        self.slice_bytes(abs_offset, size).ok()
    }

    fn slice_bytes(&self, offset: u64, size: usize) -> Result<Cow<'_, [u8]>> {
        match &self.storage {
            ArchiveStorage::Eager(content) => {
                let start = usize::try_from(offset).context("bundle slice out of range")?;
                let end = start
                    .checked_add(size)
                    .context("bundle slice out of range")?;
                Ok(Cow::Borrowed(
                    content
                        .get(start..end)
                        .context("bundle slice out of range")?,
                ))
            }
            ArchiveStorage::Chunked(chunked) | ArchiveStorage::LazyLzma(chunked) => {
                Ok(Cow::Owned(chunked.read_range(offset, size)?))
            }
        }
    }

    /// Resident backing buffer bytes owned directly by this archive (`0` for file-backed lazy
    /// archives, compressed archive bytes for memory-backed lazy archives, or full uncompressed
    /// bytes for small eager archives).
    pub fn backing_bytes(&self) -> usize {
        match &self.storage {
            ArchiveStorage::Eager(content) => content.len(),
            ArchiveStorage::Chunked(chunked) | ArchiveStorage::LazyLzma(chunked) => {
                chunked.backing_bytes()
            }
        }
    }

    /// Decoded block bytes currently cached for this archive inside the global LRU block cache.
    pub fn cached_block_bytes(&self) -> usize {
        match &self.storage {
            ArchiveStorage::Eager(_) => 0,
            ArchiveStorage::Chunked(chunked) | ArchiveStorage::LazyLzma(chunked) => {
                chunked.cached_block_bytes()
            }
        }
    }

    /// Total resident archive memory (`backing_bytes + cached_block_bytes`).
    pub fn resident_bytes(&self) -> usize {
        self.backing_bytes() + self.cached_block_bytes()
    }

    /// Number of parsed serialized-file header indices currently cached on this archive.
    pub fn cached_serialized_index_count(&self) -> usize {
        self.serialized_indices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    /// Evicts this archive's decoded blocks from the global LRU cache and drops parsed serialized
    /// file header indices (which rebuild lazily if needed again). Returns the number of decoded
    /// block bytes reclaimed.
    pub fn evict_caches(&self) -> usize {
        self.serialized_indices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        match &self.storage {
            ArchiveStorage::Eager(_) => 0,
            ArchiveStorage::Chunked(chunked) | ArchiveStorage::LazyLzma(chunked) => {
                chunked.evict_cached_blocks()
            }
        }
    }

    /// A serialized file's objects as documents, with texture/mesh/shader conversions applied.
    pub fn documents(&self, path: &str) -> Result<Vec<unbound_yaml::Document>> {
        self.documents_with_texture_mode(path, TextureInlineMode::Expanded)
    }

    /// Like [`documents`](Self::documents), but keeps plain block-compressed textures (DXT/BC/ETC/ASTC)
    /// as their compressed blocks in `image data` instead of expanding every mip to RGBA32 and
    /// duplicating `m_SourceTextureData`. Cuts peak memory by ~8-10x on builds whose
    /// `Texture2D.ReadSerializedBlocks` uploads compressed blocks directly to the GPU.
    pub fn documents_compact(&self, path: &str) -> Result<Vec<unbound_yaml::Document>> {
        self.documents_with_texture_mode(path, TextureInlineMode::Compact)
    }

    pub(crate) fn documents_with_texture_mode(
        &self,
        path: &str,
        texture_mode: TextureInlineMode,
    ) -> Result<Vec<unbound_yaml::Document>> {
        let data = self.file_bytes(path)?;
        let mut docs = crate::serialized::documents_with(&data, external_reference)?;
        prepare_documents_with_mode(self, &mut docs, texture_mode)?;
        Ok(docs)
    }

    fn serialized_index(&self, path: &str) -> Result<(u64, usize, Arc<SerializedFileIndex>)> {
        let node = self
            .node(path)
            .with_context(|| format!("the bundle has no file {path}"))?;
        let node_offset = node.offset as u64;
        let node_size = node.size as usize;
        if let Some(hit) = self
            .serialized_indices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(path)
            .cloned()
        {
            return Ok((node_offset, node_size, hit));
        }
        let probe_len = node_size.min(48);
        let probe = self.slice_bytes(node_offset, probe_len)?;
        let header_len = SerializedFileIndex::header_prefix_len(&probe, node_size)?;
        let header = self.slice_bytes(node_offset, header_len)?;
        let index = Arc::new(SerializedFileIndex::parse(&header)?);
        self.serialized_indices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(path.to_string(), index.clone());
        Ok((node_offset, node_size, index))
    }

    fn read_serialized_slice(
        &self,
        node_offset: u64,
        node_size: usize,
        rel_offset: usize,
        size: usize,
    ) -> Result<Cow<'_, [u8]>> {
        let end = rel_offset
            .checked_add(size)
            .filter(|&e| e <= node_size)
            .context("the object lies outside the file")?;
        let _ = end;
        self.slice_bytes(node_offset + rel_offset as u64, size)
    }

    /// Reads only the metadata objects (`AssetBundle` class 142 and `MonoScript` class 115) of a
    /// serialized file so opening a bundle avoids decoding every asset until one is requested.
    pub fn header_documents(&self, path: &str) -> Result<Vec<unbound_yaml::Document>> {
        let (node_offset, node_size, index) = self.serialized_index(path)?;
        index.documents_with_object_filter(
            |off, len| self.read_serialized_slice(node_offset, node_size, off, len),
            external_reference,
            |class_id, _| class_id == 142 || class_id == 115,
        )
    }

    /// Reads only the objects whose `path_id` is in `ids`, with texture/mesh/shader conversions
    /// applied, so `AssetBundle.LoadAsset` can load one asset and its preload closure without
    /// decoding every other asset in a large bundle.
    pub fn documents_for_ids(
        &self,
        path: &str,
        ids: &[i64],
    ) -> Result<Vec<unbound_yaml::Document>> {
        self.documents_for_ids_with_texture_mode(path, ids, TextureInlineMode::Expanded)
    }

    /// Like [`documents_for_ids`](Self::documents_for_ids), keeping plain block-compressed
    /// textures in their compressed block representation for direct GPU block upload.
    pub fn documents_for_ids_compact(
        &self,
        path: &str,
        ids: &[i64],
    ) -> Result<Vec<unbound_yaml::Document>> {
        self.documents_for_ids_with_texture_mode(path, ids, TextureInlineMode::Compact)
    }

    fn documents_for_ids_with_texture_mode(
        &self,
        path: &str,
        ids: &[i64],
        texture_mode: TextureInlineMode,
    ) -> Result<Vec<unbound_yaml::Document>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let wanted: HashSet<i64> = ids.iter().copied().collect();
        let (node_offset, node_size, index) = self.serialized_index(path)?;
        let mut docs = index.documents_with_object_filter(
            |off, len| self.read_serialized_slice(node_offset, node_size, off, len),
            external_reference,
            |_, path_id| wanted.contains(&path_id),
        )?;
        prepare_documents_with_mode(self, &mut docs, texture_mode)?;
        Ok(docs)
    }

    /// Reads the transitive local PPtr closure reachable from `seeds` (skipping IDs in `skip` and
    /// bundle header objects 142/115), applying texture/mesh/shader conversions without touching
    /// unrelated objects in the serialized file.
    pub fn documents_for_closure(
        &self,
        path: &str,
        seeds: &[i64],
        skip: &[i64],
    ) -> Result<Vec<unbound_yaml::Document>> {
        let skip_set: HashSet<i64> = skip.iter().copied().collect();
        self.documents_for_closure_with_skip_set(path, seeds, &skip_set)
    }

    /// Like [`documents_for_closure`](Self::documents_for_closure), accepting a pre-built skip set
    /// so callers tracking decoded IDs per open archive avoid rebuilding the set per call.
    pub fn documents_for_closure_with_skip_set(
        &self,
        path: &str,
        seeds: &[i64],
        skip: &HashSet<i64>,
    ) -> Result<Vec<unbound_yaml::Document>> {
        self.documents_for_closure_with_texture_mode(path, seeds, skip, TextureInlineMode::Expanded)
    }

    /// Like [`documents_for_closure`](Self::documents_for_closure), keeping plain block-compressed
    /// textures in their compressed block representation for direct GPU block upload.
    pub fn documents_for_closure_compact(
        &self,
        path: &str,
        seeds: &[i64],
        skip: &[i64],
    ) -> Result<Vec<unbound_yaml::Document>> {
        let skip_set: HashSet<i64> = skip.iter().copied().collect();
        self.documents_for_closure_compact_with_skip_set(path, seeds, &skip_set)
    }

    /// Like [`documents_for_closure_compact`](Self::documents_for_closure_compact), accepting a
    /// pre-built skip set.
    pub fn documents_for_closure_compact_with_skip_set(
        &self,
        path: &str,
        seeds: &[i64],
        skip: &HashSet<i64>,
    ) -> Result<Vec<unbound_yaml::Document>> {
        self.documents_for_closure_with_texture_mode(path, seeds, skip, TextureInlineMode::Compact)
    }

    fn documents_for_closure_with_texture_mode(
        &self,
        path: &str,
        seeds: &[i64],
        skip: &HashSet<i64>,
        texture_mode: TextureInlineMode,
    ) -> Result<Vec<unbound_yaml::Document>> {
        if seeds.is_empty() {
            return Ok(Vec::new());
        }
        let (node_offset, node_size, index) = self.serialized_index(path)?;
        let mut docs = index.documents_for_closure(
            |off, len| self.read_serialized_slice(node_offset, node_size, off, len),
            external_reference,
            seeds,
            skip,
        )?;
        prepare_documents_with_mode(self, &mut docs, texture_mode)?;
        Ok(docs)
    }
}

/// Parsed mode for a `bundle:[header:|ids:|closure:|prepare:|accept:]<id>/<file>[#...]` document request key.
#[derive(Debug, PartialEq, Eq)]
pub enum DocumentsRequest {
    Full,
    Header,
    Ids(Vec<i64>),
    /// Main-thread integration accepted these speculative documents.
    Accept(Vec<i64>),
    Closure {
        seeds: Vec<i64>,
        skip: Vec<i64>,
        /// Speculative reads can be cancelled or overtaken by a synchronous load.
        /// Only a consuming request may advance the per-file decoded set.
        speculative: bool,
    },
}

/// Parses a bundle document request key (with or without a leading `bundle:` prefix) shared
/// between desktop (`unbound-runtime`) and mobile (`unbound-mobile-runtime`) bundle registries.
pub fn parse_documents_key(key: &str) -> Result<(u64, &str, DocumentsRequest)> {
    fn parse_id_list(text: &str) -> Result<Vec<i64>> {
        let mut ids = Vec::new();
        for part in text.split(',').filter(|s| !s.is_empty()) {
            ids.push(part.parse::<i64>().context("bad bundle object path_id")?);
        }
        Ok(ids)
    }
    let key = key.strip_prefix("bundle:").unwrap_or(key);
    let (mode, rest) = if let Some(rest) = key.strip_prefix("header:") {
        (DocumentsRequest::Header, rest)
    } else if let Some(rest) = key
        .strip_prefix("closure:")
        .or_else(|| key.strip_prefix("prepare:"))
    {
        let (target, spec) = rest
            .rsplit_once('#')
            .context("a bundle closure key is bundle:closure:<id>/<file>#<seeds>[|<skip>]")?;
        let (seeds_str, skip_str) = spec.split_once('|').unwrap_or((spec, ""));
        (
            DocumentsRequest::Closure {
                seeds: parse_id_list(seeds_str)?,
                skip: parse_id_list(skip_str)?,
                speculative: key.starts_with("prepare:"),
            },
            target,
        )
    } else if let Some(rest) = key
        .strip_prefix("ids:")
        .or_else(|| key.strip_prefix("accept:"))
    {
        let (target, ids_str) = rest
            .rsplit_once('#')
            .context("a bundle ids key is bundle:ids:<id>/<file>#<id1>,<id2>,...")?;
        let ids = parse_id_list(ids_str)?;
        let mode = if key.starts_with("accept:") {
            DocumentsRequest::Accept(ids)
        } else {
            DocumentsRequest::Ids(ids)
        };
        (mode, target)
    } else {
        (DocumentsRequest::Full, key)
    };
    let (id_str, file) = rest
        .split_once('/')
        .context("a bundle document key is bundle:<id>/<file>")?;
    let id: u64 = id_str.parse().context("a bundle id is a number")?;
    Ok((id, file, mode))
}

/// An open [`Archive`] paired with per-file tracking of object IDs already returned by
/// `bundle:closure:` requests so incremental selective loads skip shared dependencies in O(1)
/// amortized work without re-serializing all loaded IDs across FFI on every call.
pub struct OpenBundle {
    pub archive: Arc<Archive>,
    closure_decoded: Mutex<HashMap<String, Arc<RwLock<HashSet<i64>>>>>,
}

impl OpenBundle {
    pub fn new(archive: Archive) -> Self {
        Self {
            archive: Arc::new(archive),
            closure_decoded: Mutex::new(HashMap::new()),
        }
    }

    /// Evicts this open bundle's rebuildable decoded-block and serialized-index caches without
    /// closing the bundle or losing incremental closure state.
    pub fn evict_caches(&self) -> usize {
        self.archive.evict_caches()
    }

    /// Number of parsed serialized-file header indices currently cached on this open bundle.
    pub fn cached_serialized_index_count(&self) -> usize {
        self.archive.cached_serialized_index_count()
    }

    pub fn documents_for_request(
        &self,
        file: &str,
        mode: DocumentsRequest,
        compact: bool,
    ) -> Result<Vec<unbound_yaml::Document>> {
        let texture_mode = if compact {
            TextureInlineMode::Compact
        } else {
            TextureInlineMode::Expanded
        };
        self.documents_for_request_with_texture_mode(file, mode, texture_mode)
    }

    fn decoded_ids(&self, file: &str) -> Arc<RwLock<HashSet<i64>>> {
        let mut map = self
            .closure_decoded
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(ids) = map.get(file) {
            return ids.clone();
        }
        let ids = Arc::new(RwLock::new(HashSet::new()));
        map.insert(file.to_owned(), ids.clone());
        ids
    }

    pub fn documents_for_request_with_texture_mode(
        &self,
        file: &str,
        mode: DocumentsRequest,
        texture_mode: TextureInlineMode,
    ) -> Result<Vec<unbound_yaml::Document>> {
        match mode {
            DocumentsRequest::Accept(ids) => {
                self.decoded_ids(file)
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .extend(ids);
                Ok(Vec::new())
            }
            DocumentsRequest::Header => self.archive.header_documents(file),
            DocumentsRequest::Ids(ids) => {
                self.archive
                    .documents_for_ids_with_texture_mode(file, &ids, texture_mode)
            }
            DocumentsRequest::Full => self.archive.documents_with_texture_mode(file, texture_mode),
            DocumentsRequest::Closure {
                seeds,
                skip,
                speculative,
            } => {
                if seeds.is_empty() {
                    return Ok(Vec::new());
                }
                let decoded_lock = self.decoded_ids(file);
                let docs = {
                    let seen = decoded_lock.read().unwrap_or_else(|e| e.into_inner());
                    if skip.is_empty() {
                        self.archive.documents_for_closure_with_texture_mode(
                            file,
                            &seeds,
                            &seen,
                            texture_mode,
                        )?
                    } else {
                        let mut combined = HashSet::with_capacity(seen.len() + skip.len());
                        combined.extend(seen.iter().copied());
                        combined.extend(skip.iter().copied());
                        self.archive.documents_for_closure_with_texture_mode(
                            file,
                            &seeds,
                            &combined,
                            texture_mode,
                        )?
                    }
                };
                if !speculative && !docs.is_empty() {
                    let mut seen = decoded_lock.write().unwrap_or_else(|e| e.into_inner());
                    for doc in &docs {
                        seen.insert(doc.file_id);
                    }
                }
                Ok(docs)
            }
        }
    }
}

impl StreamSource for Archive {
    fn stream_bytes(&self, path: &str, offset: usize, size: usize) -> Option<Cow<'_, [u8]>> {
        self.stream(path, offset, size)
    }
}
