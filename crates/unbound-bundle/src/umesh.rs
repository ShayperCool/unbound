//! Packed model container (`.umesh`) for standalone mobile builds.
//!
//! Stores a host-imported model's binary-encoded Unity documents (`unbound_scene::encode_documents`,
//! covering `GameObject`, `Transform`, `Mesh`, `Material`, `SkinnedMeshRenderer`, `AnimationClip`,
//! and `Avatar`) alongside LZ4-compressed `model-mesh` JSON payloads for O(1) indexed mesh lookup
//! at runtime without shipping `ufbx` or raw `.fbx`/`.obj` sources.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use anyhow::{Context, Result, bail};

pub const UMESH_MAGIC: &[u8; 4] = b"UMSH";
/// Current `.umesh` container version. Version 4 uses per-chunk LZ4/Deflate selection (picking
/// the smaller encoding) and transparent lossless `UMB2` byte-plane shuffling + `u16` submesh
/// index compaction for `UMB1` binary mesh chunks, while readers remain backwards-compatible with
/// version 2 (JSON) and version 3 (`UMB1` LZ4) containers.
pub const UMESH_FORMAT_VERSION: u16 = 4;
/// Magic prefix for a binary mesh chunk inside a `.umesh` container (`UMB1`).
pub const UMB1_MAGIC: &[u8; 4] = b"UMB1";
/// Internal wire magic for byte-plane-shuffled + `u16`-index-compacted binary mesh chunks.
const UMB2_MAGIC: &[u8; 4] = b"UMB2";
/// Header flag indicating v4 chunk framing (`[u32 uncompressed_len][u8 codec][payload]`).
const HEADER_FLAG_CODEC_TAGGED: u16 = 1;
const CHUNK_CODEC_LZ4: u8 = 0;
const CHUNK_CODEC_DEFLATE: u8 = 1;
const HEADER_LEN: usize = 24;
/// Upper bound on a single decompressed `model-mesh` JSON payload to prevent OOM aborts on
/// corrupted `.umesh` files.
const MAX_DECOMPRESSED_MESH_BYTES: usize = 128 * 1024 * 1024;
/// Upper bound on a decompressed `.umesh` `UYB2` document blob to prevent OOM aborts on
/// corrupted `.umesh` files.
const MAX_DECOMPRESSED_DOCS_BYTES: usize = 128 * 1024 * 1024;

fn shuffle_stride4(src: &[u8], out: &mut Vec<u8>) {
    let count = src.len() / 4;
    let rem = src.len() % 4;
    let base = out.len();
    out.resize(base + src.len(), 0);
    let (p0, rest) = out[base..base + count * 4].split_at_mut(count);
    let (p1, rest) = rest.split_at_mut(count);
    let (p2, p3) = rest.split_at_mut(count);
    for (i, c) in src[..count * 4].chunks_exact(4).enumerate() {
        p0[i] = c[0];
        p1[i] = c[1];
        p2[i] = c[2];
        p3[i] = c[3];
    }
    if rem != 0 {
        out[base + count * 4..].copy_from_slice(&src[count * 4..]);
    }
}

fn unshuffle_stride4(src: &[u8], out: &mut Vec<u8>) {
    let count = src.len() / 4;
    let rem = src.len() % 4;
    let p0 = &src[0..count];
    let p1 = &src[count..count * 2];
    let p2 = &src[count * 2..count * 3];
    let p3 = &src[count * 3..count * 4];
    let base = out.len();
    out.resize(base + src.len(), 0);
    let dst = &mut out[base..base + count * 4];
    for (i, c) in dst.chunks_exact_mut(4).enumerate() {
        c[0] = p0[i];
        c[1] = p1[i];
        c[2] = p2[i];
        c[3] = p3[i];
    }
    if rem != 0 {
        out[base + count * 4..].copy_from_slice(&src[count * 4..]);
    }
}

fn shuffle_stride2(src: &[u8], out: &mut Vec<u8>) {
    let count = src.len() / 2;
    let rem = src.len() % 2;
    let base = out.len();
    out.resize(base + src.len(), 0);
    let (p0, p1) = out[base..base + count * 2].split_at_mut(count);
    for (i, c) in src[..count * 2].chunks_exact(2).enumerate() {
        p0[i] = c[0];
        p1[i] = c[1];
    }
    if rem != 0 {
        out[base + count * 2..].copy_from_slice(&src[count * 2..]);
    }
}

/// Losslessly transforms a `UMB1` binary mesh payload into byte-plane-shuffled + `u16`-index-
/// compacted `UMB2` form so Deflate/LZ4 achieves ~25-30% smaller `.umesh` blobs while expanding
/// back bit-for-bit identically to `UMB1`.
fn pack_umb1_to_umb2(umb1: &[u8]) -> Option<Vec<u8>> {
    let dec = decode_binary_mesh(umb1).ok()?;
    let mut out = Vec::with_capacity(umb1.len());
    out.extend_from_slice(UMB2_MAGIC);
    for ch in [dec.positions, dec.normals, dec.tangents, dec.colors] {
        out.extend_from_slice(&(ch.len() as u32).to_le_bytes());
        shuffle_stride4(ch, &mut out);
    }
    out.extend_from_slice(&(dec.uvs.len() as u32).to_le_bytes());
    for uv in &dec.uvs {
        out.extend_from_slice(&(uv.len() as u32).to_le_bytes());
        shuffle_stride4(uv, &mut out);
    }
    out.extend_from_slice(&(dec.submeshes.len() as u32).to_le_bytes());
    let mut u16_scratch = Vec::new();
    for sm in &dec.submeshes {
        let can_u16 = sm.len().is_multiple_of(4)
            && sm
                .chunks_exact(4)
                .all(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]) <= u32::from(u16::MAX));
        if can_u16 {
            let idx_count = sm.len() / 4;
            out.push(1u8); // u16 compact indices
            out.extend_from_slice(&(idx_count as u32).to_le_bytes());
            u16_scratch.clear();
            u16_scratch.reserve(idx_count * 2);
            for c in sm.chunks_exact(4) {
                u16_scratch.push(c[0]);
                u16_scratch.push(c[1]);
            }
            shuffle_stride2(&u16_scratch, &mut out);
        } else {
            out.push(0u8); // u32 indices
            out.extend_from_slice(&(sm.len() as u32).to_le_bytes());
            shuffle_stride4(sm, &mut out);
        }
    }
    out.extend_from_slice(&(dec.meta_json.len() as u32).to_le_bytes());
    out.extend_from_slice(dec.meta_json);
    Some(out)
}

