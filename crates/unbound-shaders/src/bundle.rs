//! Versioned precompiled shader bundle (`shaders.ushader`) produced at host build time by
//! `unbound-build` and loaded at runtime by mobile builds (`unbound-render` without the
//! `runtime-shader-compile` feature, so no `shaderc` or `naga` compiler ships on device).

use crate::{
    BlockRange, BufferSlot, Compiled, InlineSampler, Pragmas, Program, SampleKind, Scalar,
    StorageTextureSlot, TextureDim, TextureSlot, Uniform, UniformBinding, compute,
    gles_pretranslate::{
        GlesBindingRef, GlesPretranslatedProgram, GlesPretranslatedStage, GlesVaryingRef,
    },
    keywords, preprocess, shaderlab, stages,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
#[cfg(not(unix))]
use std::io::{Seek, SeekFrom};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
};

/// File header magic for `shaders.ushader`.
pub const BUNDLE_MAGIC: &[u8; 8] = b"USHDR001";

/// Binary envelope format version. Bumped whenever the `shaders.ushader` envelope changes.
/// - Version 4: small LZ4-compressed metadata TOC followed by independently LZ4-compressed
///   payload chunks (~256 KiB uncompressed each).
/// - Version 5: identical chunk-indexed TOC layout with a 1-byte per-block codec tag (`0` = LZ4,
///   `1` = XZ) for compact desktop bundles.
/// - Version 6: content-addressed stage WGSL pool (unique vertex, fragment, depth-stripped
///   fragment, and compute WGSL sources stored once and grouped by stage kind into ~256 KiB LZ4
///   chunks) plus deduplicated variant/kernel metadata payloads (omitting redundant
///   `compiled.keywords` from payloads). Readers remain backward-compatible with v4 and v5.
/// - Version 7: v6 pooled layout with the v5 per-block LZ4/XZ codec tag (`encode_compact`).
/// - Version 8: v6 pooled layout plus optional pooled pre-translated GLSL ES stages and reflection
///   metadata (`Compiled::gles_pretranslated`) so Android GLES3 skips Naga at runtime. Readers
///   remain backward-compatible with v4, v5, v6, and v7.
/// - Version 9: v8 layout with the per-block LZ4/XZ codec tag (`encode_compact`).
const BUNDLE_FORMAT_VERSION_V4: u32 = 4;
const BUNDLE_FORMAT_VERSION_V5_COMPACT: u32 = 5;
const BUNDLE_FORMAT_VERSION_V6: u32 = 6;
const BUNDLE_FORMAT_VERSION_V7_COMPACT: u32 = 7;
pub const BUNDLE_FORMAT_VERSION: u32 = 8;
const BUNDLE_FORMAT_VERSION_COMPACT: u32 = 9;
const BLOCK_CODEC_LZ4: u8 = 0;
const BLOCK_CODEC_XZ: u8 = 1;

/// Maximum decompressed payload chunks kept in `VariantBacking::File`'s bounded LRU cache.
const CHUNK_LRU_MAX_ENTRIES: usize = 16;
/// Maximum total uncompressed bytes kept in `VariantBacking::File`'s bounded LRU cache (4 MiB).
const CHUNK_LRU_MAX_BYTES: usize = 4 * 1024 * 1024;

fn is_compact_block_ver(bundle_ver: u32) -> bool {
    matches!(
        bundle_ver,
        BUNDLE_FORMAT_VERSION_V5_COMPACT
            | BUNDLE_FORMAT_VERSION_V7_COMPACT
            | BUNDLE_FORMAT_VERSION_COMPACT
    )
}

fn is_pooled_ver(bundle_ver: u32) -> bool {
    matches!(
        bundle_ver,
        BUNDLE_FORMAT_VERSION_V6
            | BUNDLE_FORMAT_VERSION_V7_COMPACT
            | BUNDLE_FORMAT_VERSION
            | BUNDLE_FORMAT_VERSION_COMPACT
    )
}

fn has_gles_pretranslated_ver(bundle_ver: u32) -> bool {
    matches!(
        bundle_ver,
        BUNDLE_FORMAT_VERSION | BUNDLE_FORMAT_VERSION_COMPACT
    )
}

/// Header size of a v4 `shaders.ushader` file: magic (8) + bundle_ver (4) + shader_ver (4) +
/// compressed TOC length (4).
const BUNDLE_HEADER_LEN: usize = 20;

/// Target uncompressed byte budget per LZ4 payload chunk in `shaders.ushader` v4.
/// Grouping adjacent variants of the same shader into ~256 KiB chunks preserves LZ4's 64 KiB
/// sliding-window deduplication across shader variants while keeping on-demand single-variant
/// reads fast and temporary decompression buffers small.
const PAYLOAD_CHUNK_TARGET_BYTES: usize = 256 * 1024;

/// Maximum uncompressed TOC or payload chunk size accepted on decode.
const MAX_DECOMPRESSED_BLOCK_BYTES: usize = 64 * 1024 * 1024;

/// Line prefix injected into stripped ShaderLab program blocks to identify the precompiled pass.
pub const PRECOMPILED_MARKER: &str = "// __UNBOUND_PRECOMPILED__:";

/// One ShaderLab asset packed into a precompiled shader bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackedShaderEntry {
    /// ShaderLab name (`Shader "<name>"`).
    pub name: String,
    /// Optional Unity `.shader.meta` / `.shadergraph.meta` GUID.
    #[serde(default)]
    pub guid: Option<String>,
    /// Virtual path used inside [`shaderlab::ShaderIndex`] (e.g. `precompiled/Standard.shader`).
    pub virtual_path: String,
    /// Stripped ShaderLab source preserving SubShaders, Passes, Properties, Tags, render states,
    /// `#pragma` directives, and [`PRECOMPILED_MARKER`] keys in place of full HLSL/CG bodies.
    pub stripped_shaderlab: String,
}

/// One precompiled graphics shader pass variant stored in a bundle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrecompiledVariant {
    pub shader_name: String,
    pub program_key: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub linear: bool,
    #[serde(default)]
    pub uav_formats: Vec<(u32, String)>,
    pub compiled: Compiled,
}

/// One precompiled compute shader kernel variant stored in a bundle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrecompiledComputeKernel {
    pub file: String,
    pub kernel: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    pub compiled: compute::CompiledKernel,
}

/// Serializable payload of a `shaders.ushader` bundle.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PrecompiledShaderBundle {
    pub device: String,
    pub unity_version: String,
    #[serde(default)]
    pub shaders: Vec<PackedShaderEntry>,
    #[serde(default)]
    pub variants: Vec<PrecompiledVariant>,
    #[serde(default)]
    pub compute_kernels: Vec<PrecompiledComputeKernel>,
}

/// Computes the deterministic content key for a ShaderLab pass program (`cg` + combined code).
pub fn program_key(cg: bool, combined_source: &str) -> String {
    let mut h = blake3::Hasher::new();
    h.update(&[u8::from(cg)]);
    for line in combined_source.lines() {
        h.update(line.trim_end_matches('\r').as_bytes());
        h.update(b"\n");
    }
    h.finalize().to_hex().to_string()
}

/// Extracts the [`PRECOMPILED_MARKER`] key from a stripped pass program source, if present.
pub fn extract_precompiled_key(source: &str) -> Option<&str> {
    let idx = source.rfind(PRECOMPILED_MARKER)?;
    let rest = &source[idx + PRECOMPILED_MARKER.len()..];
    let key = rest.lines().next()?.trim();
    if key.is_empty() { None } else { Some(key) }
}

/// Qualifies a pass program content key with its normalized ShaderLab `LightMode` tag so
/// synthesized multi-pass surface shaders (`ForwardBase`, `ForwardAdd`, `ShadowCaster`) that
/// share identical source text never collide in the precompiled shader bundle.
pub fn qualify_program_key(base_key: &str, light_mode: Option<&str>) -> String {
    match light_mode.map(str::trim).filter(|m| !m.is_empty()) {
        Some(mode) => format!("{base_key}:{}", mode.to_ascii_lowercase()),
        None => base_key.to_string(),
    }
}

/// Resolves the bundle lookup key for `program`: uses its embedded [`PRECOMPILED_MARKER`] when
/// present (stripped ShaderLab), otherwise hashes `(program.cg, program.source)` (e.g. synthesized
/// fixed-function pass programs), qualified with `program.light_mode` so passes with distinct
/// `LightMode` tags remain isolated.
pub fn lookup_key_for_program(program: &Program) -> String {
    let base = if let Some(key) = extract_precompiled_key(&program.source) {
        key.to_string()
    } else {
        program_key(program.cg, &program.source)
    };
    qualify_program_key(&base, program.light_mode.as_deref())
}

/// Strips HLSL/CG program bodies from a `.shader` source while keeping all ShaderLab structure,
/// properties, tags, render states, `#pragma` directives, and injecting [`PRECOMPILED_MARKER`]
/// keys matching [`program_key`] of each pass's full combined code.
pub fn strip_shaderlab_for_bundle(source: &str) -> String {
    shaderlab::strip_shaderlab_for_bundle(source)
}

/// Strips a `#<16-hex>` generated-shader content-key suffix from `name`, returning the base
/// ShaderLab name when present.
pub fn strip_content_key_suffix(name: &str) -> Option<&str> {
    let (base, suffix) = name.rsplit_once('#')?;
    if !base.is_empty() && suffix.len() == 16 && suffix.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(base)
    } else {
        None
    }
}

fn decompress_bounded_lz4(block: &[u8], context_label: &str) -> Result<Vec<u8>> {
    if block.len() < 4 {
        bail!(
            "{context_label}: truncated LZ4 block ({} bytes)",
            block.len()
        );
    }
    let expected = u32::from_le_bytes(block[..4].try_into().unwrap()) as usize;
    if expected > MAX_DECOMPRESSED_BLOCK_BYTES {
        bail!(
            "{context_label}: uncompressed block size {expected} exceeds limit {MAX_DECOMPRESSED_BLOCK_BYTES}"
        );
    }
    lz4_flex::decompress_size_prepended(block).with_context(|| context_label.to_string())
}

fn compress_bundle_block(raw: &[u8], compact: bool) -> Result<Vec<u8>> {
    if !compact {
        return Ok(lz4_flex::compress_prepend_size(raw));
    }
    let raw_len = u32::try_from(raw.len()).context("precompiled shader block exceeds u32::MAX")?;
    let lz4 = lz4_flex::block::compress(raw);
    #[cfg(feature = "native-lzma")]
    let xz = if raw.len() >= 1024 {
        let mut encoder = liblzma::read::XzEncoder::new(raw, 1);
        let mut out = Vec::with_capacity(lz4.len() / 2);
        encoder
            .read_to_end(&mut out)
            .context("XZ-compressing precompiled shader block")?;
        Some(out)
    } else {
        None
    };
    #[cfg(not(feature = "native-lzma"))]
    let xz: Option<Vec<u8>> = None;

    let (codec, body) = match xz {
        Some(ref x) if x.len() + 32 < lz4.len() => (BLOCK_CODEC_XZ, x.as_slice()),
        _ => (BLOCK_CODEC_LZ4, lz4.as_slice()),
    };
    let mut out = Vec::with_capacity(5 + body.len());
    out.extend_from_slice(&raw_len.to_le_bytes());
    out.push(codec);
    out.extend_from_slice(body);
    Ok(out)
}

fn decompress_bundle_block(bundle_ver: u32, block: &[u8], context_label: &str) -> Result<Vec<u8>> {
    if !is_compact_block_ver(bundle_ver) {
        return decompress_bounded_lz4(block, context_label);
    }
    if block.len() < 5 {
        bail!(
            "{context_label}: truncated compact block ({} bytes)",
            block.len()
        );
    }
    let expected = u32::from_le_bytes(block[..4].try_into().unwrap()) as usize;
    if expected > MAX_DECOMPRESSED_BLOCK_BYTES {
        bail!(
            "{context_label}: uncompressed block size {expected} exceeds limit {MAX_DECOMPRESSED_BLOCK_BYTES}"
        );
    }
    let codec = block[4];
    let body = &block[5..];
    match codec {
        BLOCK_CODEC_LZ4 => {
            lz4_flex::block::decompress(body, expected).with_context(|| context_label.to_string())
        }
        BLOCK_CODEC_XZ => {
            #[cfg(feature = "native-lzma")]
            {
                let mut decoder =
                    liblzma::read::XzDecoder::new(body).take((expected as u64).saturating_add(1));
                let mut out = Vec::with_capacity(expected);
                decoder
                    .read_to_end(&mut out)
                    .with_context(|| context_label.to_string())?;
                if out.len() != expected {
                    bail!(
                        "{context_label}: XZ block length mismatch (expected {expected}, got {})",
                        out.len()
                    );
                }
                Ok(out)
            }
            #[cfg(not(feature = "native-lzma"))]
            {
                let _ = body;
                bail!(
                    "{context_label}: XZ-compressed shader bundle requires the `native-lzma` feature"
                );
            }
        }
        other => bail!("{context_label}: unsupported shader block codec {other}"),
    }
}

fn validate_bundle_header(header: &[u8]) -> Result<(u32, usize)> {
    if header.len() < BUNDLE_HEADER_LEN {
        bail!(
            "precompiled shader bundle truncated ({} bytes)",
            header.len()
        );
    }
    if &header[..8] != BUNDLE_MAGIC {
        bail!("invalid precompiled shader bundle magic");
    }
    let bundle_ver = u32::from_le_bytes(header[8..12].try_into().unwrap());
    if !matches!(
        bundle_ver,
        BUNDLE_FORMAT_VERSION_V4
            | BUNDLE_FORMAT_VERSION_V5_COMPACT
            | BUNDLE_FORMAT_VERSION_V6
            | BUNDLE_FORMAT_VERSION_V7_COMPACT
            | BUNDLE_FORMAT_VERSION
            | BUNDLE_FORMAT_VERSION_COMPACT
    ) {
        bail!(
            "unsupported precompiled shader bundle format version {bundle_ver} (expected {BUNDLE_FORMAT_VERSION_V4}..={BUNDLE_FORMAT_VERSION_COMPACT})"
        );
    }
    let shader_ver = u32::from_le_bytes(header[12..16].try_into().unwrap());
    if shader_ver != crate::FORMAT_VERSION {
        bail!(
            "precompiled shader bundle shader format version {shader_ver} does not match runtime {}",
            crate::FORMAT_VERSION
        );
    }
    let toc_len = u32::from_le_bytes(header[16..20].try_into().unwrap()) as usize;
    Ok((bundle_ver, toc_len))
}

#[derive(Debug, Clone, Copy, Default)]
struct ChunkLocation {
    chunk_index: u32,
    offset: u32,
    len: u32,
}

struct VariantTocEntry {
    shader_name: String,
    program_key: String,
    keywords: Vec<String>,
    /// Keywords stamped onto `Compiled::keywords` when loaded from a v6/v7 pooled bundle.
    compiled_keywords: Vec<String>,
    linear: bool,
    uav_formats: Vec<(u32, String)>,
    location: ChunkLocation,
}

struct ComputeTocEntry {
    file: String,
    kernel: String,
    keywords: Vec<String>,
    /// Keywords stamped onto `CompiledKernel::keywords` when loaded from a v6/v7 pooled bundle.
    compiled_keywords: Vec<String>,
    workgroup_size: [u32; 3],
    location: ChunkLocation,
}

struct BundleToc {
    device: String,
    unity_version: String,
    shaders: Vec<PackedShaderEntry>,
    chunks: Vec<(u64, u32)>,
    /// Content-addressed stage WGSL locations (1-based IDs; empty for legacy v4/v5 bundles).
    stage_locs: Vec<ChunkLocation>,
    variants: Vec<VariantTocEntry>,
    compute_kernels: Vec<ComputeTocEntry>,
}

fn build_shader_index_from_entries(
    shaders: &[PackedShaderEntry],
    rules: Option<shaderlab::SelectionRules>,
) -> shaderlab::ShaderIndex {
    let mut seen: HashSet<String> = HashSet::with_capacity(shaders.len());
    let mut entries: Vec<(String, PathBuf, String)> = Vec::with_capacity(shaders.len());
    for s in shaders {
        seen.insert(s.name.clone());
        entries.push((
            s.name.clone(),
            PathBuf::from(&s.virtual_path),
            s.stripped_shaderlab.clone(),
        ));
    }
    // Register base-name aliases for generated shaders (e.g. `Shader Graphs/Example#...`
    // -> `Shader Graphs/Example`) when no unhashed shader with that exact name exists.
    for s in shaders {
        if let Some(base) = strip_content_key_suffix(&s.name)
            && seen.insert(base.to_string())
        {
            entries.push((
                base.to_string(),
                PathBuf::from(&s.virtual_path),
                s.stripped_shaderlab.clone(),
            ));
        }
    }
    shaderlab::ShaderIndex::from_in_memory(entries, rules)
}

impl PrecompiledShaderBundle {
    /// Pre-translates all eligible graphics variants in this bundle from WGSL to GLSL ES 3.00/3.10
    /// (with `wgpu-hal::gles` binding reflection) in parallel across CPU cores so Android GLES3
    /// runtimes skip Naga WGSL parsing, validation, and GLSL codegen on cold scene loads.
    #[cfg(feature = "compile")]
    pub fn populate_gles_pretranslated(&mut self) {
        use rayon::prelude::*;
        self.variants.par_iter_mut().for_each(|v| {
            if v.compiled.gles_pretranslated.is_none() {
                v.compiled.gles_pretranslated =
                    crate::gles_pretranslate::pretranslate_compiled_gles(&v.compiled);
            }
        });
    }

    /// Encodes this bundle into the versioned chunk-indexed LZ4 binary `shaders.ushader` v8 format
    /// with content-addressed stage WGSL/GLSL and payload deduplication.
    pub fn encode(&self) -> Result<Vec<u8>> {
        self.encode_with_mode(false)
    }

    /// Encodes this bundle into the compact chunk-indexed `shaders.ushader` v9 format using
    /// content-addressed stage/payload deduplication plus per-chunk XZ compression (when
    /// `native-lzma` is enabled) while preserving lazy ~256 KiB on-demand chunk reads.
    pub fn encode_compact(&self) -> Result<Vec<u8>> {
        self.encode_with_mode(true)
    }

    fn flush_payload_chunk(
        chunk_buf: &mut BinWriter,
        chunks: &mut Vec<(u64, u32)>,
        payload_section: &mut Vec<u8>,
        compact: bool,
    ) -> Result<()> {
        if chunk_buf.buf.is_empty() {
            return Ok(());
        }
        if chunk_buf.buf.len() > MAX_DECOMPRESSED_BLOCK_BYTES {
            bail!(
                "precompiled shader payload chunk size {} exceeds limit {MAX_DECOMPRESSED_BLOCK_BYTES}",
                chunk_buf.buf.len()
            );
        }
        let compressed = compress_bundle_block(&chunk_buf.buf, compact)?;
        let offset = payload_section.len() as u64;
        let len = u32::try_from(compressed.len())
            .context("precompiled shader payload chunk exceeds u32::MAX")?;
        payload_section.extend_from_slice(&compressed);
        chunks.push((offset, len));
        chunk_buf.buf.clear();
        Ok(())
    }

    fn encode_with_mode(&self, compact: bool) -> Result<Vec<u8>> {
        let mut payload_section = Vec::with_capacity(self.estimated_binary_size() / 6);
        let mut chunk_buf = BinWriter::with_capacity(PAYLOAD_CHUNK_TARGET_BYTES + 64 * 1024);
        let mut chunks: Vec<(u64, u32)> = Vec::new();

        // 1. Content-addressed stage WGSL pool: intern unique non-empty stage sources grouped by
        //    stage kind (vertex, fragment/depth-stripped fragment, compute) so similar stages land
        //    adjacent in the same ~256 KiB LZ4/XZ chunk for optimal sliding-window compression.
        //    ID 0 is reserved for the empty string; non-empty stages use 1-based IDs indexing
        //    `stage_locs[id - 1]`.
        fn intern_stage<'a>(
            src: &'a str,
            stage_ids: &mut HashMap<&'a str, u32>,
            stage_locs: &mut Vec<ChunkLocation>,
            chunk_buf: &mut BinWriter,
            chunks: &mut Vec<(u64, u32)>,
            payload_section: &mut Vec<u8>,
            compact: bool,
        ) -> Result<u32> {
            if src.is_empty() {
                return Ok(0);
            }
            if let Some(&id) = stage_ids.get(src) {
                return Ok(id);
            }
            if !chunk_buf.buf.is_empty() && chunk_buf.buf.len() >= PAYLOAD_CHUNK_TARGET_BYTES {
                PrecompiledShaderBundle::flush_payload_chunk(
                    chunk_buf,
                    chunks,
                    payload_section,
                    compact,
                )?;
            }
            let chunk_index =
                u32::try_from(chunks.len()).context("precompiled shader chunk count overflow")?;
            let start = chunk_buf.buf.len();
            chunk_buf.buf.extend_from_slice(src.as_bytes());
            let len = src.len();
            let loc = ChunkLocation {
                chunk_index,
                offset: u32::try_from(start).context("stage chunk offset exceeds u32::MAX")?,
                len: u32::try_from(len).context("stage payload length exceeds u32::MAX")?,
            };
            stage_locs.push(loc);
            let id = u32::try_from(stage_locs.len())
                .context("precompiled shader stage pool exceeds u32::MAX")?;
            stage_ids.insert(src, id);
            Ok(id)
        }

        let mut stage_ids: HashMap<&str, u32> = HashMap::new();
        let mut stage_locs: Vec<ChunkLocation> = Vec::new();
        let mut variant_stage_ids: Vec<(u32, u32, u32)> = vec![(0, 0, 0); self.variants.len()];
        for (idx, v) in self.variants.iter().enumerate() {
            variant_stage_ids[idx].0 = intern_stage(
                &v.compiled.vertex,
                &mut stage_ids,
                &mut stage_locs,
                &mut chunk_buf,
                &mut chunks,
                &mut payload_section,
                compact,
            )?;
        }
        for (idx, v) in self.variants.iter().enumerate() {
            variant_stage_ids[idx].1 = intern_stage(
                &v.compiled.fragment,
                &mut stage_ids,
                &mut stage_locs,
                &mut chunk_buf,
                &mut chunks,
                &mut payload_section,
                compact,
            )?;
            if let Some((ref frag_nd, _)) = v.compiled.fragment_without_depth {
                variant_stage_ids[idx].2 = intern_stage(
                    frag_nd,
                    &mut stage_ids,
                    &mut stage_locs,
                    &mut chunk_buf,
                    &mut chunks,
                    &mut payload_section,
                    compact,
                )?;
            }
        }
        let mut compute_stage_ids: Vec<u32> = Vec::with_capacity(self.compute_kernels.len());
        for k in &self.compute_kernels {
            compute_stage_ids.push(intern_stage(
                &k.compiled.wgsl,
                &mut stage_ids,
                &mut stage_locs,
                &mut chunk_buf,
                &mut chunks,
                &mut payload_section,
                compact,
            )?);
        }

        // Flush WGSL stage chunks before GLSL ES stages so non-GLES backends (Vulkan, Metal)
        // never decompress GLSL chunks when reading WGSL stages on demand.
        let has_any_gles = self
            .variants
            .iter()
            .any(|v| v.compiled.gles_pretranslated.is_some());
        let mut variant_gles_stage_ids: Vec<(u32, u32, u32)> = vec![(0, 0, 0); self.variants.len()];
        if has_any_gles {
            Self::flush_payload_chunk(&mut chunk_buf, &mut chunks, &mut payload_section, compact)?;
            for (idx, v) in self.variants.iter().enumerate() {
                if let Some(ref gles) = v.compiled.gles_pretranslated {
                    variant_gles_stage_ids[idx].0 = intern_stage(
                        &gles.vertex.glsl,
                        &mut stage_ids,
                        &mut stage_locs,
                        &mut chunk_buf,
                        &mut chunks,
                        &mut payload_section,
                        compact,
                    )?;
                }
            }
            for (idx, v) in self.variants.iter().enumerate() {
                if let Some(ref gles) = v.compiled.gles_pretranslated {
                    variant_gles_stage_ids[idx].1 = intern_stage(
                        &gles.fragment.glsl,
                        &mut stage_ids,
                        &mut stage_locs,
                        &mut chunk_buf,
                        &mut chunks,
                        &mut payload_section,
                        compact,
                    )?;
                    if let Some(ref nd) = gles.fragment_without_depth {
                        variant_gles_stage_ids[idx].2 = intern_stage(
                            &nd.glsl,
                            &mut stage_ids,
                            &mut stage_locs,
                            &mut chunk_buf,
                            &mut chunks,
                            &mut payload_section,
                            compact,
                        )?;
                    }
                }
            }
        }

        // Flush stage pool before metadata payloads when nearly full so metadata stays tightly
        // clustered in dedicated chunks for fast sequential decode and compact lazy reads.
        if !chunk_buf.buf.is_empty() && chunk_buf.buf.len() >= PAYLOAD_CHUNK_TARGET_BYTES / 2 {
            Self::flush_payload_chunk(&mut chunk_buf, &mut chunks, &mut payload_section, compact)?;
        }

        // 2. Deduplicated variant & compute metadata payloads (referencing stage IDs and omitting
        //    `compiled.keywords`, which are restored from the TOC).
        let mut variant_payload_dedup: HashMap<Vec<u8>, ChunkLocation> =
            HashMap::with_capacity(self.variants.len());
        let mut variant_locs = Vec::with_capacity(self.variants.len());
        let mut scratch = BinWriter::with_capacity(1024);
        for ((v, &sids), &gsids) in self
            .variants
            .iter()
            .zip(&variant_stage_ids)
            .zip(&variant_gles_stage_ids)
        {
            scratch.buf.clear();
            scratch.write_compiled_inner(&v.compiled, Some(sids), Some(gsids));
            if let Some(&existing) = variant_payload_dedup.get(&scratch.buf) {
                variant_locs.push(existing);
                continue;
            }
            if !chunk_buf.buf.is_empty() && chunk_buf.buf.len() >= PAYLOAD_CHUNK_TARGET_BYTES {
                Self::flush_payload_chunk(
                    &mut chunk_buf,
                    &mut chunks,
                    &mut payload_section,
                    compact,
                )?;
            }
            let chunk_index =
                u32::try_from(chunks.len()).context("precompiled shader chunk count overflow")?;
            let start = chunk_buf.buf.len();
            chunk_buf.buf.extend_from_slice(&scratch.buf);
            let len = scratch.buf.len();
            let loc = ChunkLocation {
                chunk_index,
                offset: u32::try_from(start).context("variant chunk offset exceeds u32::MAX")?,
                len: u32::try_from(len).context("variant payload length exceeds u32::MAX")?,
            };
            variant_payload_dedup.insert(scratch.buf.clone(), loc);
            variant_locs.push(loc);
        }

        let mut compute_payload_dedup: HashMap<Vec<u8>, ChunkLocation> =
            HashMap::with_capacity(self.compute_kernels.len());
        let mut compute_locs = Vec::with_capacity(self.compute_kernels.len());
        for (k, &wid) in self.compute_kernels.iter().zip(&compute_stage_ids) {
            scratch.buf.clear();
            scratch.write_compiled_kernel_inner(&k.compiled, Some(wid));
            if let Some(&existing) = compute_payload_dedup.get(&scratch.buf) {
                compute_locs.push(existing);
                continue;
            }
            if !chunk_buf.buf.is_empty() && chunk_buf.buf.len() >= PAYLOAD_CHUNK_TARGET_BYTES {
                Self::flush_payload_chunk(
                    &mut chunk_buf,
                    &mut chunks,
                    &mut payload_section,
                    compact,
                )?;
            }
            let chunk_index =
                u32::try_from(chunks.len()).context("precompiled shader chunk count overflow")?;
            let start = chunk_buf.buf.len();
            chunk_buf.buf.extend_from_slice(&scratch.buf);
            let len = scratch.buf.len();
            let loc = ChunkLocation {
                chunk_index,
                offset: u32::try_from(start).context("compute chunk offset exceeds u32::MAX")?,
                len: u32::try_from(len).context("compute payload length exceeds u32::MAX")?,
            };
            compute_payload_dedup.insert(scratch.buf.clone(), loc);
            compute_locs.push(loc);
        }

        Self::flush_payload_chunk(&mut chunk_buf, &mut chunks, &mut payload_section, compact)?;

        let mut toc_writer = BinWriter::with_capacity(
            64 + self.device.len()
                + self.unity_version.len()
                + self.shaders.len() * 256
                + chunks.len() * 12
                + stage_locs.len() * 12
                + self.variants.len() * 128
                + self.compute_kernels.len() * 96,
        );
        toc_writer.write_toc(
            self,
            &chunks,
            Some(&stage_locs),
            &variant_locs,
            &compute_locs,
        );
        let toc_compressed = compress_bundle_block(&toc_writer.buf, compact)?;
        let toc_len = u32::try_from(toc_compressed.len())
            .context("precompiled shader bundle TOC exceeds u32::MAX")?;
        let bundle_ver = if compact {
            BUNDLE_FORMAT_VERSION_COMPACT
        } else {
            BUNDLE_FORMAT_VERSION
        };

        let mut out =
            Vec::with_capacity(BUNDLE_HEADER_LEN + toc_compressed.len() + payload_section.len());
        out.extend_from_slice(BUNDLE_MAGIC);
        out.extend_from_slice(&bundle_ver.to_le_bytes());
        out.extend_from_slice(&crate::FORMAT_VERSION.to_le_bytes());
        out.extend_from_slice(&toc_len.to_le_bytes());
        out.extend_from_slice(&toc_compressed);
        out.extend_from_slice(&payload_section);
        Ok(out)
    }

    #[cfg(test)]
    fn encode_legacy_for_test(&self, compact: bool) -> Result<Vec<u8>> {
        let mut payload_section = Vec::with_capacity(self.estimated_binary_size() / 4);
        let mut chunk_buf = BinWriter::with_capacity(PAYLOAD_CHUNK_TARGET_BYTES + 64 * 1024);
        let mut chunks: Vec<(u64, u32)> = Vec::new();
        let mut variant_locs = Vec::with_capacity(self.variants.len());
        for v in &self.variants {
            if !chunk_buf.buf.is_empty() && chunk_buf.buf.len() >= PAYLOAD_CHUNK_TARGET_BYTES {
                Self::flush_payload_chunk(
                    &mut chunk_buf,
                    &mut chunks,
                    &mut payload_section,
                    compact,
                )?;
            }
            let chunk_index =
                u32::try_from(chunks.len()).context("precompiled shader chunk count overflow")?;
            let start = chunk_buf.buf.len();
            chunk_buf.write_compiled_inner(&v.compiled, None, None);
            let len = chunk_buf.buf.len() - start;
            variant_locs.push(ChunkLocation {
                chunk_index,
                offset: u32::try_from(start).context("variant chunk offset exceeds u32::MAX")?,
                len: u32::try_from(len).context("variant payload length exceeds u32::MAX")?,
            });
        }
        let mut compute_locs = Vec::with_capacity(self.compute_kernels.len());
        for k in &self.compute_kernels {
            if !chunk_buf.buf.is_empty() && chunk_buf.buf.len() >= PAYLOAD_CHUNK_TARGET_BYTES {
                Self::flush_payload_chunk(
                    &mut chunk_buf,
                    &mut chunks,
                    &mut payload_section,
                    compact,
                )?;
            }
            let chunk_index =
                u32::try_from(chunks.len()).context("precompiled shader chunk count overflow")?;
            let start = chunk_buf.buf.len();
            chunk_buf.write_compiled_kernel_inner(&k.compiled, None);
            let len = chunk_buf.buf.len() - start;
            compute_locs.push(ChunkLocation {
                chunk_index,
                offset: u32::try_from(start).context("compute chunk offset exceeds u32::MAX")?,
                len: u32::try_from(len).context("compute payload length exceeds u32::MAX")?,
            });
        }
        Self::flush_payload_chunk(&mut chunk_buf, &mut chunks, &mut payload_section, compact)?;
        let mut toc_writer = BinWriter::with_capacity(4096);
        toc_writer.write_toc(self, &chunks, None, &variant_locs, &compute_locs);
        let toc_compressed = compress_bundle_block(&toc_writer.buf, compact)?;
        let toc_len = u32::try_from(toc_compressed.len())
            .context("precompiled shader bundle TOC exceeds u32::MAX")?;
        let ver = if compact {
            BUNDLE_FORMAT_VERSION_V5_COMPACT
        } else {
            BUNDLE_FORMAT_VERSION_V4
        };
        let mut out =
            Vec::with_capacity(BUNDLE_HEADER_LEN + toc_compressed.len() + payload_section.len());
        out.extend_from_slice(BUNDLE_MAGIC);
        out.extend_from_slice(&ver.to_le_bytes());
        out.extend_from_slice(&crate::FORMAT_VERSION.to_le_bytes());
        out.extend_from_slice(&toc_len.to_le_bytes());
        out.extend_from_slice(&toc_compressed);
        out.extend_from_slice(&payload_section);
        Ok(out)
    }

    /// Decodes a `shaders.ushader` v4..v9 binary bundle in full, validating magic, format
    /// versions, TOC integrity, every payload chunk, and every stage/variant/kernel entry.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let (bundle_ver, toc_len) = validate_bundle_header(bytes)?;
        let pooled = is_pooled_ver(bundle_ver);
        let has_gles = has_gles_pretranslated_ver(bundle_ver);
        let data_base = BUNDLE_HEADER_LEN
            .checked_add(toc_len)
            .ok_or_else(|| anyhow::anyhow!("precompiled shader bundle TOC length overflow"))?;
        if data_base > bytes.len() {
            bail!(
                "precompiled shader bundle TOC truncated (need {data_base} bytes, got {})",
                bytes.len()
            );
        }
        let toc_payload = decompress_bundle_block(
            bundle_ver,
            &bytes[BUNDLE_HEADER_LEN..data_base],
            "decompressing precompiled shader bundle TOC",
        )?;
        let mut toc_reader = BinReader::new(&toc_payload);
        let toc = toc_reader
            .read_toc(pooled)
            .context("decoding binary precompiled shader bundle TOC")?;
        if toc_reader.remaining() != 0 {
            bail!(
                "precompiled shader bundle TOC has {} trailing byte(s)",
                toc_reader.remaining()
            );
        }

        let payload_bytes = &bytes[data_base..];
        let mut consumed_end = 0usize;
        for (idx, &(rel_offset, comp_len)) in toc.chunks.iter().enumerate() {
            let start = usize::try_from(rel_offset).context("chunk offset overflow")?;
            let end = start
                .checked_add(comp_len as usize)
                .ok_or_else(|| anyhow::anyhow!("chunk end overflow"))?;
            if end > payload_bytes.len() {
                bail!(
                    "precompiled shader payload chunk #{idx} truncated (need {end}, len {})",
                    payload_bytes.len()
                );
            }
            consumed_end = consumed_end.max(end);
        }
        if consumed_end != payload_bytes.len() {
            bail!(
                "precompiled shader bundle has {} trailing payload byte(s)",
                payload_bytes.len().saturating_sub(consumed_end)
            );
        }

        // Small 4-slot chunk cache keeps sequential decode from re-decompressing the active
        // vertex, fragment, and metadata chunks on every variant.
        const DECODE_CHUNK_CACHE_SLOTS: usize = 4;
        fn load_decoded_chunk<'a>(
            cache: &'a mut Vec<(u32, Vec<u8>)>,
            bundle_ver: u32,
            chunks: &[(u64, u32)],
            payload_bytes: &[u8],
            chunk_index: u32,
        ) -> Result<&'a [u8]> {
            if let Some(pos) = cache.iter().position(|(idx, _)| *idx == chunk_index) {
                return Ok(&cache[pos].1);
            }
            let &(rel_offset, comp_len) = chunks.get(chunk_index as usize).ok_or_else(|| {
                anyhow::anyhow!("precompiled shader chunk index {chunk_index} out of range")
            })?;
            let start = rel_offset as usize;
            let end = start + comp_len as usize;
            let raw = decompress_bundle_block(
                bundle_ver,
                &payload_bytes[start..end],
                "decompressing precompiled shader payload chunk",
            )?;
            if cache.len() >= DECODE_CHUNK_CACHE_SLOTS {
                cache.remove(0);
            }
            cache.push((chunk_index, raw));
            Ok(&cache.last().unwrap().1)
        }

        fn load_stage_source(
            cache: &mut Vec<(u32, Vec<u8>)>,
            bundle_ver: u32,
            chunks: &[(u64, u32)],
            stage_locs: &[ChunkLocation],
            payload_bytes: &[u8],
            stage_id: u32,
        ) -> Result<String> {
            if stage_id == 0 {
                return Ok(String::new());
            }
            let loc = *stage_locs.get((stage_id - 1) as usize).ok_or_else(|| {
                anyhow::anyhow!("precompiled shader stage id {stage_id} out of range")
            })?;
            let raw_chunk =
                load_decoded_chunk(cache, bundle_ver, chunks, payload_bytes, loc.chunk_index)?;
            let start = loc.offset as usize;
            let end = start
                .checked_add(loc.len as usize)
                .ok_or_else(|| anyhow::anyhow!("stage slice end overflow"))?;
            let slice = raw_chunk.get(start..end).ok_or_else(|| {
                anyhow::anyhow!(
                    "precompiled shader stage #{stage_id} out of chunk bounds (need {end}, chunk len {})",
                    raw_chunk.len()
                )
            })?;
            let text = std::str::from_utf8(slice)
                .context("invalid UTF-8 in precompiled shader stage WGSL")?;
            Ok(text.to_owned())
        }

        let mut cached_chunks: Vec<(u32, Vec<u8>)> = Vec::with_capacity(DECODE_CHUNK_CACHE_SLOTS);

        let mut variants = Vec::with_capacity(toc.variants.len());
        for v in toc.variants {
            let (mut compiled, (vs_id, fs_id, fs_nd_id), (gvs_id, gfs_id, gfs_nd_id)) = {
                let raw_chunk = load_decoded_chunk(
                    &mut cached_chunks,
                    bundle_ver,
                    &toc.chunks,
                    payload_bytes,
                    v.location.chunk_index,
                )?;
                let start = v.location.offset as usize;
                let end = start
                    .checked_add(v.location.len as usize)
                    .ok_or_else(|| anyhow::anyhow!("variant slice end overflow"))?;
                if end > raw_chunk.len() {
                    bail!(
                        "precompiled shader variant `{}` out of chunk bounds (need {end}, chunk len {})",
                        v.shader_name,
                        raw_chunk.len()
                    );
                }
                let mut r = BinReader::new(&raw_chunk[start..end]);
                let decoded = r
                    .read_compiled_inner(pooled, has_gles)
                    .context("decoding precompiled shader variant")?;
                if r.remaining() != 0 {
                    bail!(
                        "precompiled shader variant has {} trailing byte(s)",
                        r.remaining()
                    );
                }
                decoded
            };
            if pooled {
                compiled.vertex = load_stage_source(
                    &mut cached_chunks,
                    bundle_ver,
                    &toc.chunks,
                    &toc.stage_locs,
                    payload_bytes,
                    vs_id,
                )?;
                compiled.fragment = load_stage_source(
                    &mut cached_chunks,
                    bundle_ver,
                    &toc.chunks,
                    &toc.stage_locs,
                    payload_bytes,
                    fs_id,
                )?;
                if let Some((ref mut nd_src, _)) = compiled.fragment_without_depth {
                    *nd_src = load_stage_source(
                        &mut cached_chunks,
                        bundle_ver,
                        &toc.chunks,
                        &toc.stage_locs,
                        payload_bytes,
                        fs_nd_id,
                    )?;
                }
                if let Some(ref mut gles) = compiled.gles_pretranslated {
                    gles.vertex.glsl = load_stage_source(
                        &mut cached_chunks,
                        bundle_ver,
                        &toc.chunks,
                        &toc.stage_locs,
                        payload_bytes,
                        gvs_id,
                    )?;
                    gles.fragment.glsl = load_stage_source(
                        &mut cached_chunks,
                        bundle_ver,
                        &toc.chunks,
                        &toc.stage_locs,
                        payload_bytes,
                        gfs_id,
                    )?;
                    if let Some(ref mut nd) = gles.fragment_without_depth {
                        nd.glsl = load_stage_source(
                            &mut cached_chunks,
                            bundle_ver,
                            &toc.chunks,
                            &toc.stage_locs,
                            payload_bytes,
                            gfs_nd_id,
                        )?;
                    }
                }
                compiled.keywords = v.compiled_keywords;
            }
            variants.push(PrecompiledVariant {
                shader_name: v.shader_name,
                program_key: v.program_key,
                keywords: v.keywords,
                linear: v.linear,
                uav_formats: v.uav_formats,
                compiled,
            });
        }

        let mut compute_kernels = Vec::with_capacity(toc.compute_kernels.len());
        for k in toc.compute_kernels {
            let (mut compiled, wgsl_id) = {
                let raw_chunk = load_decoded_chunk(
                    &mut cached_chunks,
                    bundle_ver,
                    &toc.chunks,
                    payload_bytes,
                    k.location.chunk_index,
                )?;
                let start = k.location.offset as usize;
                let end = start
                    .checked_add(k.location.len as usize)
                    .ok_or_else(|| anyhow::anyhow!("compute slice end overflow"))?;
                if end > raw_chunk.len() {
                    bail!(
                        "precompiled compute kernel `{}:{}` out of chunk bounds (need {end}, chunk len {})",
                        k.file,
                        k.kernel,
                        raw_chunk.len()
                    );
                }
                let mut r = BinReader::new(&raw_chunk[start..end]);
                let decoded = r
                    .read_compiled_kernel_inner(pooled)
                    .context("decoding precompiled compute kernel")?;
                if r.remaining() != 0 {
                    bail!(
                        "precompiled compute kernel has {} trailing byte(s)",
                        r.remaining()
                    );
                }
                decoded
            };
            if pooled {
                compiled.wgsl = load_stage_source(
                    &mut cached_chunks,
                    bundle_ver,
                    &toc.chunks,
                    &toc.stage_locs,
                    payload_bytes,
                    wgsl_id,
                )?;
                compiled.keywords = k.compiled_keywords;
            }
            compute_kernels.push(PrecompiledComputeKernel {
                file: k.file,
                kernel: k.kernel,
                keywords: k.keywords,
                compiled,
            });
        }

        Ok(Self {
            device: toc.device,
            unity_version: toc.unity_version,
            shaders: toc.shaders,
            variants,
            compute_kernels,
        })
    }

    fn estimated_binary_size(&self) -> usize {
        let mut est = 64 + self.device.len() + self.unity_version.len();
        for s in &self.shaders {
            est += 32 + s.name.len() + s.virtual_path.len() + s.stripped_shaderlab.len();
        }
        for v in &self.variants {
            est += 128
                + v.shader_name.len()
                + v.program_key.len()
                + v.compiled.vertex.len()
                + v.compiled.fragment.len()
                + v.compiled
                    .fragment_without_depth
                    .as_ref()
                    .map_or(0, |(a, b)| a.len() + b.len())
                + v.compiled.uniforms.len() * 32;
        }
        for k in &self.compute_kernels {
            est += 64 + k.file.len() + k.kernel.len() + k.compiled.wgsl.len();
        }
        est
    }

    /// Lists all shader names in this bundle plus base-name aliases for generated `#<hex16>`
    /// shaders when no unhashed shader with that exact name exists.
    pub fn shader_names_with_aliases(&self) -> Vec<String> {
        let mut seen: HashSet<String> = HashSet::with_capacity(self.shaders.len());
        let mut names: Vec<String> = Vec::with_capacity(self.shaders.len());
        for s in &self.shaders {
            if seen.insert(s.name.clone()) {
                names.push(s.name.clone());
            }
        }
        for s in &self.shaders {
            if let Some(base) = strip_content_key_suffix(&s.name)
                && seen.insert(base.to_string())
            {
                names.push(base.to_string());
            }
        }
        names
    }

    /// Builds an in-memory [`shaderlab::ShaderIndex`] from the stripped ShaderLab entries in this
    /// bundle so `Resolver`, `Shader.Find`, and `shader-passes` work without filesystem scanning.
    pub fn build_shader_index(
        &self,
        rules: Option<shaderlab::SelectionRules>,
    ) -> shaderlab::ShaderIndex {
        build_shader_index_from_entries(&self.shaders, rules)
    }
}

type ExactVariantKey = (String, Vec<String>, bool, Vec<(u32, String)>);

struct IndexedVariant {
    keywords: Vec<String>,
    linear: bool,
    uav_formats: Vec<(u32, String)>,
    variant_id: usize,
}

struct IndexedCompute {
    keywords: Vec<String>,
    workgroup_size: [u32; 3],
    compute_id: usize,
}

/// Runtime statistics for `VariantBacking::File`'s bounded decompressed-chunk LRU cache.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChunkCacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub cached_chunks: usize,
    pub cached_bytes: usize,
}

struct ChunkLruCache {
    /// `(chunk_index, decompressed_bytes)` ordered least-recently-used at index 0 to
    /// most-recently-used at the back.
    entries: Vec<(u32, Arc<[u8]>)>,
    total_bytes: usize,
    max_entries: usize,
    max_bytes: usize,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl ChunkLruCache {
    fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            entries: Vec::with_capacity(max_entries.min(32)),
            total_bytes: 0,
            max_entries,
            max_bytes,
            hits: 0,
            misses: 0,
            evictions: 0,
        }
    }

    fn get(&mut self, chunk_index: u32) -> Option<Arc<[u8]>> {
        if let Some(pos) = self.entries.iter().position(|(idx, _)| *idx == chunk_index) {
            self.hits += 1;
            let last = self.entries.len() - 1;
            if pos != last {
                let entry = self.entries.remove(pos);
                let out = Arc::clone(&entry.1);
                self.entries.push(entry);
                return Some(out);
            }
            return Some(Arc::clone(&self.entries[pos].1));
        }
        self.misses += 1;
        None
    }

    fn insert(&mut self, chunk_index: u32, data: Arc<[u8]>) {
        let len = data.len();
        if self.max_entries == 0 || len > self.max_bytes {
            return;
        }
        if let Some(pos) = self.entries.iter().position(|(idx, _)| *idx == chunk_index) {
            let old = self.entries.remove(pos);
            self.total_bytes = self.total_bytes.saturating_sub(old.1.len());
        }
        while !self.entries.is_empty()
            && (self.entries.len() >= self.max_entries
                || self.total_bytes.saturating_add(len) > self.max_bytes)
        {
            let evicted = self.entries.remove(0);
            self.total_bytes = self.total_bytes.saturating_sub(evicted.1.len());
            self.evictions += 1;
        }
        self.total_bytes = self.total_bytes.saturating_add(len);
        self.entries.push((chunk_index, data));
    }

    fn stats(&self) -> ChunkCacheStats {
        ChunkCacheStats {
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
            cached_chunks: self.entries.len(),
            cached_bytes: self.total_bytes,
        }
    }
}

enum VariantBacking {
    /// Eager in-memory storage (constructed via [`PrecompiledShaderIndex::from_bundle`]).
    Memory {
        variants: Vec<Arc<Compiled>>,
        computes: Vec<Arc<compute::CompiledKernel>>,
    },
    /// Lazy on-demand storage backed by a `shaders.ushader` v4..v9 file on disk. Only the
    /// lightweight metadata TOC (and stage location table for v6..v9) stays resident in RAM;
    /// individual ~256 KiB payload chunks are read and decompressed through a bounded LRU chunk
    /// cache (16 chunks / 4 MiB cap), with weak handles deduplicating live active variants.
    File {
        file: File,
        #[cfg(not(unix))]
        io_lock: Mutex<()>,
        bundle_ver: u32,
        data_base: u64,
        chunks: Vec<(u64, u32)>,
        stage_locs: Vec<ChunkLocation>,
        variant_locs: Vec<ChunkLocation>,
        variant_compiled_keywords: Vec<Vec<String>>,
        compute_locs: Vec<ChunkLocation>,
        compute_compiled_keywords: Vec<Vec<String>>,
        chunk_cache: Mutex<ChunkLruCache>,
        live_variants: Mutex<HashMap<usize, Weak<Compiled>>>,
        live_computes: Mutex<HashMap<usize, Weak<compute::CompiledKernel>>>,
    },
}