/// Losslessly expands a `UMB2` payload back into canonical bit-exact `UMB1` bytes.
fn unpack_umb2_to_umb1(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() < 4 || &bytes[..4] != UMB2_MAGIC {
        bail!("invalid UMB2 magic");
    }
    let mut pos = 4usize;
    let read_u8 = |pos: &mut usize| -> Result<u8> {
        let b = *bytes.get(*pos).context("truncated UMB2 u8")?;
        *pos += 1;
        Ok(b)
    };
    let read_u32 = |pos: &mut usize| -> Result<u32> {
        let end = pos.checked_add(4).context("UMB2 offset overflow")?;
        let slice = bytes.get(*pos..end).context("truncated UMB2 u32")?;
        *pos = end;
        Ok(u32::from_le_bytes(slice.try_into().unwrap()))
    };
    let read_slice = |pos: &mut usize, len: usize| -> Result<&[u8]> {
        let end = pos.checked_add(len).context("UMB2 slice overflow")?;
        let slice = bytes.get(*pos..end).context("truncated UMB2 slice")?;
        *pos = end;
        Ok(slice)
    };

    let mut out = Vec::with_capacity(bytes.len().saturating_add(bytes.len() / 4));
    out.extend_from_slice(UMB1_MAGIC);

    for _ in 0..4 {
        let len = read_u32(&mut pos)? as usize;
        let ch = read_slice(&mut pos, len)?;
        out.extend_from_slice(&(len as u32).to_le_bytes());
        unshuffle_stride4(ch, &mut out);
    }

    let uv_count = read_u32(&mut pos)? as usize;
    if uv_count > 64 {
        bail!("UMB2 uv channel count {uv_count} exceeds limit");
    }
    out.extend_from_slice(&(uv_count as u32).to_le_bytes());
    for _ in 0..uv_count {
        let len = read_u32(&mut pos)? as usize;
        let ch = read_slice(&mut pos, len)?;
        out.extend_from_slice(&(len as u32).to_le_bytes());
        unshuffle_stride4(ch, &mut out);
    }

    let sm_count = read_u32(&mut pos)? as usize;
    if sm_count > 65536 {
        bail!("UMB2 submesh count {sm_count} exceeds limit");
    }
    out.extend_from_slice(&(sm_count as u32).to_le_bytes());
    for _ in 0..sm_count {
        let mode = read_u8(&mut pos)?;
        if mode == 1 {
            let idx_count = read_u32(&mut pos)? as usize;
            let byte_len = idx_count
                .checked_mul(2)
                .context("UMB2 u16 submesh length overflow")?;
            let shuf = read_slice(&mut pos, byte_len)?;
            let out_bytes: u32 = idx_count
                .checked_mul(4)
                .and_then(|n| u32::try_from(n).ok())
                .context("UMB2 u32 submesh length overflow")?;
            out.extend_from_slice(&out_bytes.to_le_bytes());
            let lo = &shuf[..idx_count];
            let hi = &shuf[idx_count..];
            let base = out.len();
            out.resize(base + out_bytes as usize, 0);
            for (i, c) in out[base..].chunks_exact_mut(4).enumerate() {
                c[0] = lo[i];
                c[1] = hi[i];
            }
        } else if mode == 0 {
            let len = read_u32(&mut pos)? as usize;
            let ch = read_slice(&mut pos, len)?;
            out.extend_from_slice(&(len as u32).to_le_bytes());
            unshuffle_stride4(ch, &mut out);
        } else {
            bail!("unsupported UMB2 submesh encoding mode {mode}");
        }
    }

    let meta_len = read_u32(&mut pos)? as usize;
    let meta = read_slice(&mut pos, meta_len)?;
    out.extend_from_slice(&(meta_len as u32).to_le_bytes());
    out.extend_from_slice(meta);
    Ok(out)
}

fn compress_v4_chunk(raw: &[u8], allow_deflate: bool) -> Result<Vec<u8>> {
    use std::io::Write as _;
    let raw_len: u32 = raw
        .len()
        .try_into()
        .context("umesh uncompressed chunk exceeds 4 GiB")?;
    let lz4 = crate::bundle::compress_lz4_chunk(raw, true);
    let deflate = if allow_deflate && raw.len() >= 128 {
        let mut enc = flate2::write::DeflateEncoder::new(
            Vec::with_capacity(raw.len() / 2),
            flate2::Compression::new(6),
        );
        enc.write_all(raw)?;
        Some(enc.finish()?)
    } else {
        None
    };
    let (codec, body) = match deflate {
        Some(ref d) if d.len() + 16 < lz4.len() => (CHUNK_CODEC_DEFLATE, d.as_slice()),
        _ => (CHUNK_CODEC_LZ4, lz4.as_slice()),
    };
    let mut out = Vec::with_capacity(5 + body.len());
    out.extend_from_slice(&raw_len.to_le_bytes());
    out.push(codec);
    out.extend_from_slice(body);
    Ok(out)
}

fn decompress_v4_chunk(compressed: &[u8], max_bytes: usize, label: &str) -> Result<Vec<u8>> {
    if compressed.len() < 5 {
        bail!("truncated .umesh v4 compressed {label}");
    }
    let uncompressed_len = u32::from_le_bytes(compressed[..4].try_into()?) as usize;
    if uncompressed_len > max_bytes {
        bail!(".umesh {label} uncompressed size {uncompressed_len} exceeds limit {max_bytes}");
    }
    let codec = compressed[4];
    let body = &compressed[5..];
    match codec {
        CHUNK_CODEC_LZ4 => lz4_flex::decompress(body, uncompressed_len)
            .map_err(|e| anyhow::anyhow!("decompressing .umesh LZ4 {label}: {e}")),
        CHUNK_CODEC_DEFLATE => {
            let mut out = Vec::with_capacity(uncompressed_len);
            let mut dec = flate2::read::DeflateDecoder::new(body)
                .take((uncompressed_len as u64).saturating_add(1));
            dec.read_to_end(&mut out)
                .with_context(|| format!("decompressing .umesh Deflate {label}"))?;
            if out.len() != uncompressed_len {
                bail!(
                    ".umesh Deflate {label} length mismatch (expected {uncompressed_len}, got {})",
                    out.len()
                );
            }
            Ok(out)
        }
        other => bail!("unsupported .umesh chunk codec {other} in {label}"),
    }
}