impl VariantBacking {
    fn read_file_slice(
        file: &File,
        #[cfg(not(unix))] io_lock: &Mutex<()>,
        abs_offset: u64,
        len: u32,
    ) -> Result<Vec<u8>> {
        let mut buf = vec![0u8; len as usize];
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileExt;
            file.read_exact_at(&mut buf, abs_offset)
                .with_context(|| format!("reading shader payload at offset {abs_offset}"))?;
        }
        #[cfg(not(unix))]
        {
            let _guard = io_lock.lock().unwrap_or_else(|e| e.into_inner());
            let mut f = file;
            f.seek(SeekFrom::Start(abs_offset))
                .with_context(|| format!("seeking shader payload at offset {abs_offset}"))?;
            f.read_exact(&mut buf)
                .with_context(|| format!("reading shader payload at offset {abs_offset}"))?;
        }
        Ok(buf)
    }

    fn read_chunk(
        file: &File,
        #[cfg(not(unix))] io_lock: &Mutex<()>,
        bundle_ver: u32,
        data_base: u64,
        chunks: &[(u64, u32)],
        chunk_index: u32,
    ) -> Result<Vec<u8>> {
        let &(rel_offset, comp_len) = chunks
            .get(chunk_index as usize)
            .ok_or_else(|| anyhow::anyhow!("shader payload chunk #{chunk_index} out of bounds"))?;
        let abs_offset = data_base.checked_add(rel_offset).ok_or_else(|| {
            anyhow::anyhow!("shader payload chunk #{chunk_index} offset overflow")
        })?;
        let compressed = Self::read_file_slice(
            file,
            #[cfg(not(unix))]
            io_lock,
            abs_offset,
            comp_len,
        )?;
        decompress_bundle_block(
            bundle_ver,
            &compressed,
            "decompressing lazy precompiled shader chunk",
        )
    }

    fn read_chunk_cached(
        file: &File,
        #[cfg(not(unix))] io_lock: &Mutex<()>,
        bundle_ver: u32,
        data_base: u64,
        chunks: &[(u64, u32)],
        chunk_cache: &Mutex<ChunkLruCache>,
        chunk_index: u32,
    ) -> Result<Arc<[u8]>> {
        if let Some(hit) = chunk_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(chunk_index)
        {
            return Ok(hit);
        }
        let raw = Self::read_chunk(
            file,
            #[cfg(not(unix))]
            io_lock,
            bundle_ver,
            data_base,
            chunks,
            chunk_index,
        )?;
        let shared: Arc<[u8]> = Arc::from(raw);
        chunk_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(chunk_index, Arc::clone(&shared));
        Ok(shared)
    }

    fn load_stage_from_file(
        file: &File,
        #[cfg(not(unix))] io_lock: &Mutex<()>,
        bundle_ver: u32,
        data_base: u64,
        chunks: &[(u64, u32)],
        stage_locs: &[ChunkLocation],
        chunk_cache: &Mutex<ChunkLruCache>,
        stage_id: u32,
    ) -> Result<String> {
        if stage_id == 0 {
            return Ok(String::new());
        }
        let loc = *stage_locs.get((stage_id - 1) as usize).ok_or_else(|| {
            anyhow::anyhow!("precompiled shader stage id {stage_id} out of range")
        })?;
        let raw_chunk = Self::read_chunk_cached(
            file,
            #[cfg(not(unix))]
            io_lock,
            bundle_ver,
            data_base,
            chunks,
            chunk_cache,
            loc.chunk_index,
        )?;
        let start = loc.offset as usize;
        let end = start
            .checked_add(loc.len as usize)
            .ok_or_else(|| anyhow::anyhow!("stage slice end overflow"))?;
        let slice = raw_chunk.get(start..end).ok_or_else(|| {
            anyhow::anyhow!(
                "precompiled shader stage #{stage_id} slice {start}..{end} out of chunk bounds ({})",
                raw_chunk.len()
            )
        })?;
        let text =
            std::str::from_utf8(slice).context("invalid UTF-8 in lazy precompiled shader stage")?;
        Ok(text.to_owned())
    }

    fn load_variant(&self, id: usize) -> Option<Arc<Compiled>> {
        match self {
            VariantBacking::Memory { variants, .. } => variants.get(id).cloned(),
            VariantBacking::File {
                file,
                #[cfg(not(unix))]
                io_lock,
                bundle_ver,
                data_base,
                chunks,
                stage_locs,
                variant_locs,
                variant_compiled_keywords,
                chunk_cache,
                live_variants,
                ..
            } => {
                if let Some(existing) = live_variants
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&id)
                    .and_then(Weak::upgrade)
                {
                    return Some(existing);
                }
                let loc = *variant_locs.get(id)?;
                let pooled = is_pooled_ver(*bundle_ver);
                let has_gles = has_gles_pretranslated_ver(*bundle_ver);
                let raw_chunk = match Self::read_chunk_cached(
                    file,
                    #[cfg(not(unix))]
                    io_lock,
                    *bundle_ver,
                    *data_base,
                    chunks,
                    chunk_cache,
                    loc.chunk_index,
                ) {
                    Ok(b) => b,
                    Err(e) => {
                        tracing::error!("failed reading precompiled shader variant #{id}: {e}");
                        return None;
                    }
                };
                let start = loc.offset as usize;
                let Some(end) = start.checked_add(loc.len as usize) else {
                    tracing::error!("precompiled shader variant #{id} slice overflow");
                    return None;
                };
                let Some(slice) = raw_chunk.get(start..end) else {
                    tracing::error!(
                        "precompiled shader variant #{id} slice {start}..{end} out of chunk bounds ({})",
                        raw_chunk.len()
                    );
                    return None;
                };
                let mut reader = BinReader::new(slice);
                let (mut compiled, (vs_id, fs_id, fs_nd_id), (gvs_id, gfs_id, gfs_nd_id)) =
                    match reader.read_compiled_inner(pooled, has_gles) {
                        Ok(decoded) if reader.remaining() == 0 => decoded,
                        Ok(_) => {
                            tracing::error!(
                                "lazy precompiled shader variant #{id} has {} trailing byte(s)",
                                reader.remaining()
                            );
                            return None;
                        }
                        Err(e) => {
                            tracing::error!(
                                "failed decoding precompiled shader variant #{id}: {e}"
                            );
                            return None;
                        }
                    };
                drop(raw_chunk);
                if pooled {
                    let load_stage = |sid: u32| {
                        Self::load_stage_from_file(
                            file,
                            #[cfg(not(unix))]
                            io_lock,
                            *bundle_ver,
                            *data_base,
                            chunks,
                            stage_locs,
                            chunk_cache,
                            sid,
                        )
                    };
                    compiled.vertex = match load_stage(vs_id) {
                        Ok(s) => s,
                        Err(e) => {
                            tracing::error!("failed loading vertex stage for variant #{id}: {e}");
                            return None;
                        }
                    };
                    compiled.fragment = match load_stage(fs_id) {
                        Ok(s) => s,
                        Err(e) => {
                            tracing::error!("failed loading fragment stage for variant #{id}: {e}");
                            return None;
                        }
                    };
                    if let Some((ref mut nd_src, _)) = compiled.fragment_without_depth {
                        *nd_src = match load_stage(fs_nd_id) {
                            Ok(s) => s,
                            Err(e) => {
                                tracing::error!(
                                    "failed loading depth-stripped fragment stage for variant #{id}: {e}"
                                );
                                return None;
                            }
                        };
                    }
                    if let Some(ref mut gles) = compiled.gles_pretranslated {
                        gles.vertex.glsl = match load_stage(gvs_id) {
                            Ok(s) => s,
                            Err(e) => {
                                tracing::error!(
                                    "failed loading pre-translated GLSL vertex stage for variant #{id}: {e}"
                                );
                                return None;
                            }
                        };
                        gles.fragment.glsl = match load_stage(gfs_id) {
                            Ok(s) => s,
                            Err(e) => {
                                tracing::error!(
                                    "failed loading pre-translated GLSL fragment stage for variant #{id}: {e}"
                                );
                                return None;
                            }
                        };
                        if let Some(ref mut nd) = gles.fragment_without_depth {
                            nd.glsl = match load_stage(gfs_nd_id) {
                                Ok(s) => s,
                                Err(e) => {
                                    tracing::error!(
                                        "failed loading pre-translated GLSL depth-stripped fragment stage for variant #{id}: {e}"
                                    );
                                    return None;
                                }
                            };
                        }
                    }
                    compiled.keywords = variant_compiled_keywords
                        .get(id)
                        .cloned()
                        .unwrap_or_default();
                }
                let arc = Arc::new(compiled);
                let mut live = live_variants.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(existing) = live.get(&id).and_then(Weak::upgrade) {
                    return Some(existing);
                }
                live.insert(id, Arc::downgrade(&arc));
                Some(arc)
            }
        }
    }

    fn load_compute(&self, id: usize) -> Option<Arc<compute::CompiledKernel>> {
        match self {
            VariantBacking::Memory { computes, .. } => computes.get(id).cloned(),
            VariantBacking::File {
                file,
                #[cfg(not(unix))]
                io_lock,
                bundle_ver,
                data_base,
                chunks,
                stage_locs,
                compute_locs,
                compute_compiled_keywords,
                chunk_cache,
                live_computes,
                ..
            } => {
                if let Some(existing) = live_computes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&id)
                    .and_then(Weak::upgrade)
                {
                    return Some(existing);
                }
                let loc = *compute_locs.get(id)?;
                let pooled = is_pooled_ver(*bundle_ver);
                let raw_chunk = match Self::read_chunk_cached(
                    file,
                    #[cfg(not(unix))]
                    io_lock,
                    *bundle_ver,
                    *data_base,
                    chunks,
                    chunk_cache,
                    loc.chunk_index,
                ) {
                    Ok(b) => b,
                    Err(e) => {
                        tracing::error!("failed reading precompiled compute kernel #{id}: {e}");
                        return None;
                    }
                };
                let start = loc.offset as usize;
                let Some(end) = start.checked_add(loc.len as usize) else {
                    tracing::error!("precompiled compute kernel #{id} slice overflow");
                    return None;
                };
                let Some(slice) = raw_chunk.get(start..end) else {
                    tracing::error!(
                        "precompiled compute kernel #{id} slice {start}..{end} out of chunk bounds ({})",
                        raw_chunk.len()
                    );
                    return None;
                };
                let mut reader = BinReader::new(slice);
                let (mut compiled, wgsl_id) = match reader.read_compiled_kernel_inner(pooled) {
                    Ok(decoded) if reader.remaining() == 0 => decoded,
                    Ok(_) => {
                        tracing::error!(
                            "lazy precompiled compute kernel #{id} has {} trailing byte(s)",
                            reader.remaining()
                        );
                        return None;
                    }
                    Err(e) => {
                        tracing::error!("failed decoding precompiled compute kernel #{id}: {e}");
                        return None;
                    }
                };
                drop(raw_chunk);
                if pooled {
                    compiled.wgsl = match Self::load_stage_from_file(
                        file,
                        #[cfg(not(unix))]
                        io_lock,
                        *bundle_ver,
                        *data_base,
                        chunks,
                        stage_locs,
                        chunk_cache,
                        wgsl_id,
                    ) {
                        Ok(s) => s,
                        Err(e) => {
                            tracing::error!("failed loading compute stage for kernel #{id}: {e}");
                            return None;
                        }
                    };
                    compiled.keywords = compute_compiled_keywords
                        .get(id)
                        .cloned()
                        .unwrap_or_default();
                }
                let arc = Arc::new(compiled);
                let mut live = live_computes.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(existing) = live.get(&id).and_then(Weak::upgrade) {
                    return Some(existing);
                }
                live.insert(id, Arc::downgrade(&arc));
                Some(arc)
            }
        }
    }

    fn chunk_cache_stats(&self) -> ChunkCacheStats {
        match self {
            VariantBacking::Memory { .. } => ChunkCacheStats::default(),
            VariantBacking::File { chunk_cache, .. } => chunk_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .stats(),
        }
    }

    fn resident_variant_count(&self) -> usize {
        match self {
            VariantBacking::Memory { variants, .. } => variants.len(),
            VariantBacking::File { .. } => 0,
        }
    }
}

/// Fast runtime lookup table constructed from a [`PrecompiledShaderBundle`] or opened lazily from
/// a `shaders.ushader` v4 file on disk.
pub struct PrecompiledShaderIndex {
    backing: VariantBacking,
    exact: HashMap<ExactVariantKey, usize>,
    by_program: HashMap<String, Vec<IndexedVariant>>,
    known_keywords_by_program: HashMap<String, HashSet<String>>,
    by_shader_name: HashMap<String, Vec<IndexedVariant>>,
    compute_exact: HashMap<(String, String, Vec<String>), usize>,
    compute_by_kernel: HashMap<(String, String), Vec<IndexedCompute>>,
    compute_workgroup_sizes: Vec<[u32; 3]>,
    compute_files: HashMap<String, Vec<String>>,
    shader_guid_by_name: HashMap<String, String>,
    shader_name_by_guid: HashMap<String, String>,
    shader_sources_by_name: HashMap<String, String>,
    program_pragmas: Mutex<HashMap<String, Arc<Pragmas>>>,
    warned_fallbacks: Mutex<HashSet<(String, Vec<String>, bool)>>,
}

impl std::fmt::Debug for PrecompiledShaderIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrecompiledShaderIndex")
            .field("shaders", &self.shader_sources_by_name.len())
            .field("variants", &self.exact.len())
            .field("resident_variants", &self.backing.resident_variant_count())
            .field("compute_kernels", &self.compute_exact.len())
            .finish()
    }
}

impl PrecompiledShaderIndex {
    /// Opens a `shaders.ushader` v4 file lazily, reading only its compact metadata TOC into RAM
    /// and returning both the [`PrecompiledShaderIndex`] and the [`shaderlab::ShaderIndex`].
    /// Individual variant/kernel WGSL payloads remain compressed on disk until looked up.
    pub fn open_file(
        path: &Path,
        rules: Option<shaderlab::SelectionRules>,
    ) -> Result<(Self, shaderlab::ShaderIndex)> {
        let mut file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
        let file_len = file
            .metadata()
            .with_context(|| format!("stat {}", path.display()))?
            .len();
        let mut header = [0u8; BUNDLE_HEADER_LEN];
        file.read_exact(&mut header)
            .with_context(|| format!("reading header of {}", path.display()))?;
        let (bundle_ver, toc_len) = validate_bundle_header(&header)?;
        let pooled = is_pooled_ver(bundle_ver);
        let data_base = (BUNDLE_HEADER_LEN as u64)
            .checked_add(toc_len as u64)
            .ok_or_else(|| anyhow::anyhow!("precompiled shader bundle TOC length overflow"))?;
        if data_base > file_len {
            bail!(
                "precompiled shader bundle '{}' TOC truncated (need {data_base} bytes, file len {file_len})",
                path.display()
            );
        }
        let mut toc_compressed = vec![0u8; toc_len];
        file.read_exact(&mut toc_compressed)
            .with_context(|| format!("reading TOC of {}", path.display()))?;
        let toc_raw = decompress_bundle_block(
            bundle_ver,
            &toc_compressed,
            "decompressing precompiled shader bundle TOC",
        )?;
        let mut toc_reader = BinReader::new(&toc_raw);
        let mut toc = toc_reader
            .read_toc(pooled)
            .with_context(|| format!("decoding TOC of {}", path.display()))?;
        if toc_reader.remaining() != 0 {
            bail!(
                "precompiled shader bundle TOC has {} trailing byte(s)",
                toc_reader.remaining()
            );
        }

        let payload_len = file_len.saturating_sub(data_base);
        let mut consumed_end = 0u64;
        for (idx, &(rel_offset, comp_len)) in toc.chunks.iter().enumerate() {
            let end = rel_offset
                .checked_add(u64::from(comp_len))
                .ok_or_else(|| anyhow::anyhow!("payload chunk #{idx} offset overflow"))?;
            if end > payload_len {
                bail!(
                    "precompiled shader payload chunk #{idx} out of bounds (end {end} > payload {payload_len})"
                );
            }
            consumed_end = consumed_end.max(end);
        }
        if consumed_end != payload_len {
            bail!(
                "precompiled shader bundle has {} trailing payload byte(s)",
                payload_len.saturating_sub(consumed_end)
            );
        }
        for (idx, loc) in toc.stage_locs.iter().enumerate() {
            if (loc.chunk_index as usize) >= toc.chunks.len() {
                bail!(
                    "precompiled shader stage #{} references missing chunk #{}",
                    idx + 1,
                    loc.chunk_index
                );
            }
            if loc.offset.checked_add(loc.len).is_none() {
                bail!("precompiled shader stage #{} slice overflow", idx + 1);
            }
        }
        let mut variant_locs = Vec::with_capacity(toc.variants.len());
        let mut variant_compiled_keywords =
            Vec::with_capacity(if pooled { toc.variants.len() } else { 0 });
        for v in &mut toc.variants {
            if (v.location.chunk_index as usize) >= toc.chunks.len() {
                bail!(
                    "precompiled shader variant `{}` references missing chunk #{}",
                    v.shader_name,
                    v.location.chunk_index
                );
            }
            if v.location.offset.checked_add(v.location.len).is_none() {
                bail!(
                    "precompiled shader variant `{}` slice overflow",
                    v.shader_name
                );
            }
            variant_locs.push(v.location);
            if pooled {
                variant_compiled_keywords.push(std::mem::take(&mut v.compiled_keywords));
            }
        }
        let mut compute_locs = Vec::with_capacity(toc.compute_kernels.len());
        let mut compute_compiled_keywords =
            Vec::with_capacity(if pooled { toc.compute_kernels.len() } else { 0 });
        for k in &mut toc.compute_kernels {
            if (k.location.chunk_index as usize) >= toc.chunks.len() {
                bail!(
                    "precompiled compute kernel `{}:{}` references missing chunk #{}",
                    k.file,
                    k.kernel,
                    k.location.chunk_index
                );
            }
            if k.location.offset.checked_add(k.location.len).is_none() {
                bail!(
                    "precompiled compute kernel `{}:{}` slice overflow",
                    k.file,
                    k.kernel
                );
            }
            compute_locs.push(k.location);
            if pooled {
                compute_compiled_keywords.push(std::mem::take(&mut k.compiled_keywords));
            }
        }

        let shader_index = build_shader_index_from_entries(&toc.shaders, rules);
        let backing = VariantBacking::File {
            file,
            #[cfg(not(unix))]
            io_lock: Mutex::new(()),
            bundle_ver,
            data_base,
            chunks: toc.chunks,
            stage_locs: toc.stage_locs,
            variant_locs,
            variant_compiled_keywords,
            compute_locs,
            compute_compiled_keywords,
            chunk_cache: Mutex::new(ChunkLruCache::new(
                CHUNK_LRU_MAX_ENTRIES,
                CHUNK_LRU_MAX_BYTES,
            )),
            live_variants: Mutex::new(HashMap::new()),
            live_computes: Mutex::new(HashMap::new()),
        };
        let index =
            Self::from_toc_and_backing(toc.shaders, toc.variants, toc.compute_kernels, backing);
        Ok((index, shader_index))
    }

    /// Returns statistics for `VariantBacking::File`'s bounded decompressed-chunk LRU cache.
    pub fn chunk_cache_stats(&self) -> ChunkCacheStats {
        self.backing.chunk_cache_stats()
    }

    /// Indexes all precompiled variants and compute kernels in `bundle` for O(1) exact lookups.
    pub fn from_bundle(bundle: PrecompiledShaderBundle) -> Self {
        let mut variant_storage = Vec::with_capacity(bundle.variants.len());
        let mut variant_toc = Vec::with_capacity(bundle.variants.len());
        for v in bundle.variants {
            variant_storage.push(Arc::new(v.compiled));
            variant_toc.push(VariantTocEntry {
                shader_name: v.shader_name,
                program_key: v.program_key,
                keywords: v.keywords,
                compiled_keywords: Vec::new(),
                linear: v.linear,
                uav_formats: v.uav_formats,
                location: ChunkLocation::default(),
            });
        }
        let mut compute_storage = Vec::with_capacity(bundle.compute_kernels.len());
        let mut compute_toc = Vec::with_capacity(bundle.compute_kernels.len());
        for k in bundle.compute_kernels {
            let wg = k.compiled.workgroup_size;
            compute_storage.push(Arc::new(k.compiled));
            compute_toc.push(ComputeTocEntry {
                file: k.file,
                kernel: k.kernel,
                keywords: k.keywords,
                compiled_keywords: Vec::new(),
                workgroup_size: wg,
                location: ChunkLocation::default(),
            });
        }
        Self::from_toc_and_backing(
            bundle.shaders,
            variant_toc,
            compute_toc,
            VariantBacking::Memory {
                variants: variant_storage,
                computes: compute_storage,
            },
        )
    }

    fn from_toc_and_backing(
        shaders: Vec<PackedShaderEntry>,
        variants: Vec<VariantTocEntry>,
        compute_kernels: Vec<ComputeTocEntry>,
        backing: VariantBacking,
    ) -> Self {
        let mut exact = HashMap::with_capacity(variants.len());
        let mut by_program: HashMap<String, Vec<IndexedVariant>> =
            HashMap::with_capacity(shaders.len().saturating_mul(2));
        let mut known_keywords_by_program: HashMap<String, HashSet<String>> =
            HashMap::with_capacity(shaders.len().saturating_mul(2));
        let mut by_shader_name: HashMap<String, Vec<IndexedVariant>> =
            HashMap::with_capacity(shaders.len());

        for (variant_id, mut v) in variants.into_iter().enumerate() {
            if v.keywords.len() > 1 {
                v.keywords.sort();
                v.keywords.dedup();
            }
            if v.uav_formats.len() > 1 {
                v.uav_formats.sort();
            }
            let key = (
                v.program_key.clone(),
                v.keywords.clone(),
                v.linear,
                v.uav_formats.clone(),
            );
            exact.entry(key).or_insert(variant_id);
            // Alias the first declared-UAV variant under `uav_formats: []` in memory so callers
            // without explicit UAV format overrides get an O(1) hit without duplicating WGSL in
            // the serialized bundle.
            if !v.uav_formats.is_empty() {
                let default_key = (
                    v.program_key.clone(),
                    v.keywords.clone(),
                    v.linear,
                    Vec::new(),
                );
                exact.entry(default_key).or_insert(variant_id);
            }
            {
                let kw_set = known_keywords_by_program
                    .entry(v.program_key.clone())
                    .or_default();
                for kw in &v.keywords {
                    kw_set.insert(kw.clone());
                }
            }
            by_program
                .entry(v.program_key)
                .or_default()
                .push(IndexedVariant {
                    keywords: v.keywords.clone(),
                    linear: v.linear,
                    uav_formats: v.uav_formats.clone(),
                    variant_id,
                });
            let base_alias = strip_content_key_suffix(&v.shader_name).map(str::to_string);
            if let Some(base) = base_alias {
                by_shader_name
                    .entry(v.shader_name)
                    .or_default()
                    .push(IndexedVariant {
                        keywords: v.keywords.clone(),
                        linear: v.linear,
                        uav_formats: v.uav_formats.clone(),
                        variant_id,
                    });
                by_shader_name
                    .entry(base)
                    .or_default()
                    .push(IndexedVariant {
                        keywords: v.keywords,
                        linear: v.linear,
                        uav_formats: v.uav_formats,
                        variant_id,
                    });
            } else {
                by_shader_name
                    .entry(v.shader_name)
                    .or_default()
                    .push(IndexedVariant {
                        keywords: v.keywords,
                        linear: v.linear,
                        uav_formats: v.uav_formats,
                        variant_id,
                    });
            }
        }

        let mut compute_exact = HashMap::with_capacity(compute_kernels.len());
        let mut compute_by_kernel: HashMap<(String, String), Vec<IndexedCompute>> = HashMap::new();
        let mut compute_workgroup_sizes = Vec::with_capacity(compute_kernels.len());
        let mut compute_files: HashMap<String, Vec<String>> = HashMap::new();
        for (compute_id, mut k) in compute_kernels.into_iter().enumerate() {
            k.keywords.sort();
            k.keywords.dedup();
            let norm_file = normalize_compute_file_key(&k.file);
            compute_workgroup_sizes.push(k.workgroup_size);
            let kw_list = compute_files.entry(norm_file.clone()).or_default();
            for kw in &k.keywords {
                if !kw_list.contains(kw) {
                    kw_list.push(kw.clone());
                }
            }
            compute_exact
                .entry((norm_file.clone(), k.kernel.clone(), k.keywords.clone()))
                .or_insert(compute_id);
            compute_by_kernel
                .entry((norm_file, k.kernel))
                .or_default()
                .push(IndexedCompute {
                    keywords: k.keywords,
                    workgroup_size: k.workgroup_size,
                    compute_id,
                });
        }

        let mut shader_guid_by_name = HashMap::new();
        let mut shader_name_by_guid = HashMap::new();
        let mut shader_sources_by_name = HashMap::with_capacity(shaders.len());
        for s in &shaders {
            shader_sources_by_name.insert(s.name.clone(), s.stripped_shaderlab.clone());
            if let Some(guid) = &s.guid {
                let g = guid.to_ascii_lowercase();
                shader_guid_by_name.insert(s.name.clone(), g.clone());
                shader_name_by_guid.insert(g, s.name.clone());
            }
        }
        for s in &shaders {
            if let Some(base) = strip_content_key_suffix(&s.name) {
                shader_sources_by_name
                    .entry(base.to_string())
                    .or_insert_with(|| s.stripped_shaderlab.clone());
                if let Some(guid) = &s.guid {
                    shader_guid_by_name
                        .entry(base.to_string())
                        .or_insert_with(|| guid.to_ascii_lowercase());
                }
            }
        }

        Self {
            backing,
            exact,
            by_program,
            known_keywords_by_program,
            by_shader_name,
            compute_exact,
            compute_by_kernel,
            compute_workgroup_sizes,
            compute_files,
            shader_guid_by_name,
            shader_name_by_guid,
            shader_sources_by_name,
            program_pragmas: Mutex::new(HashMap::new()),
            warned_fallbacks: Mutex::new(HashSet::new()),
        }
    }

    pub fn variant_count(&self) -> usize {
        self.exact.len()
    }

    /// Number of decoded `Compiled` variants permanently retained in RAM by this index
    /// (`0` for file-backed lazy bundles).
    pub fn resident_variant_count(&self) -> usize {
        self.backing.resident_variant_count()
    }

    pub fn compute_kernel_count(&self) -> usize {
        self.compute_exact.len()
    }

    pub fn shader_guid(&self, name: &str) -> Option<&str> {
        self.shader_guid_by_name.get(name).map(String::as_str)
    }

    pub fn shader_name_by_guid(&self, guid: &str) -> Option<&str> {
        self.shader_name_by_guid
            .get(&guid.to_ascii_lowercase())
            .map(String::as_str)
    }

    fn pragmas_for_program(&self, program_key: &str, program: &Program) -> Arc<Pragmas> {
        // `program_key` from `lookup_key_for_program` already embeds `:{light_mode}` via
        // `qualify_program_key`, so keying by `String` avoids allocating on cache hits.
        if let Some(cached) = self
            .program_pragmas
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(program_key)
            .cloned()
        {
            return cached;
        }
        let parsed = Arc::new(parse_bundle_program_pragmas(program));
        self.program_pragmas
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(program_key.to_string())
            .or_insert_with(|| parsed.clone())
            .clone()
    }

    fn resolve_graphics_keywords(
        &self,
        program_key: &str,
        program: &Program,
        norm_kw: &[String],
    ) -> Vec<String> {
        let pragmas = self.pragmas_for_program(program_key, program);
        let mut resolved = pragmas.select(norm_kw);
        let known = self.known_keywords_by_program.get(program_key);

        for kw in norm_kw {
            if kw == crate::MESH_INSTANCE_REPLAY
                || kw == crate::GPU_INSTANCING_BATCH
                || kw == crate::FETCH_MULTISAMPLED
            {
                continue;
            }
            let governed_by_pragma = pragmas
                .keyword_sets
                .iter()
                .any(|(set, _)| set.iter().any(|k| k == kw));
            if governed_by_pragma {
                continue;
            }
            // Only retain un-governed keywords that actually appear in this program's bundled
            // variants. Keywords declared by `#pragma multi_compile_instancing` / `multi_compile`
            // are already selected by `pragmas.select` above, whereas keywords stripped by
            // `ShaderCompiler::compile` (such as `PROCEDURAL_INSTANCING_ON` on passes without a
            // procedural-instancing variant or stale `INSTANCING_ON` on non-instanced shaders)
            // must not force a spurious bundle fallback warning.
            let keep = match known {
                Some(kset) => kset.contains(kw),
                None => true,
            };
            if keep {
                resolved.push(kw.clone());
            }
        }
        if norm_kw.iter().any(|k| k == crate::MESH_INSTANCE_REPLAY) {
            resolved.push(crate::MESH_INSTANCE_REPLAY.into());
        }
        if norm_kw.iter().any(|k| k == crate::GPU_INSTANCING_BATCH)
            && resolved.iter().any(|k| k == "INSTANCING_ON")
        {
            resolved.push(crate::GPU_INSTANCING_BATCH.into());
        }
        if norm_kw.iter().any(|k| k == crate::FETCH_MULTISAMPLED) {
            resolved.push(crate::FETCH_MULTISAMPLED.into());
        }
        resolved.sort();
        resolved.dedup();
        resolved
    }

    /// Looks up a precompiled graphics shader pass variant.
    ///
    /// First tries an exact match on `(program_key, sorted_keywords, linear, uav_formats)`, then
    /// resolves `#pragma` keyword selection (including `#pragma multi_compile_fwdbase`,
    /// `#pragma multi_compile_fwdadd*`, `#pragma multi_compile_prepassfinal`, and generated
    /// `#pragma surface` pass pragmas) to match `ShaderCompiler::compile_with_uav_formats`
    /// identically before trying exact lookup again. If the resolved variant was still not
    /// precompiled, selects the closest compatible variant of the same pass and logs a single
    /// warning per missed key.
    pub fn lookup_graphics(
        &self,
        shader_name: &str,
        program: &Program,
        keywords: &[String],
        linear: bool,
        uav_formats: &[(u32, String)],
    ) -> Option<Arc<Compiled>> {
        let program_key = lookup_key_for_program(program);
        let mut norm_kw: Vec<String> = keywords.to_vec();
        norm_kw.sort();
        norm_kw.dedup();
        let mut norm_uav: Vec<(u32, String)> = uav_formats.to_vec();
        norm_uav.sort();

        let exact_key = (
            program_key.clone(),
            norm_kw.clone(),
            linear,
            norm_uav.clone(),
        );
        if let Some(&variant_id) = self.exact.get(&exact_key) {
            return self.backing.load_variant(variant_id);
        }

        let resolved_kw = self.resolve_graphics_keywords(&program_key, program, &norm_kw);
        if resolved_kw != norm_kw {
            let resolved_exact_key = (
                program_key.clone(),
                resolved_kw.clone(),
                linear,
                norm_uav.clone(),
            );
            if let Some(&variant_id) = self.exact.get(&resolved_exact_key) {
                return self.backing.load_variant(variant_id);
            }
        }

        // Never cross-fallback an additive `ForwardAdd` or depth-only `ShadowCaster` pass to
        // `by_shader_name` (which mixes `ForwardBase` variants and would blend unattenuated base
        // lighting additively on top of every point/spot light).
        let disallow_cross_pass_fallback = program.light_mode.as_deref().is_some_and(|m| {
            m.eq_ignore_ascii_case("forwardadd") || m.eq_ignore_ascii_case("shadowcaster")
        });
        let candidates = match self.by_program.get(&program_key) {
            Some(c) => c,
            None if disallow_cross_pass_fallback => return None,
            None => self.by_shader_name.get(shader_name)?,
        };
        let best = pick_best_variant(candidates, &resolved_kw, linear, &norm_uav)?;

        if self
            .warned_fallbacks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((program_key, resolved_kw.clone(), linear))
        {
            tracing::warn!(
                "precompiled shader `{shader_name}`: variant (keywords=[{}], linear={linear}) not in bundle; falling back to (keywords=[{}], linear={})",
                resolved_kw.join(" "),
                best.keywords.join(" "),
                best.linear,
            );
        }
        self.backing.load_variant(best.variant_id)
    }