/// Encodes a model's binary document blob and per-mesh payloads (`UMB1` binary or JSON) into a
/// `.umesh` v4 buffer.
pub fn encode(main_file_id: i64, docs_blob: &[u8], mesh_jsons: &[Vec<u8>]) -> Result<Vec<u8>> {
    // Use Deflate for the small `docs_blob` metadata and fast LZ4HC for `UMB2` geometry chunks
    // so mesh-heavy scenes keep multi-GB/s decompression speed while still shrinking ~20-30%.
    let compressed_docs = compress_v4_chunk(docs_blob, true)?;
    let docs_len: u32 = compressed_docs
        .len()
        .try_into()
        .context("umesh compressed docs blob exceeds 4 GiB")?;
    let mesh_count: u32 = mesh_jsons
        .len()
        .try_into()
        .context("umesh mesh count exceeds u32::MAX")?;

    let mut compressed = Vec::with_capacity(mesh_jsons.len());
    for raw in mesh_jsons {
        let prepared = if is_binary_mesh(raw) {
            pack_umb1_to_umb2(raw)
        } else {
            None
        };
        let chunk = match prepared.as_deref() {
            Some(umb2) => compress_v4_chunk(umb2, false)?,
            None => compress_v4_chunk(raw, true)?,
        };
        compressed.push(chunk);
    }

    let dir_offset = HEADER_LEN
        .checked_add(compressed_docs.len())
        .context("umesh directory offset overflow")?;
    let dir_bytes = compressed
        .len()
        .checked_mul(8)
        .context("umesh directory size overflow")?;
    let payload_start = dir_offset
        .checked_add(dir_bytes)
        .context("umesh payload start overflow")?;
    let mut total_size = payload_start;
    for chunk in &compressed {
        total_size = total_size
            .checked_add(chunk.len())
            .context("umesh total size overflow")?;
    }

    let mut out = Vec::with_capacity(total_size);
    out.extend_from_slice(UMESH_MAGIC);
    out.extend_from_slice(&UMESH_FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&HEADER_FLAG_CODEC_TAGGED.to_le_bytes());
    out.extend_from_slice(&main_file_id.to_le_bytes());
    out.extend_from_slice(&docs_len.to_le_bytes());
    out.extend_from_slice(&mesh_count.to_le_bytes());
    out.extend_from_slice(&compressed_docs);

    let mut cursor = payload_start;
    for chunk in &compressed {
        let off: u32 = cursor
            .try_into()
            .context("umesh payload offset exceeds 4 GiB")?;
        let len: u32 = chunk
            .len()
            .try_into()
            .context("umesh compressed mesh exceeds 4 GiB")?;
        out.extend_from_slice(&off.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        cursor = cursor
            .checked_add(chunk.len())
            .context("umesh payload cursor overflow")?;
    }
    for chunk in &compressed {
        out.extend_from_slice(chunk);
    }
    Ok(out)
}

/// Returns true when `bytes` begins with the `.umesh` magic header.
pub fn is_umesh(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && &bytes[..4] == UMESH_MAGIC
}

struct Header {
    flags: u16,
    main_file_id: i64,
    docs_len: usize,
    mesh_count: usize,
}

fn parse_header_bytes(header: &[u8; HEADER_LEN], total_len: u64) -> Result<Header> {
    if &header[..4] != UMESH_MAGIC {
        bail!("invalid .umesh magic");
    }
    let version = u16::from_le_bytes([header[4], header[5]]);
    if version != 2 && version != 3 && version != UMESH_FORMAT_VERSION {
        bail!("unsupported .umesh format version {version}");
    }
    let flags = u16::from_le_bytes([header[6], header[7]]);
    let main_file_id = i64::from_le_bytes(header[8..16].try_into()?);
    let docs_len = u32::from_le_bytes(header[16..20].try_into()?) as usize;
    let mesh_count = u32::from_le_bytes(header[20..24].try_into()?) as usize;
    let dir_bytes = mesh_count
        .checked_mul(8)
        .context("umesh directory size overflow")?;
    let dir_end = (HEADER_LEN as u64)
        .checked_add(docs_len as u64)
        .and_then(|n| n.checked_add(dir_bytes as u64))
        .context("umesh header size overflow")?;
    if total_len < dir_end {
        bail!("truncated .umesh body");
    }
    Ok(Header {
        flags,
        main_file_id,
        docs_len,
        mesh_count,
    })
}

fn parse_header(bytes: &[u8]) -> Result<Header> {
    if bytes.len() < HEADER_LEN {
        bail!("truncated .umesh header ({} bytes)", bytes.len());
    }
    let header: &[u8; HEADER_LEN] = bytes[..HEADER_LEN].try_into()?;
    parse_header_bytes(header, bytes.len() as u64)
}

fn decompress_mesh_chunk(flags: u16, compressed: &[u8], index: usize) -> Result<Vec<u8>> {
    let raw = if flags & HEADER_FLAG_CODEC_TAGGED != 0 {
        decompress_v4_chunk(
            compressed,
            MAX_DECOMPRESSED_MESH_BYTES,
            &format!("mesh {index}"),
        )?
    } else {
        if compressed.len() < 4 {
            bail!("truncated .umesh compressed mesh {index}");
        }
        let uncompressed_len = u32::from_le_bytes(compressed[..4].try_into()?) as usize;
        if uncompressed_len > MAX_DECOMPRESSED_MESH_BYTES {
            bail!(
                ".umesh mesh {index} uncompressed size {uncompressed_len} exceeds limit {MAX_DECOMPRESSED_MESH_BYTES}"
            );
        }
        lz4_flex::decompress_size_prepended(compressed)
            .map_err(|e| anyhow::anyhow!("decompressing .umesh mesh {index}: {e}"))?
    };
    if raw.len() >= 4 && &raw[..4] == UMB2_MAGIC {
        unpack_umb2_to_umb1(&raw)
    } else {
        Ok(raw)
    }
}

fn decompress_docs_blob(flags: u16, compressed: &[u8]) -> Result<Vec<u8>> {
    if flags & HEADER_FLAG_CODEC_TAGGED != 0 {
        return decompress_v4_chunk(compressed, MAX_DECOMPRESSED_DOCS_BYTES, "docs blob");
    }
    if compressed.len() < 4 {
        bail!("truncated .umesh compressed docs blob");
    }
    let uncompressed_len = u32::from_le_bytes(compressed[..4].try_into()?) as usize;
    if uncompressed_len > MAX_DECOMPRESSED_DOCS_BYTES {
        bail!(
            ".umesh docs blob uncompressed size {uncompressed_len} exceeds limit {MAX_DECOMPRESSED_DOCS_BYTES}"
        );
    }
    lz4_flex::decompress_size_prepended(compressed)
        .map_err(|e| anyhow::anyhow!("decompressing .umesh docs blob: {e}"))
}

/// Reads the main sub-asset `fileID` recorded in the `.umesh` header.
pub fn read_main_file_id(bytes: &[u8]) -> Result<i64> {
    Ok(parse_header(bytes)?.main_file_id)
}

/// Reads only the 24-byte header from a `.umesh` file on disk to obtain its `main_file_id`.
pub fn read_main_file_id_from_file(path: &Path) -> Result<i64> {
    let mut file = File::open(path)?;
    let total_len = file.metadata()?.len();
    let mut header = [0u8; HEADER_LEN];
    file.read_exact(&mut header)?;
    Ok(parse_header_bytes(&header, total_len)?.main_file_id)
}

/// Reads and decompresses the pre-encoded `unbound_scene` document blob from a `.umesh` buffer.
pub fn read_docs_blob(bytes: &[u8]) -> Result<Vec<u8>> {
    let h = parse_header(bytes)?;
    decompress_docs_blob(h.flags, &bytes[HEADER_LEN..HEADER_LEN + h.docs_len])
}

/// Reads and decompresses only the header and document blob from a `.umesh` file on disk.
pub fn read_docs_blob_from_file(path: &Path) -> Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let total_len = file.metadata()?.len();
    let mut header = [0u8; HEADER_LEN];
    file.read_exact(&mut header)?;
    let h = parse_header_bytes(&header, total_len)?;
    let mut docs = vec![0u8; h.docs_len];
    file.read_exact(&mut docs)?;
    decompress_docs_blob(h.flags, &docs)
}

/// Borrowed raw mesh geometry channels + non-geometry JSON metadata for `UMB1` binary encoding.
pub struct BinaryMeshInput<'a> {
    pub positions: &'a [[f32; 3]],
    pub normals: &'a [[f32; 3]],
    pub tangents: &'a [[f32; 4]],
    pub colors: &'a [[f32; 4]],
    pub uvs: &'a [Vec<[f32; 2]>],
    pub submeshes: &'a [Vec<u32>],
    pub meta_json: &'a [u8],
}

/// Zero-copy view of a decoded `UMB1` binary mesh payload.
pub struct DecodedBinaryMesh<'a> {
    pub positions: &'a [u8],
    pub normals: &'a [u8],
    pub tangents: &'a [u8],
    pub colors: &'a [u8],
    pub uvs: Vec<&'a [u8]>,
    pub submeshes: Vec<&'a [u8]>,
    pub meta_json: &'a [u8],
}

/// Returns `true` when a decompressed `.umesh` mesh payload uses the binary `UMB1` encoding.
pub fn is_binary_mesh(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && &bytes[..4] == UMB1_MAGIC
}

/// Encodes mesh geometry channels in compact little-endian binary (`UMB1`) plus trailing
/// non-geometry metadata JSON so GPU uploads skip JSON parsing and Base64 decoding completely.
pub fn encode_binary_mesh(input: &BinaryMeshInput<'_>) -> Result<Vec<u8>> {
    fn write_len_prefixed(out: &mut Vec<u8>, bytes: &[u8], label: &str) -> Result<()> {
        let len: u32 = bytes
            .len()
            .try_into()
            .with_context(|| format!("UMB1 {label} exceeds 4 GiB"))?;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(bytes);
        Ok(())
    }
    fn write_floats<const N: usize>(
        out: &mut Vec<u8>,
        items: &[[f32; N]],
        label: &str,
    ) -> Result<()> {
        let byte_len = items
            .len()
            .checked_mul(N * 4)
            .with_context(|| format!("UMB1 {label} byte length overflow"))?;
        let len: u32 = byte_len
            .try_into()
            .with_context(|| format!("UMB1 {label} exceeds 4 GiB"))?;
        out.extend_from_slice(&len.to_le_bytes());
        for item in items {
            for v in item {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        Ok(())
    }

    let approx = 4
        + 4 * 4
        + input.positions.len() * 12
        + input.normals.len() * 12
        + input.tangents.len() * 16
        + input.colors.len() * 16
        + input.uvs.iter().map(|u| 4 + u.len() * 8).sum::<usize>()
        + input
            .submeshes
            .iter()
            .map(|s| 4 + s.len() * 4)
            .sum::<usize>()
        + 12
        + input.meta_json.len();
    let mut out = Vec::with_capacity(approx);
    out.extend_from_slice(UMB1_MAGIC);
    write_floats(&mut out, input.positions, "positions")?;
    write_floats(&mut out, input.normals, "normals")?;
    write_floats(&mut out, input.tangents, "tangents")?;
    write_floats(&mut out, input.colors, "colors")?;

    let uv_count: u32 = input
        .uvs
        .len()
        .try_into()
        .context("UMB1 uv channel count exceeds u32::MAX")?;
    out.extend_from_slice(&uv_count.to_le_bytes());
    for uv in input.uvs {
        write_floats(&mut out, uv, "uv")?;
    }

    let sm_count: u32 = input
        .submeshes
        .len()
        .try_into()
        .context("UMB1 submesh count exceeds u32::MAX")?;
    out.extend_from_slice(&sm_count.to_le_bytes());
    for sm in input.submeshes {
        let byte_len = sm
            .len()
            .checked_mul(4)
            .context("UMB1 submesh byte length overflow")?;
        let len: u32 = byte_len.try_into().context("UMB1 submesh exceeds 4 GiB")?;
        out.extend_from_slice(&len.to_le_bytes());
        for idx in sm {
            out.extend_from_slice(&idx.to_le_bytes());
        }
    }

    write_len_prefixed(&mut out, input.meta_json, "meta_json")?;
    Ok(out)
}

/// Validates and slices a `UMB1` binary mesh payload without copying channel bytes.
pub fn decode_binary_mesh(bytes: &[u8]) -> Result<DecodedBinaryMesh<'_>> {
    if !is_binary_mesh(bytes) {
        bail!("invalid UMB1 magic");
    }
    let mut pos = 4usize;
    let read_u32 = |pos: &mut usize| -> Result<u32> {
        let end = pos.checked_add(4).context("UMB1 offset overflow")?;
        let slice = bytes.get(*pos..end).context("truncated UMB1 u32")?;
        *pos = end;
        Ok(u32::from_le_bytes(slice.try_into().unwrap()))
    };
    let read_slice = |pos: &mut usize| -> Result<&[u8]> {
        let len = read_u32(pos)? as usize;
        let end = pos.checked_add(len).context("UMB1 slice overflow")?;
        let slice = bytes.get(*pos..end).context("truncated UMB1 slice")?;
        *pos = end;
        Ok(slice)
    };

    let positions = read_slice(&mut pos)?;
    let normals = read_slice(&mut pos)?;
    let tangents = read_slice(&mut pos)?;
    let colors = read_slice(&mut pos)?;

    let uv_count = read_u32(&mut pos)? as usize;
    if uv_count > 64 {
        bail!("UMB1 uv channel count {uv_count} exceeds limit");
    }
    let mut uvs = Vec::with_capacity(uv_count);
    for _ in 0..uv_count {
        uvs.push(read_slice(&mut pos)?);
    }

    let sm_count = read_u32(&mut pos)? as usize;
    if sm_count > 65536 {
        bail!("UMB1 submesh count {sm_count} exceeds limit");
    }
    let mut submeshes = Vec::with_capacity(sm_count);
    for _ in 0..sm_count {
        submeshes.push(read_slice(&mut pos)?);
    }

    let meta_json = read_slice(&mut pos)?;
    Ok(DecodedBinaryMesh {
        positions,
        normals,
        tangents,
        colors,
        uvs,
        submeshes,
        meta_json,
    })
}

fn encode_base64_standard(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        let n = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Expands a `UMB1` binary mesh payload into the canonical `model-mesh` JSON object for CPU
/// readback callers (`isReadable`, `MeshCollider`, `SkinnedMeshRenderer` bone weights).
pub fn binary_mesh_to_json(bytes: &[u8]) -> Result<Vec<u8>> {
    let decoded = decode_binary_mesh(bytes)?;
    let mut obj: serde_json::Map<String, serde_json::Value> = if decoded.meta_json.is_empty() {
        serde_json::Map::new()
    } else {
        serde_json::from_slice(decoded.meta_json).context("invalid UMB1 metadata JSON")?
    };
    obj.insert(
        "positions".into(),
        serde_json::Value::String(encode_base64_standard(decoded.positions)),
    );
    obj.insert(
        "normals".into(),
        serde_json::Value::String(encode_base64_standard(decoded.normals)),
    );
    obj.insert(
        "tangents".into(),
        serde_json::Value::String(encode_base64_standard(decoded.tangents)),
    );
    obj.insert(
        "colors".into(),
        serde_json::Value::String(encode_base64_standard(decoded.colors)),
    );
    obj.insert(
        "uvs".into(),
        serde_json::Value::Array(
            decoded
                .uvs
                .iter()
                .map(|u| serde_json::Value::String(encode_base64_standard(u)))
                .collect(),
        ),
    );
    obj.insert(
        "submeshes".into(),
        serde_json::Value::Array(
            decoded
                .submeshes
                .iter()
                .map(|s| serde_json::Value::String(encode_base64_standard(s)))
                .collect(),
        ),
    );
    Ok(serde_json::to_vec(&serde_json::Value::Object(obj))?)
}

/// Decompresses and returns the raw mesh chunk payload (`UMB1` binary or legacy JSON) for `index`.
pub fn read_mesh_payload(bytes: &[u8], index: usize) -> Result<Vec<u8>> {
    let h = parse_header(bytes)?;
    if index >= h.mesh_count {
        bail!("no such mesh {index} (umesh has {} mesh(es))", h.mesh_count);
    }
    let entry_off = HEADER_LEN + h.docs_len + index * 8;
    let off = u32::from_le_bytes(bytes[entry_off..entry_off + 4].try_into()?) as usize;
    let len = u32::from_le_bytes(bytes[entry_off + 4..entry_off + 8].try_into()?) as usize;
    let end = off.checked_add(len).context("umesh mesh slice overflow")?;
    let compressed = bytes
        .get(off..end)
        .context("truncated .umesh mesh payload")?;
    decompress_mesh_chunk(h.flags, compressed, index)
}

/// Seeks directly to the directory entry and decompresses the raw mesh payload (`UMB1` or JSON).
pub fn read_mesh_payload_from_file(path: &Path, index: usize) -> Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let total_len = file.metadata()?.len();
    let mut header = [0u8; HEADER_LEN];
    file.read_exact(&mut header)?;
    let h = parse_header_bytes(&header, total_len)?;
    if index >= h.mesh_count {
        bail!("no such mesh {index} (umesh has {} mesh(es))", h.mesh_count);
    }
    let entry_off = (HEADER_LEN as u64) + (h.docs_len as u64) + (index as u64) * 8;
    file.seek(SeekFrom::Start(entry_off))?;
    let mut entry = [0u8; 8];
    file.read_exact(&mut entry)?;
    let off = u32::from_le_bytes(entry[0..4].try_into()?) as u64;
    let len = u32::from_le_bytes(entry[4..8].try_into()?) as usize;
    let end = off
        .checked_add(len as u64)
        .context("umesh mesh slice overflow")?;
    if end > total_len {
        bail!("truncated .umesh mesh payload");
    }
    file.seek(SeekFrom::Start(off))?;
    let mut compressed = vec![0u8; len];
    file.read_exact(&mut compressed)?;
    decompress_mesh_chunk(h.flags, &compressed, index)
}

/// Decompresses and returns the `model-mesh` JSON bytes for mesh `index`, expanding `UMB1`
/// binary payloads on demand.
pub fn read_mesh_json(bytes: &[u8], index: usize) -> Result<Vec<u8>> {
    let payload = read_mesh_payload(bytes, index)?;
    if is_binary_mesh(&payload) {
        binary_mesh_to_json(&payload)
    } else {
        Ok(payload)
    }
}

/// Seeks directly to the directory entry and returns `model-mesh` JSON bytes for mesh `index`,
/// expanding `UMB1` binary payloads on demand.
pub fn read_mesh_json_from_file(path: &Path, index: usize) -> Result<Vec<u8>> {
    let payload = read_mesh_payload_from_file(path, index)?;
    if is_binary_mesh(&payload) {
        binary_mesh_to_json(&payload)
    } else {
        Ok(payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn umesh_round_trips_docs_and_indexed_meshes() {
        let docs = b"binary-encoded-docs-payload";
        let m0 = br#"{"name":"MeshA","vertexCount":3,"readable":false}"#.to_vec();
        let m1 = br#"{"name":"MeshB","vertexCount":6,"readable":true}"#.to_vec();
        let encoded = encode(919132149155446097, docs, &[m0.clone(), m1.clone()]).unwrap();

        assert!(is_umesh(&encoded));
        assert_eq!(read_main_file_id(&encoded).unwrap(), 919132149155446097);
        assert_eq!(read_docs_blob(&encoded).unwrap(), docs);
        assert_eq!(read_mesh_json(&encoded, 0).unwrap(), m0);
        assert_eq!(read_mesh_json(&encoded, 1).unwrap(), m1);
        assert!(read_mesh_json(&encoded, 2).is_err());

        let tmp =
            std::env::temp_dir().join(format!("unbound_umesh_test_{}.umesh", std::process::id()));
        std::fs::write(&tmp, &encoded).unwrap();
        assert_eq!(
            read_main_file_id_from_file(&tmp).unwrap(),
            919132149155446097
        );
        assert_eq!(read_docs_blob_from_file(&tmp).unwrap(), docs);
        assert_eq!(read_mesh_json_from_file(&tmp, 0).unwrap(), m0);
        assert_eq!(read_mesh_json_from_file(&tmp, 1).unwrap(), m1);
        assert!(read_mesh_json_from_file(&tmp, 2).is_err());
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn umesh_rejects_bad_magic_version_and_oversized_decompression() {
        assert!(!is_umesh(b"NOT!"));
        assert!(read_docs_blob(b"NOT!").is_err());
        let mut bad = encode(1, b"x", &[b"{}".to_vec()]).unwrap();
        bad[4] = 99;
        assert!(read_docs_blob(&bad).is_err());

        // Corrupt prepended LZ4 uncompressed size for docs blob to exceed MAX_DECOMPRESSED_DOCS_BYTES.
        let mut huge_docs = encode(1, b"x", &[b"{}".to_vec()]).unwrap();
        huge_docs[HEADER_LEN..HEADER_LEN + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read_docs_blob(&huge_docs).is_err());

        // Corrupt prepended LZ4 uncompressed size for mesh payload to exceed MAX_DECOMPRESSED_MESH_BYTES.
        let mut huge = encode(1, b"x", &[b"{}".to_vec()]).unwrap();
        let docs_len = u32::from_le_bytes(huge[16..20].try_into().unwrap()) as usize;
        let off = u32::from_le_bytes(
            huge[HEADER_LEN + docs_len..HEADER_LEN + docs_len + 4]
                .try_into()
                .unwrap(),
        ) as usize;
        huge[off..off + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read_mesh_json(&huge, 0).is_err());
    }

    #[test]
    fn umesh_compresses_repetitive_docs_blob() {
        let mut docs = b"UYB2".to_vec();
        for _ in 0..512 {
            docs.extend_from_slice(b"AnimationClip\0m_RotationCurves\0m_PositionCurves\0");
        }
        let encoded = encode(100000, &docs, &[]).unwrap();
        assert!(
            encoded.len() < docs.len() / 4,
            "expected >4x docs compression in .umesh v2, got {} -> {}",
            docs.len(),
            encoded.len()
        );
        assert_eq!(read_docs_blob(&encoded).unwrap(), docs);
    }

    #[test]
    fn umesh_preserves_normals_bone_weights_and_bindposes() {
        let docs = b"skinned-model-docs";
        let payload = br#"{
            "name": "HeroMesh",
            "vertexCount": 2,
            "positions": "AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAA",
            "normals": "AAAAAAAAgD8AAAAAAAAAAAAAgD8AAAAA",
            "boneWeights": "AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAAQAAAAAAAAAAAACAPwAAAAAAAAAAAAAA",
            "bindPoses": "AACAPwAAAAAAAAAAAAAAAAAAAAAAAIA/AAAAAAAAAAAAAAAAAAAAAAAAgD8AAAAAAAAAAAAAAAAAAAAAAACAPw==",
            "readable": false
        }"#
        .to_vec();
        let encoded = encode(123456, docs, &[payload.clone()]).unwrap();
        let decoded = read_mesh_json(&encoded, 0).unwrap();
        assert_eq!(decoded, payload);
        let parsed: serde_json::Value = serde_json::from_slice(&decoded).unwrap();
        assert_eq!(parsed["name"], "HeroMesh");
        assert!(!parsed["normals"].as_str().unwrap().is_empty());
        assert!(!parsed["boneWeights"].as_str().unwrap().is_empty());
        assert!(!parsed["bindPoses"].as_str().unwrap().is_empty());
    }

    #[test]
    fn umesh_preserves_tangents_uv0_to_uv7_blendshapes_and_submeshes() {
        let docs = b"full-featured-model-docs";
        let payload = br#"{
            "name": "FullMesh",
            "vertexCount": 3,
            "positions": "AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAgD8AAAAAAAAA",
            "normals": "AAAAAAAAgD8AAAAAAAAAAAAAgD8AAAAAAAAAAAAAgD8AAAAA",
            "tangents": "AACAPwAAAAAAAAAAAACAPwAAgD8AAAAAAAAAAAAAgD8AAIA/AAAAAAAAAAAAgD8=",
            "uvs": [
                "AAAAAAAAAACAPwAAAAAAAAAAAACAPwAA",
                "AACAPwAAAAAAAAAAAAAAgD8AAAAAAAAA",
                "AAAAAAAAgD8AAAAAAAAAAAAAgD8AAAAA",
                "AACAPwAAgD8AAAAAAACAPwAAgD8AAAAA",
                "AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAA",
                "AAAAAAAAAACAPwAAAAAAAAAAAAAAgD8A",
                "AACAPwAAAAAAAAAAAACAPwAAAAAAAAAA",
                "AAAAAAAAgD8AAAAAAACAPwAAgD8AAAAA"
            ],
            "submeshes": [[0, 1, 2], [2, 1, 0]],
            "blendShapes": [
                {
                    "name": "Smile",
                    "frames": [{"weight": 100.0, "deltaVertices": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}]
                }
            ],
            "readable": true
        }"#
        .to_vec();
        let encoded = encode(4300000, docs, &[payload.clone()]).unwrap();
        let decoded = read_mesh_json(&encoded, 0).unwrap();
        assert_eq!(decoded, payload);
        let parsed: serde_json::Value = serde_json::from_slice(&decoded).unwrap();
        assert!(!parsed["tangents"].as_str().unwrap().is_empty());
        assert_eq!(parsed["uvs"].as_array().unwrap().len(), 8);
        assert_eq!(parsed["submeshes"].as_array().unwrap().len(), 2);
        assert_eq!(parsed["blendShapes"][0]["name"], "Smile");
    }

    #[test]
    fn umb1_binary_mesh_round_trips_and_expands_to_json() {
        let positions = [[0.0f32, 1.0, 2.0], [3.0, 4.0, 5.0], [6.0, 7.0, 8.0]];
        let normals = [[0.0f32, 0.0, 1.0]; 3];
        let tangents = [[1.0f32, 0.0, 0.0, 1.0]; 3];
        let colors = [[1.0f32, 0.5, 0.0, 1.0]; 3];
        let uvs = vec![vec![[0.0f32, 0.0], [1.0, 0.0], [0.5, 1.0]]];
        let submeshes = vec![vec![0u32, 1, 2]];
        let meta = br#"{"name":"Tri","vertexCount":3,"readable":true,"boundsMin":[0,1,2],"boundsMax":[6,7,8]}"#;
        let payload = encode_binary_mesh(&BinaryMeshInput {
            positions: &positions,
            normals: &normals,
            tangents: &tangents,
            colors: &colors,
            uvs: &uvs,
            submeshes: &submeshes,
            meta_json: meta,
        })
        .unwrap();
        assert!(is_binary_mesh(&payload));
        let container = encode(4300000, b"UYB2", &[payload.clone()]).unwrap();
        let raw = read_mesh_payload(&container, 0).unwrap();
        assert_eq!(raw, payload);

        let dec = decode_binary_mesh(&raw).unwrap();
        assert_eq!(dec.positions.len(), 36);
        assert_eq!(dec.normals.len(), 36);
        assert_eq!(dec.tangents.len(), 48);
        assert_eq!(dec.colors.len(), 48);
        assert_eq!(dec.uvs.len(), 1);
        assert_eq!(dec.uvs[0].len(), 24);
        assert_eq!(dec.submeshes.len(), 1);
        assert_eq!(dec.submeshes[0].len(), 12);

        let expanded = read_mesh_json(&container, 0).unwrap();
        let val: serde_json::Value = serde_json::from_slice(&expanded).unwrap();
        assert_eq!(val["name"], "Tri");
        assert_eq!(val["readable"], true);
        assert!(!val["positions"].as_str().unwrap().is_empty());
        assert_eq!(val["uvs"].as_array().unwrap().len(), 1);
        assert_eq!(val["submeshes"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn umesh_v4_umb2_preserves_bit_exact_floats_and_handles_u16_and_u32_submeshes() {
        // Include NaN, negative zero, subnormal, and large vertex indices (> u16::MAX).
        let n_verts = 256usize;
        let mut positions = Vec::with_capacity(n_verts);
        let mut normals = Vec::with_capacity(n_verts);
        let mut uvs0 = Vec::with_capacity(n_verts);
        for i in 0..n_verts {
            let f = i as f32 * 0.125;
            positions.push([f, -0.0f32, f * 0.5 + 1e-40]);
            normals.push([0.0, 1.0, 0.0]);
            uvs0.push([f / 32.0, 1.0 - f / 32.0]);
        }
        positions[7] = [
            f32::from_bits(0x7fc0_1234),
            -f32::INFINITY,
            f32::MIN_POSITIVE,
        ];
        let submeshes = vec![
            (0..150u32).collect::<Vec<u32>>(),       // <= u16::MAX -> u16 path
            vec![0u32, 65535, 65536, 120_000, 1, 2], // > u16::MAX -> u32 path
        ];
        let payload = encode_binary_mesh(&BinaryMeshInput {
            positions: &positions,
            normals: &normals,
            tangents: &[],
            colors: &[],
            uvs: &[uvs0],
            submeshes: &submeshes,
            meta_json: br#"{"name":"MixedIndices","vertexCount":256}"#,
        })
        .unwrap();

        let encoded = encode(4300000, b"UYB2_docs", &[payload.clone()]).unwrap();
        // v4 UMB2 + LZ4HC should compress significantly vs raw UMB1.
        assert!(encoded.len() < payload.len());
        let decoded = read_mesh_payload(&encoded, 0).unwrap();
        assert_eq!(
            decoded, payload,
            "v4 UMB2 round-trip must be bit-for-bit identical to UMB1 (including NaN bits and u32 indices)"
        );

        // Verify legacy v3 LZ4 container remains readable.
        let v3_docs = lz4_flex::compress_prepend_size(b"UYB2_legacy");
        let v3_mesh = lz4_flex::compress_prepend_size(&payload);
        let mut v3 = Vec::new();
        v3.extend_from_slice(UMESH_MAGIC);
        v3.extend_from_slice(&3u16.to_le_bytes());
        v3.extend_from_slice(&0u16.to_le_bytes());
        v3.extend_from_slice(&4300000i64.to_le_bytes());
        v3.extend_from_slice(&(v3_docs.len() as u32).to_le_bytes());
        v3.extend_from_slice(&1u32.to_le_bytes());
        v3.extend_from_slice(&v3_docs);
        let off = (HEADER_LEN + v3_docs.len() + 8) as u32;
        v3.extend_from_slice(&off.to_le_bytes());
        v3.extend_from_slice(&(v3_mesh.len() as u32).to_le_bytes());
        v3.extend_from_slice(&v3_mesh);
        assert_eq!(read_docs_blob(&v3).unwrap(), b"UYB2_legacy");
        assert_eq!(read_mesh_payload(&v3, 0).unwrap(), payload);
    }
}