    /// Looks up a precompiled compute kernel variant, falling back to the nearest compatible
    /// keyword subset for `(file, kernel)` when the exact keyword set is absent. Matches both
    /// exact file paths and normalized `Assets/...` / `Packages/...` project-relative paths.
    pub fn lookup_compute(
        &self,
        file: &str,
        kernel: &str,
        keywords: &[String],
    ) -> Option<Arc<compute::CompiledKernel>> {
        let mut norm_kw: Vec<String> = keywords.to_vec();
        norm_kw.sort();
        norm_kw.dedup();
        let norm_file = normalize_compute_file_key(file);
        if let Some(&compute_id) =
            self.compute_exact
                .get(&(norm_file.clone(), kernel.to_string(), norm_kw.clone()))
        {
            return self.backing.load_compute(compute_id);
        }
        let candidates = self
            .compute_by_kernel
            .get(&(norm_file, kernel.to_string()))?;
        let best = candidates
            .iter()
            .max_by_key(|c| keyword_match_score(&c.keywords, &norm_kw))?;
        self.backing.load_compute(best.compute_id)
    }

    /// Returns the workgroup thread-group dimensions `[x, y, z]` of a precompiled compute kernel
    /// directly from the metadata TOC without decompressing its WGSL payload.
    pub fn compute_kernel_threads(
        &self,
        file: &str,
        kernel: &str,
        keywords: &[String],
    ) -> Option<[u32; 3]> {
        let mut norm_kw: Vec<String> = keywords.to_vec();
        norm_kw.sort();
        norm_kw.dedup();
        let norm_file = normalize_compute_file_key(file);
        if let Some(&compute_id) =
            self.compute_exact
                .get(&(norm_file.clone(), kernel.to_string(), norm_kw.clone()))
        {
            return self.compute_workgroup_sizes.get(compute_id).copied();
        }
        let candidates = self
            .compute_by_kernel
            .get(&(norm_file, kernel.to_string()))?;
        let best = candidates
            .iter()
            .max_by_key(|c| keyword_match_score(&c.keywords, &norm_kw))?;
        Some(best.workgroup_size)
    }

    /// Returns all known precompiled keywords for a compute shader file, or `None` if not in bundle.
    pub fn compute_keywords_for_file(&self, file: &str) -> Option<&[String]> {
        let norm = normalize_compute_file_key(file);
        self.compute_files.get(&norm).map(Vec::as_slice)
    }

    /// Returns a `ShaderDeclarations`-compatible JSON object for a precompiled compute shader file.
    pub fn compute_declarations_json(&self, file: &str) -> String {
        let Some(keywords) = self.compute_keywords_for_file(file) else {
            return serde_json::json!({
                "found": false,
                "keywords_known": false,
            })
            .to_string();
        };
        let kw_json: Vec<serde_json::Value> = keywords
            .iter()
            .map(|name| {
                serde_json::json!({
                    "name": name,
                    "local": false,
                    "dynamic": false,
                })
            })
            .collect();
        serde_json::json!({
            "found": true,
            "supported": true,
            "keywords_known": true,
            "keywords": kw_json,
        })
        .to_string()
    }

    /// Collects the sorted, deduplicated non-empty keywords bundled for a single ShaderLab pass,
    /// resolving `UsePass "Shader/Pass"` references up to a bounded depth. Returns `None` for
    /// grab passes or passes with no precompiled variants in this bundle.
    fn pass_bundled_keywords(&self, pass: &shaderlab::PassInfo, depth: u8) -> Option<Vec<String>> {
        if pass.grab.is_some() {
            return None;
        }
        if let Some(prog) = pass.program.as_ref() {
            let raw_light_mode = pass.states.tags.get("LightMode").map(String::as_str);
            let light_mode = if prog.surface {
                raw_light_mode.or(Some("ForwardBase"))
            } else {
                raw_light_mode
            };
            let base = extract_precompiled_key(&prog.code)
                .map(str::to_string)
                .unwrap_or_else(|| program_key(prog.cg, &prog.code));
            let key = qualify_program_key(&base, light_mode);
            let variants = self.by_program.get(&key)?;
            let mut kws = Vec::new();
            for v in variants {
                for kw in &v.keywords {
                    if !kw.is_empty() && !kws.contains(kw) {
                        kws.push(kw.clone());
                    }
                }
            }
            kws.sort();
            return Some(kws);
        }
        if depth < 4
            && let Some(use_pass) = pass.use_pass.as_deref()
            && let Some((target_shader, target_pass)) = use_pass.rsplit_once('/')
            && let Some(target_src) = self.shader_sources_by_name.get(target_shader)
            && let Some(parsed) = shaderlab::ShaderLab::parse(target_src)
        {
            for sub in &parsed.subshaders {
                for target_p in &sub.passes {
                    if target_p.name.eq_ignore_ascii_case(target_pass)
                        && let Some(kws) = self.pass_bundled_keywords(target_p, depth + 1)
                    {
                        return Some(kws);
                    }
                }
            }
        }
        None
    }

    /// Returns a `ShaderDeclarations`-compatible JSON object for a precompiled graphics shader by
    /// parsing its packed stripped ShaderLab (SubShader/Pass tags, names, GrabPass, LOD) and
    /// collecting per-pass and shader-wide keywords present in its precompiled variants.
    pub fn shader_declarations_json(&self, name: &str) -> String {
        let Some(source) = self.shader_sources_by_name.get(name) else {
            return serde_json::json!({
                "found": false,
                "subshaders_known": false,
                "keywords_known": false,
            })
            .to_string();
        };
        let mut keywords: Vec<String> = Vec::new();
        if let Some(variants) = self.by_shader_name.get(name) {
            for v in variants {
                for kw in &v.keywords {
                    if !keywords.contains(kw) {
                        keywords.push(kw.clone());
                    }
                }
            }
            keywords.sort();
        }
        let kw_json: Vec<serde_json::Value> = keywords
            .iter()
            .map(|kw| {
                serde_json::json!({
                    "name": kw,
                    "local": false,
                    "dynamic": false,
                })
            })
            .collect();

        if let Some(parsed) = shaderlab::ShaderLab::parse(source) {
            let subshaders: Vec<serde_json::Value> = parsed
                .subshaders
                .iter()
                .map(|sub| {
                    let mut sub_tags: Vec<serde_json::Value> = sub
                        .tags
                        .iter()
                        .map(|(k, v)| serde_json::json!([k, v]))
                        .collect();
                    sub_tags.sort_by(|a, b| a[0].as_str().cmp(&b[0].as_str()));
                    let passes: Vec<serde_json::Value> = sub
                        .passes
                        .iter()
                        .map(|p| {
                            let mut ptags: Vec<serde_json::Value> = p
                                .own_tags
                                .iter()
                                .map(|(k, v)| serde_json::json!([k, v]))
                                .collect();
                            ptags.sort_by(|a, b| a[0].as_str().cmp(&b[0].as_str()));
                            let pass_name = (!p.name.is_empty()).then_some(p.name.as_str());
                            let (kw_sets, kw_reason, instancing, procedural) = if p.grab.is_some() {
                                (serde_json::Value::Null, "grab", Some(false), Some(false))
                            } else if let Some(pass_kws) = self.pass_bundled_keywords(p, 0) {
                                let has_instancing = pass_kws.iter().any(|k| k == "INSTANCING_ON");
                                let has_procedural =
                                    pass_kws.iter().any(|k| k == "PROCEDURAL_INSTANCING_ON");
                                let sets: Vec<serde_json::Value> = pass_kws
                                    .iter()
                                    .map(|kw| serde_json::json!(["_", kw]))
                                    .collect();
                                (
                                    serde_json::Value::Array(sets),
                                    "",
                                    Some(has_instancing),
                                    Some(has_procedural),
                                )
                            } else {
                                (serde_json::Value::Null, "not precompiled", None, None)
                            };
                            serde_json::json!({
                                "name": pass_name,
                                "tags": ptags,
                                "is_grab_pass": p.grab.is_some(),
                                "keyword_sets": kw_sets,
                                "keyword_sets_reason": kw_reason,
                                "keyword_sets_transient": false,
                                "instancing": instancing,
                                "procedural_instancing": procedural,
                            })
                        })
                        .collect();
                    serde_json::json!({
                        "tags": sub_tags,
                        "lod": sub.lod,
                        "runs": !sub.unsupported,
                        "passes": passes,
                    })
                })
                .collect();
            let sub_count = subshaders.len();
            return serde_json::json!({
                "found": true,
                "supported": sub_count > 0 && parsed.subshaders.iter().any(|s| !s.unsupported),
                "subshaders_known": true,
                "serialized_subshaders_known": true,
                "serialized_subshader_count": sub_count,
                "subshaders": subshaders,
                "keywords_known": !kw_json.is_empty(),
                "keywords": kw_json,
            })
            .to_string();
        }

        serde_json::json!({
            "found": true,
            "supported": true,
            "subshaders_known": false,
            "keywords_known": !kw_json.is_empty(),
            "keywords": kw_json,
        })
        .to_string()
    }
}

/// Normalizes a `.compute` file path (whether absolute on-device, generated under
/// `GeneratedShaders/`, or project-relative) to its canonical lowercase Unity asset tail
/// (`assets/...`, `packages/...`, or `generatedshaders/...`) for bundle lookup.
pub fn normalize_compute_file_key(file: &str) -> String {
    let slash = file.replace('\\', "/");
    let lower = slash.to_ascii_lowercase();
    let trimmed = lower.trim_start_matches("./");
    if trimmed.starts_with("packages/")
        || trimmed.starts_with("generatedshaders/")
        || trimmed.starts_with("assets/")
    {
        return trimmed.to_string();
    }
    // Standalone packs unpack Unity asset trees under `<Data>/assets/<UnityPath>`, producing
    // paths with a lowercase `/assets/` pack dir before `Packages/` or `Assets/`. Strip only that
    // pack prefix so authored project paths like `/proj/Assets/Packages/...` stay under `assets/`.
    if let Some(idx) = ["/assets/Packages/", "/assets/Assets/"]
        .iter()
        .filter_map(|marker| slash.rfind(marker))
        .max()
    {
        return slash[idx + "/assets/".len()..].to_ascii_lowercase();
    }
    // Otherwise pick the outermost matching Unity root (using `rfind` per root so an ancestor
    // directory with the same name as that root does not shadow the project's own root, while
    // `.min()` preserves nested paths like `/proj/Packages/pkg/Assets/...` and
    // `/proj/Assets/Packages/...`).
    if let Some(idx) = ["/generatedshaders/", "/packages/", "/assets/"]
        .iter()
        .filter_map(|marker| lower.rfind(marker))
        .min()
    {
        return lower[idx + 1..].to_string();
    }
    trimmed.trim_start_matches('/').to_string()
}

/// Extracts uncommented `#pragma ...` directives from raw or stripped ShaderLab program code
/// without requiring filesystem include resolution.
fn scan_source_pragmas(source: &str) -> Vec<preprocess::Pragma> {
    let mut out = Vec::new();
    crate::shaderlab::for_each_pragma_line(source, |line| {
        let rest = line
            .strip_prefix('#')
            .map(|r| r.trim_start_matches(crate::is_ws_or_bom))
            .and_then(|r| r.strip_prefix("pragma"))
            .unwrap_or("");
        let words: Vec<String> = rest.split_whitespace().map(str::to_string).collect();
        if !words.is_empty() {
            out.push(preprocess::Pragma { words });
        }
    });
    out
}

/// Parses `#pragma` keyword sets for a precompiled graphics pass, expanding `#pragma surface`
/// into the exact generated pass directives (`multi_compile_fwdbase*`, `multi_compile_fwdadd*`,
/// `multi_compile_fog`, `multi_compile_prepassfinal`, `multi_compile_shadowcaster`) used at
/// host precompilation time.
fn parse_bundle_program_pragmas(program: &Program) -> Pragmas {
    let raw = scan_source_pragmas(&program.source);
    if let Some(surface_pragma) = raw
        .iter()
        .find(|p| p.words.first().is_some_and(|w| w == "surface"))
    {
        let options = if surface_pragma.words.len() >= 3 {
            &surface_pragma.words[3..]
        } else {
            &[]
        };
        let mut combined = keywords::SurfacePragmaFlags::from_options(options)
            .generated_pass_pragmas(program.light_mode.as_deref());
        for p in &raw {
            if p.words.first().is_none_or(|w| w != "surface") {
                combined.push(p.clone());
            }
        }
        Pragmas::read(&combined)
    } else {
        Pragmas::read(&raw)
    }
}

/// Unrequested keywords that fundamentally alter lighting, lightmap sampling, shadows, or fog
/// and must not be preferred over default ForwardBase branch keywords (`DIRECTIONAL`,
/// `LIGHTPROBE_SH`) when falling back to an approximate precompiled variant.
fn is_incompatible_extra_keyword(kw: &str) -> bool {
    matches!(
        kw,
        "LIGHTMAP_ON"
            | "DYNAMICLIGHTMAP_ON"
            | "DIRLIGHTMAP_COMBINED"
            | "LIGHTMAP_SHADOW_MIXING"
            | "SHADOWS_SHADOWMASK"
            | "SHADOWS_SCREEN"
            | "SHADOWS_DEPTH"
            | "SHADOWS_CUBE"
            | "SHADOWS_SOFT"
            | "_MAIN_LIGHT_SHADOWS"
            | "_MAIN_LIGHT_SHADOWS_CASCADE"
            | "_MAIN_LIGHT_SHADOWS_SCREEN"
            | "_ADDITIONAL_LIGHT_SHADOWS"
            | "_SHADOWS_SOFT"
            | "FOG_LINEAR"
            | "FOG_EXP"
            | "FOG_EXP2"
            | "VERTEXLIGHT_ON"
            | "POINT"
            | "POINT_COOKIE"
            | "SPOT"
            | "DIRECTIONAL_COOKIE"
            | "INSTANCING_ON"
            | "PROCEDURAL_INSTANCING_ON"
            | "DOTS_INSTANCING_ON"
            | crate::GPU_INSTANCING_BATCH
            | crate::MESH_INSTANCE_REPLAY
    )
}

/// Additive ForwardBase lighting / spherical-harmonic keywords that must not be silently
/// injected over variants that omit them, while still remaining preferable to incompatible
/// lightmap sampling (`LIGHTMAP_ON`) when every variant of a `multi_compile_fwdbase` pass
/// requires one of those branches.
fn is_additive_lighting_extra_keyword(kw: &str) -> bool {
    matches!(kw, "DIRECTIONAL" | "LIGHTPROBE_SH")
}

/// Instancing mode keywords that alter vertex/instance buffer binding layout and must match
/// between requested draw and chosen precompiled variant whenever a compatible variant exists.
fn is_instancing_mode_keyword(kw: &str) -> bool {
    matches!(
        kw,
        "INSTANCING_ON"
            | "PROCEDURAL_INSTANCING_ON"
            | "DOTS_INSTANCING_ON"
            | crate::GPU_INSTANCING_BATCH
            | crate::MESH_INSTANCE_REPLAY
    )
}

fn keyword_match_score(candidate: &[String], requested: &[String]) -> (i32, i32, i32, i32, i32) {
    let mut matched = 0i32;
    let mut extra = 0i32;
    let mut incompatible_extra = 0i32;
    let mut additive_lighting_extra = 0i32;
    let mut instancing_mismatch = false;
    for k in candidate {
        if requested.binary_search(k).is_ok() {
            matched += 1;
        } else {
            extra += 1;
            if is_instancing_mode_keyword(k) {
                instancing_mismatch = true;
            }
            if is_incompatible_extra_keyword(k) {
                incompatible_extra += 1;
            } else if is_additive_lighting_extra_keyword(k) {
                additive_lighting_extra += 1;
            }
        }
    }
    if !instancing_mismatch {
        for k in requested {
            if is_instancing_mode_keyword(k) && candidate.binary_search(k).is_err() {
                instancing_mismatch = true;
                break;
            }
        }
    }
    let is_subset = i32::from(extra == 0);
    let non_lighting_extra = extra - incompatible_extra - additive_lighting_extra;
    // Prefer:
    // 1. Exact instancing-mode match (never fall back an instanced terrain/GPU-batch draw to a
    //    non-instanced variant when an instanced variant exists, or vice versa).
    // 2. Exact subset of requested keywords (no unrequested extras at all).
    // 3. Fewest semantically incompatible unrequested extras (never select LIGHTMAP_ON /
    //    DIRLIGHTMAP_COMBINED / VERTEXLIGHT_ON / SHADOWS / FOG when not requested).
    // 4. Highest weighted keyword match score, penalizing unrequested additive lighting keywords
    //    (`LIGHTPROBE_SH`, `DIRECTIONAL`: -12 each) more strongly than unrelated material feature
    //    extras (-8 each), while still letting strong multi-keyword matches beat 0-match variants
    //    with many wrong material features, and letting `LIGHTPROBE_SH` beat `LIGHTMAP_ON` when
    //    every variant of a `multi_compile_fwdbase` pass requires one of them.
    // 5. Shortest candidate keyword list.
    (
        i32::from(!instancing_mismatch),
        is_subset,
        -incompatible_extra,
        matched * 4 - non_lighting_extra * 8 - additive_lighting_extra * 12,
        -(candidate.len() as i32),
    )
}

fn pick_best_variant<'a>(
    candidates: &'a [IndexedVariant],
    requested_kw: &[String],
    linear: bool,
    uav_formats: &[(u32, String)],
) -> Option<&'a IndexedVariant> {
    candidates.iter().max_by_key(|c| {
        let uav_match = i32::from(c.uav_formats == uav_formats);
        let linear_match = i32::from(c.linear == linear);
        let kw_score = keyword_match_score(&c.keywords, requested_kw);
        (uav_match, linear_match, kw_score)
    })
}

// -----------------------------------------------------------------------------
// Compact little-endian binary codec for `shaders.ushader` (format v4)
// -----------------------------------------------------------------------------

struct BinWriter {
    buf: Vec<u8>,
}

impl BinWriter {
    fn with_capacity(cap: usize) -> Self {
        Self {
            buf: Vec::with_capacity(cap),
        }
    }

    fn write_u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    fn write_bool(&mut self, v: bool) {
        self.buf.push(u8::from(v));
    }

    fn write_u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn write_i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn write_u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn write_len(&mut self, len: usize) {
        self.write_u32(u32::try_from(len).expect("shader bundle sequence exceeds u32::MAX"));
    }

    fn write_str(&mut self, s: &str) {
        self.write_len(s.len());
        self.buf.extend_from_slice(s.as_bytes());
    }

    fn write_opt_str(&mut self, s: Option<&str>) {
        match s {
            Some(v) => {
                self.write_bool(true);
                self.write_str(v);
            }
            None => self.write_bool(false),
        }
    }

    fn write_opt_u32(&mut self, v: Option<u32>) {
        match v {
            Some(n) => {
                self.write_bool(true);
                self.write_u32(n);
            }
            None => self.write_bool(false),
        }
    }

    fn write_str_slice(&mut self, items: &[String]) {
        self.write_len(items.len());
        for s in items {
            self.write_str(s);
        }
    }

    fn write_scalar(&mut self, s: Scalar) {
        self.write_u8(match s {
            Scalar::Float => 0,
            Scalar::Int => 1,
            Scalar::Uint => 2,
        });
    }

    fn write_texture_dim(&mut self, d: TextureDim) {
        self.write_u8(match d {
            TextureDim::D2 => 0,
            TextureDim::D2Array => 1,
            TextureDim::Cube => 2,
            TextureDim::D3 => 3,
            TextureDim::CubeArray => 4,
        });
    }

    fn write_sample_kind(&mut self, k: SampleKind) {
        self.write_u8(match k {
            SampleKind::Float => 0,
            SampleKind::Sint => 1,
            SampleKind::Uint => 2,
            SampleKind::Depth => 3,
        });
    }

    fn write_uniform(&mut self, u: &Uniform) {
        let Uniform {
            name,
            offset,
            scalar,
            rows,
            columns,
            count,
            stride,
            unread,
        } = u;
        self.write_str(name);
        self.write_u32(*offset);
        self.write_scalar(*scalar);
        self.write_u32(*rows);
        self.write_u32(*columns);
        self.write_u32(*count);
        self.write_u32(*stride);
        self.write_bool(*unread);
    }

    fn write_native_spirv(&mut self, s: &stages::NativeSpirv) {
        let stages::NativeSpirv {
            words,
            entry_point,
            gl_binding_remaps,
        } = s;
        self.write_len(words.len());
        for &w in words {
            self.write_u32(w);
        }
        self.write_str(entry_point);
        self.write_len(gl_binding_remaps.len());
        for &(word_idx, group, binding) in gl_binding_remaps {
            self.write_u64(word_idx as u64);
            self.write_u32(group);
            self.write_u32(binding);
        }
    }

    fn write_opt_native_spirv(&mut self, s: Option<&stages::NativeSpirv>) {
        match s {
            Some(v) => {
                self.write_bool(true);
                self.write_native_spirv(v);
            }
            None => self.write_bool(false),
        }
    }

    fn write_native_stages(&mut self, ns: &stages::NativeStages) {
        let stages::NativeStages {
            vertex,
            hull,
            domain,
            geometry,
            fragment,
            patch_control_points,
            geometry_input,
            gl_sampler_pairs,
        } = ns;
        self.write_native_spirv(vertex);
        self.write_opt_native_spirv(hull.as_ref());
        self.write_opt_native_spirv(domain.as_ref());
        self.write_opt_native_spirv(geometry.as_ref());
        self.write_native_spirv(fragment);
        self.write_u32(*patch_control_points);
        match geometry_input {
            None => self.write_u8(0),
            Some(stages::GeometryInput::Points) => self.write_u8(1),
            Some(stages::GeometryInput::Lines) => self.write_u8(2),
            Some(stages::GeometryInput::Triangles) => self.write_u8(3),
        }
        self.write_len(gl_sampler_pairs.len());
        for &(tg, tb, sg, sb) in gl_sampler_pairs {
            self.write_u32(tg);
            self.write_u32(tb);
            self.write_u32(sg);
            self.write_u32(sb);
        }
    }

    fn write_gles_stage(&mut self, s: &GlesPretranslatedStage, stage_id: u32) {
        self.write_u32(stage_id);
        self.write_u32(u32::from(s.glsl_version));
        self.write_u32(s.writer_flags);
        self.write_bool(s.needs_binding_remap);
        self.write_len(s.name_bindings.len());
        for b in &s.name_bindings {
            self.write_str(&b.name);
            self.write_u8(b.register);
            self.write_u8(b.slot);
        }
        self.write_len(s.sampler_pairs.len());
        for &(tex, sam) in &s.sampler_pairs {
            self.write_u8(tex);
            self.write_u8(sam);
        }
        self.write_len(s.varyings.len());
        for v in &s.varyings {
            self.write_u32(v.location);
            self.write_str(&v.name);
        }
        self.write_u32(s.clip_distance_count);
    }

    fn write_compiled_inner(
        &mut self,
        c: &Compiled,
        stage_ids: Option<(u32, u32, u32)>,
        gles_stage_ids: Option<(u32, u32, u32)>,
    ) {
        let Compiled {
            vertex,
            fragment,
            vertex_entry,
            fragment_entry,
            uniforms,
            instanced_properties,
            mesh_instance_stride,
            mesh_instance_uniform_scaling,
            mesh_instance_max_count,
            uniform_size,
            uniform_bindings,
            textures,
            texture_dims,
            main_texture,
            keywords,
            texture_slots,
            texture_aliases,
            blocks,
            buffers,
            storage_textures,
            extra_vertex_inputs,
            vertex_inputs,
            framebuffer_fetch,
            native_stages,
            native_fragment_outputs,
            native_fragment_output_kinds,
            fragment_without_depth,
            gles_pretranslated,
        } = c;
        if let Some((vs_id, fs_id, _)) = stage_ids {
            self.write_u32(vs_id);
            self.write_u32(fs_id);
        } else {
            self.write_str(vertex);
            self.write_str(fragment);
        }
        self.write_str(vertex_entry);
        self.write_str(fragment_entry);
        self.write_len(uniforms.len());
        for u in uniforms {
            self.write_uniform(u);
        }
        self.write_str_slice(instanced_properties);
        self.write_opt_u32(*mesh_instance_stride);
        self.write_bool(*mesh_instance_uniform_scaling);
        self.write_opt_u32(*mesh_instance_max_count);
        self.write_u32(*uniform_size);
        self.write_len(uniform_bindings.len());
        for UniformBinding { offset, size } in uniform_bindings {
            self.write_u32(*offset);
            self.write_u32(*size);
        }
        self.write_str_slice(textures);
        self.write_len(texture_dims.len());
        for &d in texture_dims {
            self.write_texture_dim(d);
        }
        self.write_bool(*main_texture);
        if stage_ids.is_none() {
            self.write_str_slice(keywords);
        }
        self.write_len(texture_slots.len());
        for TextureSlot {
            sample,
            multisampled,
            comparison,
            inline,
            sampler,
        } in texture_slots
        {
            self.write_sample_kind(*sample);
            self.write_bool(*multisampled);
            self.write_bool(*comparison);
            match inline {
                Some(InlineSampler {
                    filter,
                    wrap,
                    aniso,
                }) => {
                    self.write_bool(true);
                    self.write_i32(*filter);
                    self.write_i32(wrap[0]);
                    self.write_i32(wrap[1]);
                    self.write_i32(wrap[2]);
                    self.write_i32(*aniso);
                }
                None => self.write_bool(false),
            }
            self.write_bool(*sampler);
        }
        self.write_len(texture_aliases.len());
        for &a in texture_aliases {
            self.write_u32(a);
        }
        self.write_len(blocks.len());
        for BlockRange { name, offset, size } in blocks {
            self.write_str(name);
            self.write_u32(*offset);
            self.write_u32(*size);
        }
        self.write_len(buffers.len());
        for BufferSlot {
            name,
            read_only,
            register,
        } in buffers
        {
            self.write_str(name);
            self.write_bool(*read_only);
            self.write_opt_u32(*register);
        }
        self.write_len(storage_textures.len());
        for StorageTextureSlot {
            name,
            dim,
            format,
            write_only,
            register,
        } in storage_textures
        {
            self.write_str(name);
            self.write_texture_dim(*dim);
            self.write_str(format);
            self.write_bool(*write_only);
            self.write_u32(*register);
        }
        self.write_bool(*extra_vertex_inputs);
        self.write_bool(*vertex_inputs);
        self.write_u8(*framebuffer_fetch);
        match native_stages {
            Some(ns) => {
                self.write_bool(true);
                self.write_native_stages(ns);
            }
            None => self.write_bool(false),
        }
        self.write_u8(*native_fragment_outputs);
        self.write_len(native_fragment_output_kinds.len());
        for &(loc, sc) in native_fragment_output_kinds {
            self.write_u32(loc);
            self.write_scalar(sc);
        }
        match fragment_without_depth {
            Some((src, entry)) => {
                self.write_bool(true);
                if let Some((_, _, fs_nd_id)) = stage_ids {
                    self.write_u32(fs_nd_id);
                } else {
                    self.write_str(src);
                }
                self.write_str(entry);
            }
            None => self.write_bool(false),
        }
        if let Some((gvs_id, gfs_id, gfs_nd_id)) = gles_stage_ids {
            match gles_pretranslated {
                Some(gles) => {
                    self.write_bool(true);
                    self.write_gles_stage(&gles.vertex, gvs_id);
                    self.write_gles_stage(&gles.fragment, gfs_id);
                    match &gles.fragment_without_depth {
                        Some(nd) => {
                            self.write_bool(true);
                            self.write_gles_stage(nd, gfs_nd_id);
                        }
                        None => self.write_bool(false),
                    }
                }
                None => self.write_bool(false),
            }
        }
    }

    fn write_compiled_kernel_inner(&mut self, k: &compute::CompiledKernel, wgsl_id: Option<u32>) {
        let compute::CompiledKernel {
            wgsl,
            entry,
            workgroup_size,
            blocks,
            resources,
            keywords,
        } = k;
        if let Some(id) = wgsl_id {
            self.write_u32(id);
        } else {
            self.write_str(wgsl);
        }
        self.write_str(entry);
        self.write_u32(workgroup_size[0]);
        self.write_u32(workgroup_size[1]);
        self.write_u32(workgroup_size[2]);
        self.write_len(blocks.len());
        for compute::UniformBlock {
            name,
            binding,
            size,
            uniforms,
        } in blocks
        {
            self.write_str(name);
            self.write_u32(*binding);
            self.write_u32(*size);
            self.write_len(uniforms.len());
            for u in uniforms {
                self.write_uniform(u);
            }
        }
        self.write_len(resources.len());
        for compute::KernelResource {
            name,
            binding,
            kind,
        } in resources
        {
            self.write_str(name);
            self.write_u32(*binding);
            match kind {
                compute::ResourceKind::Buffer { read_only } => {
                    self.write_u8(0);
                    self.write_bool(*read_only);
                }
                compute::ResourceKind::Texture {
                    dim,
                    sample,
                    multisampled,
                } => {
                    self.write_u8(1);
                    self.write_texture_dim(*dim);
                    self.write_str(sample);
                    self.write_bool(*multisampled);
                }
                compute::ResourceKind::StorageTexture {
                    dim,
                    format,
                    write_only,
                } => {
                    self.write_u8(2);
                    self.write_texture_dim(*dim);
                    self.write_str(format);
                    self.write_bool(*write_only);
                }
                compute::ResourceKind::Sampler {
                    texture,
                    comparison,
                    unfiltered,
                } => {
                    self.write_u8(3);
                    self.write_opt_str(texture.as_deref());
                    self.write_bool(*comparison);
                    self.write_bool(*unfiltered);
                }
            }
        }
        if wgsl_id.is_none() {
            self.write_str_slice(keywords);
        }
    }

    fn write_toc(
        &mut self,
        bundle: &PrecompiledShaderBundle,
        chunks: &[(u64, u32)],
        stage_locs: Option<&[ChunkLocation]>,
        variant_locs: &[ChunkLocation],
        compute_locs: &[ChunkLocation],
    ) {
        let PrecompiledShaderBundle {
            device,
            unity_version,
            shaders,
            variants,
            compute_kernels,
        } = bundle;
        self.write_str(device);
        self.write_str(unity_version);
        self.write_len(shaders.len());
        for PackedShaderEntry {
            name,
            guid,
            virtual_path,
            stripped_shaderlab,
        } in shaders
        {
            self.write_str(name);
            self.write_opt_str(guid.as_deref());
            self.write_str(virtual_path);
            self.write_str(stripped_shaderlab);
        }
        self.write_len(chunks.len());
        for &(offset, len) in chunks {
            self.write_u64(offset);
            self.write_u32(len);
        }
        if let Some(stages) = stage_locs {
            self.write_len(stages.len());
            for loc in stages {
                self.write_u32(loc.chunk_index);
                self.write_u32(loc.offset);
                self.write_u32(loc.len);
            }
        }
        let pooled = stage_locs.is_some();
        self.write_len(variants.len());
        for (
            PrecompiledVariant {
                shader_name,
                program_key,
                keywords,
                linear,
                uav_formats,
                compiled,
            },
            loc,
        ) in variants.iter().zip(variant_locs)
        {
            self.write_str(shader_name);
            self.write_str(program_key);
            self.write_str_slice(keywords);
            self.write_bool(*linear);
            self.write_len(uav_formats.len());
            for (reg, fmt) in uav_formats {
                self.write_u32(*reg);
                self.write_str(fmt);
            }
            self.write_u32(loc.chunk_index);
            self.write_u32(loc.offset);
            self.write_u32(loc.len);
            if pooled {
                let differs = compiled.keywords != *keywords;
                self.write_bool(differs);
                if differs {
                    self.write_str_slice(&compiled.keywords);
                }
            }
        }
        self.write_len(compute_kernels.len());
        for (
            PrecompiledComputeKernel {
                file,
                kernel,
                keywords,
                compiled,
            },
            loc,
        ) in compute_kernels.iter().zip(compute_locs)
        {
            self.write_str(file);
            self.write_str(kernel);
            self.write_str_slice(keywords);
            self.write_u32(compiled.workgroup_size[0]);
            self.write_u32(compiled.workgroup_size[1]);
            self.write_u32(compiled.workgroup_size[2]);
            self.write_u32(loc.chunk_index);
            self.write_u32(loc.offset);
            self.write_u32(loc.len);
            if pooled {
                let differs = compiled.keywords != *keywords;
                self.write_bool(differs);
                if differs {
                    self.write_str_slice(&compiled.keywords);
                }
            }
        }
    }
}

struct BinReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BinReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn read_bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| anyhow::anyhow!("binary shader bundle offset overflow"))?;
        if end > self.data.len() {
            bail!(
                "unexpected EOF in binary shader bundle (needed {n} bytes, {} remaining)",
                self.remaining()
            );
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8> {
        Ok(self.read_bytes(1)?[0])
    }

    fn read_bool(&mut self) -> Result<bool> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => bail!("invalid bool byte {other} in binary shader bundle"),
        }
    }

    fn read_u32(&mut self) -> Result<u32> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_le_bytes(b.try_into().unwrap()))
    }

    fn read_i32(&mut self) -> Result<i32> {
        let b = self.read_bytes(4)?;
        Ok(i32::from_le_bytes(b.try_into().unwrap()))
    }

    fn read_u64(&mut self) -> Result<u64> {
        let b = self.read_bytes(8)?;
        Ok(u64::from_le_bytes(b.try_into().unwrap()))
    }

    fn read_len(&mut self) -> Result<usize> {
        Ok(self.read_u32()? as usize)
    }

    fn read_str(&mut self) -> Result<String> {
        let len = self.read_len()?;
        let bytes = self.read_bytes(len)?;
        let s =
            std::str::from_utf8(bytes).context("invalid UTF-8 string in binary shader bundle")?;
        Ok(s.to_owned())
    }

    fn read_opt_str(&mut self) -> Result<Option<String>> {
        if self.read_bool()? {
            Ok(Some(self.read_str()?))
        } else {
            Ok(None)
        }
    }

    fn read_opt_u32(&mut self) -> Result<Option<u32>> {
        if self.read_bool()? {
            Ok(Some(self.read_u32()?))
        } else {
            Ok(None)
        }
    }

    fn read_vec<T>(&mut self, mut read_item: impl FnMut(&mut Self) -> Result<T>) -> Result<Vec<T>> {
        let len = self.read_len()?;
        let cap = len.min(self.remaining()).min(65_536);
        let mut out = Vec::with_capacity(cap);
        for _ in 0..len {
            out.push(read_item(self)?);
        }
        Ok(out)
    }

    fn read_str_vec(&mut self) -> Result<Vec<String>> {
        self.read_vec(Self::read_str)
    }

    fn read_scalar(&mut self) -> Result<Scalar> {
        match self.read_u8()? {
            0 => Ok(Scalar::Float),
            1 => Ok(Scalar::Int),
            2 => Ok(Scalar::Uint),
            other => bail!("invalid Scalar tag {other}"),
        }
    }

    fn read_texture_dim(&mut self) -> Result<TextureDim> {
        match self.read_u8()? {
            0 => Ok(TextureDim::D2),
            1 => Ok(TextureDim::D2Array),
            2 => Ok(TextureDim::Cube),
            3 => Ok(TextureDim::D3),
            4 => Ok(TextureDim::CubeArray),
            other => bail!("invalid TextureDim tag {other}"),
        }
    }

    fn read_sample_kind(&mut self) -> Result<SampleKind> {
        match self.read_u8()? {
            0 => Ok(SampleKind::Float),
            1 => Ok(SampleKind::Sint),
            2 => Ok(SampleKind::Uint),
            3 => Ok(SampleKind::Depth),
            other => bail!("invalid SampleKind tag {other}"),
        }
    }

    fn read_uniform(&mut self) -> Result<Uniform> {
        Ok(Uniform {
            name: self.read_str()?,
            offset: self.read_u32()?,
            scalar: self.read_scalar()?,
            rows: self.read_u32()?,
            columns: self.read_u32()?,
            count: self.read_u32()?,
            stride: self.read_u32()?,
            unread: self.read_bool()?,
        })
    }

    fn read_native_spirv(&mut self) -> Result<stages::NativeSpirv> {
        let words = self.read_vec(Self::read_u32)?;
        let entry_point = self.read_str()?;
        let gl_binding_remaps = self.read_vec(|r| {
            let idx = usize::try_from(r.read_u64()?)
                .map_err(|_| anyhow::anyhow!("gl_binding_remap index overflow"))?;
            Ok((idx, r.read_u32()?, r.read_u32()?))
        })?;
        Ok(stages::NativeSpirv {
            words,
            entry_point,
            gl_binding_remaps,
        })
    }

    fn read_opt_native_spirv(&mut self) -> Result<Option<stages::NativeSpirv>> {
        if self.read_bool()? {
            Ok(Some(self.read_native_spirv()?))
        } else {
            Ok(None)
        }
    }

    fn read_native_stages(&mut self) -> Result<stages::NativeStages> {
        let vertex = self.read_native_spirv()?;
        let hull = self.read_opt_native_spirv()?;
        let domain = self.read_opt_native_spirv()?;
        let geometry = self.read_opt_native_spirv()?;
        let fragment = self.read_native_spirv()?;
        let patch_control_points = self.read_u32()?;
        let geometry_input = match self.read_u8()? {
            0 => None,
            1 => Some(stages::GeometryInput::Points),
            2 => Some(stages::GeometryInput::Lines),
            3 => Some(stages::GeometryInput::Triangles),
            other => bail!("invalid GeometryInput tag {other}"),
        };
        let gl_sampler_pairs =
            self.read_vec(|r| Ok((r.read_u32()?, r.read_u32()?, r.read_u32()?, r.read_u32()?)))?;
        Ok(stages::NativeStages {
            vertex,
            hull,
            domain,
            geometry,
            fragment,
            patch_control_points,
            geometry_input,
            gl_sampler_pairs,
        })
    }

    fn read_gles_stage(&mut self) -> Result<(GlesPretranslatedStage, u32)> {
        let stage_id = self.read_u32()?;
        let glsl_version = u16::try_from(self.read_u32()?)
            .map_err(|_| anyhow::anyhow!("invalid GLSL ES version in shader bundle"))?;
        let writer_flags = self.read_u32()?;
        let needs_binding_remap = self.read_bool()?;
        let name_bindings = self.read_vec(|r| {
            Ok(GlesBindingRef {
                name: r.read_str()?,
                register: r.read_u8()?,
                slot: r.read_u8()?,
            })
        })?;
        let sampler_pairs = self.read_vec(|r| Ok((r.read_u8()?, r.read_u8()?)))?;
        let varyings = self.read_vec(|r| {
            Ok(GlesVaryingRef {
                location: r.read_u32()?,
                name: r.read_str()?,
            })
        })?;
        let clip_distance_count = self.read_u32()?;
        Ok((
            GlesPretranslatedStage {
                glsl: String::new(),
                glsl_version,
                writer_flags,
                needs_binding_remap,
                name_bindings,
                sampler_pairs,
                varyings,
                clip_distance_count,
            },
            stage_id,
        ))
    }

    fn read_compiled_inner(
        &mut self,
        pooled: bool,
        has_gles: bool,
    ) -> Result<(Compiled, (u32, u32, u32), (u32, u32, u32))> {
        let (vertex, fragment, vs_id, fs_id) = if pooled {
            (
                String::new(),
                String::new(),
                self.read_u32()?,
                self.read_u32()?,
            )
        } else {
            (self.read_str()?, self.read_str()?, 0, 0)
        };
        let vertex_entry = self.read_str()?;
        let fragment_entry = self.read_str()?;
        let uniforms = self.read_vec(Self::read_uniform)?;
        let instanced_properties = self.read_str_vec()?;
        let mesh_instance_stride = self.read_opt_u32()?;
        let mesh_instance_uniform_scaling = self.read_bool()?;
        let mesh_instance_max_count = self.read_opt_u32()?;
        let uniform_size = self.read_u32()?;
        let uniform_bindings = self.read_vec(|r| {
            Ok(UniformBinding {
                offset: r.read_u32()?,
                size: r.read_u32()?,
            })
        })?;
        let textures = self.read_str_vec()?;
        let texture_dims = self.read_vec(Self::read_texture_dim)?;
        let main_texture = self.read_bool()?;
        let keywords = if pooled {
            Vec::new()
        } else {
            self.read_str_vec()?
        };
        let texture_slots = self.read_vec(|r| {
            let sample = r.read_sample_kind()?;
            let multisampled = r.read_bool()?;
            let comparison = r.read_bool()?;
            let inline = if r.read_bool()? {
                Some(InlineSampler {
                    filter: r.read_i32()?,
                    wrap: [r.read_i32()?, r.read_i32()?, r.read_i32()?],
                    aniso: r.read_i32()?,
                })
            } else {
                None
            };
            let sampler = r.read_bool()?;
            Ok(TextureSlot {
                sample,
                multisampled,
                comparison,
                inline,
                sampler,
            })
        })?;
        let texture_aliases = self.read_vec(Self::read_u32)?;
        let blocks = self.read_vec(|r| {
            Ok(BlockRange {
                name: r.read_str()?,
                offset: r.read_u32()?,
                size: r.read_u32()?,
            })
        })?;
        let buffers = self.read_vec(|r| {
            Ok(BufferSlot {
                name: r.read_str()?,
                read_only: r.read_bool()?,
                register: r.read_opt_u32()?,
            })
        })?;
        let storage_textures = self.read_vec(|r| {
            Ok(StorageTextureSlot {
                name: r.read_str()?,
                dim: r.read_texture_dim()?,
                format: r.read_str()?,
                write_only: r.read_bool()?,
                register: r.read_u32()?,
            })
        })?;
        let extra_vertex_inputs = self.read_bool()?;
        let vertex_inputs = self.read_bool()?;
        let framebuffer_fetch = self.read_u8()?;
        let native_stages = if self.read_bool()? {
            Some(self.read_native_stages()?)
        } else {
            None
        };
        let native_fragment_outputs = self.read_u8()?;
        let native_fragment_output_kinds =
            self.read_vec(|r| Ok((r.read_u32()?, r.read_scalar()?)))?;
        let (fragment_without_depth, fs_nd_id) = if self.read_bool()? {
            if pooled {
                let id = self.read_u32()?;
                let entry = self.read_str()?;
                (Some((String::new(), entry)), id)
            } else {
                (Some((self.read_str()?, self.read_str()?)), 0)
            }
        } else {
            (None, 0)
        };
        let (gles_pretranslated, gles_stage_ids) = if has_gles && self.read_bool()? {
            let (vertex, gvs_id) = self.read_gles_stage()?;
            let (fragment, gfs_id) = self.read_gles_stage()?;
            let (fragment_without_depth, gfs_nd_id) = if self.read_bool()? {
                let (nd, id) = self.read_gles_stage()?;
                (Some(nd), id)
            } else {
                (None, 0)
            };
            (
                Some(GlesPretranslatedProgram {
                    vertex,
                    fragment,
                    fragment_without_depth,
                }),
                (gvs_id, gfs_id, gfs_nd_id),
            )
        } else {
            (None, (0, 0, 0))
        };
        Ok((
            Compiled {
                vertex,
                fragment,
                vertex_entry,
                fragment_entry,
                uniforms,
                instanced_properties,
                mesh_instance_stride,
                mesh_instance_uniform_scaling,
                mesh_instance_max_count,
                uniform_size,
                uniform_bindings,
                textures,
                texture_dims,
                main_texture,
                keywords,
                texture_slots,
                texture_aliases,
                blocks,
                buffers,
                storage_textures,
                extra_vertex_inputs,
                vertex_inputs,
                framebuffer_fetch,
                native_stages,
                native_fragment_outputs,
                native_fragment_output_kinds,
                fragment_without_depth,
                gles_pretranslated,
            },
            (vs_id, fs_id, fs_nd_id),
            gles_stage_ids,
        ))
    }

    fn read_compiled_kernel_inner(
        &mut self,
        pooled: bool,
    ) -> Result<(compute::CompiledKernel, u32)> {
        let (wgsl, wgsl_id) = if pooled {
            (String::new(), self.read_u32()?)
        } else {
            (self.read_str()?, 0)
        };
        let entry = self.read_str()?;
        let workgroup_size = [self.read_u32()?, self.read_u32()?, self.read_u32()?];
        let blocks = self.read_vec(|r| {
            Ok(compute::UniformBlock {
                name: r.read_str()?,
                binding: r.read_u32()?,
                size: r.read_u32()?,
                uniforms: r.read_vec(Self::read_uniform)?,
            })
        })?;
        let resources = self.read_vec(|r| {
            let name = r.read_str()?;
            let binding = r.read_u32()?;
            let kind = match r.read_u8()? {
                0 => compute::ResourceKind::Buffer {
                    read_only: r.read_bool()?,
                },
                1 => compute::ResourceKind::Texture {
                    dim: r.read_texture_dim()?,
                    sample: r.read_str()?,
                    multisampled: r.read_bool()?,
                },
                2 => compute::ResourceKind::StorageTexture {
                    dim: r.read_texture_dim()?,
                    format: r.read_str()?,
                    write_only: r.read_bool()?,
                },
                3 => compute::ResourceKind::Sampler {
                    texture: r.read_opt_str()?,
                    comparison: r.read_bool()?,
                    unfiltered: r.read_bool()?,
                },
                other => bail!("invalid ResourceKind tag {other}"),
            };
            Ok(compute::KernelResource {
                name,
                binding,
                kind,
            })
        })?;
        let keywords = if pooled {
            Vec::new()
        } else {
            self.read_str_vec()?
        };
        Ok((
            compute::CompiledKernel {
                wgsl,
                entry,
                workgroup_size,
                blocks,
                resources,
                keywords,
            },
            wgsl_id,
        ))
    }

    fn read_toc(&mut self, pooled: bool) -> Result<BundleToc> {
        let device = self.read_str()?;
        let unity_version = self.read_str()?;
        let shaders = self.read_vec(|r| {
            Ok(PackedShaderEntry {
                name: r.read_str()?,
                guid: r.read_opt_str()?,
                virtual_path: r.read_str()?,
                stripped_shaderlab: r.read_str()?,
            })
        })?;
        let chunks = self.read_vec(|r| Ok((r.read_u64()?, r.read_u32()?)))?;
        let stage_locs = if pooled {
            self.read_vec(|r| {
                Ok(ChunkLocation {
                    chunk_index: r.read_u32()?,
                    offset: r.read_u32()?,
                    len: r.read_u32()?,
                })
            })?
        } else {
            Vec::new()
        };
        let variants = self.read_vec(|r| {
            let shader_name = r.read_str()?;
            let program_key = r.read_str()?;
            let keywords = r.read_str_vec()?;
            let linear = r.read_bool()?;
            let uav_formats = r.read_vec(|r2| Ok((r2.read_u32()?, r2.read_str()?)))?;
            let location = ChunkLocation {
                chunk_index: r.read_u32()?,
                offset: r.read_u32()?,
                len: r.read_u32()?,
            };
            let compiled_keywords = if pooled {
                if r.read_bool()? {
                    r.read_str_vec()?
                } else {
                    keywords.clone()
                }
            } else {
                Vec::new()
            };
            Ok(VariantTocEntry {
                shader_name,
                program_key,
                keywords,
                compiled_keywords,
                linear,
                uav_formats,
                location,
            })
        })?;
        let compute_kernels = self.read_vec(|r| {
            let file = r.read_str()?;
            let kernel = r.read_str()?;
            let keywords = r.read_str_vec()?;
            let workgroup_size = [r.read_u32()?, r.read_u32()?, r.read_u32()?];
            let location = ChunkLocation {
                chunk_index: r.read_u32()?,
                offset: r.read_u32()?,
                len: r.read_u32()?,
            };
            let compiled_keywords = if pooled {
                if r.read_bool()? {
                    r.read_str_vec()?
                } else {
                    keywords.clone()
                }
            } else {
                Vec::new()
            };
            Ok(ComputeTocEntry {
                file,
                kernel,
                keywords,
                compiled_keywords,
                workgroup_size,
                location,
            })
        })?;
        Ok(BundleToc {
            device,
            unity_version,
            shaders,
            chunks,
            stage_locs,
            variants,
            compute_kernels,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_compiled(tag: &str, keywords: &[&str]) -> Compiled {
        Compiled {
            vertex: format!("// vs {tag}"),
            fragment: format!("// fs {tag}"),
            vertex_entry: "vs_main".to_string(),
            fragment_entry: "fs_main".to_string(),
            uniforms: Vec::new(),
            instanced_properties: Vec::new(),
            mesh_instance_stride: Some(0),
            mesh_instance_uniform_scaling: false,
            mesh_instance_max_count: None,
            uniform_size: 0,
            uniform_bindings: Vec::new(),
            textures: Vec::new(),
            texture_dims: Vec::new(),
            main_texture: false,
            keywords: keywords.iter().map(|s| (*s).to_string()).collect(),
            texture_slots: Vec::new(),
            texture_aliases: Vec::new(),
            blocks: Vec::new(),
            buffers: Vec::new(),
            storage_textures: Vec::new(),
            extra_vertex_inputs: false,
            vertex_inputs: true,
            framebuffer_fetch: 0,
            native_stages: None,
            native_fragment_outputs: 0,
            native_fragment_output_kinds: Vec::new(),
            fragment_without_depth: None,
            gles_pretranslated: None,
        }
    }

    #[test]
    fn bundle_round_trip_and_fallback_selection() {
        let src = r#"Shader "Test/Simple" {
            Properties { _Color ("Color", Color) = (1,1,1,1) }
            SubShader {
                Tags { "RenderType"="Opaque" }
                Pass {
                    Tags { "LightMode"="ForwardBase" }
                    CGPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 1; }
                    ENDCG
                }
            }
        }"#;
        let stripped = strip_shaderlab_for_bundle(src);
        let orig = shaderlab::ShaderLab::parse_file(src, std::path::Path::new("Simple.shader"))
            .expect("orig parse");
        let parsed_stripped = shaderlab::ShaderLab::parse_file(
            &stripped,
            std::path::Path::new("precompiled/Simple.shader"),
        )
        .expect("stripped parse");
        assert_eq!(orig.passes.len(), parsed_stripped.passes.len());
        let orig_prog = orig.passes[0].program.as_ref().unwrap();
        let stripped_prog = parsed_stripped.passes[0].program.as_ref().unwrap();
        let raw_key = program_key(orig_prog.cg, &orig_prog.code);
        assert_eq!(
            extract_precompiled_key(&stripped_prog.code),
            Some(raw_key.as_str())
        );
        let expected_key = qualify_program_key(&raw_key, Some("ForwardBase"));

        let bundle = PrecompiledShaderBundle {
            device: "Metal".to_string(),
            unity_version: "6000.0.71f1".to_string(),
            shaders: vec![PackedShaderEntry {
                name: "Test/Simple".to_string(),
                guid: Some("abcd1234".to_string()),
                virtual_path: "precompiled/Simple.shader".to_string(),
                stripped_shaderlab: stripped,
            }],
            variants: vec![
                PrecompiledVariant {
                    shader_name: "Test/Simple".to_string(),
                    program_key: expected_key.clone(),
                    keywords: vec![],
                    linear: true,
                    uav_formats: vec![],
                    compiled: dummy_compiled("base_linear", &[]),
                },
                PrecompiledVariant {
                    shader_name: "Test/Simple".to_string(),
                    program_key: expected_key.clone(),
                    keywords: vec!["_NORMALMAP".to_string()],
                    linear: true,
                    uav_formats: vec![],
                    compiled: dummy_compiled("normal_linear", &["_NORMALMAP"]),
                },
                PrecompiledVariant {
                    shader_name: "Test/Simple".to_string(),
                    program_key: expected_key,
                    keywords: vec!["_EMISSION".to_string(), "_NORMALMAP".to_string()],
                    linear: true,
                    uav_formats: vec![],
                    compiled: dummy_compiled("both_linear", &["_EMISSION", "_NORMALMAP"]),
                },
            ],
            compute_kernels: vec![],
        };

        let bytes = bundle.encode().expect("encode");
        let decoded = PrecompiledShaderBundle::decode(&bytes).expect("decode");
        assert_eq!(bundle, decoded);

        let mut shader_idx =
            decoded.build_shader_index(Some(shaderlab::SelectionRules::Unity6000_0));
        let loaded = shader_idx
            .get("Test/Simple")
            .expect("loaded from in-memory index");
        assert_eq!(loaded.passes.len(), 1);
        let prog = Program {
            file: PathBuf::from("precompiled/Simple.shader"),
            source: loaded.passes[0].program.as_ref().unwrap().code.clone(),
            cg: loaded.passes[0].program.as_ref().unwrap().cg,
            light_mode: Some("ForwardBase".to_string()),
        };

        let index = PrecompiledShaderIndex::from_bundle(decoded);
        // Exact match:
        let hit = index
            .lookup_graphics("Test/Simple", &prog, &["_NORMALMAP".into()], true, &[])
            .unwrap();
        assert_eq!(hit.vertex, "// vs normal_linear");
        // Missing extra keyword falls back to maximal subset (_NORMALMAP), not unrelated (_EMISSION + _NORMALMAP):
        let fallback = index
            .lookup_graphics(
                "Test/Simple",
                &prog,
                &["_NORMALMAP".into(), "_FOG_EXP".into()],
                true,
                &[],
            )
            .unwrap();
        assert_eq!(fallback.vertex, "// vs normal_linear");
        // Missing unrelated keyword falls back to base variant ([]):
        let base_fb = index
            .lookup_graphics("Test/Simple", &prog, &["_UNKNOWN_KW".into()], true, &[])
            .unwrap();
        assert_eq!(base_fb.vertex, "// vs base_linear");
        // Gamma fallback to linear when only linear exists:
        let gamma_fb = index
            .lookup_graphics("Test/Simple", &prog, &[], false, &[])
            .unwrap();
        assert_eq!(gamma_fb.vertex, "// vs base_linear");

        // Control: a ForwardAdd pass sharing identical source text must NEVER fall back to
        // ForwardBase variants (which would blend full directional+ambient lighting additively).
        let add_prog = Program {
            light_mode: Some("ForwardAdd".to_string()),
            ..prog.clone()
        };
        assert_ne!(
            lookup_key_for_program(&prog),
            lookup_key_for_program(&add_prog)
        );
        assert!(
            index
                .lookup_graphics("Test/Simple", &add_prog, &["SPOT".into()], true, &[])
                .is_none(),
            "ForwardAdd pass must not cross-fallback to ForwardBase variants"
        );
    }

    #[test]
    fn strip_content_key_suffix_and_base_name_alias() {
        assert_eq!(
            strip_content_key_suffix("Shader Graphs/Example#0123456789abcdef"),
            Some("Shader Graphs/Example")
        );
        assert_eq!(
            strip_content_key_suffix("Shader Graphs/Example#ABCDEF0123456789"),
            Some("Shader Graphs/Example")
        );
        assert_eq!(
            strip_content_key_suffix("Shader Graphs/Example#short"),
            None
        );
        assert_eq!(
            strip_content_key_suffix("Shader Graphs/Example#0123456789abcdeg"),
            None
        );
        assert_eq!(strip_content_key_suffix("Shader Graphs/Example"), None);
        assert_eq!(strip_content_key_suffix("#0123456789abcdef"), None);

        let src = r#"Shader "Shader Graphs/Example#0123456789abcdef" {
            SubShader {
                Pass {
                    Tags { "LightMode"="UniversalForward" }
                    CGPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 1; }
                    ENDCG
                }
            }
        }"#;
        let stripped = strip_shaderlab_for_bundle(src);
        let parsed = shaderlab::ShaderLab::parse_file(src, std::path::Path::new("Example.shader"))
            .expect("parse");
        let key = program_key(
            parsed.passes[0].program.as_ref().unwrap().cg,
            &parsed.passes[0].program.as_ref().unwrap().code,
        );
        let bundle = PrecompiledShaderBundle {
            device: "Metal".to_string(),
            unity_version: "6000.0.71f1".to_string(),
            shaders: vec![PackedShaderEntry {
                name: "Shader Graphs/Example#0123456789abcdef".to_string(),
                guid: Some("deadbeef".to_string()),
                virtual_path: "precompiled/Example.shader".to_string(),
                stripped_shaderlab: stripped,
            }],
            variants: vec![PrecompiledVariant {
                shader_name: "Shader Graphs/Example#0123456789abcdef".to_string(),
                program_key: key,
                keywords: vec![],
                linear: true,
                uav_formats: vec![],
                compiled: dummy_compiled("aliased_base", &[]),
            }],
            compute_kernels: vec![],
        };

        let names = bundle.shader_names_with_aliases();
        assert!(names.contains(&"Shader Graphs/Example#0123456789abcdef".to_string()));
        assert!(names.contains(&"Shader Graphs/Example".to_string()));

        let mut shader_idx =
            bundle.build_shader_index(Some(shaderlab::SelectionRules::Unity6000_0));
        assert!(shader_idx.get("Shader Graphs/Example").is_some());
        let precompiled = PrecompiledShaderIndex::from_bundle(bundle);
        assert_eq!(
            precompiled.shader_guid("Shader Graphs/Example"),
            Some("deadbeef")
        );
    }

    #[test]
    fn forward_base_fallback_prefers_lightprobe_sh_over_lightmap_on() {
        let src = r#"Shader "Test/ForwardLit" {
            SubShader {
                Pass {
                    Tags { "LightMode"="ForwardBase" }
                    CGPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 1; }
                    ENDCG
                }
            }
        }"#;
        let stripped = strip_shaderlab_for_bundle(src);
        let parsed =
            shaderlab::ShaderLab::parse_file(src, std::path::Path::new("ForwardLit.shader"))
                .expect("parse");
        let key = program_key(
            parsed.passes[0].program.as_ref().unwrap().cg,
            &parsed.passes[0].program.as_ref().unwrap().code,
        );
        // Place LIGHTMAP_ON AFTER LIGHTPROBE_SH (same insertion order as shader_precompile) so
        // any tie-breaker that falls through to the last element would erroneously pick LIGHTMAP_ON.
        let bundle = PrecompiledShaderBundle {
            device: "Vulkan".to_string(),
            unity_version: "6000.0.71f1".to_string(),
            shaders: vec![PackedShaderEntry {
                name: "Test/ForwardLit".to_string(),
                guid: None,
                virtual_path: "precompiled/ForwardLit.shader".to_string(),
                stripped_shaderlab: stripped,
            }],
            variants: vec![
                PrecompiledVariant {
                    shader_name: "Test/ForwardLit".to_string(),
                    program_key: key.clone(),
                    keywords: vec!["DIRECTIONAL".into(), "LIGHTPROBE_SH".into()],
                    linear: false,
                    uav_formats: vec![],
                    compiled: dummy_compiled("sh", &["DIRECTIONAL", "LIGHTPROBE_SH"]),
                },
                PrecompiledVariant {
                    shader_name: "Test/ForwardLit".to_string(),
                    program_key: key.clone(),
                    keywords: vec!["DIRECTIONAL".into(), "LIGHTMAP_ON".into()],
                    linear: false,
                    uav_formats: vec![],
                    compiled: dummy_compiled("lightmap", &["DIRECTIONAL", "LIGHTMAP_ON"]),
                },
                PrecompiledVariant {
                    shader_name: "Test/ForwardLit".to_string(),
                    program_key: key.clone(),
                    keywords: vec![
                        "DIRECTIONAL".into(),
                        "LIGHTPROBE_SH".into(),
                        "SHADOWS_SCREEN".into(),
                    ],
                    linear: false,
                    uav_formats: vec![],
                    compiled: dummy_compiled(
                        "sh_shadows",
                        &["DIRECTIONAL", "LIGHTPROBE_SH", "SHADOWS_SCREEN"],
                    ),
                },
                PrecompiledVariant {
                    shader_name: "Test/ForwardLit".to_string(),
                    program_key: key,
                    keywords: vec![
                        "DIRECTIONAL".into(),
                        "LIGHTMAP_ON".into(),
                        "SHADOWS_SCREEN".into(),
                    ],
                    linear: false,
                    uav_formats: vec![],
                    compiled: dummy_compiled(
                        "lightmap_shadows",
                        &["DIRECTIONAL", "LIGHTMAP_ON", "SHADOWS_SCREEN"],
                    ),
                },
            ],
            compute_kernels: vec![],
        };
        let mut shader_idx =
            bundle.build_shader_index(Some(shaderlab::SelectionRules::Unity6000_0));
        let loaded = shader_idx.get("Test/ForwardLit").expect("loaded");
        let prog = Program {
            file: PathBuf::from("precompiled/ForwardLit.shader"),
            source: loaded.passes[0].program.as_ref().unwrap().code.clone(),
            cg: loaded.passes[0].program.as_ref().unwrap().cg,
            light_mode: Some("ForwardBase".to_string()),
        };
        let index = PrecompiledShaderIndex::from_bundle(bundle);

        // Unshadowed non-lightmapped draw: must select LIGHTPROBE_SH, never LIGHTMAP_ON.
        let empty = index
            .lookup_graphics("Test/ForwardLit", &prog, &[], false, &[])
            .unwrap();
        assert_eq!(empty.vertex, "// vs sh");

        let dir_only = index
            .lookup_graphics(
                "Test/ForwardLit",
                &prog,
                &["DIRECTIONAL".into()],
                false,
                &[],
            )
            .unwrap();
        assert_eq!(dir_only.vertex, "// vs sh");

        // Shadowed non-lightmapped draw: must select LIGHTPROBE_SH + SHADOWS_SCREEN.
        let shadowed = index
            .lookup_graphics(
                "Test/ForwardLit",
                &prog,
                &["DIRECTIONAL".into(), "SHADOWS_SCREEN".into()],
                false,
                &[],
            )
            .unwrap();
        assert_eq!(shadowed.vertex, "// vs sh_shadows");

        // Control: explicitly requesting LIGHTMAP_ON still selects the lightmapped variant.
        let lm = index
            .lookup_graphics(
                "Test/ForwardLit",
                &prog,
                &["DIRECTIONAL".into(), "LIGHTMAP_ON".into()],
                false,
                &[],
            )
            .unwrap();
        assert_eq!(lm.vertex, "// vs lightmap");
    }

    #[test]
    fn bundle_lookup_applies_pragma_keyword_selection_for_fwdbase_and_surface_shaders() {
        // 1. Surface shader with ForwardBase options + custom shader_feature: runtime requests
        //    `[FOG_LINEAR, SHADOWS_SCREEN]` or `[]` without spelling mandatory `DIRECTIONAL` /
        //    `LIGHTPROBE_SH`. Lookup must resolve exact bundled variants with zero fallback
        //    warnings, and on a genuine miss must keep `LIGHTPROBE_SH` instead of dropping it
        //    for an unrequested material-feature variant.
        let surface_src = r#"Shader "Test/SurfaceColormask" {
            Properties { _MainTex ("Base", 2D) = "white" {} }
            SubShader {
                Tags { "RenderType"="Opaque" }
                CGPROGRAM
                #pragma surface surf BlinnPhong nodynlightmap nodirlightmap nolightmap noforwardadd
                #pragma shader_feature _COLORMASK
                struct Input { float2 uv_MainTex; };
                void surf(Input IN, inout SurfaceOutput o) { o.Albedo = 1; }
                ENDCG
            }
        }"#;
        let surface_stripped = strip_shaderlab_for_bundle(surface_src);
        let surface_parsed = shaderlab::ShaderLab::parse(&surface_stripped).expect("parse surface");
        let surface_prog_raw = surface_parsed.subshaders[0].passes[0]
            .program
            .as_ref()
            .expect("surface program");
        let surface_key = qualify_program_key(
            extract_precompiled_key(&surface_prog_raw.code).expect("surface key"),
            Some("ForwardBase"),
        );

        // 2. Surface shader with ForwardAdd pass (no `noforwardadd`): mandatory `POINT` must
        //    be resolved from generated `multi_compile_fwdadd`.
        let surf_add_src = r#"Shader "Test/SurfaceWithAdd" {
            SubShader {
                CGPROGRAM
                #pragma surface surf Lambert
                struct Input { float2 uv_MainTex; };
                void surf(Input IN, inout SurfaceOutput o) { o.Albedo = 1; }
                ENDCG
            }
        }"#;
        let surf_add_stripped = strip_shaderlab_for_bundle(surf_add_src);
        let surf_add_parsed =
            shaderlab::ShaderLab::parse(&surf_add_stripped).expect("parse surf add");
        let surf_add_pass = surf_add_parsed.subshaders[0]
            .passes
            .iter()
            .find(|p| p.states.tags.get("LightMode").map(String::as_str) == Some("ForwardAdd"))
            .expect("ForwardAdd pass");
        let surf_add_key = qualify_program_key(
            extract_precompiled_key(&surf_add_pass.program.as_ref().unwrap().code)
                .expect("surf add key"),
            Some("ForwardAdd"),
        );

        // 3. Explicit `#pragma multi_compile_fwdbase` pass.
        let fwdbase_src = r#"Shader "Test/ExplicitFwdBase" {
            SubShader {
                Pass {
                    Tags { "LightMode"="ForwardBase" }
                    CGPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma multi_compile_fwdbase
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 1; }
                    ENDCG
                }
            }
        }"#;
        let fwdbase_stripped = strip_shaderlab_for_bundle(fwdbase_src);
        let fwdbase_parsed = shaderlab::ShaderLab::parse(&fwdbase_stripped).expect("parse fwdbase");
        let fwdbase_key = qualify_program_key(
            extract_precompiled_key(
                &fwdbase_parsed.subshaders[0].passes[0]
                    .program
                    .as_ref()
                    .unwrap()
                    .code,
            )
            .expect("fwdbase key"),
            Some("ForwardBase"),
        );

        // 4. Control: optional `#pragma multi_compile _ LIGHTPROBE_SH` must NOT inject LIGHTPROBE_SH.
        let optional_src = r#"Shader "Test/OptionalSH" {
            SubShader {
                Pass {
                    Tags { "LightMode"="ForwardBase" }
                    CGPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma multi_compile _ LIGHTPROBE_SH
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 1; }
                    ENDCG
                }
            }
        }"#;
        let optional_stripped = strip_shaderlab_for_bundle(optional_src);
        let optional_parsed =
            shaderlab::ShaderLab::parse(&optional_stripped).expect("parse optional");
        let optional_key = qualify_program_key(
            extract_precompiled_key(
                &optional_parsed.subshaders[0].passes[0]
                    .program
                    .as_ref()
                    .unwrap()
                    .code,
            )
            .expect("optional key"),
            Some("ForwardBase"),
        );

        let bundle = PrecompiledShaderBundle {
            device: "Vulkan".into(),
            unity_version: "6000.0.71f1".into(),
            shaders: vec![
                PackedShaderEntry {
                    name: "Test/SurfaceColormask".into(),
                    guid: None,
                    virtual_path: "precompiled/SurfaceColormask.shader".into(),
                    stripped_shaderlab: surface_stripped,
                },
                PackedShaderEntry {
                    name: "Test/SurfaceWithAdd".into(),
                    guid: None,
                    virtual_path: "precompiled/SurfaceWithAdd.shader".into(),
                    stripped_shaderlab: surf_add_stripped,
                },
                PackedShaderEntry {
                    name: "Test/ExplicitFwdBase".into(),
                    guid: None,
                    virtual_path: "precompiled/ExplicitFwdBase.shader".into(),
                    stripped_shaderlab: fwdbase_stripped,
                },
                PackedShaderEntry {
                    name: "Test/OptionalSH".into(),
                    guid: None,
                    virtual_path: "precompiled/OptionalSH.shader".into(),
                    stripped_shaderlab: optional_stripped,
                },
            ],
            variants: vec![
                // SurfaceColormask: put a distractor without LIGHTPROBE_SH alongside real SH variants.
                PrecompiledVariant {
                    shader_name: "Test/SurfaceColormask".into(),
                    program_key: surface_key.clone(),
                    keywords: vec!["DIRECTIONAL".into(), "_COLORMASK".into()],
                    linear: false,
                    uav_formats: vec![],
                    compiled: dummy_compiled("bad_no_sh", &["DIRECTIONAL", "_COLORMASK"]),
                },
                PrecompiledVariant {
                    shader_name: "Test/SurfaceColormask".into(),
                    program_key: surface_key.clone(),
                    keywords: vec!["DIRECTIONAL".into(), "LIGHTPROBE_SH".into()],
                    linear: false,
                    uav_formats: vec![],
                    compiled: dummy_compiled("surf_sh_base", &["DIRECTIONAL", "LIGHTPROBE_SH"]),
                },
                PrecompiledVariant {
                    shader_name: "Test/SurfaceColormask".into(),
                    program_key: surface_key,
                    keywords: vec![
                        "DIRECTIONAL".into(),
                        "FOG_LINEAR".into(),
                        "LIGHTPROBE_SH".into(),
                        "SHADOWS_SCREEN".into(),
                    ],
                    linear: false,
                    uav_formats: vec![],
                    compiled: dummy_compiled(
                        "surf_sh_fog_shadows",
                        &[
                            "DIRECTIONAL",
                            "FOG_LINEAR",
                            "LIGHTPROBE_SH",
                            "SHADOWS_SCREEN",
                        ],
                    ),
                },
                PrecompiledVariant {
                    shader_name: "Test/SurfaceWithAdd".into(),
                    program_key: surf_add_key,
                    keywords: vec!["POINT".into()],
                    linear: false,
                    uav_formats: vec![],
                    compiled: dummy_compiled("surf_add_point", &["POINT"]),
                },
                PrecompiledVariant {
                    shader_name: "Test/ExplicitFwdBase".into(),
                    program_key: fwdbase_key.clone(),
                    keywords: vec!["DIRECTIONAL".into(), "LIGHTPROBE_SH".into()],
                    linear: false,
                    uav_formats: vec![],
                    compiled: dummy_compiled("fwd_sh", &["DIRECTIONAL", "LIGHTPROBE_SH"]),
                },
                PrecompiledVariant {
                    shader_name: "Test/ExplicitFwdBase".into(),
                    program_key: fwdbase_key,
                    keywords: vec!["DIRECTIONAL".into(), "LIGHTMAP_ON".into()],
                    linear: false,
                    uav_formats: vec![],
                    compiled: dummy_compiled("fwd_lm", &["DIRECTIONAL", "LIGHTMAP_ON"]),
                },
                PrecompiledVariant {
                    shader_name: "Test/OptionalSH".into(),
                    program_key: optional_key.clone(),
                    keywords: vec![],
                    linear: false,
                    uav_formats: vec![],
                    compiled: dummy_compiled("opt_plain", &[]),
                },
                PrecompiledVariant {
                    shader_name: "Test/OptionalSH".into(),
                    program_key: optional_key,
                    keywords: vec!["LIGHTPROBE_SH".into()],
                    linear: false,
                    uav_formats: vec![],
                    compiled: dummy_compiled("opt_sh", &["LIGHTPROBE_SH"]),
                },
            ],
            compute_kernels: vec![],
        };

        let index = PrecompiledShaderIndex::from_bundle(bundle);

        let surface_prog = Program {
            file: PathBuf::from("precompiled/SurfaceColormask.shader"),
            source: surface_prog_raw.code.clone(),
            cg: surface_prog_raw.cg,
            light_mode: Some("ForwardBase".into()),
        };
        let surf_fog = index
            .lookup_graphics(
                "Test/SurfaceColormask",
                &surface_prog,
                &["FOG_LINEAR".into(), "SHADOWS_SCREEN".into()],
                false,
                &[],
            )
            .unwrap();
        assert_eq!(surf_fog.vertex, "// vs surf_sh_fog_shadows");

        // Must hit exact LIGHTPROBE_SH base variant (not `bad_no_sh`!) with zero fallback warnings.
        let surf_base = index
            .lookup_graphics("Test/SurfaceColormask", &surface_prog, &[], false, &[])
            .unwrap();
        assert_eq!(surf_base.vertex, "// vs surf_sh_base");

        // ForwardAdd surface pass resolves mandatory POINT with zero fallback warnings.
        let surf_add_prog = Program {
            file: PathBuf::from("precompiled/SurfaceWithAdd.shader"),
            source: surf_add_pass.program.as_ref().unwrap().code.clone(),
            cg: true,
            light_mode: Some("ForwardAdd".into()),
        };
        let surf_add = index
            .lookup_graphics("Test/SurfaceWithAdd", &surf_add_prog, &[], false, &[])
            .unwrap();
        assert_eq!(surf_add.vertex, "// vs surf_add_point");

        // Explicit multi_compile_fwdbase: [] -> LIGHTPROBE_SH, [LIGHTMAP_ON] -> LIGHTMAP_ON.
        let fwdbase_prog = Program {
            file: PathBuf::from("precompiled/ExplicitFwdBase.shader"),
            source: fwdbase_parsed.subshaders[0].passes[0]
                .program
                .as_ref()
                .unwrap()
                .code
                .clone(),
            cg: true,
            light_mode: Some("ForwardBase".into()),
        };
        assert_eq!(
            index
                .lookup_graphics("Test/ExplicitFwdBase", &fwdbase_prog, &[], false, &[])
                .unwrap()
                .vertex,
            "// vs fwd_sh"
        );
        assert_eq!(
            index
                .lookup_graphics(
                    "Test/ExplicitFwdBase",
                    &fwdbase_prog,
                    &["LIGHTMAP_ON".into()],
                    false,
                    &[],
                )
                .unwrap()
                .vertex,
            "// vs fwd_lm"
        );

        // Control: optional `#pragma multi_compile _ LIGHTPROBE_SH` stays on `opt_plain` for `[]`.
        let optional_prog = Program {
            file: PathBuf::from("precompiled/OptionalSH.shader"),
            source: optional_parsed.subshaders[0].passes[0]
                .program
                .as_ref()
                .unwrap()
                .code
                .clone(),
            cg: true,
            light_mode: Some("ForwardBase".into()),
        };
        assert_eq!(
            index
                .lookup_graphics("Test/OptionalSH", &optional_prog, &[], false, &[])
                .unwrap()
                .vertex,
            "// vs opt_plain"
        );

        // All six lookups above must be exact pragma-resolved hits (zero fallback warnings).
        assert!(
            index
                .warned_fallbacks
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty(),
            "pragma-resolved lookups must hit exact variants without fallback warnings"
        );

        // Genuine bundle miss control: requesting an unbundled optional keyword (`FOG_EXP2`) on
        // the surface shader must still select the LIGHTPROBE_SH base variant over `bad_no_sh`.
        let surf_miss = index
            .lookup_graphics(
                "Test/SurfaceColormask",
                &surface_prog,
                &["FOG_EXP2".into()],
                false,
                &[],
            )
            .unwrap();
        assert_eq!(surf_miss.vertex, "// vs surf_sh_base");
        assert_eq!(
            index
                .warned_fallbacks
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .len(),
            1,
            "genuine unbundled variant miss should record one fallback warning"
        );
    }

    #[test]
    fn binary_v3_round_trips_all_graphics_native_and_compute_fields() {
        let mut rich = dummy_compiled("rich", &["_NORMALMAP", "INSTANCING_ON"]);
        rich.uniforms = vec![
            Uniform {
                name: "_Color".into(),
                offset: 0,
                scalar: Scalar::Float,
                rows: 4,
                columns: 1,
                count: 1,
                stride: 16,
                unread: false,
            },
            Uniform {
                name: "_Count".into(),
                offset: 16,
                scalar: Scalar::Uint,
                rows: 1,
                columns: 1,
                count: 4,
                stride: 4,
                unread: true,
            },
            Uniform {
                name: "_Mode".into(),
                offset: 32,
                scalar: Scalar::Int,
                rows: 1,
                columns: 1,
                count: 1,
                stride: 4,
                unread: false,
            },
        ];
        rich.instanced_properties = vec!["_Color".into()];
        rich.mesh_instance_stride = Some(64);
        rich.mesh_instance_uniform_scaling = true;
        rich.mesh_instance_max_count = Some(512);
        rich.uniform_size = 64;
        rich.uniform_bindings = vec![UniformBinding {
            offset: 0,
            size: 64,
        }];
        rich.textures = vec!["_MainTex".into(), "_ShadowMap".into(), "_Cube".into()];
        rich.texture_dims = vec![TextureDim::D2, TextureDim::D2Array, TextureDim::CubeArray];
        rich.main_texture = true;
        rich.texture_slots = vec![
            TextureSlot {
                sample: SampleKind::Float,
                multisampled: false,
                comparison: false,
                inline: Some(InlineSampler {
                    filter: 2,
                    wrap: [1, 2, 3],
                    aniso: 8,
                }),
                sampler: true,
            },
            TextureSlot {
                sample: SampleKind::Depth,
                multisampled: true,
                comparison: true,
                inline: None,
                sampler: true,
            },
            TextureSlot {
                sample: SampleKind::Uint,
                multisampled: false,
                comparison: false,
                inline: None,
                sampler: false,
            },
        ];
        rich.texture_aliases = vec![0, 2];
        rich.blocks = vec![BlockRange {
            name: "UnityPerMaterial".into(),
            offset: 0,
            size: 64,
        }];
        rich.buffers = vec![
            BufferSlot {
                name: "_Instances".into(),
                read_only: true,
                register: None,
            },
            BufferSlot {
                name: "_OutBuf".into(),
                read_only: false,
                register: Some(1),
            },
        ];
        rich.storage_textures = vec![StorageTextureSlot {
            name: "_RWImg".into(),
            dim: TextureDim::D3,
            format: "Rgba16Float".into(),
            write_only: true,
            register: 2,
        }];
        rich.extra_vertex_inputs = true;
        rich.vertex_inputs = false;
        rich.framebuffer_fetch = 0b101;
        rich.native_stages = Some(stages::NativeStages {
            vertex: stages::NativeSpirv {
                words: vec![0x0723_0203, 1, 2],
                entry_point: "vs".into(),
                gl_binding_remaps: vec![(1, 0, 2)],
            },
            hull: Some(stages::NativeSpirv {
                words: vec![42],
                entry_point: "hs".into(),
                gl_binding_remaps: vec![],
            }),
            domain: Some(stages::NativeSpirv {
                words: vec![43, 44],
                entry_point: "ds".into(),
                gl_binding_remaps: vec![],
            }),
            geometry: Some(stages::NativeSpirv {
                words: vec![45],
                entry_point: "gs".into(),
                gl_binding_remaps: vec![],
            }),
            fragment: stages::NativeSpirv {
                words: vec![99],
                entry_point: "fs".into(),
                gl_binding_remaps: vec![(0, 1, 3)],
            },
            patch_control_points: 3,
            geometry_input: Some(stages::GeometryInput::Triangles),
            gl_sampler_pairs: vec![(1, 0, 1, 1)],
        });
        rich.native_fragment_outputs = 0b11;
        rich.native_fragment_output_kinds = vec![(0, Scalar::Float), (1, Scalar::Int)];
        rich.fragment_without_depth = Some(("// fs_no_depth".into(), "fs_main_no_depth".into()));

        let bundle = PrecompiledShaderBundle {
            device: "Vulkan".into(),
            unity_version: "6000.0.71f1".into(),
            shaders: vec![PackedShaderEntry {
                name: "Test/Rich".into(),
                guid: Some("0123456789abcdef".into()),
                virtual_path: "precompiled/Rich.shader".into(),
                stripped_shaderlab: "Shader \"Test/Rich\" {}".into(),
            }],
            variants: vec![PrecompiledVariant {
                shader_name: "Test/Rich".into(),
                program_key: "deadbeef:forwardbase".into(),
                keywords: vec!["_NORMALMAP".into(), "INSTANCING_ON".into()],
                linear: false,
                uav_formats: vec![(2, "Rgba16Float".into())],
                compiled: rich,
            }],
            compute_kernels: vec![PrecompiledComputeKernel {
                file: "Assets/Shaders/Sim.compute".into(),
                kernel: "CSMain".into(),
                keywords: vec!["USE_FAST".into()],
                compiled: compute::CompiledKernel {
                    wgsl: "@compute @workgroup_size(8, 8, 1) fn cs_main() {}".into(),
                    entry: "cs_main".into(),
                    workgroup_size: [8, 8, 1],
                    blocks: vec![compute::UniformBlock {
                        name: "$Globals".into(),
                        binding: 0,
                        size: 16,
                        uniforms: vec![Uniform {
                            name: "_Dt".into(),
                            offset: 0,
                            scalar: Scalar::Float,
                            rows: 1,
                            columns: 1,
                            count: 1,
                            stride: 4,
                            unread: false,
                        }],
                    }],
                    resources: vec![
                        compute::KernelResource {
                            name: "_Buf".into(),
                            binding: 1,
                            kind: compute::ResourceKind::Buffer { read_only: false },
                        },
                        compute::KernelResource {
                            name: "_Tex".into(),
                            binding: 2,
                            kind: compute::ResourceKind::Texture {
                                dim: TextureDim::Cube,
                                sample: "sint".into(),
                                multisampled: false,
                            },
                        },
                        compute::KernelResource {
                            name: "_Out".into(),
                            binding: 3,
                            kind: compute::ResourceKind::StorageTexture {
                                dim: TextureDim::D2,
                                format: "Rgba8Unorm".into(),
                                write_only: false,
                            },
                        },
                        compute::KernelResource {
                            name: "sampler_Tex".into(),
                            binding: 4,
                            kind: compute::ResourceKind::Sampler {
                                texture: Some("_Tex".into()),
                                comparison: false,
                                unfiltered: true,
                            },
                        },
                    ],
                    keywords: vec!["USE_FAST".into()],
                },
            }],
        };

        let encoded = bundle.encode().expect("encode v3");
        assert_eq!(&encoded[..8], BUNDLE_MAGIC);
        assert_eq!(
            u32::from_le_bytes(encoded[8..12].try_into().unwrap()),
            BUNDLE_FORMAT_VERSION
        );
        let decoded = PrecompiledShaderBundle::decode(&encoded).expect("decode v3");
        assert_eq!(bundle, decoded);

        // Old format version must be rejected cleanly.
        let mut stale = encoded.clone();
        stale[8..12].copy_from_slice(&2u32.to_le_bytes());
        assert!(PrecompiledShaderBundle::decode(&stale).is_err());

        // Truncated payload must be rejected cleanly.
        assert!(PrecompiledShaderBundle::decode(&encoded[..encoded.len() - 4]).is_err());

        // Lazy file-backed index keeps 0 compiled variants resident in RAM and decodes on demand.
        let tmp_dir =
            std::env::temp_dir().join(format!("unbound-shader-v4-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp_dir);
        let bundle_path = tmp_dir.join("shaders.ushader");
        std::fs::write(&bundle_path, &encoded).expect("write v4 bundle");
        let (lazy_index, mut shader_idx) =
            PrecompiledShaderIndex::open_file(&bundle_path, None).expect("open_file v4");
        assert_eq!(lazy_index.resident_variant_count(), 0);
        assert_eq!(lazy_index.variant_count(), 2); // explicit UAV format + empty-UAV alias
        assert_eq!(lazy_index.compute_kernel_count(), 1);
        assert!(shader_idx.get("Test/Rich").is_some());

        let prog = Program {
            cg: false,
            source: "// __UNBOUND_PRECOMPILED__:pk_rich\n".into(),
            file: PathBuf::from("precompiled/Rich.shader"),
            light_mode: None,
        };
        let loaded = lazy_index
            .lookup_graphics(
                "Test/Rich",
                &prog,
                &["KW_A".to_string()],
                true,
                &[(1, "Rgba16Float".to_string())],
            )
            .expect("lazy graphics variant");
        assert_eq!(*loaded, bundle.variants[0].compiled);
        assert_eq!(
            lazy_index.compute_kernel_threads(
                "Assets/Shaders/Sim.compute",
                "CSMain",
                &["USE_FAST".to_string()],
            ),
            Some([8, 8, 1])
        );
        let loaded_compute = lazy_index
            .lookup_compute(
                "Assets/Shaders/Sim.compute",
                "CSMain",
                &["USE_FAST".to_string()],
            )
            .expect("lazy compute kernel");
        assert_eq!(*loaded_compute, bundle.compute_kernels[0].compiled);
        // Lazy index never retains decoded variants in RAM after lookup.
        assert_eq!(lazy_index.resident_variant_count(), 0);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn lazy_v4_multi_chunk_round_trip_deduplicates_live_variants_and_reloads_after_drop() {
        // Build 6 variants (~96 KiB each = ~576 KiB total) so v4 spans multiple ~256 KiB chunks
        // and exercises cross-variant LZ4 compression as well as chunk-indexed lazy loading.
        let shared_body =
            "fn helper(x: vec4<f32>) -> vec4<f32> { return x * 0.5 + vec4<f32>(0.25); }\n"
                .repeat(1200);
        let mut variants = Vec::new();
        for i in 0..6 {
            let mut c = dummy_compiled(&format!("var_{i}"), &[&format!("KW_{i}")]);
            c.vertex = format!("// variant {i}\n{shared_body}");
            c.fragment = format!("// frag {i}\n{shared_body}");
            variants.push(PrecompiledVariant {
                shader_name: "Test/Chunked".into(),
                program_key: "pk_chunked".into(),
                keywords: vec![format!("KW_{i}")],
                linear: i % 2 == 0,
                uav_formats: Vec::new(),
                compiled: c,
            });
        }
        let bundle = PrecompiledShaderBundle {
            device: "test-gpu".into(),
            unity_version: "6000.0.71f1".into(),
            shaders: vec![PackedShaderEntry {
                name: "Test/Chunked".into(),
                guid: None,
                virtual_path: "precompiled/Chunked.shader".into(),
                stripped_shaderlab: "Shader \"Test/Chunked\" { SubShader { Pass {} } }".into(),
            }],
            variants,
            compute_kernels: Vec::new(),
        };

        let encoded = bundle.encode().expect("encode multi-chunk v4");
        // Verify chunked LZ4 compresses repetitive WGSL far below raw payload size.
        assert!(
            encoded.len() < 32 * 1024,
            "expected multi-variant LZ4 chunking to compress ~1 MiB WGSL below 32 KiB, got {} bytes",
            encoded.len()
        );
        let decoded = PrecompiledShaderBundle::decode(&encoded).expect("decode multi-chunk v4");
        assert_eq!(bundle, decoded);

        let tmp_dir = std::env::temp_dir().join(format!(
            "unbound-shader-v4-multichunk-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&tmp_dir);
        let bundle_path = tmp_dir.join("shaders.ushader");
        std::fs::write(&bundle_path, &encoded).expect("write multi-chunk v4");

        let (lazy_index, _) =
            PrecompiledShaderIndex::open_file(&bundle_path, None).expect("open_file multi-chunk");
        assert_eq!(lazy_index.resident_variant_count(), 0);
        if let VariantBacking::File { chunks, .. } = &lazy_index.backing {
            assert!(
                chunks.len() >= 3,
                "expected >= 3 payload chunks for ~1 MiB of variants, got {}",
                chunks.len()
            );
        } else {
            panic!("expected file-backed lazy index");
        }

        let prog = Program {
            cg: false,
            source: "// __UNBOUND_PRECOMPILED__:pk_chunked\n".into(),
            file: PathBuf::from("precompiled/Chunked.shader"),
            light_mode: None,
        };
        // Lookup variants from first, middle, and last chunks.
        let v0 = lazy_index
            .lookup_graphics("Test/Chunked", &prog, &["KW_0".into()], true, &[])
            .expect("variant 0");
        let v0_again = lazy_index
            .lookup_graphics("Test/Chunked", &prog, &["KW_0".into()], true, &[])
            .expect("variant 0 again");
        assert!(
            Arc::ptr_eq(&v0, &v0_again),
            "live weak cache should return the exact same Arc without re-allocating"
        );
        let v5 = lazy_index
            .lookup_graphics("Test/Chunked", &prog, &["KW_5".into()], false, &[])
            .expect("variant 5");
        assert_eq!(*v0, bundle.variants[0].compiled);
        assert_eq!(*v5, bundle.variants[5].compiled);

        // Drop all strong references and verify subsequent lookup reloads cleanly from disk.
        drop(v0);
        drop(v0_again);
        drop(v5);
        assert_eq!(lazy_index.resident_variant_count(), 0);
        let v5_reloaded = lazy_index
            .lookup_graphics("Test/Chunked", &prog, &["KW_5".into()], false, &[])
            .expect("variant 5 reloaded");
        assert_eq!(*v5_reloaded, bundle.variants[5].compiled);

        // Verify compact encoding (`encode_compact`) round-trips through both `decode` and
        // lazy `open_file` while keeping chunk-indexed lazy loading.
        let compact_bytes = bundle.encode_compact().expect("encode_compact");
        let _standard_bytes = bundle.encode().expect("encode standard");
        #[cfg(feature = "native-lzma")]
        assert!(
            compact_bytes.len() < _standard_bytes.len(),
            "compact v7 ({}) should be smaller than v6 LZ4 ({})",
            compact_bytes.len(),
            _standard_bytes.len()
        );
        let decoded_v5 = PrecompiledShaderBundle::decode(&compact_bytes).expect("decode v5");
        assert_eq!(decoded_v5.variants.len(), bundle.variants.len());
        assert_eq!(decoded_v5.variants[5].compiled, bundle.variants[5].compiled);
        let compact_path = tmp_dir.join("shaders_v5.ushader");
        std::fs::write(&compact_path, &compact_bytes).unwrap();
        let (lazy_v5, _) = PrecompiledShaderIndex::open_file(&compact_path, None).expect("open v5");
        assert_eq!(lazy_v5.resident_variant_count(), 0);
        let v5_lazy = lazy_v5
            .lookup_graphics("Test/Chunked", &prog, &["KW_5".into()], false, &[])
            .expect("variant 5 lazy v5");
        assert_eq!(*v5_lazy, bundle.variants[5].compiled);
        drop(v5_lazy);
        assert_eq!(lazy_v5.resident_variant_count(), 0);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn shader_declarations_json_emits_per_pass_keyword_sets_and_instancing() {
        let raw_shader = r#"Shader "Test/DotsAndPlain" {
            SubShader {
                Tags { "RenderPipeline"="UniversalPipeline" }
                Pass {
                    Name "ForwardLit"
                    Tags { "LightMode"="UniversalForward" }
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    void vert() {}
                    void frag() {}
                    ENDHLSL
                }
                Pass {
                    Name "Meta"
                    Tags { "LightMode"="Meta" }
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    void vert() {}
                    void frag() {}
                    ENDHLSL
                }
            }
        }"#;
        let stripped = strip_shaderlab_for_bundle(raw_shader);
        let parsed = shaderlab::ShaderLab::parse(&stripped).expect("parse stripped");
        let fwd_prog = parsed.subshaders[0].passes[0]
            .program
            .as_ref()
            .expect("fwd program");
        let meta_prog = parsed.subshaders[0].passes[1]
            .program
            .as_ref()
            .expect("meta program");
        let fwd_key = qualify_program_key(
            extract_precompiled_key(&fwd_prog.code).expect("fwd marker"),
            Some("UniversalForward"),
        );
        let meta_key = qualify_program_key(
            extract_precompiled_key(&meta_prog.code).expect("meta marker"),
            Some("Meta"),
        );

        let use_pass_shader = r#"Shader "Test/UseForward" {
            SubShader {
                UsePass "Test/DotsAndPlain/FORWARDLIT"
            }
        }"#;

        // Negative control: shader declares `#pragma multi_compile_instancing` in ShaderLab,
        // but only a non-instanced variant is bundled -> must report `instancing: false` and omit
        // `INSTANCING_ON` so runtime draws never emit instanced batches without a matching variant.
        let unbundled_inst_shader = r#"Shader "Test/PragmaOnlyInstancing" {
            SubShader {
                Pass {
                    Name "Forward"
                    Tags { "LightMode"="UniversalForward" }
                    HLSLPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma multi_compile_instancing
                    void vert() {}
                    void frag() {}
                    ENDHLSL
                }
            }
        }"#;
        let unbundled_stripped = strip_shaderlab_for_bundle(unbundled_inst_shader);
        let unbundled_parsed =
            shaderlab::ShaderLab::parse(&unbundled_stripped).expect("parse unbundled");
        let unbundled_prog = unbundled_parsed.subshaders[0].passes[0]
            .program
            .as_ref()
            .expect("unbundled program");
        let unbundled_key = qualify_program_key(
            extract_precompiled_key(&unbundled_prog.code).expect("unbundled marker"),
            Some("UniversalForward"),
        );

        let plain_v = dummy_compiled("plain", &[]);
        let gpu_batch_v =
            dummy_compiled("gpu_batch", &["INSTANCING_ON", crate::GPU_INSTANCING_BATCH]);
        let replay_v = dummy_compiled("replay", &["INSTANCING_ON", crate::MESH_INSTANCE_REPLAY]);

        let bundle = PrecompiledShaderBundle {
            device: "Vulkan".into(),
            unity_version: "6000.0.71f1".into(),
            shaders: vec![
                PackedShaderEntry {
                    name: "Test/DotsAndPlain".into(),
                    guid: None,
                    virtual_path: "precompiled/DotsAndPlain.shader".into(),
                    stripped_shaderlab: stripped,
                },
                PackedShaderEntry {
                    name: "Test/UseForward".into(),
                    guid: None,
                    virtual_path: "precompiled/UseForward.shader".into(),
                    stripped_shaderlab: strip_shaderlab_for_bundle(use_pass_shader),
                },
                PackedShaderEntry {
                    name: "Test/PragmaOnlyInstancing".into(),
                    guid: None,
                    virtual_path: "precompiled/PragmaOnlyInstancing.shader".into(),
                    stripped_shaderlab: unbundled_stripped,
                },
            ],
            variants: vec![
                PrecompiledVariant {
                    shader_name: "Test/DotsAndPlain".into(),
                    program_key: fwd_key,
                    keywords: vec!["DOTS_INSTANCING_ON".into(), "INSTANCING_ON".into()],
                    linear: true,
                    uav_formats: Vec::new(),
                    compiled: dummy_compiled("fwd", &["DOTS_INSTANCING_ON", "INSTANCING_ON"]),
                },
                PrecompiledVariant {
                    shader_name: "Test/DotsAndPlain".into(),
                    program_key: meta_key,
                    keywords: vec![],
                    linear: true,
                    uav_formats: Vec::new(),
                    compiled: dummy_compiled("meta", &[]),
                },
                PrecompiledVariant {
                    shader_name: "Test/PragmaOnlyInstancing".into(),
                    program_key: unbundled_key,
                    keywords: vec![],
                    linear: true,
                    uav_formats: Vec::new(),
                    compiled: plain_v.clone(),
                },
                PrecompiledVariant {
                    shader_name: "Test/TerrainInstanced".into(),
                    program_key: "pk_terrain".into(),
                    keywords: Vec::new(),
                    linear: true,
                    uav_formats: Vec::new(),
                    compiled: plain_v.clone(),
                },
                PrecompiledVariant {
                    shader_name: "Test/TerrainInstanced".into(),
                    program_key: "pk_terrain".into(),
                    keywords: vec!["INSTANCING_ON".into(), crate::GPU_INSTANCING_BATCH.into()],
                    linear: true,
                    uav_formats: Vec::new(),
                    compiled: gpu_batch_v.clone(),
                },
                PrecompiledVariant {
                    shader_name: "Test/TerrainInstanced".into(),
                    program_key: "pk_terrain".into(),
                    keywords: vec!["INSTANCING_ON".into(), crate::MESH_INSTANCE_REPLAY.into()],
                    linear: true,
                    uav_formats: Vec::new(),
                    compiled: replay_v.clone(),
                },
            ],
            compute_kernels: Vec::new(),
        };

        let index = PrecompiledShaderIndex::from_bundle(bundle);
        let decl: serde_json::Value =
            serde_json::from_str(&index.shader_declarations_json("Test/DotsAndPlain"))
                .expect("valid json");
        let passes = decl["subshaders"][0]["passes"].as_array().expect("passes");
        assert_eq!(passes.len(), 2);
        assert_eq!(
            passes[0]["keyword_sets"],
            serde_json::json!([["_", "DOTS_INSTANCING_ON"], ["_", "INSTANCING_ON"]])
        );
        assert_eq!(passes[0]["instancing"], serde_json::json!(true));
        assert_eq!(passes[0]["procedural_instancing"], serde_json::json!(false));
        assert_eq!(passes[1]["keyword_sets"], serde_json::json!([]));
        assert_eq!(passes[1]["instancing"], serde_json::json!(false));

        // Control: UsePass resolves through to the referenced pass's bundled keyword_sets.
        let use_decl: serde_json::Value =
            serde_json::from_str(&index.shader_declarations_json("Test/UseForward"))
                .expect("valid json");
        let use_passes = use_decl["subshaders"][0]["passes"]
            .as_array()
            .expect("use passes");
        assert_eq!(
            use_passes[0]["keyword_sets"],
            serde_json::json!([["_", "DOTS_INSTANCING_ON"], ["_", "INSTANCING_ON"]])
        );
        assert_eq!(use_passes[0]["instancing"], serde_json::json!(true));

        // Negative control: pragma-only `#pragma multi_compile_instancing` without a bundled
        // instanced variant reports `instancing: false` and omits `INSTANCING_ON`.
        let unbundled_decl: serde_json::Value =
            serde_json::from_str(&index.shader_declarations_json("Test/PragmaOnlyInstancing"))
                .expect("valid json");
        let unbundled_pass = &unbundled_decl["subshaders"][0]["passes"][0];
        assert_eq!(unbundled_pass["instancing"], serde_json::json!(false));
        assert_eq!(unbundled_pass["keyword_sets"], serde_json::json!([]));

        // Variant fallback matching strictly preserves instancing mode separation.
        let prog = Program {
            cg: false,
            source: "// __UNBOUND_PRECOMPILED__:pk_terrain\n".into(),
            file: PathBuf::from("precompiled/0.shader"),
            light_mode: None,
        };
        let got_gpu = index
            .lookup_graphics(
                "Test/TerrainInstanced",
                &prog,
                &[
                    "INSTANCING_ON".into(),
                    crate::GPU_INSTANCING_BATCH.into(),
                    "UNRELATED_GLOBAL".into(),
                ],
                true,
                &[],
            )
            .expect("gpu batch variant");
        assert_eq!(*got_gpu, gpu_batch_v);

        let got_replay = index
            .lookup_graphics(
                "Test/TerrainInstanced",
                &prog,
                &[
                    "INSTANCING_ON".into(),
                    crate::MESH_INSTANCE_REPLAY.into(),
                    "UNRELATED_GLOBAL".into(),
                ],
                true,
                &[],
            )
            .expect("replay variant");
        assert_eq!(*got_replay, replay_v);

        let got_plain = index
            .lookup_graphics(
                "Test/TerrainInstanced",
                &prog,
                &["UNRELATED_GLOBAL".into()],
                true,
                &[],
            )
            .expect("plain variant");
        assert_eq!(*got_plain, plain_v);
    }

    #[test]
    fn normalize_compute_file_key_handles_generated_and_nested_package_paths() {
        assert_eq!(
            normalize_compute_file_key(
                "/mnt/work/project-data/GeneratedShaders/vfx_update_abc123.compute"
            ),
            "generatedshaders/vfx_update_abc123.compute"
        );
        assert_eq!(
            normalize_compute_file_key("GeneratedShaders/vfx_update_abc123.compute"),
            "generatedshaders/vfx_update_abc123.compute"
        );
        // Standalone `<Data>/assets/Packages/...` must normalize to `packages/...`, not `assets/packages/...`.
        assert_eq!(
            normalize_compute_file_key(
                "/opt/game/Game_Data/assets/Packages/com.unity.visualeffectgraph/Shaders/Sort.compute"
            ),
            "packages/com.unity.visualeffectgraph/shaders/sort.compute"
        );
        assert_eq!(
            normalize_compute_file_key("/opt/game/Game_Data/assets/Assets/Shaders/Sim.compute"),
            "assets/shaders/sim.compute"
        );
        // Relative package path containing an inner `Assets/` folder must keep `packages/...`.
        assert_eq!(
            normalize_compute_file_key("Packages/com.vendor.pkg/Assets/Shaders/Sim.compute"),
            "packages/com.vendor.pkg/assets/shaders/sim.compute"
        );
        // Absolute and relative authored compute paths under `Assets/Packages/...` must keep `assets/...`.
        assert_eq!(
            normalize_compute_file_key("/proj/Assets/Packages/Tool/Sim.compute"),
            "assets/packages/tool/sim.compute"
        );
        assert_eq!(
            normalize_compute_file_key("Assets/Packages/Tool/Sim.compute"),
            "assets/packages/tool/sim.compute"
        );
        assert_eq!(
            normalize_compute_file_key("/proj/Packages/com.vendor.pkg/Assets/Sim.compute"),
            "packages/com.vendor.pkg/assets/sim.compute"
        );
    }

    #[test]
    fn fallback_penalizes_unrequested_additive_lighting_keywords_over_non_lighting_variants() {
        let src = r#"Shader "Test/StylizedForward" {
            SubShader {
                Pass {
                    Tags { "LightMode"="ForwardBase" }
                    CGPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 1; }
                    ENDCG
                }
            }
        }"#;
        let stripped = strip_shaderlab_for_bundle(src);
        let parsed =
            shaderlab::ShaderLab::parse_file(src, std::path::Path::new("StylizedForward.shader"))
                .expect("parse");
        let key = qualify_program_key(
            &program_key(
                parsed.passes[0].program.as_ref().unwrap().cg,
                &parsed.passes[0].program.as_ref().unwrap().code,
            ),
            Some("ForwardBase"),
        );

        let bundle = PrecompiledShaderBundle {
            device: "Vulkan".to_string(),
            unity_version: "6000.0.71f1".to_string(),
            shaders: vec![PackedShaderEntry {
                name: "Test/StylizedForward".to_string(),
                guid: None,
                virtual_path: "precompiled/StylizedForward.shader".to_string(),
                stripped_shaderlab: stripped,
            }],
            variants: vec![
                PrecompiledVariant {
                    shader_name: "Test/StylizedForward".to_string(),
                    program_key: key.clone(),
                    keywords: vec![
                        "DIRECTIONAL".into(),
                        "LIGHTPROBE_SH".into(),
                        "SHADOWS_SCREEN".into(),
                    ],
                    linear: false,
                    uav_formats: vec![],
                    compiled: dummy_compiled(
                        "dir_sh_shadows",
                        &["DIRECTIONAL", "LIGHTPROBE_SH", "SHADOWS_SCREEN"],
                    ),
                },
                PrecompiledVariant {
                    shader_name: "Test/StylizedForward".to_string(),
                    program_key: key.clone(),
                    keywords: vec!["SHADOWS_SCREEN".into(), "_MAT_TINT".into()],
                    linear: false,
                    uav_formats: vec![],
                    compiled: dummy_compiled("tint_shadows", &["SHADOWS_SCREEN", "_MAT_TINT"]),
                },
                PrecompiledVariant {
                    shader_name: "Test/StylizedForward".to_string(),
                    program_key: key.clone(),
                    keywords: vec!["SHADOWS_SCREEN".into(), "VERTEXLIGHT_ON".into()],
                    linear: false,
                    uav_formats: vec![],
                    compiled: dummy_compiled(
                        "vlight_shadows",
                        &["SHADOWS_SCREEN", "VERTEXLIGHT_ON"],
                    ),
                },
                PrecompiledVariant {
                    shader_name: "Test/StylizedForward".to_string(),
                    program_key: key.clone(),
                    keywords: vec![
                        "DIRLIGHTMAP_COMBINED".into(),
                        "LIGHTMAP_ON".into(),
                        "SHADOWS_SCREEN".into(),
                    ],
                    linear: false,
                    uav_formats: vec![],
                    compiled: dummy_compiled(
                        "dirlm_shadows",
                        &["DIRLIGHTMAP_COMBINED", "LIGHTMAP_ON", "SHADOWS_SCREEN"],
                    ),
                },
            ],
            compute_kernels: vec![],
        };

        let mut shader_idx =
            bundle.build_shader_index(Some(shaderlab::SelectionRules::Unity6000_0));
        let loaded = shader_idx.get("Test/StylizedForward").expect("loaded");
        let prog = Program {
            file: PathBuf::from("precompiled/StylizedForward.shader"),
            source: loaded.passes[0].program.as_ref().unwrap().code.clone(),
            cg: loaded.passes[0].program.as_ref().unwrap().cg,
            light_mode: Some("ForwardBase".to_string()),
        };
        let index = PrecompiledShaderIndex::from_bundle(bundle);

        // Requesting `[SHADOWS_SCREEN]` (missing exact variant) must NOT pick
        // `DIRECTIONAL + LIGHTPROBE_SH`, `VERTEXLIGHT_ON`, or `LIGHTMAP_ON + DIRLIGHTMAP_COMBINED`
        // when a non-lighting variant (`SHADOWS_SCREEN + _MAT_TINT`) exists.
        let got = index
            .lookup_graphics(
                "Test/StylizedForward",
                &prog,
                &["SHADOWS_SCREEN".into()],
                false,
                &[],
            )
            .expect("fallback variant");
        assert_eq!(got.vertex, "// vs tint_shadows");

        // Direct scorer checks: fewer unrequested additive lighting keywords always win.
        let req = vec!["SHADOWS_SCREEN".to_string()];
        let score_non_lighting =
            keyword_match_score(&["SHADOWS_SCREEN".into(), "_MAT_TINT".into()], &req);
        let score_dir_only =
            keyword_match_score(&["DIRECTIONAL".into(), "SHADOWS_SCREEN".into()], &req);
        let score_dir_sh = keyword_match_score(
            &[
                "DIRECTIONAL".into(),
                "LIGHTPROBE_SH".into(),
                "SHADOWS_SCREEN".into(),
            ],
            &req,
        );
        let score_vertexlight =
            keyword_match_score(&["SHADOWS_SCREEN".into(), "VERTEXLIGHT_ON".into()], &req);
        let score_lightmap = keyword_match_score(
            &[
                "DIRLIGHTMAP_COMBINED".into(),
                "LIGHTMAP_ON".into(),
                "SHADOWS_SCREEN".into(),
            ],
            &req,
        );
        assert!(score_non_lighting > score_dir_only);
        assert!(score_dir_only > score_dir_sh);
        assert!(score_dir_sh > score_vertexlight);
        assert!(score_dir_sh > score_lightmap);

        // Control: a strong multi-keyword match with 1 unrequested `DIRECTIONAL` must still beat
        // a 0-match candidate carrying multiple unrelated material feature keywords.
        let multi_req = vec![
            "MODE_A".to_string(),
            "SHADOWS_SCREEN".to_string(),
            "_FEAT_1".to_string(),
            "_FEAT_2".to_string(),
        ];
        let strong_match_with_dir = keyword_match_score(
            &[
                "DIRECTIONAL".into(),
                "MODE_A".into(),
                "SHADOWS_SCREEN".into(),
                "_FEAT_1".into(),
                "_FEAT_2".into(),
            ],
            &multi_req,
        );
        let zero_match_wrong_features = keyword_match_score(
            &[
                "MODE_B".into(),
                "_WRONG_1".into(),
                "_WRONG_2".into(),
                "_WRONG_3".into(),
            ],
            &multi_req,
        );
        assert!(
            strong_match_with_dir > zero_match_wrong_features,
            "strong multi-keyword match must beat 0-match unrelated material features"
        );
    }

    #[test]
    fn v6_stage_and_payload_dedup_shrinks_bundle_dramatically_and_keeps_v4_compat() {
        // Construct a realistic commercial-style shader bundle where:
        // - 32 lighting/fog variants share 1 large pseudo-incompressible vertex WGSL (~24 KiB)
        //   across 4 distinct large fragment WGSLs (~24 KiB each, each repeated 8x across unused
        //   keyword combinations).
        // - 8 compute kernel variants share 2 compute WGSLs (~16 KiB each).
        // Deterministic pseudo-random WGSL identifiers simulate real high-entropy compiled WGSL
        // so LZ4 alone cannot collapse copies across ~256 KiB chunk boundaries.
        fn synth_wgsl(seed: u64, lines: usize) -> String {
            let mut s = String::with_capacity(lines * 64);
            let mut x = seed ^ 0x9e37_79b9_7f4a_7c15;
            s.push_str("@vertex fn main() -> @builtin(position) vec4<f32> {\n");
            for i in 0..lines {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                s.push_str(&format!(
                    "    let v{i}_{:08x}: f32 = f32({}u) * 0.0001 + f32({}u);\n",
                    (x as u32),
                    (x >> 32) & 0xffff,
                    (x >> 48) & 0xffff
                ));
            }
            s.push_str("    return vec4<f32>(0.0, 0.0, 0.0, 1.0);\n}\n");
            s
        }

        let shared_vs = synth_wgsl(100, 350);
        let frags: Vec<String> = (0..4).map(|i| synth_wgsl(200 + i, 350)).collect();
        let compute_wgsls: Vec<String> = (0..2).map(|i| synth_wgsl(300 + i, 240)).collect();

        let mut variants = Vec::new();
        for f_idx in 0..4usize {
            for u_idx in 0..8usize {
                let kws = vec![format!("FRAG_MODE_{f_idx}"), format!("UNUSED_KW_{u_idx}")];
                let mut c = dummy_compiled("dedup", &[]);
                c.vertex = shared_vs.clone();
                c.fragment = frags[f_idx].clone();
                // Test both matching compiled.keywords == v.keywords AND mismatched override
                // on one variant to guarantee exact lossless round-trip.
                c.keywords = if f_idx == 3 && u_idx == 7 {
                    vec!["CUSTOM_COMPILED_KW".into()]
                } else {
                    kws.clone()
                };
                if f_idx == 0 {
                    c.fragment_without_depth = Some((frags[f_idx].clone(), "fs_no_depth".into()));
                }
                variants.push(PrecompiledVariant {
                    shader_name: "Test/PBR".into(),
                    program_key: "pk_pbr".into(),
                    keywords: kws,
                    linear: true,
                    uav_formats: Vec::new(),
                    compiled: c,
                });
            }
        }

        let mut compute_kernels = Vec::new();
        for k_idx in 0..8usize {
            let kws = vec![format!("CK_{k_idx}")];
            compute_kernels.push(PrecompiledComputeKernel {
                file: "Assets/Shaders/Sim.compute".into(),
                kernel: "CSMain".into(),
                keywords: kws.clone(),
                compiled: compute::CompiledKernel {
                    wgsl: compute_wgsls[k_idx % 2].clone(),
                    entry: "CSMain".into(),
                    workgroup_size: [8, 8, 1],
                    blocks: Vec::new(),
                    resources: Vec::new(),
                    keywords: kws,
                },
            });
        }

        let bundle = PrecompiledShaderBundle {
            device: "Vulkan".into(),
            unity_version: "6000.0.71f1".into(),
            shaders: vec![PackedShaderEntry {
                name: "Test/PBR".into(),
                guid: None,
                virtual_path: "precompiled/PBR.shader".into(),
                stripped_shaderlab: "Shader \"Test/PBR\" { SubShader { Pass {} } }".into(),
            }],
            variants,
            compute_kernels,
        };

        let v4_bytes = bundle.encode_legacy_for_test(false).expect("encode v4");
        let v5_bytes = bundle.encode_legacy_for_test(true).expect("encode v5");
        let v6_bytes = bundle.encode().expect("encode v6");
        let v7_bytes = bundle.encode_compact().expect("encode v7");

        // v6 pools 1 shared vertex + 4 unique fragments + 2 unique compute WGSLs = 7 unique
        // stages (vs 80 raw stage copies in v4) and deduplicates metadata payloads -> >3x smaller
        // even against LZ4-compressed v4 chunks!
        assert!(
            v6_bytes.len() * 3 < v4_bytes.len(),
            "expected v6 ({} bytes) to be >3x smaller than v4 ({} bytes)",
            v6_bytes.len(),
            v4_bytes.len()
        );
        // Truncated v6 bundle must be rejected cleanly.
        assert!(PrecompiledShaderBundle::decode(&v6_bytes[..v6_bytes.len() - 4]).is_err());
        eprintln!(
            "bundle dedup benchmark: v4={} bytes, v5={} bytes, v6={} bytes ({:.1}% smaller), v7={} bytes",
            v4_bytes.len(),
            v5_bytes.len(),
            v6_bytes.len(),
            100.0 * (1.0 - v6_bytes.len() as f64 / v4_bytes.len() as f64),
            v7_bytes.len()
        );

        // Lossless exact round-trip across v4/v5 (backward-compat), v6, and v7!
        assert_eq!(PrecompiledShaderBundle::decode(&v4_bytes).unwrap(), bundle);
        assert_eq!(PrecompiledShaderBundle::decode(&v5_bytes).unwrap(), bundle);
        assert_eq!(PrecompiledShaderBundle::decode(&v6_bytes).unwrap(), bundle);
        assert_eq!(PrecompiledShaderBundle::decode(&v7_bytes).unwrap(), bundle);

        // Lazy file-backed open_file works on v4/v5 AND v6/v7, retains 0 resident variants, and
        // preserves both standard and overridden `compiled.keywords` + `fragment_without_depth`.
        let tmp_dir =
            std::env::temp_dir().join(format!("unbound-shader-v6-dedup-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp_dir);
        let prog = Program {
            cg: false,
            source: "// __UNBOUND_PRECOMPILED__:pk_pbr\n".into(),
            file: PathBuf::from("precompiled/PBR.shader"),
            light_mode: None,
        };
        for (label, data) in [
            ("v4", &v4_bytes),
            ("v5", &v5_bytes),
            ("v6", &v6_bytes),
            ("v7", &v7_bytes),
        ] {
            let path = tmp_dir.join(format!("shaders_{label}.ushader"));
            std::fs::write(&path, data).unwrap();
            let (idx, _) = PrecompiledShaderIndex::open_file(&path, None).expect(label);
            assert_eq!(idx.resident_variant_count(), 0);
            let v0 = idx
                .lookup_graphics(
                    "Test/PBR",
                    &prog,
                    &["FRAG_MODE_0".into(), "UNUSED_KW_0".into()],
                    true,
                    &[],
                )
                .unwrap();
            assert_eq!(*v0, bundle.variants[0].compiled);
            let v_override = idx
                .lookup_graphics(
                    "Test/PBR",
                    &prog,
                    &["FRAG_MODE_3".into(), "UNUSED_KW_7".into()],
                    true,
                    &[],
                )
                .unwrap();
            assert_eq!(*v_override, bundle.variants[31].compiled);
            assert_eq!(v_override.keywords, vec!["CUSTOM_COMPILED_KW"]);
            let k = idx
                .lookup_compute("Assets/Shaders/Sim.compute", "CSMain", &["CK_5".into()])
                .unwrap();
            assert_eq!(*k, bundle.compute_kernels[5].compiled);
            drop((v0, v_override, k));
            assert_eq!(idx.resident_variant_count(), 0);
        }
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn scan_source_pragmas_handles_multiple_and_multiline_block_comments() {
        let src = "\
/* lead */ #pragma multi_compile _ FOO /* trailing */
/* inline */ float x; /* open multiline
#pragma multi_compile BAD_INSIDE_BLOCK_COMMENT
*/ #pragma/*sep*/multi_compile _ BAR // /* not a block comment
#pragma multi_compile _ BAZ
#pragma_not_a_directive IGNORED
";
        let pragmas = scan_source_pragmas(src);
        let words: Vec<Vec<&str>> = pragmas
            .iter()
            .map(|p| p.words.iter().map(String::as_str).collect())
            .collect();
        assert_eq!(
            words,
            vec![
                vec!["multi_compile", "_", "FOO"],
                vec!["multi_compile", "_", "BAR"],
                vec!["multi_compile", "_", "BAZ"],
            ]
        );
    }

    #[test]
    fn bundle_lookup_strips_unbundled_procedural_instancing_and_matches_shadow_mixing_variants() {
        let particle_src = r#"Shader "Test/ParticlesStandardUnlit" {
            SubShader {
                Pass {
                    Name "ShadowCaster"
                    Tags { "LightMode"="ShadowCaster" }
                    CGPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma multi_compile_shadowcaster
                    #pragma multi_compile_instancing
                    #pragma instancing_options procedural:vertInstancingSetup
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 0; }
                    ENDCG
                }
            }
        }"#;
        let particle_stripped = strip_shaderlab_for_bundle(particle_src);
        let particle_parsed =
            shaderlab::ShaderLab::parse(&particle_stripped).expect("parse particle");
        let particle_prog_raw = particle_parsed.subshaders[0].passes[0]
            .program
            .as_ref()
            .expect("particle program");
        let particle_key = qualify_program_key(
            extract_precompiled_key(&particle_prog_raw.code).expect("particle key"),
            Some("ShadowCaster"),
        );

        let std_src = r#"Shader "Test/StandardLike" {
            SubShader {
                Pass {
                    Tags { "LightMode"="ForwardBase" }
                    CGPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    #pragma multi_compile_fwdbase
                    #pragma shader_feature_local _GLOSSYREFLECTIONS_OFF
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 1; }
                    ENDCG
                }
            }
        }"#;
        let std_stripped = strip_shaderlab_for_bundle(std_src);
        let std_parsed = shaderlab::ShaderLab::parse(&std_stripped).expect("parse std");
        let std_prog_raw = std_parsed.subshaders[0].passes[0]
            .program
            .as_ref()
            .expect("std program");
        let std_key = qualify_program_key(
            extract_precompiled_key(&std_prog_raw.code).expect("std key"),
            Some("ForwardBase"),
        );

        let shadow_depth_v = dummy_compiled("particle_shadow_depth", &["SHADOWS_DEPTH"]);
        let std_mixed_v = dummy_compiled(
            "std_mixed_shadow",
            &[
                "DIRECTIONAL",
                "LIGHTMAP_SHADOW_MIXING",
                "LIGHTPROBE_SH",
                "SHADOWS_SCREEN",
                "_GLOSSYREFLECTIONS_OFF",
            ],
        );

        let bundle = PrecompiledShaderBundle {
            device: "Vulkan".into(),
            unity_version: "6000.0.71f1".into(),
            shaders: vec![
                PackedShaderEntry {
                    name: "Test/ParticlesStandardUnlit".into(),
                    guid: None,
                    virtual_path: "precompiled/ParticlesStandardUnlit.shader".into(),
                    stripped_shaderlab: particle_stripped.clone(),
                },
                PackedShaderEntry {
                    name: "Test/StandardLike".into(),
                    guid: None,
                    virtual_path: "precompiled/StandardLike.shader".into(),
                    stripped_shaderlab: std_stripped,
                },
            ],
            variants: vec![
                PrecompiledVariant {
                    shader_name: "Test/ParticlesStandardUnlit".into(),
                    program_key: particle_key.clone(),
                    keywords: vec!["SHADOWS_DEPTH".into()],
                    linear: false,
                    uav_formats: vec![],
                    compiled: shadow_depth_v.clone(),
                },
                PrecompiledVariant {
                    shader_name: "Test/StandardLike".into(),
                    program_key: std_key,
                    keywords: vec![
                        "DIRECTIONAL".into(),
                        "LIGHTMAP_SHADOW_MIXING".into(),
                        "LIGHTPROBE_SH".into(),
                        "SHADOWS_SCREEN".into(),
                        "_GLOSSYREFLECTIONS_OFF".into(),
                    ],
                    linear: false,
                    uav_formats: vec![],
                    compiled: std_mixed_v.clone(),
                },
            ],
            compute_kernels: vec![],
        };

        let index = PrecompiledShaderIndex::from_bundle(bundle);
        let particle_prog = Program {
            cg: particle_prog_raw.cg,
            source: particle_prog_raw.code.clone(),
            file: PathBuf::from("precompiled/ParticlesStandardUnlit.shader"),
            light_mode: Some("ShadowCaster".into()),
        };
        let std_prog = Program {
            cg: std_prog_raw.cg,
            source: std_prog_raw.code.clone(),
            file: PathBuf::from("precompiled/StandardLike.shader"),
            light_mode: Some("ForwardBase".into()),
        };

        // 1. Stale material keyword `PROCEDURAL_INSTANCING_ON` on a pass whose bundled variants do
        //    not include procedural instancing must match `[SHADOWS_DEPTH]` exactly with ZERO
        //    fallback warnings (matching desktop `ShaderCompiler::compile` via `Pragmas::select`).
        let got_particle = index
            .lookup_graphics(
                "Test/ParticlesStandardUnlit",
                &particle_prog,
                &["PROCEDURAL_INSTANCING_ON".into(), "SHADOWS_DEPTH".into()],
                false,
                &[],
            )
            .expect("particle shadow variant");
        assert_eq!(*got_particle, shadow_depth_v);
        assert!(
            index.warned_fallbacks.lock().unwrap().is_empty(),
            "unbundled PROCEDURAL_INSTANCING_ON must not trigger a fallback warning; got {:?}",
            index.warned_fallbacks.lock().unwrap()
        );

        // 2. ForwardBase with `LIGHTMAP_SHADOW_MIXING`, `SHADOWS_SCREEN`, and
        //    `_GLOSSYREFLECTIONS_OFF` resolves mandatory `DIRECTIONAL` + `LIGHTPROBE_SH` and
        //    matches exactly with zero fallback warnings.
        let got_std = index
            .lookup_graphics(
                "Test/StandardLike",
                &std_prog,
                &[
                    "LIGHTMAP_SHADOW_MIXING".into(),
                    "SHADOWS_SCREEN".into(),
                    "_GLOSSYREFLECTIONS_OFF".into(),
                ],
                false,
                &[],
            )
            .expect("standard shadow mixing variant");
        assert_eq!(*got_std, std_mixed_v);
        assert!(
            index.warned_fallbacks.lock().unwrap().is_empty(),
            "ForwardBase LIGHTMAP_SHADOW_MIXING + _GLOSSYREFLECTIONS_OFF must match with zero fallback warnings"
        );

        // 3. Control: missing declared `#pragma multi_compile_instancing` variant (`INSTANCING_ON`)
        //    still logs a genuine fallback warning.
        let _ = index
            .lookup_graphics(
                "Test/ParticlesStandardUnlit",
                &particle_prog,
                &["INSTANCING_ON".into(), "SHADOWS_DEPTH".into()],
                false,
                &[],
            )
            .expect("fallback to non-instanced shadow depth");
        assert_eq!(
            index.warned_fallbacks.lock().unwrap().len(),
            1,
            "genuine missing INSTANCING_ON variant declared by multi_compile_instancing must still warn"
        );

        // 4. Control: when a bundle explicitly includes a `PROCEDURAL_INSTANCING_ON` variant,
        //    requesting it still resolves to the procedural variant.
        let proc_v = dummy_compiled(
            "particle_procedural_shadow_depth",
            &["PROCEDURAL_INSTANCING_ON", "SHADOWS_DEPTH"],
        );
        let bundle_with_proc = PrecompiledShaderBundle {
            device: "Vulkan".into(),
            unity_version: "6000.0.71f1".into(),
            shaders: vec![PackedShaderEntry {
                name: "Test/ParticlesStandardUnlit".into(),
                guid: None,
                virtual_path: "precompiled/ParticlesStandardUnlit.shader".into(),
                stripped_shaderlab: particle_stripped,
            }],
            variants: vec![
                PrecompiledVariant {
                    shader_name: "Test/ParticlesStandardUnlit".into(),
                    program_key: particle_key.clone(),
                    keywords: vec!["SHADOWS_DEPTH".into()],
                    linear: false,
                    uav_formats: vec![],
                    compiled: shadow_depth_v,
                },
                PrecompiledVariant {
                    shader_name: "Test/ParticlesStandardUnlit".into(),
                    program_key: particle_key,
                    keywords: vec!["PROCEDURAL_INSTANCING_ON".into(), "SHADOWS_DEPTH".into()],
                    linear: false,
                    uav_formats: vec![],
                    compiled: proc_v.clone(),
                },
            ],
            compute_kernels: vec![],
        };
        let proc_index = PrecompiledShaderIndex::from_bundle(bundle_with_proc);
        let got_proc = proc_index
            .lookup_graphics(
                "Test/ParticlesStandardUnlit",
                &particle_prog,
                &["PROCEDURAL_INSTANCING_ON".into(), "SHADOWS_DEPTH".into()],
                false,
                &[],
            )
            .expect("bundled procedural variant");
        assert_eq!(*got_proc, proc_v);
        assert!(proc_index.warned_fallbacks.lock().unwrap().is_empty());
    }

    #[test]
    fn chunk_lru_cache_hits_evicts_lru_and_enforces_byte_cap() {
        let mut cache = ChunkLruCache::new(3, 100);
        assert!(cache.get(0).is_none());
        assert_eq!(
            cache.stats(),
            ChunkCacheStats {
                hits: 0,
                misses: 1,
                evictions: 0,
                cached_chunks: 0,
                cached_bytes: 0,
            }
        );

        let c0: Arc<[u8]> = Arc::from(vec![0u8; 30]);
        let c1: Arc<[u8]> = Arc::from(vec![1u8; 30]);
        let c2: Arc<[u8]> = Arc::from(vec![2u8; 30]);
        cache.insert(0, Arc::clone(&c0));
        cache.insert(1, Arc::clone(&c1));
        cache.insert(2, Arc::clone(&c2));
        assert_eq!(cache.total_bytes, 90);

        // Touch chunk 0 so chunk 1 becomes least recently used.
        assert_eq!(cache.get(0).unwrap().as_ref(), c0.as_ref());
        assert_eq!(cache.stats().hits, 1);

        // Inserting chunk 3 exceeds max_entries (3) -> evicts LRU chunk 1, keeps 0 and 2.
        let c3: Arc<[u8]> = Arc::from(vec![3u8; 30]);
        cache.insert(3, Arc::clone(&c3));
        assert!(cache.get(1).is_none());
        assert!(cache.get(0).is_some());
        assert!(cache.get(2).is_some());
        assert!(cache.get(3).is_some());
        assert!(cache.stats().evictions >= 1);

        // Inserting a chunk of 80 bytes exceeds max_bytes (100) -> evicts oldest entries until <= 100.
        let big: Arc<[u8]> = Arc::from(vec![9u8; 80]);
        cache.insert(9, Arc::clone(&big));
        assert!(cache.total_bytes <= 100);
        assert_eq!(cache.get(9).unwrap().as_ref(), big.as_ref());

        // Oversized chunk (> max_bytes) is not cached and does not corrupt existing state.
        let huge: Arc<[u8]> = Arc::from(vec![7u8; 150]);
        cache.insert(10, huge);
        assert!(cache.get(10).is_none());
        assert!(cache.get(9).is_some());
    }

    #[test]
    fn file_backed_bundle_chunk_lru_and_gles_pretranslated_roundtrip() {
        let mut variants = Vec::new();
        let src = r#"Shader "Test/GlesBundle" {
            SubShader {
                Pass {
                    CGPROGRAM
                    #pragma vertex vert
                    #pragma fragment frag
                    float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
                    float4 frag() : SV_Target { return 1; }
                    ENDCG
                }
            }
        }"#;
        let stripped = strip_shaderlab_for_bundle(src);
        let parsed =
            shaderlab::ShaderLab::parse_file(src, std::path::Path::new("GlesBundle.shader"))
                .expect("parse");
        let key = program_key(
            parsed.passes[0].program.as_ref().unwrap().cg,
            &parsed.passes[0].program.as_ref().unwrap().code,
        );

        let vs_wgsl = "@vertex fn vs(@location(0) pos: vec3<f32>) -> @builtin(position) vec4<f32> { return vec4<f32>(pos, 1.0); }";
        let fs_wgsl_base = |i: usize| {
            format!(
                "@fragment fn fs() -> @location(0) vec4<f32> {{ return vec4<f32>({:.3}, 0.25, 0.5, 1.0); }}",
                (i as f32 + 1.0) / 16.0
            )
        };

        for i in 0..8usize {
            let mut compiled = dummy_compiled(&format!("v{i}"), &[&format!("KW_{i}")]);
            compiled.vertex = vs_wgsl.to_string();
            compiled.fragment = fs_wgsl_base(i);
            compiled.vertex_entry = "vs".into();
            compiled.fragment_entry = "fs".into();
            compiled.vertex_inputs = true;
            variants.push(PrecompiledVariant {
                shader_name: "Test/GlesBundle".into(),
                program_key: key.clone(),
                keywords: vec![format!("KW_{i}")],
                linear: false,
                uav_formats: vec![],
                compiled,
            });
        }

        let mut bundle = PrecompiledShaderBundle {
            device: "Vulkan".into(),
            unity_version: "6000.0.71f1".into(),
            shaders: vec![PackedShaderEntry {
                name: "Test/GlesBundle".into(),
                guid: None,
                virtual_path: "precompiled/GlesBundle.shader".into(),
                stripped_shaderlab: stripped,
            }],
            variants,
            compute_kernels: vec![],
        };
        #[cfg(feature = "compile")]
        {
            bundle.populate_gles_pretranslated();
            for v in &bundle.variants {
                let gles = v
                    .compiled
                    .gles_pretranslated
                    .as_ref()
                    .expect("gles_pretranslated must be populated");
                assert_eq!(gles.vertex.glsl_version, 300);
                assert!(gles.vertex.glsl.starts_with("#version 300 es"));
                assert!(gles.fragment.glsl.starts_with("#version 300 es"));
            }
        }

        let tmp = std::env::temp_dir().join(format!(
            "unbound-bundle-lru-gles-{}-{}.ushader",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let encoded = bundle.encode_compact().expect("encode v9 compact bundle");
        std::fs::write(&tmp, &encoded).expect("write v9 compact bundle");

        let (index, mut shader_idx) =
            PrecompiledShaderIndex::open_file(&tmp, Some(shaderlab::SelectionRules::Unity6000_0))
                .expect("load v9 bundle");
        let loaded = shader_idx.get("Test/GlesBundle").expect("loaded shader");
        let prog = Program {
            file: PathBuf::from("precompiled/GlesBundle.shader"),
            source: loaded.passes[0].program.as_ref().unwrap().code.clone(),
            cg: loaded.passes[0].program.as_ref().unwrap().cg,
            light_mode: None,
        };

        // Load all 8 variants from the same compressed chunk(s): after the first variant loads
        // each chunk, subsequent variants in that chunk must hit the LRU chunk cache.
        for i in 0..8usize {
            let got = index
                .lookup_graphics("Test/GlesBundle", &prog, &[format!("KW_{i}")], false, &[])
                .expect("lookup variant");
            assert_eq!(got.vertex, vs_wgsl);
            assert_eq!(got.fragment, fs_wgsl_base(i));
            #[cfg(feature = "compile")]
            {
                let gles = got
                    .gles_pretranslated
                    .as_ref()
                    .expect("pre-translated GLSL ES must round-trip through v9 file bundle");
                assert_eq!(gles.vertex.glsl_version, 300);
                assert!(gles.vertex.glsl.starts_with("#version 300 es"));
                assert!(gles.fragment.glsl.starts_with("#version 300 es"));
                let encoded = crate::gles_pretranslate::encode_passthrough_glsl(&gles.fragment);
                assert!(encoded.starts_with(crate::gles_pretranslate::GLES_PRETRANSLATED_PREFIX));
            }
        }
        let stats = index.chunk_cache_stats();
        assert!(
            stats.hits > stats.misses,
            "8 variants sharing chunks must produce more LRU cache hits than misses: {stats:?}"
        );

        let _ = std::fs::remove_file(&tmp);
    }
}
