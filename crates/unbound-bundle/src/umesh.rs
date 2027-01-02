//! Packed model container (`.umesh`) for standalone mobile builds.
//!
//! Stores a host-imported model's binary-encoded Unity documents (`unbound_scene::encode_documents`,
//! covering `GameObject`, `Transform`, `Mesh`, `Material`, `SkinnedMeshRenderer`, `AnimationClip`,
//! and `Avatar`) alongside LZ4-compressed `model-mesh` JSON payloads for O(1) indexed mesh lookup
//! at runtime without shipping `ufbx` or raw `.fbx`/`.obj` sources.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use anyhow::{Context, Result, bail};

pub const UMESH_MAGIC: &[u8; 4] = b"UMSH";
/// Current `.umesh` container version. Version 8 adds compact `boneWeights`
/// (`ATTR_MODE_COMPACT_BONE_WEIGHTS`: packed active-influence tags, `u8`/`u16`/`i32` bone indices,
/// and lossless `u8`/`f32` or `UMB4` `UNorm16` weights) and sparse `blendShapes`
/// (`ATTR_MODE_SPARSE_VEC3`: delta-varint non-zero vertex indices with lossless `UMB3` or `UMB4`
/// `UNorm16-AABB` deltas) inside `UMB3`/`UMB4` metadata blobs. Version 7 added compact `UMB4`
/// channel-compressed geometry chunks honoring Unity's `VertexChannelCompressionMask` and
/// `ModelImporter.meshCompression` on non-readable meshes while keeping `isReadable == true`
/// meshes lossless `UMB3`. Version 6 added the O(1)-seekable deduplicated binary animation clip
/// section (`HEADER_FLAG_HAS_CLIPS`, `UMC2`). Readers remain 100% backwards-compatible with
/// versions 2 (JSON), 3 (`UMB1` LZ4), 4 (`UMB2` LZ4/Deflate), 5 (`UMB3` LZ4/Deflate/Raw), 6
/// (`UMB3` + `UMC2` clips), and 7 (`UMB4` geometry).
pub const UMESH_FORMAT_VERSION: u16 = 8;
/// Magic prefix for a binary mesh chunk inside a `.umesh` container (`UMB1`).
pub const UMB1_MAGIC: &[u8; 4] = b"UMB1";
/// Legacy v4 wire magic for byte-plane-shuffled + `u16`-index-compacted binary mesh chunks.
const UMB2_MAGIC: &[u8; 4] = b"UMB2";
/// Wire magic for lossless adaptive component-delta + triangle-varint + Base64-compacted chunks.
pub const UMB3_MAGIC: &[u8; 4] = b"UMB3";
/// Wire magic for v7+ channel-compressed geometry chunks (`VertexChannelCompressionMask` /
/// `ModelImporter.meshCompression` on non-readable meshes).
pub const UMB4_MAGIC: &[u8; 4] = b"UMB4";

/// Unity's default `PlayerSettings.vertexChannelCompressionMask` (`4054` / `0xFD6`: Normal,
/// Tangent, TexCoord0, and TexCoord2..TexCoord7 enabled; Position, Color, and TexCoord1 off).
pub const DEFAULT_VERTEX_CHANNEL_COMPRESSION_MASK: u32 = 4054;
/// `VertexAttribute.Position` bit in `PlayerSettings.vertexChannelCompressionMask`.
pub const VERTEX_CHANNEL_POSITION: u32 = 1 << 0;
/// `VertexAttribute.Normal` bit in `PlayerSettings.vertexChannelCompressionMask`.
pub const VERTEX_CHANNEL_NORMAL: u32 = 1 << 1;
/// `VertexAttribute.Tangent` bit in `PlayerSettings.vertexChannelCompressionMask`.
pub const VERTEX_CHANNEL_TANGENT: u32 = 1 << 2;
/// `VertexAttribute.Color` bit in `PlayerSettings.vertexChannelCompressionMask`.
pub const VERTEX_CHANNEL_COLOR: u32 = 1 << 3;

/// Returns the `PlayerSettings.vertexChannelCompressionMask` bit for UV channel `ch` (`0..8`).
#[inline]
pub const fn vertex_channel_texcoord(ch: usize) -> u32 {
    if ch < 8 { 1u32 << (4 + ch) } else { 0 }
}

/// Per-model encoding policy controlling `UMB4` vertex channel compression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshEncodeOptions {
    /// `ModelImporter.isReadable`: readable meshes always remain lossless `f32` (`UMB3`).
    pub is_readable: bool,
    /// `PlayerSettings.vertexChannelCompressionMask` (Unity default `4054` / `0xFD6`).
    pub vertex_channel_compression_mask: u32,
    /// `ModelImporter.meshCompression` (`0 = Off, 1 = Low, 2 = Medium, 3 = High`).
    pub mesh_compression: u8,
}

impl MeshEncodeOptions {
    /// Lossless `UMB3` encoding (`is_readable = true`, no channel compression).
    pub const fn lossless() -> Self {
        Self {
            is_readable: true,
            vertex_channel_compression_mask: 0,
            mesh_compression: 0,
        }
    }

    /// Returns true when compact `UMB4` channel encoding may be applied.
    #[inline]
    pub const fn should_compress(&self) -> bool {
        !self.is_readable
            && (self.vertex_channel_compression_mask != 0 || self.mesh_compression > 0)
    }
}

impl Default for MeshEncodeOptions {
    fn default() -> Self {
        Self::lossless()
    }
}
/// Wire magic for canonical binary model animation clip curve payloads (`UMC1`).
pub const UMC1_MAGIC: &[u8; 4] = b"UMC1";
/// Wire magic for compact lossless `.umesh` v6 animation clip curve payloads (`UMC2`).
pub const UMC2_MAGIC: &[u8; 4] = b"UMC2";
/// Header flag indicating codec-tagged chunk framing (`[u32 uncompressed_len][u8 codec][payload]`).
pub const HEADER_FLAG_CODEC_TAGGED: u16 = 1;
/// Header flag indicating a v6 clip directory (`[u32 clip_count][(u32 off, u32 len); clip_count]`)
/// immediately following the mesh directory.
pub const HEADER_FLAG_HAS_CLIPS: u16 = 1 << 1;
const CHUNK_CODEC_LZ4: u8 = 0;
const CHUNK_CODEC_DEFLATE: u8 = 1;
pub const CHUNK_CODEC_RAW: u8 = 2;
const HEADER_LEN: usize = 24;
/// Upper bound on a single decompressed `model-mesh` JSON payload to prevent OOM aborts on
/// corrupted `.umesh` files.
const MAX_DECOMPRESSED_MESH_BYTES: usize = 128 * 1024 * 1024;
/// Upper bound on a decompressed `.umesh` `UYB2` document blob to prevent OOM aborts on
/// corrupted `.umesh` files.
const MAX_DECOMPRESSED_DOCS_BYTES: usize = 128 * 1024 * 1024;
/// Upper bound on a single decompressed/unpacked `UMC1` animation clip payload to prevent OOM
/// aborts on corrupted `.umesh` files.
const MAX_DECOMPRESSED_CLIP_BYTES: usize = 128 * 1024 * 1024;
const MAX_UMC2_STRINGS: usize = 1_000_000;
const MAX_UMC2_TIME_TABLES: usize = 1_000_000;
const MAX_UMC2_RECORDS: usize = 1_000_000;

const CURVE_KIND_POSITION: u8 = 0;
const CURVE_KIND_ROTATION: u8 = 1;
const CURVE_KIND_SCALE: u8 = 2;
const CURVE_KIND_FLOAT: u8 = 3;
const CURVE_KIND_PARAMETER: u8 = 4;

const CURVE_FLAG_CONSTANT: u8 = 1 << 0;
const CURVE_FLAG_ZERO_SLOPES: u8 = 1 << 1;
const CURVE_FLAG_SYMMETRIC_SLOPES: u8 = 1 << 2;
/// Theoretical upper bound on LZ4 block expansion (`<= 255x` per length byte, padded to 256x + 64B)
/// so tiny corrupted chunks claiming huge uncompressed lengths fail immediately without OOM.
const LZ4_MAX_EXPANSION_RATIO: usize = 256;
const LZ4_MAX_EXPANSION_SLACK: usize = 64;
const DEFLATE_PREALLOC_MULTIPLIER: usize = 16;
const DEFLATE_PREALLOC_MIN: usize = 4096;

const ATTR_MODE_STRIDE4: u8 = 0;
const ATTR_MODE_COMP_SHUF: u8 = 1;
const ATTR_MODE_COMP_ZZSUB: u8 = 2;
/// `UMB4` compact channel modes.
const ATTR_MODE_OCT16_NORMAL: u8 = 10;
const ATTR_MODE_OCT16_TANGENT: u8 = 11;
const ATTR_MODE_SNORM16: u8 = 12;
const ATTR_MODE_FP16: u8 = 13;
const ATTR_MODE_UNORM8: u8 = 14;
const ATTR_MODE_UNORM16_AABB: u8 = 15;
/// `UMB3`/`UMB4` v8 sparse `Vector3` metadata blob (blendshape deltas: non-zero vertex indices +
/// values). Lossless in `UMB3`; optional `UNorm16-AABB` value quantization in `UMB4`.
const ATTR_MODE_SPARSE_VEC3: u8 = 16;
/// `UMB3`/`UMB4` v8 compact `BoneWeight` metadata blob (packed 4-bit per-vertex influence tags,
/// `u8`/`u16`/`i32` slot-planar bone indices, lossless `u8`/`f32` or `UMB4` `UNorm16` weights).
const ATTR_MODE_COMPACT_BONE_WEIGHTS: u8 = 17;

const BONE_IDX_FMT_U8: u8 = 0;
const BONE_IDX_FMT_U16: u8 = 1;
const BONE_IDX_FMT_I32: u8 = 2;

const BONE_WEIGHT_FMT_F32: u8 = 0;
const BONE_WEIGHT_FMT_UNORM16: u8 = 1;
const BONE_WEIGHT_FMT_UNORM8: u8 = 2;

const PACKED_SUBMODE_SHUF: u8 = 0;
const PACKED_SUBMODE_ZZSUB: u8 = 1;

/// Maximum absolute UV/position magnitude eligible for 16-bit half-float / AABB UV compression
/// before falling back to lossless `f32`.
const MAX_COMPACT_UV_ABS: f32 = 2048.0;
/// Maximum per-axis UV span for 16-bit AABB UNorm16 quantization (`128 / 65535 / 2 < 1e-3` max
/// error everywhere in the range, e.g. `2.44e-4` across `[-16, 16]`).
const MAX_UNORM16_UV_SPAN: f32 = 128.0;
/// Maximum finite IEEE-754 binary16 magnitude (`65504.0`).
const MAX_FP16_ABS: f32 = 65504.0;

const SUBMESH_MODE_U32_SHUF: u8 = 0;
const SUBMESH_MODE_TRI_ZZ_VARINT: u8 = 2;

/// Minimum Base64 string byte length inside `meta_json` before `UMB3` extracts and byte-plane-
/// shuffles it into a binary metadata blob (e.g. skinned `boneWeights`/`bindPoses`/`blendShapes`).
const META_B64_MIN_LEN: usize = 128;
const MAX_META_BLOBS: usize = 4096;

/// Base64 decoding lookup table (`0..63` for valid chars, `0xFE` for `'='`, `0xFF` for invalid).
const B64_DECODE_LUT: [u8; 256] = {
    let mut lut = [0xFFu8; 256];
    let mut b = b'A';
    while b <= b'Z' {
        lut[b as usize] = b - b'A';
        b += 1;
    }
    let mut b = b'a';
    while b <= b'z' {
        lut[b as usize] = 26 + (b - b'a');
        b += 1;
    }
    let mut b = b'0';
    while b <= b'9' {
        lut[b as usize] = 52 + (b - b'0');
        b += 1;
    }
    lut[b'+' as usize] = 62;
    lut[b'/' as usize] = 63;
    lut[b'=' as usize] = 0xFE;
    lut
};

#[inline]
fn zz_encode_i32(d: i32) -> u32 {
    ((d << 1) ^ (d >> 31)) as u32
}

#[inline]
fn zz_decode_i32(z: u32) -> i32 {
    ((z >> 1) as i32) ^ -((z & 1) as i32)
}

#[inline]
fn write_varint_u32(mut v: u32, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push((v as u8 & 0x7f) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

#[inline]
fn read_varint_u32(bytes: &[u8], pos: &mut usize) -> Result<u32> {
    let b0 = *bytes.get(*pos).context("truncated UMB3 varint")?;
    *pos += 1;
    if b0 < 0x80 {
        return Ok(u32::from(b0));
    }
    let mut result = u32::from(b0 & 0x7f);
    let mut shift = 7u32;
    loop {
        let b = *bytes.get(*pos).context("truncated UMB3 varint")?;
        *pos += 1;
        if shift == 28 && b > 0x0f {
            bail!("UMB3 varint overflow");
        }
        result |= u32::from(b & 0x7f) << shift;
        if b < 0x80 {
            return Ok(result);
        }
        shift += 7;
    }
}

fn check_lz4_expansion_bound(body_len: usize, uncompressed_len: usize, label: &str) -> Result<()> {
    let max_possible = body_len
        .saturating_mul(LZ4_MAX_EXPANSION_RATIO)
        .saturating_add(LZ4_MAX_EXPANSION_SLACK);
    if uncompressed_len > max_possible {
        bail!(
            ".umesh {label} uncompressed size {uncompressed_len} exceeds max possible LZ4 expansion ({max_possible}) for {body_len}-byte input"
        );
    }
    Ok(())
}

fn encode_base64_into(bytes: &[u8], out: &mut Vec<u8>) {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let b64_len = bytes.len().div_ceil(3) * 4;
    let base = out.len();
    out.resize(base + b64_len, 0);
    let dst = &mut out[base..];
    let mut di = 0usize;
    let mut chunks = bytes.chunks_exact(3);
    for c in chunks.by_ref() {
        let n = (u32::from(c[0]) << 16) | (u32::from(c[1]) << 8) | u32::from(c[2]);
        dst[di] = ALPHABET[(n >> 18) as usize & 63];
        dst[di + 1] = ALPHABET[(n >> 12) as usize & 63];
        dst[di + 2] = ALPHABET[(n >> 6) as usize & 63];
        dst[di + 3] = ALPHABET[n as usize & 63];
        di += 4;
    }
    let rem = chunks.remainder();
    if !rem.is_empty() {
        let b0 = rem[0];
        let b1 = *rem.get(1).unwrap_or(&0);
        let n = (u32::from(b0) << 16) | (u32::from(b1) << 8);
        dst[di] = ALPHABET[(n >> 18) as usize & 63];
        dst[di + 1] = ALPHABET[(n >> 12) as usize & 63];
        dst[di + 2] = if rem.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63]
        } else {
            b'='
        };
        dst[di + 3] = b'=';
    }
}

/// Decodes strict canonical standard Base64 (no whitespace, exact padding, zero unused padding
/// bits) so re-encoding via [`encode_base64_into`] is guaranteed byte-for-byte identical.
fn decode_canonical_base64(b64: &[u8]) -> Option<Vec<u8>> {
    if b64.is_empty() || !b64.len().is_multiple_of(4) {
        return None;
    }
    let pad = if b64.ends_with(b"==") {
        2
    } else if b64.ends_with(b"=") {
        1
    } else {
        0
    };
    let out_len = (b64.len() / 4) * 3 - pad;
    let mut out = Vec::with_capacity(out_len);
    let full_quads = if pad == 0 {
        b64.len() / 4
    } else {
        b64.len() / 4 - 1
    };
    for q in b64[..full_quads * 4].chunks_exact(4) {
        let a = B64_DECODE_LUT[q[0] as usize];
        let b = B64_DECODE_LUT[q[1] as usize];
        let c = B64_DECODE_LUT[q[2] as usize];
        let d = B64_DECODE_LUT[q[3] as usize];
        if (a | b | c | d) >= 64 {
            return None;
        }
        let n = (u32::from(a) << 18) | (u32::from(b) << 12) | (u32::from(c) << 6) | u32::from(d);
        out.push((n >> 16) as u8);
        out.push((n >> 8) as u8);
        out.push(n as u8);
    }
    if pad > 0 {
        let q = &b64[full_quads * 4..];
        let a = B64_DECODE_LUT[q[0] as usize];
        let b = B64_DECODE_LUT[q[1] as usize];
        if (a | b) >= 64 {
            return None;
        }
        if pad == 2 {
            if b & 0x0f != 0 {
                return None; // non-canonical trailing bits
            }
            out.push((a << 2) | (b >> 4));
        } else {
            let c = B64_DECODE_LUT[q[2] as usize];
            if c >= 64 || (c & 0x03) != 0 {
                return None; // non-canonical trailing bits
            }
            let n = (u32::from(a) << 12) | (u32::from(b) << 6) | u32::from(c);
            out.push((n >> 10) as u8);
            out.push((n >> 2) as u8);
        }
    }
    Some(out)
}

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

fn pack_attr_comp(src: &[u8], comps: usize, zzsub: bool, out: &mut Vec<u8>) {
    let stride = comps * 4;
    let verts = src.len() / stride;
    let base = out.len();
    out.resize(base + src.len(), 0);
    for c in 0..comps {
        let comp_base = base + c * verts * 4;
        let (p0, rest) = out[comp_base..comp_base + verts * 4].split_at_mut(verts);
        let (p1, rest) = rest.split_at_mut(verts);
        let (p2, p3) = rest.split_at_mut(verts);
        let mut prev = 0u32;
        for v in 0..verts {
            let off = v * stride + c * 4;
            let val = u32::from_le_bytes([src[off], src[off + 1], src[off + 2], src[off + 3]]);
            let enc = if zzsub {
                let d = val.wrapping_sub(prev) as i32;
                prev = val;
                zz_encode_i32(d)
            } else {
                val
            };
            let b = enc.to_le_bytes();
            p0[v] = b[0];
            p1[v] = b[1];
            p2[v] = b[2];
            p3[v] = b[3];
        }
    }
}

fn unpack_attr_comp(src: &[u8], comps: usize, zzsub: bool, out: &mut Vec<u8>) -> Result<()> {
    let stride = comps
        .checked_mul(4)
        .context("UMB3 component stride overflow")?;
    if stride == 0 || !src.len().is_multiple_of(stride) {
        bail!(
            "UMB3 attribute channel length {} is not a multiple of stride {stride}",
            src.len()
        );
    }
    let verts = src.len() / stride;
    let base = out.len();
    let new_len = base
        .checked_add(src.len())
        .context("UMB3 attribute output overflow")?;
    if new_len > MAX_DECOMPRESSED_MESH_BYTES {
        bail!("UMB3 unpacked mesh size {new_len} exceeds limit {MAX_DECOMPRESSED_MESH_BYTES}");
    }
    out.resize(new_len, 0);
    let dst = &mut out[base..];
    for c in 0..comps {
        let comp_base = c * verts * 4;
        let p0 = &src[comp_base..comp_base + verts];
        let p1 = &src[comp_base + verts..comp_base + verts * 2];
        let p2 = &src[comp_base + verts * 2..comp_base + verts * 3];
        let p3 = &src[comp_base + verts * 3..comp_base + verts * 4];
        let mut prev = 0u32;
        for v in 0..verts {
            let word = u32::from_le_bytes([p0[v], p1[v], p2[v], p3[v]]);
            let val = if zzsub {
                prev = prev.wrapping_add(zz_decode_i32(word) as u32);
                prev
            } else {
                word
            };
            let off = v * stride + c * 4;
            dst[off..off + 4].copy_from_slice(&val.to_le_bytes());
        }
    }
    Ok(())
}

/// Encodes one vertex attribute channel into `[u8 mode][u32 byte_len][payload]`, automatically
/// selecting between component-deinterleaved byte-plane shuffle (`ATTR_MODE_COMP_SHUF`) and
/// ZigZag-delta + byte-plane shuffle (`ATTR_MODE_COMP_ZZSUB`) using a fast LZ4 probe.
fn write_umb3_attr_channel(
    src: &[u8],
    comps: usize,
    out: &mut Vec<u8>,
    scratch_a: &mut Vec<u8>,
    scratch_b: &mut Vec<u8>,
    lz4_scratch: &mut Vec<u8>,
) {
    let stride = comps * 4;
    if src.is_empty() || !src.len().is_multiple_of(stride) || src.len() / stride < 2 {
        out.push(ATTR_MODE_STRIDE4);
        out.extend_from_slice(&(src.len() as u32).to_le_bytes());
        shuffle_stride4(src, out);
        return;
    }
    scratch_a.clear();
    pack_attr_comp(src, comps, false, scratch_a);
    scratch_b.clear();
    pack_attr_comp(src, comps, true, scratch_b);
    let max_lz4 = lz4_flex::block::get_maximum_output_size(src.len());
    if lz4_scratch.len() < max_lz4 {
        lz4_scratch.resize(max_lz4, 0);
    }
    let lz4_a = lz4_flex::block::compress_into(scratch_a, lz4_scratch).unwrap_or(usize::MAX);
    let lz4_b = lz4_flex::block::compress_into(scratch_b, lz4_scratch).unwrap_or(usize::MAX);
    if lz4_b < lz4_a {
        out.push(ATTR_MODE_COMP_ZZSUB);
        out.extend_from_slice(&(src.len() as u32).to_le_bytes());
        out.extend_from_slice(scratch_b);
    } else {
        out.push(ATTR_MODE_COMP_SHUF);
        out.extend_from_slice(&(src.len() as u32).to_le_bytes());
        out.extend_from_slice(scratch_a);
    }
}

fn read_umb3_attr_channel(mode: u8, src: &[u8], comps: usize, out: &mut Vec<u8>) -> Result<()> {
    let new_len = out
        .len()
        .checked_add(src.len())
        .context("UMB3 attribute output overflow")?;
    if new_len > MAX_DECOMPRESSED_MESH_BYTES {
        bail!("UMB3 unpacked mesh size {new_len} exceeds limit {MAX_DECOMPRESSED_MESH_BYTES}");
    }
    match mode {
        ATTR_MODE_STRIDE4 => {
            unshuffle_stride4(src, out);
            Ok(())
        }
        ATTR_MODE_COMP_SHUF => unpack_attr_comp(src, comps, false, out),
        ATTR_MODE_COMP_ZZSUB => unpack_attr_comp(src, comps, true, out),
        other => bail!("unsupported UMB3 attribute mode {other}"),
    }
}

fn pack_submesh_tri_zz_varint(sm: &[u8], out: &mut Vec<u8>) {
    let idx_count = sm.len() / 4;
    let read_idx = |i: usize| -> u32 {
        let o = i * 4;
        u32::from_le_bytes([sm[o], sm[o + 1], sm[o + 2], sm[o + 3]])
    };
    let mut prev_v0 = 0u32;
    let mut i = 0usize;
    while i + 2 < idx_count {
        let v0 = read_idx(i);
        let v1 = read_idx(i + 1);
        let v2 = read_idx(i + 2);
        write_varint_u32(zz_encode_i32(v0.wrapping_sub(prev_v0) as i32), out);
        write_varint_u32(zz_encode_i32(v1.wrapping_sub(v0) as i32), out);
        write_varint_u32(zz_encode_i32(v2.wrapping_sub(v1) as i32), out);
        prev_v0 = v0;
        i += 3;
    }
    let mut prev = prev_v0;
    while i < idx_count {
        let v = read_idx(i);
        write_varint_u32(zz_encode_i32(v.wrapping_sub(prev) as i32), out);
        prev = v;
        i += 1;
    }
}

fn unpack_submesh_tri_zz_varint(
    varint_bytes: &[u8],
    idx_count: usize,
    out: &mut Vec<u8>,
) -> Result<()> {
    // Every varint consumes at least 1 byte, so `idx_count` can never exceed `varint_bytes.len()`.
    if idx_count > varint_bytes.len() {
        bail!(
            "UMB3 submesh index count {idx_count} exceeds varint byte length {}",
            varint_bytes.len()
        );
    }
    let out_bytes = idx_count
        .checked_mul(4)
        .context("UMB3 submesh byte length overflow")?;
    let new_len = out
        .len()
        .checked_add(out_bytes)
        .context("UMB3 submesh output overflow")?;
    if new_len > MAX_DECOMPRESSED_MESH_BYTES {
        bail!("UMB3 unpacked mesh size {new_len} exceeds limit {MAX_DECOMPRESSED_MESH_BYTES}");
    }
    let base = out.len();
    out.resize(new_len, 0);
    let dst = &mut out[base..];

    let mut pos = 0usize;
    let mut prev_v0 = 0u32;
    let mut i = 0usize;
    while i + 2 < idx_count {
        let d0 = zz_decode_i32(read_varint_u32(varint_bytes, &mut pos)?) as u32;
        let v0 = prev_v0.wrapping_add(d0);
        let d1 = zz_decode_i32(read_varint_u32(varint_bytes, &mut pos)?) as u32;
        let v1 = v0.wrapping_add(d1);
        let d2 = zz_decode_i32(read_varint_u32(varint_bytes, &mut pos)?) as u32;
        let v2 = v1.wrapping_add(d2);
        dst[i * 4..i * 4 + 4].copy_from_slice(&v0.to_le_bytes());
        dst[(i + 1) * 4..(i + 1) * 4 + 4].copy_from_slice(&v1.to_le_bytes());
        dst[(i + 2) * 4..(i + 2) * 4 + 4].copy_from_slice(&v2.to_le_bytes());
        prev_v0 = v0;
        i += 3;
    }
    let mut prev = prev_v0;
    while i < idx_count {
        let d = zz_decode_i32(read_varint_u32(varint_bytes, &mut pos)?) as u32;
        prev = prev.wrapping_add(d);
        dst[i * 4..i * 4 + 4].copy_from_slice(&prev.to_le_bytes());
        i += 1;
    }
    if pos != varint_bytes.len() {
        bail!(
            "UMB3 submesh varint trailing bytes (consumed {pos} of {})",
            varint_bytes.len()
        );
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MetaBlobKind {
    Generic,
    BoneWeights,
    BlendShapeVec3,
}

struct MetaB64Blob {
    template_offset: u32,
    comps: u8,
    kind: MetaBlobKind,
    raw: Vec<u8>,
}

/// Scans a JSON byte slice for large canonical Base64 string values (e.g. skinned `boneWeights`,
/// `bindPoses`, blendshape deltas) and replaces them with empty placeholders in `template` while
/// recording exact splice offsets and component strides for lossless reconstruction.
fn extract_meta_b64_blobs(meta_json: &[u8]) -> (Vec<u8>, Vec<MetaB64Blob>) {
    if meta_json.len() < META_B64_MIN_LEN + 8 {
        return (Vec::new(), Vec::new());
    }
    fn scan_json_string(bytes: &[u8], open_quote: usize) -> Option<(usize, usize, bool)> {
        let mut i = open_quote + 1;
        let mut has_escape = false;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' => {
                    has_escape = true;
                    i += 2;
                }
                b'"' => return Some((open_quote + 1, i, has_escape)),
                _ => i += 1,
            }
        }
        None
    }

    let mut template = Vec::new();
    let mut blobs: Vec<MetaB64Blob> = Vec::new();
    let mut copy_cursor = 0usize;
    let mut i = 0usize;
    while i < meta_json.len() {
        if meta_json[i] != b'"' {
            i += 1;
            continue;
        }
        let Some((k_start, k_end, _)) = scan_json_string(meta_json, i) else {
            break;
        };
        let key = &meta_json[k_start..k_end];
        let mut j = k_end + 1;
        while j < meta_json.len() && matches!(meta_json[j], b' ' | b'\t' | b'\r' | b'\n') {
            j += 1;
        }
        if j < meta_json.len() && meta_json[j] == b':' {
            j += 1;
            while j < meta_json.len() && matches!(meta_json[j], b' ' | b'\t' | b'\r' | b'\n') {
                j += 1;
            }
            if j < meta_json.len() && meta_json[j] == b'"' {
                let Some((v_start, v_end, has_escape)) = scan_json_string(meta_json, j) else {
                    break;
                };
                if !has_escape
                    && v_end - v_start >= META_B64_MIN_LEN
                    && blobs.len() < MAX_META_BLOBS
                    && let Some(decoded) = decode_canonical_base64(&meta_json[v_start..v_end])
                {
                    let (comps, kind): (u8, MetaBlobKind) = match key {
                        b"boneWeights" => (8, MetaBlobKind::BoneWeights),
                        b"bindPoses" => (16, MetaBlobKind::Generic),
                        b"deltaVertices" | b"deltaNormals" | b"deltaTangents" | b"vertices"
                        | b"normals" | b"tangents" => (3, MetaBlobKind::BlendShapeVec3),
                        _ => (1, MetaBlobKind::Generic),
                    };
                    if let Ok(offset) = u32::try_from(template.len() + (v_start - copy_cursor)) {
                        template.extend_from_slice(&meta_json[copy_cursor..v_start]);
                        blobs.push(MetaB64Blob {
                            template_offset: offset,
                            comps,
                            kind,
                            raw: decoded,
                        });
                        copy_cursor = v_end;
                    }
                }
                i = v_end + 1;
                continue;
            }
        }
        i = k_end + 1;
    }
    if blobs.is_empty() {
        return (Vec::new(), Vec::new());
    }
    template.extend_from_slice(&meta_json[copy_cursor..]);
    (template, blobs)
}

#[inline]
fn zz_encode_i16(d: i16) -> u16 {
    ((d << 1) ^ (d >> 15)) as u16
}

#[inline]
fn zz_decode_i16(z: u16) -> i16 {
    ((z >> 1) as i16) ^ -((z & 1) as i16)
}

#[inline]
fn zz_encode_i8(d: i8) -> u8 {
    ((d << 1) ^ (d >> 7)) as u8
}

#[inline]
fn zz_decode_i8(z: u8) -> i8 {
    ((z >> 1) as i8) ^ -((z & 1) as i8)
}

#[inline]
fn sign_not_zero(v: f32) -> f32 {
    if v >= 0.0 { 1.0 } else { -1.0 }
}

/// Encodes a unit 3D vector (or `[0, 0, 0]` sentinel) into octahedral SNorm16 (`[u16; 2]`).
#[inline]
fn encode_oct16(n: [f32; 3]) -> [u16; 2] {
    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if len < 1e-6 {
        return [i16::MIN as u16, i16::MIN as u16];
    }
    let inv = 1.0 / len;
    let nx = n[0] * inv;
    let ny = n[1] * inv;
    let nz = n[2] * inv;
    let l1 = nx.abs() + ny.abs() + nz.abs();
    let mut ox = nx / l1;
    let mut oy = ny / l1;
    if nz < 0.0 {
        let rx = (1.0 - oy.abs()) * sign_not_zero(ox);
        let ry = (1.0 - ox.abs()) * sign_not_zero(oy);
        ox = rx;
        oy = ry;
    }
    let qx = (ox.clamp(-1.0, 1.0) * 32767.0).round() as i16;
    let qy = (oy.clamp(-1.0, 1.0) * 32767.0).round() as i16;
    [qx as u16, qy as u16]
}

/// Decodes octahedral SNorm16 (`[u16; 2]`) back into a unit 3D vector (or `[0, 0, 0]` sentinel).
#[inline]
fn decode_oct16(q: [u16; 2]) -> [f32; 3] {
    let qx = q[0] as i16;
    let qy = q[1] as i16;
    if qx == i16::MIN && qy == i16::MIN {
        return [0.0, 0.0, 0.0];
    }
    let ox = (f32::from(qx) / 32767.0).clamp(-1.0, 1.0);
    let oy = (f32::from(qy) / 32767.0).clamp(-1.0, 1.0);
    let nz = 1.0 - ox.abs() - oy.abs();
    let (nx, ny) = if nz < 0.0 {
        (
            (1.0 - oy.abs()) * sign_not_zero(ox),
            (1.0 - ox.abs()) * sign_not_zero(oy),
        )
    } else {
        (ox, oy)
    };
    let len = (nx * nx + ny * ny + nz * nz).sqrt();
    if len > 0.0 {
        let inv = 1.0 / len;
        [nx * inv, ny * inv, nz * inv]
    } else {
        [0.0, 0.0, 1.0]
    }
}

fn pack_u16_comp(vals: &[u16], comps: usize, zzsub: bool, out: &mut Vec<u8>) {
    let verts = vals.len() / comps;
    let base = out.len();
    out.resize(base + vals.len() * 2, 0);
    for c in 0..comps {
        let comp_base = base + c * verts * 2;
        let (p0, p1) = out[comp_base..comp_base + verts * 2].split_at_mut(verts);
        let mut prev = 0u16;
        for v in 0..verts {
            let val = vals[v * comps + c];
            let enc = if zzsub {
                let d = val.wrapping_sub(prev) as i16;
                prev = val;
                zz_encode_i16(d)
            } else {
                val
            };
            let b = enc.to_le_bytes();
            p0[v] = b[0];
            p1[v] = b[1];
        }
    }
}

fn unpack_u16_comp(src: &[u8], comps: usize, zzsub: bool, out: &mut Vec<u16>) -> Result<()> {
    let stride = comps
        .checked_mul(2)
        .context("UMB4 u16 component stride overflow")?;
    if stride == 0 || !src.len().is_multiple_of(stride) {
        bail!(
            "UMB4 u16 payload length {} is not a multiple of stride {stride}",
            src.len()
        );
    }
    let verts = src.len() / stride;
    let count = verts
        .checked_mul(comps)
        .context("UMB4 u16 element count overflow")?;
    out.clear();
    out.resize(count, 0);
    for c in 0..comps {
        let comp_base = c * verts * 2;
        let p0 = &src[comp_base..comp_base + verts];
        let p1 = &src[comp_base + verts..comp_base + verts * 2];
        let mut prev = 0u16;
        for v in 0..verts {
            let word = u16::from_le_bytes([p0[v], p1[v]]);
            let val = if zzsub {
                prev = prev.wrapping_add(zz_decode_i16(word) as u16);
                prev
            } else {
                word
            };
            out[v * comps + c] = val;
        }
    }
    Ok(())
}

fn write_u16_comp_stream(
    vals: &[u16],
    comps: usize,
    out: &mut Vec<u8>,
    scratch_a: &mut Vec<u8>,
    scratch_b: &mut Vec<u8>,
    lz4_scratch: &mut Vec<u8>,
) {
    let verts = vals.len() / comps;
    if verts < 2 {
        out.push(PACKED_SUBMODE_SHUF);
        pack_u16_comp(vals, comps, false, out);
        return;
    }
    scratch_a.clear();
    pack_u16_comp(vals, comps, false, scratch_a);
    scratch_b.clear();
    pack_u16_comp(vals, comps, true, scratch_b);
    let max_lz4 = lz4_flex::block::get_maximum_output_size(scratch_a.len());
    if lz4_scratch.len() < max_lz4 {
        lz4_scratch.resize(max_lz4, 0);
    }
    let lz4_a = lz4_flex::block::compress_into(scratch_a, lz4_scratch).unwrap_or(usize::MAX);
    let lz4_b = lz4_flex::block::compress_into(scratch_b, lz4_scratch).unwrap_or(usize::MAX);
    if lz4_b < lz4_a {
        out.push(PACKED_SUBMODE_ZZSUB);
        out.extend_from_slice(scratch_b);
    } else {
        out.push(PACKED_SUBMODE_SHUF);
        out.extend_from_slice(scratch_a);
    }
}

fn pack_u8_comp(vals: &[u8], comps: usize, zzsub: bool, out: &mut Vec<u8>) {
    let verts = vals.len() / comps;
    let base = out.len();
    out.resize(base + vals.len(), 0);
    for c in 0..comps {
        let dst = &mut out[base + c * verts..base + (c + 1) * verts];
        let mut prev = 0u8;
        for v in 0..verts {
            let val = vals[v * comps + c];
            dst[v] = if zzsub {
                let d = val.wrapping_sub(prev) as i8;
                prev = val;
                zz_encode_i8(d)
            } else {
                val
            };
        }
    }
}

fn unpack_u8_comp(src: &[u8], comps: usize, zzsub: bool, out: &mut Vec<u8>) -> Result<()> {
    if comps == 0 || !src.len().is_multiple_of(comps) {
        bail!(
            "UMB4 u8 payload length {} is not a multiple of comps {comps}",
            src.len()
        );
    }
    let verts = src.len() / comps;
    out.clear();
    out.resize(src.len(), 0);
    for c in 0..comps {
        let plane = &src[c * verts..(c + 1) * verts];
        let mut prev = 0u8;
        for v in 0..verts {
            let b = plane[v];
            let val = if zzsub {
                prev = prev.wrapping_add(zz_decode_i8(b) as u8);
                prev
            } else {
                b
            };
            out[v * comps + c] = val;
        }
    }
    Ok(())
}

fn write_u8_comp_stream(
    vals: &[u8],
    comps: usize,
    out: &mut Vec<u8>,
    scratch_a: &mut Vec<u8>,
    scratch_b: &mut Vec<u8>,
    lz4_scratch: &mut Vec<u8>,
) {
    let verts = vals.len() / comps;
    if verts < 2 {
        out.push(PACKED_SUBMODE_SHUF);
        pack_u8_comp(vals, comps, false, out);
        return;
    }
    scratch_a.clear();
    pack_u8_comp(vals, comps, false, scratch_a);
    scratch_b.clear();
    pack_u8_comp(vals, comps, true, scratch_b);
    let max_lz4 = lz4_flex::block::get_maximum_output_size(scratch_a.len());
    if lz4_scratch.len() < max_lz4 {
        lz4_scratch.resize(max_lz4, 0);
    }
    let lz4_a = lz4_flex::block::compress_into(scratch_a, lz4_scratch).unwrap_or(usize::MAX);
    let lz4_b = lz4_flex::block::compress_into(scratch_b, lz4_scratch).unwrap_or(usize::MAX);
    if lz4_b < lz4_a {
        out.push(PACKED_SUBMODE_ZZSUB);
        out.extend_from_slice(scratch_b);
    } else {
        out.push(PACKED_SUBMODE_SHUF);
        out.extend_from_slice(scratch_a);
    }
}

#[inline]
fn read_le_f32(bytes: &[u8], off: usize) -> f32 {
    f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

fn write_umb4_mode_payload(mode: u8, payload: &[u8], out: &mut Vec<u8>) {
    out.push(mode);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
}

fn write_umb4_snorm16(
    src: &[u8],
    comps: usize,
    out: &mut Vec<u8>,
    scratch_a: &mut Vec<u8>,
    scratch_b: &mut Vec<u8>,
    lz4_scratch: &mut Vec<u8>,
) {
    let count = src.len() / 4;
    let mut q = Vec::with_capacity(count);
    for i in 0..count {
        let v = read_le_f32(src, i * 4);
        let s = (v.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        q.push(s as u16);
    }
    let mut payload = Vec::with_capacity(1 + q.len() * 2);
    write_u16_comp_stream(&q, comps, &mut payload, scratch_a, scratch_b, lz4_scratch);
    write_umb4_mode_payload(ATTR_MODE_SNORM16, &payload, out);
}

fn write_umb4_fp16(
    src: &[u8],
    comps: usize,
    out: &mut Vec<u8>,
    scratch_a: &mut Vec<u8>,
    scratch_b: &mut Vec<u8>,
    lz4_scratch: &mut Vec<u8>,
) {
    let count = src.len() / 4;
    let mut q = Vec::with_capacity(count);
    for i in 0..count {
        q.push(crate::astc_hdr::f32_to_f16(read_le_f32(src, i * 4)));
    }
    let mut payload = Vec::with_capacity(1 + q.len() * 2);
    write_u16_comp_stream(&q, comps, &mut payload, scratch_a, scratch_b, lz4_scratch);
    write_umb4_mode_payload(ATTR_MODE_FP16, &payload, out);
}

fn write_umb4_unorm8(
    src: &[u8],
    comps: usize,
    out: &mut Vec<u8>,
    scratch_a: &mut Vec<u8>,
    scratch_b: &mut Vec<u8>,
    lz4_scratch: &mut Vec<u8>,
) {
    let count = src.len() / 4;
    let mut q = Vec::with_capacity(count);
    for i in 0..count {
        let v = read_le_f32(src, i * 4);
        let b = if v >= 0.0 {
            (v.min(1.0) * 255.0 + 0.5) as u8
        } else {
            0u8
        };
        q.push(b);
    }
    let mut payload = Vec::with_capacity(1 + q.len());
    write_u8_comp_stream(&q, comps, &mut payload, scratch_a, scratch_b, lz4_scratch);
    write_umb4_mode_payload(ATTR_MODE_UNORM8, &payload, out);
}

fn write_umb4_unorm16_aabb(
    src: &[u8],
    comps: usize,
    bits: u8,
    mins: &[f32],
    maxs: &[f32],
    out: &mut Vec<u8>,
    scratch_a: &mut Vec<u8>,
    scratch_b: &mut Vec<u8>,
    lz4_scratch: &mut Vec<u8>,
) {
    let verts = src.len() / (comps * 4);
    let max_q = ((1u32 << bits) - 1) as f64;
    let mut spans = [0.0f64; 4];
    for c in 0..comps {
        spans[c] = f64::from(maxs[c]) - f64::from(mins[c]);
    }
    let mut q = Vec::with_capacity(verts * comps);
    for v in 0..verts {
        for c in 0..comps {
            let val = read_le_f32(src, (v * comps + c) * 4);
            let encoded = if spans[c] <= 0.0 {
                0u16
            } else {
                (((f64::from(val) - f64::from(mins[c])) / spans[c]) * max_q)
                    .round()
                    .clamp(0.0, max_q) as u16
            };
            q.push(encoded);
        }
    }
    let mut payload = Vec::with_capacity(1 + comps * 8 + 1 + q.len() * 2);
    payload.push(bits);
    for c in 0..comps {
        payload.extend_from_slice(&mins[c].to_le_bytes());
    }
    for c in 0..comps {
        payload.extend_from_slice(&maxs[c].to_le_bytes());
    }
    write_u16_comp_stream(&q, comps, &mut payload, scratch_a, scratch_b, lz4_scratch);
    write_umb4_mode_payload(ATTR_MODE_UNORM16_AABB, &payload, out);
}

/// Compresses the Position channel (`comps = 3`) when enabled by `mesh_compression` or
/// `VERTEX_CHANNEL_POSITION`, returning `true` iff a compact mode was emitted.
fn write_umb4_positions(
    src: &[u8],
    opts: MeshEncodeOptions,
    out: &mut Vec<u8>,
    scratch_a: &mut Vec<u8>,
    scratch_b: &mut Vec<u8>,
    lz4_scratch: &mut Vec<u8>,
) -> bool {
    if !src.is_empty() && src.len().is_multiple_of(12) {
        let verts = src.len() / 12;
        if opts.mesh_compression > 0 {
            let mut mins = [f32::INFINITY; 3];
            let mut maxs = [f32::NEG_INFINITY; 3];
            let mut all_ok = true;
            for v in 0..verts {
                for c in 0..3 {
                    let val = read_le_f32(src, v * 12 + c * 4);
                    if !val.is_finite() {
                        all_ok = false;
                        break;
                    }
                    mins[c] = mins[c].min(val);
                    maxs[c] = maxs[c].max(val);
                }
                if !all_ok {
                    break;
                }
            }
            if all_ok
                && (0..3).all(|c| {
                    let span = f64::from(maxs[c]) - f64::from(mins[c]);
                    span.is_finite() && span >= 0.0
                })
            {
                let bits = match opts.mesh_compression {
                    1 => 16,
                    2 => 14,
                    _ => 12,
                };
                write_umb4_unorm16_aabb(
                    src,
                    3,
                    bits,
                    &mins,
                    &maxs,
                    out,
                    scratch_a,
                    scratch_b,
                    lz4_scratch,
                );
                return true;
            }
        } else if opts.vertex_channel_compression_mask & VERTEX_CHANNEL_POSITION != 0 {
            let count = src.len() / 4;
            let all_ok = (0..count).all(|i| {
                let v = read_le_f32(src, i * 4);
                v.is_finite() && v.abs() <= MAX_COMPACT_UV_ABS
            });
            if all_ok {
                write_umb4_fp16(src, 3, out, scratch_a, scratch_b, lz4_scratch);
                return true;
            }
        }
    }
    write_umb3_attr_channel(src, 3, out, scratch_a, scratch_b, lz4_scratch);
    false
}

/// Compresses the Normal channel (`comps = 3`) using octahedral SNorm16 (`4 B/vertex`) for
/// unit/zero normals, falling back to `SNorm16x3` / `FP16x3` / lossless `f32`.
fn write_umb4_normals(
    src: &[u8],
    opts: MeshEncodeOptions,
    out: &mut Vec<u8>,
    scratch_a: &mut Vec<u8>,
    scratch_b: &mut Vec<u8>,
    lz4_scratch: &mut Vec<u8>,
) -> bool {
    if (opts.vertex_channel_compression_mask & VERTEX_CHANNEL_NORMAL != 0
        || opts.mesh_compression > 0)
        && !src.is_empty()
        && src.len().is_multiple_of(12)
    {
        let verts = src.len() / 12;
        let mut all_finite = true;
        let mut all_unit_or_zero = true;
        let mut all_in_snorm = true;
        let mut all_in_fp16 = true;
        for v in 0..verts {
            let x = read_le_f32(src, v * 12);
            let y = read_le_f32(src, v * 12 + 4);
            let z = read_le_f32(src, v * 12 + 8);
            if !x.is_finite() || !y.is_finite() || !z.is_finite() {
                all_finite = false;
                break;
            }
            let max_c = x.abs().max(y.abs()).max(z.abs());
            if max_c > 1.0 {
                all_in_snorm = false;
            }
            if max_c > MAX_FP16_ABS {
                all_in_fp16 = false;
            }
            let len = (x * x + y * y + z * z).sqrt();
            if len >= 1e-6 && (len - 1.0).abs() > 5e-4 {
                all_unit_or_zero = false;
            }
        }
        if all_finite {
            if all_unit_or_zero {
                let mut oct = Vec::with_capacity(verts * 2);
                for v in 0..verts {
                    let q = encode_oct16([
                        read_le_f32(src, v * 12),
                        read_le_f32(src, v * 12 + 4),
                        read_le_f32(src, v * 12 + 8),
                    ]);
                    oct.push(q[0]);
                    oct.push(q[1]);
                }
                let mut payload = Vec::with_capacity(1 + oct.len() * 2);
                write_u16_comp_stream(&oct, 2, &mut payload, scratch_a, scratch_b, lz4_scratch);
                write_umb4_mode_payload(ATTR_MODE_OCT16_NORMAL, &payload, out);
                return true;
            }
            if all_in_snorm {
                write_umb4_snorm16(src, 3, out, scratch_a, scratch_b, lz4_scratch);
                return true;
            }
            if all_in_fp16 {
                write_umb4_fp16(src, 3, out, scratch_a, scratch_b, lz4_scratch);
                return true;
            }
        }
    }
    write_umb3_attr_channel(src, 3, out, scratch_a, scratch_b, lz4_scratch);
    false
}

/// Compresses the Tangent channel (`comps = 4`) using octahedral SNorm16 + packed handedness sign
/// bitset (`4.125 B/vertex`), falling back to `SNorm16x4` / `FP16x4` / lossless `f32`.
fn write_umb4_tangents(
    src: &[u8],
    opts: MeshEncodeOptions,
    out: &mut Vec<u8>,
    scratch_a: &mut Vec<u8>,
    scratch_b: &mut Vec<u8>,
    lz4_scratch: &mut Vec<u8>,
) -> bool {
    if (opts.vertex_channel_compression_mask & VERTEX_CHANNEL_TANGENT != 0
        || opts.mesh_compression > 0)
        && !src.is_empty()
        && src.len().is_multiple_of(16)
    {
        let verts = src.len() / 16;
        let mut all_finite = true;
        let mut all_oct_compatible = true;
        let mut all_in_snorm = true;
        let mut all_in_fp16 = true;
        for v in 0..verts {
            let x = read_le_f32(src, v * 16);
            let y = read_le_f32(src, v * 16 + 4);
            let z = read_le_f32(src, v * 16 + 8);
            let w = read_le_f32(src, v * 16 + 12);
            if !x.is_finite() || !y.is_finite() || !z.is_finite() || !w.is_finite() {
                all_finite = false;
                break;
            }
            let max_c = x.abs().max(y.abs()).max(z.abs()).max(w.abs());
            if max_c > 1.0 {
                all_in_snorm = false;
            }
            if max_c > MAX_FP16_ABS {
                all_in_fp16 = false;
            }
            let len = (x * x + y * y + z * z).sqrt();
            if len < 1e-6 {
                if w != 0.0 && w != 1.0 && w != -1.0 {
                    all_oct_compatible = false;
                }
            } else if (len - 1.0).abs() > 5e-4 || (w != 1.0 && w != -1.0) {
                all_oct_compatible = false;
            }
        }
        if all_finite {
            if all_oct_compatible {
                let mut oct = Vec::with_capacity(verts * 2);
                let mut sign_bitset = vec![0u8; verts.div_ceil(8)];
                for v in 0..verts {
                    let x = read_le_f32(src, v * 16);
                    let y = read_le_f32(src, v * 16 + 4);
                    let z = read_le_f32(src, v * 16 + 8);
                    let w = read_le_f32(src, v * 16 + 12);
                    let len = (x * x + y * y + z * z).sqrt();
                    if len < 1e-6 {
                        let sentinel_y: i16 = if w > 0.0 {
                            1
                        } else if w < 0.0 {
                            -1
                        } else {
                            0
                        };
                        oct.push(i16::MIN as u16);
                        oct.push(sentinel_y as u16);
                    } else {
                        let q = encode_oct16([x, y, z]);
                        oct.push(q[0]);
                        oct.push(q[1]);
                        if w < 0.0 {
                            sign_bitset[v >> 3] |= 1u8 << (v & 7);
                        }
                    }
                }
                let mut payload = Vec::with_capacity(5 + oct.len() * 2 + sign_bitset.len());
                payload.extend_from_slice(&(verts as u32).to_le_bytes());
                write_u16_comp_stream(&oct, 2, &mut payload, scratch_a, scratch_b, lz4_scratch);
                payload.extend_from_slice(&sign_bitset);
                write_umb4_mode_payload(ATTR_MODE_OCT16_TANGENT, &payload, out);
                return true;
            }
            if all_in_snorm {
                write_umb4_snorm16(src, 4, out, scratch_a, scratch_b, lz4_scratch);
                return true;
            }
            if all_in_fp16 {
                write_umb4_fp16(src, 4, out, scratch_a, scratch_b, lz4_scratch);
                return true;
            }
        }
    }
    write_umb3_attr_channel(src, 4, out, scratch_a, scratch_b, lz4_scratch);
    false
}

/// Compresses the Vertex Color channel (`comps = 4`) as `UNorm8` (`4 B/vertex`) when enabled by
/// `VERTEX_CHANNEL_COLOR` / `mesh_compression` (or bit-exact when imported colors are already
/// exact `u8 / 255.0`), falling back to `FP16` for HDR colors or lossless `f32`.
fn write_umb4_colors(
    src: &[u8],
    opts: MeshEncodeOptions,
    out: &mut Vec<u8>,
    scratch_a: &mut Vec<u8>,
    scratch_b: &mut Vec<u8>,
    lz4_scratch: &mut Vec<u8>,
) -> bool {
    if !src.is_empty() && src.len().is_multiple_of(16) {
        let count = src.len() / 4;
        let explicit = opts.vertex_channel_compression_mask & VERTEX_CHANNEL_COLOR != 0
            || opts.mesh_compression > 0;
        let mut all_finite = true;
        let mut all_in_unit = true;
        let mut all_exact_u8 = true;
        let mut all_in_fp16 = true;
        for i in 0..count {
            let v = read_le_f32(src, i * 4);
            if !v.is_finite() {
                all_finite = false;
                break;
            }
            if !(0.0..=1.0).contains(&v) {
                all_in_unit = false;
                all_exact_u8 = false;
            } else if all_exact_u8 {
                let b = (v * 255.0 + 0.5) as u8;
                if (f32::from(b) / 255.0).to_bits() != v.to_bits() {
                    all_exact_u8 = false;
                }
            }
            if v.abs() > MAX_FP16_ABS {
                all_in_fp16 = false;
            }
        }
        if all_finite {
            if all_exact_u8 || (explicit && all_in_unit) {
                write_umb4_unorm8(src, 4, out, scratch_a, scratch_b, lz4_scratch);
                return true;
            }
            if explicit && all_in_fp16 {
                write_umb4_fp16(src, 4, out, scratch_a, scratch_b, lz4_scratch);
                return true;
            }
        }
    }
    write_umb3_attr_channel(src, 4, out, scratch_a, scratch_b, lz4_scratch);
    false
}

/// Compresses UV channel `ch` (`comps = 2`) using 16-bit UNorm16-AABB (`4 B/vertex`, `< 1e-3`
/// error across spans up to `128.0`, e.g. `2.44e-4` across `[-16, 16]`) or `FP16` for larger
/// finite UVs `<= 2048.0`, falling back to lossless `f32` for out-of-range or non-finite UVs.
fn write_umb4_uv(
    src: &[u8],
    ch: usize,
    opts: MeshEncodeOptions,
    out: &mut Vec<u8>,
    scratch_a: &mut Vec<u8>,
    scratch_b: &mut Vec<u8>,
    lz4_scratch: &mut Vec<u8>,
) -> bool {
    let enabled = (opts.vertex_channel_compression_mask & vertex_channel_texcoord(ch) != 0)
        || (opts.mesh_compression > 0 && ch != 1);
    if enabled && !src.is_empty() && src.len().is_multiple_of(8) {
        let verts = src.len() / 8;
        let mut mins = [f32::INFINITY; 2];
        let mut maxs = [f32::NEG_INFINITY; 2];
        let mut all_ok = true;
        for v in 0..verts {
            let u = read_le_f32(src, v * 8);
            let t = read_le_f32(src, v * 8 + 4);
            if !u.is_finite()
                || !t.is_finite()
                || u.abs() > MAX_COMPACT_UV_ABS
                || t.abs() > MAX_COMPACT_UV_ABS
            {
                all_ok = false;
                break;
            }
            mins[0] = mins[0].min(u);
            maxs[0] = maxs[0].max(u);
            mins[1] = mins[1].min(t);
            maxs[1] = maxs[1].max(t);
        }
        if all_ok {
            let span_u = maxs[0] - mins[0];
            let span_v = maxs[1] - mins[1];
            if span_u <= MAX_UNORM16_UV_SPAN && span_v <= MAX_UNORM16_UV_SPAN {
                write_umb4_unorm16_aabb(
                    src,
                    2,
                    16,
                    &mins,
                    &maxs,
                    out,
                    scratch_a,
                    scratch_b,
                    lz4_scratch,
                );
            } else {
                write_umb4_fp16(src, 2, out, scratch_a, scratch_b, lz4_scratch);
            }
            return true;
        }
    }
    write_umb3_attr_channel(src, 2, out, scratch_a, scratch_b, lz4_scratch);
    false
}

/// Decodes one `UMB3`/`UMB4` attribute channel, writing its canonical `UMB1` `[u32 len][f32...]`
/// representation into `out`.
fn read_umb_attr_channel_into_umb1(
    mode: u8,
    payload: &[u8],
    comps: usize,
    allow_compact: bool,
    out: &mut Vec<u8>,
) -> Result<()> {
    let check_out_budget = |out_len: usize, add_bytes: usize| -> Result<u32> {
        let with_hdr = out_len
            .checked_add(4)
            .and_then(|n| n.checked_add(add_bytes))
            .context("UMB4 attribute output overflow")?;
        if with_hdr > MAX_DECOMPRESSED_MESH_BYTES {
            bail!("UMB4 unpacked mesh size {with_hdr} exceeds limit {MAX_DECOMPRESSED_MESH_BYTES}");
        }
        u32::try_from(add_bytes).context("UMB4 channel length exceeds 4 GiB")
    };

    if matches!(
        mode,
        ATTR_MODE_STRIDE4 | ATTR_MODE_COMP_SHUF | ATTR_MODE_COMP_ZZSUB
    ) {
        let len_u32 = check_out_budget(out.len(), payload.len())?;
        out.extend_from_slice(&len_u32.to_le_bytes());
        return read_umb3_attr_channel(mode, payload, comps, out);
    }

    if !allow_compact {
        bail!("unsupported UMB3 attribute mode {mode}");
    }

    let parse_submode = |b: u8| -> Result<bool> {
        match b {
            PACKED_SUBMODE_SHUF => Ok(false),
            PACKED_SUBMODE_ZZSUB => Ok(true),
            other => bail!("unsupported UMB4 packed submode {other}"),
        }
    };

    match mode {
        ATTR_MODE_OCT16_NORMAL => {
            if comps != 3 {
                bail!("UMB4 OCT16_NORMAL requires comps=3, got {comps}");
            }
            let submode = *payload.first().context("truncated UMB4 OCT16_NORMAL")?;
            let zzsub = parse_submode(submode)?;
            let mut oct = Vec::new();
            unpack_u16_comp(&payload[1..], 2, zzsub, &mut oct)?;
            let verts = oct.len() / 2;
            let out_bytes = verts
                .checked_mul(12)
                .context("UMB4 OCT16_NORMAL output overflow")?;
            let len_u32 = check_out_budget(out.len(), out_bytes)?;
            out.extend_from_slice(&len_u32.to_le_bytes());
            out.reserve(out_bytes);
            for v in 0..verts {
                let n = decode_oct16([oct[v * 2], oct[v * 2 + 1]]);
                out.extend_from_slice(&n[0].to_le_bytes());
                out.extend_from_slice(&n[1].to_le_bytes());
                out.extend_from_slice(&n[2].to_le_bytes());
            }
            Ok(())
        }
        ATTR_MODE_OCT16_TANGENT => {
            if comps != 4 {
                bail!("UMB4 OCT16_TANGENT requires comps=4, got {comps}");
            }
            if payload.len() < 5 {
                bail!("truncated UMB4 OCT16_TANGENT header");
            }
            let verts = u32::from_le_bytes(payload[0..4].try_into().unwrap()) as usize;
            let zzsub = parse_submode(payload[4])?;
            let oct_bytes = verts
                .checked_mul(4)
                .context("UMB4 OCT16_TANGENT oct length overflow")?;
            let bitset_len = verts.div_ceil(8);
            let expected_len = 5usize
                .checked_add(oct_bytes)
                .and_then(|n| n.checked_add(bitset_len))
                .context("UMB4 OCT16_TANGENT length overflow")?;
            if payload.len() != expected_len {
                bail!(
                    "UMB4 OCT16_TANGENT length mismatch (expected {expected_len}, got {})",
                    payload.len()
                );
            }
            let out_bytes = verts
                .checked_mul(16)
                .context("UMB4 OCT16_TANGENT output overflow")?;
            let len_u32 = check_out_budget(out.len(), out_bytes)?;
            let mut oct = Vec::new();
            unpack_u16_comp(&payload[5..5 + oct_bytes], 2, zzsub, &mut oct)?;
            let bitset = &payload[5 + oct_bytes..];
            out.extend_from_slice(&len_u32.to_le_bytes());
            out.reserve(out_bytes);
            for v in 0..verts {
                let qx = oct[v * 2] as i16;
                let qy = oct[v * 2 + 1] as i16;
                let t = if qx == i16::MIN {
                    let w = if qy > 0 {
                        1.0f32
                    } else if qy < 0 {
                        -1.0f32
                    } else {
                        0.0f32
                    };
                    [0.0, 0.0, 0.0, w]
                } else {
                    let d = decode_oct16([oct[v * 2], oct[v * 2 + 1]]);
                    let w = if (bitset[v >> 3] >> (v & 7)) & 1 != 0 {
                        -1.0f32
                    } else {
                        1.0f32
                    };
                    [d[0], d[1], d[2], w]
                };
                for f in t {
                    out.extend_from_slice(&f.to_le_bytes());
                }
            }
            Ok(())
        }
        ATTR_MODE_SNORM16 => {
            if comps == 0 || comps > 4 {
                bail!("UMB4 SNORM16 invalid comps {comps}");
            }
            let submode = *payload.first().context("truncated UMB4 SNORM16")?;
            let zzsub = parse_submode(submode)?;
            let mut vals = Vec::new();
            unpack_u16_comp(&payload[1..], comps, zzsub, &mut vals)?;
            let out_bytes = vals
                .len()
                .checked_mul(4)
                .context("UMB4 SNORM16 output overflow")?;
            let len_u32 = check_out_budget(out.len(), out_bytes)?;
            out.extend_from_slice(&len_u32.to_le_bytes());
            out.reserve(out_bytes);
            for q in vals {
                let v = (f32::from(q as i16) / 32767.0).clamp(-1.0, 1.0);
                out.extend_from_slice(&v.to_le_bytes());
            }
            Ok(())
        }
        ATTR_MODE_FP16 => {
            if comps == 0 || comps > 4 {
                bail!("UMB4 FP16 invalid comps {comps}");
            }
            let submode = *payload.first().context("truncated UMB4 FP16")?;
            let zzsub = parse_submode(submode)?;
            let mut vals = Vec::new();
            unpack_u16_comp(&payload[1..], comps, zzsub, &mut vals)?;
            let out_bytes = vals
                .len()
                .checked_mul(4)
                .context("UMB4 FP16 output overflow")?;
            let len_u32 = check_out_budget(out.len(), out_bytes)?;
            out.extend_from_slice(&len_u32.to_le_bytes());
            out.reserve(out_bytes);
            for q in vals {
                let v = crate::astc_hdr::f16_to_f32(q);
                out.extend_from_slice(&v.to_le_bytes());
            }
            Ok(())
        }
        ATTR_MODE_UNORM8 => {
            if comps == 0 || comps > 4 {
                bail!("UMB4 UNORM8 invalid comps {comps}");
            }
            let submode = *payload.first().context("truncated UMB4 UNORM8")?;
            let zzsub = parse_submode(submode)?;
            let mut vals = Vec::new();
            unpack_u8_comp(&payload[1..], comps, zzsub, &mut vals)?;
            let out_bytes = vals
                .len()
                .checked_mul(4)
                .context("UMB4 UNORM8 output overflow")?;
            let len_u32 = check_out_budget(out.len(), out_bytes)?;
            out.extend_from_slice(&len_u32.to_le_bytes());
            out.reserve(out_bytes);
            for b in vals {
                let v = f32::from(b) / 255.0;
                out.extend_from_slice(&v.to_le_bytes());
            }
            Ok(())
        }
        ATTR_MODE_UNORM16_AABB => {
            if comps == 0 || comps > 4 {
                bail!("UMB4 UNORM16_AABB invalid comps {comps}");
            }
            let hdr_len = 1 + comps * 8 + 1;
            if payload.len() < hdr_len {
                bail!("truncated UMB4 UNORM16_AABB header");
            }
            let bits = payload[0];
            if !(1..=16).contains(&bits) {
                bail!("invalid UMB4 UNORM16_AABB bit depth {bits}");
            }
            let mut mins = [0.0f32; 4];
            let mut maxs = [0.0f32; 4];
            for c in 0..comps {
                mins[c] = read_le_f32(payload, 1 + c * 4);
                maxs[c] = read_le_f32(payload, 1 + comps * 4 + c * 4);
                if !mins[c].is_finite() || !maxs[c].is_finite() || maxs[c] < mins[c] {
                    bail!("invalid UMB4 UNORM16_AABB bounds on component {c}");
                }
            }
            let zzsub = parse_submode(payload[1 + comps * 8])?;
            let mut vals = Vec::new();
            unpack_u16_comp(&payload[hdr_len..], comps, zzsub, &mut vals)?;
            let out_bytes = vals
                .len()
                .checked_mul(4)
                .context("UMB4 UNORM16_AABB output overflow")?;
            let len_u32 = check_out_budget(out.len(), out_bytes)?;
            let max_q = (1u32 << bits) - 1;
            let inv_max_q = 1.0 / f64::from(max_q);
            let mut spans = [0.0f64; 4];
            for c in 0..comps {
                spans[c] = f64::from(maxs[c]) - f64::from(mins[c]);
            }
            out.extend_from_slice(&len_u32.to_le_bytes());
            out.reserve(out_bytes);
            let verts = vals.len() / comps;
            for v in 0..verts {
                for c in 0..comps {
                    let q = u32::from(vals[v * comps + c]);
                    if q > max_q {
                        bail!("UMB4 UNORM16_AABB quantized value {q} exceeds max {max_q}");
                    }
                    let decoded = if spans[c] == 0.0 {
                        mins[c]
                    } else {
                        (f64::from(mins[c]) + f64::from(q) * (spans[c] * inv_max_q)) as f32
                    };
                    out.extend_from_slice(&decoded.to_le_bytes());
                }
            }
            Ok(())
        }
        other => bail!("unsupported UMB4 attribute mode {other}"),
    }
}

#[inline]
fn bone_tag_index_count(tag: u8) -> usize {
    match tag {
        0 => 0,
        1 => 1,
        2..=5 => (tag - 1) as usize,
        _ => 0,
    }
}

#[inline]
fn bone_tag_weight_count(tag: u8) -> usize {
    match tag {
        0 | 1 => 0,
        2..=5 => (tag - 1) as usize,
        _ => 0,
    }
}

/// Encodes a blendshape `Vector3` delta array (`verts * 12` bytes) in `ATTR_MODE_SPARSE_VEC3`
/// when smaller than dense storage (or when all deltas are zero, costing 8 bytes).
/// Returns `Some(used_lossy)` when emitted, or `None` to fall back to dense `UMB3` encoding.
fn try_write_meta_sparse_vec3(
    raw: &[u8],
    compact_opts: Option<MeshEncodeOptions>,
    out: &mut Vec<u8>,
    scratch_a: &mut Vec<u8>,
    scratch_b: &mut Vec<u8>,
    lz4_scratch: &mut Vec<u8>,
) -> Option<bool> {
    if raw.is_empty() || !raw.len().is_multiple_of(12) {
        return None;
    }
    let verts = raw.len() / 12;
    let verts_u32 = u32::try_from(verts).ok()?;
    let mut nz_indices: Vec<u32> = Vec::new();
    let mut nz_raw: Vec<u8> = Vec::new();
    for v in 0..verts {
        let slice = &raw[v * 12..v * 12 + 12];
        if slice != [0u8; 12] {
            nz_indices.push(v as u32);
            nz_raw.extend_from_slice(slice);
        }
    }
    let nz_u32 = u32::try_from(nz_indices.len()).ok()?;
    if nz_u32 == 0 {
        let mut payload = [0u8; 8];
        payload[0..4].copy_from_slice(&verts_u32.to_le_bytes());
        write_umb4_mode_payload(ATTR_MODE_SPARSE_VEC3, &payload, out);
        return Some(false);
    }

    let mut idx_buf = Vec::with_capacity(nz_indices.len() * 2);
    let mut prev = 0u32;
    for (i, &idx) in nz_indices.iter().enumerate() {
        let delta = if i == 0 { idx } else { idx - prev - 1 };
        write_varint_u32(delta, &mut idx_buf);
        prev = idx;
    }

    let mut val_buf = Vec::with_capacity(nz_raw.len() + 32);
    let mut used_lossy = false;
    if compact_opts.is_some() {
        let nz_verts = nz_indices.len();
        let mut mins = [f32::INFINITY; 3];
        let mut maxs = [f32::NEG_INFINITY; 3];
        let mut all_finite = true;
        for v in 0..nz_verts {
            for c in 0..3 {
                let val = read_le_f32(&nz_raw, v * 12 + c * 4);
                if !val.is_finite() {
                    all_finite = false;
                    break;
                }
                mins[c] = mins[c].min(val);
                maxs[c] = maxs[c].max(val);
            }
            if !all_finite {
                break;
            }
        }
        if all_finite
            && (0..3).all(|c| {
                let span = f64::from(maxs[c]) - f64::from(mins[c]);
                span.is_finite() && span >= 0.0
            })
        {
            write_umb4_unorm16_aabb(
                &nz_raw,
                3,
                16,
                &mins,
                &maxs,
                &mut val_buf,
                scratch_a,
                scratch_b,
                lz4_scratch,
            );
            used_lossy = true;
        }
    }
    if !used_lossy {
        write_umb3_attr_channel(&nz_raw, 3, &mut val_buf, scratch_a, scratch_b, lz4_scratch);
    }

    let payload_len = 8usize
        .checked_add(4)?
        .checked_add(idx_buf.len())?
        .checked_add(val_buf.len())?;
    if payload_len >= raw.len() {
        return None;
    }
    let idx_len_u32 = u32::try_from(idx_buf.len()).ok()?;
    let payload_len_u32 = u32::try_from(payload_len).ok()?;
    out.push(ATTR_MODE_SPARSE_VEC3);
    out.extend_from_slice(&payload_len_u32.to_le_bytes());
    out.extend_from_slice(&verts_u32.to_le_bytes());
    out.extend_from_slice(&nz_u32.to_le_bytes());
    out.extend_from_slice(&idx_len_u32.to_le_bytes());
    out.extend_from_slice(&idx_buf);
    out.extend_from_slice(&val_buf);
    Some(used_lossy)
}

/// Encodes skinned `boneWeights` (`verts * 32` bytes: 4 `i32` bone indices followed by 4 `f32`
/// weights per vertex) in `ATTR_MODE_COMPACT_BONE_WEIGHTS` when smaller than dense storage.
/// Preserves exact `u8`/`u16`/`i32` indices (with lossless `u16`/`i32` fallback above 255 / 65535
/// or negative indices) and lossless `f32`/`u8` weights in `UMB3` or `UNorm16` weights in `UMB4`.
/// Returns `Some(used_lossy)` when emitted, or `None` to fall back to dense `UMB3` encoding.
fn try_write_meta_compact_bone_weights(
    raw: &[u8],
    compact_opts: Option<MeshEncodeOptions>,
    out: &mut Vec<u8>,
    scratch_a: &mut Vec<u8>,
    scratch_b: &mut Vec<u8>,
    lz4_scratch: &mut Vec<u8>,
) -> Option<bool> {
    if raw.is_empty() || !raw.len().is_multiple_of(32) {
        return None;
    }
    let verts = raw.len() / 32;
    let verts_u32 = u32::try_from(verts).ok()?;
    let mut tags = vec![0u8; verts];
    let mut min_bone = i32::MAX;
    let mut max_bone = i32::MIN;
    let mut total_indices = 0usize;
    let mut total_weights = 0usize;
    let mut all_weights_unit = true;
    let mut all_weights_exact_u8 = true;

    let one_bits = 1.0f32.to_bits();
    for (v, tag_slot) in tags.iter_mut().enumerate() {
        let base = v * 32;
        let mut bones = [0i32; 4];
        let mut weights = [0u32; 4];
        let mut active = 0usize;
        for s in 0..4 {
            let b = i32::from_le_bytes(raw[base + s * 4..base + s * 4 + 4].try_into().unwrap());
            let w_bits = u32::from_le_bytes(
                raw[base + 16 + s * 4..base + 16 + s * 4 + 4]
                    .try_into()
                    .unwrap(),
            );
            bones[s] = b;
            weights[s] = w_bits;
            if b != 0 || w_bits != 0 {
                active = s + 1;
            }
        }
        let tag: u8 = if active == 0 {
            0
        } else if active == 1 && weights[0] == one_bits {
            1
        } else {
            (active + 1) as u8
        };
        *tag_slot = tag;
        let n_idx = bone_tag_index_count(tag);
        let n_w = bone_tag_weight_count(tag);
        total_indices += n_idx;
        total_weights += n_w;
        for &b in &bones[..n_idx] {
            min_bone = min_bone.min(b);
            max_bone = max_bone.max(b);
        }
        for &w_bits in &weights[..n_w] {
            let w = f32::from_bits(w_bits);
            if !w.is_finite() || !(0.0..=1.0).contains(&w) {
                all_weights_unit = false;
                all_weights_exact_u8 = false;
            } else if all_weights_exact_u8 {
                let q = (w * 255.0 + 0.5) as u8;
                if (f32::from(q) / 255.0).to_bits() != w_bits {
                    all_weights_exact_u8 = false;
                }
            }
        }
    }

    let idx_fmt = if total_indices == 0 || (min_bone >= 0 && max_bone <= i32::from(u8::MAX)) {
        BONE_IDX_FMT_U8
    } else if min_bone >= 0 && max_bone <= i32::from(u16::MAX) {
        BONE_IDX_FMT_U16
    } else {
        BONE_IDX_FMT_I32
    };

    let (weight_fmt, used_lossy) = if total_weights == 0 {
        (BONE_WEIGHT_FMT_F32, false)
    } else if all_weights_exact_u8 {
        (BONE_WEIGHT_FMT_UNORM8, false)
    } else if compact_opts.is_some() && all_weights_unit {
        (BONE_WEIGHT_FMT_UNORM16, true)
    } else {
        (BONE_WEIGHT_FMT_F32, false)
    };

    let mut packed_tags = vec![0u8; verts.div_ceil(2)];
    for (v, &tag) in tags.iter().enumerate() {
        if v & 1 == 0 {
            packed_tags[v >> 1] = tag & 0x0f;
        } else {
            packed_tags[v >> 1] |= (tag & 0x0f) << 4;
        }
    }

    let mut idx_stream = Vec::new();
    if total_indices > 0 {
        match idx_fmt {
            BONE_IDX_FMT_U8 => {
                let mut vals = Vec::with_capacity(total_indices);
                for slot in 0..4 {
                    for (v, &tag) in tags.iter().enumerate() {
                        if slot < bone_tag_index_count(tag) {
                            let off = v * 32 + slot * 4;
                            let b = i32::from_le_bytes(raw[off..off + 4].try_into().unwrap());
                            vals.push(b as u8);
                        }
                    }
                }
                write_u8_comp_stream(&vals, 1, &mut idx_stream, scratch_a, scratch_b, lz4_scratch);
            }
            BONE_IDX_FMT_U16 => {
                let mut vals = Vec::with_capacity(total_indices);
                for slot in 0..4 {
                    for (v, &tag) in tags.iter().enumerate() {
                        if slot < bone_tag_index_count(tag) {
                            let off = v * 32 + slot * 4;
                            let b = i32::from_le_bytes(raw[off..off + 4].try_into().unwrap());
                            vals.push(b as u16);
                        }
                    }
                }
                write_u16_comp_stream(&vals, 1, &mut idx_stream, scratch_a, scratch_b, lz4_scratch);
            }
            _ => {
                let mut vals = Vec::with_capacity(total_indices * 4);
                for slot in 0..4 {
                    for (v, &tag) in tags.iter().enumerate() {
                        if slot < bone_tag_index_count(tag) {
                            let off = v * 32 + slot * 4;
                            vals.extend_from_slice(&raw[off..off + 4]);
                        }
                    }
                }
                write_umb3_attr_channel(
                    &vals,
                    1,
                    &mut idx_stream,
                    scratch_a,
                    scratch_b,
                    lz4_scratch,
                );
            }
        }
    }

    let mut weight_stream = Vec::new();
    if total_weights > 0 {
        match weight_fmt {
            BONE_WEIGHT_FMT_UNORM8 => {
                let mut vals = Vec::with_capacity(total_weights);
                for slot in 0..4 {
                    for (v, &tag) in tags.iter().enumerate() {
                        if slot < bone_tag_weight_count(tag) {
                            let w = read_le_f32(raw, v * 32 + 16 + slot * 4);
                            vals.push((w * 255.0 + 0.5) as u8);
                        }
                    }
                }
                write_u8_comp_stream(
                    &vals,
                    1,
                    &mut weight_stream,
                    scratch_a,
                    scratch_b,
                    lz4_scratch,
                );
            }
            BONE_WEIGHT_FMT_UNORM16 => {
                let mut vals = Vec::with_capacity(total_weights);
                for slot in 0..4 {
                    for (v, &tag) in tags.iter().enumerate() {
                        if slot < bone_tag_weight_count(tag) {
                            let w = read_le_f32(raw, v * 32 + 16 + slot * 4);
                            let q = (w.clamp(0.0, 1.0) * 65535.0).round() as u16;
                            vals.push(q);
                        }
                    }
                }
                write_u16_comp_stream(
                    &vals,
                    1,
                    &mut weight_stream,
                    scratch_a,
                    scratch_b,
                    lz4_scratch,
                );
            }
            _ => {
                let mut vals = Vec::with_capacity(total_weights * 4);
                for slot in 0..4 {
                    for (v, &tag) in tags.iter().enumerate() {
                        if slot < bone_tag_weight_count(tag) {
                            let off = v * 32 + 16 + slot * 4;
                            vals.extend_from_slice(&raw[off..off + 4]);
                        }
                    }
                }
                write_umb3_attr_channel(
                    &vals,
                    1,
                    &mut weight_stream,
                    scratch_a,
                    scratch_b,
                    lz4_scratch,
                );
            }
        }
    }

    let payload_len = 6usize
        .checked_add(packed_tags.len())?
        .checked_add(4)?
        .checked_add(idx_stream.len())?
        .checked_add(4)?
        .checked_add(weight_stream.len())?;
    if payload_len >= raw.len() {
        return None;
    }
    let payload_len_u32 = u32::try_from(payload_len).ok()?;
    let idx_stream_len_u32 = u32::try_from(idx_stream.len()).ok()?;
    let weight_stream_len_u32 = u32::try_from(weight_stream.len()).ok()?;

    out.push(ATTR_MODE_COMPACT_BONE_WEIGHTS);
    out.extend_from_slice(&payload_len_u32.to_le_bytes());
    out.extend_from_slice(&verts_u32.to_le_bytes());
    out.push(idx_fmt);
    out.push(weight_fmt);
    out.extend_from_slice(&packed_tags);
    out.extend_from_slice(&idx_stream_len_u32.to_le_bytes());
    out.extend_from_slice(&idx_stream);
    out.extend_from_slice(&weight_stream_len_u32.to_le_bytes());
    out.extend_from_slice(&weight_stream);
    Some(used_lossy)
}

fn meta_blob_unpacked_len(mode: u8, payload: &[u8]) -> Result<usize> {
    let raw_len = match mode {
        ATTR_MODE_STRIDE4 | ATTR_MODE_COMP_SHUF | ATTR_MODE_COMP_ZZSUB => payload.len(),
        ATTR_MODE_SPARSE_VEC3 => {
            if payload.len() < 8 {
                bail!("truncated UMB3/UMB4 SPARSE_VEC3 metadata header");
            }
            let verts = u32::from_le_bytes(payload[0..4].try_into().unwrap()) as usize;
            verts
                .checked_mul(12)
                .context("UMB3/UMB4 SPARSE_VEC3 unpacked size overflow")?
        }
        ATTR_MODE_COMPACT_BONE_WEIGHTS => {
            if payload.len() < 6 {
                bail!("truncated UMB3/UMB4 COMPACT_BONE_WEIGHTS metadata header");
            }
            let verts = u32::from_le_bytes(payload[0..4].try_into().unwrap()) as usize;
            verts
                .checked_mul(32)
                .context("UMB3/UMB4 COMPACT_BONE_WEIGHTS unpacked size overflow")?
        }
        other => bail!("unsupported UMB3/UMB4 metadata blob mode {other}"),
    };
    if raw_len > MAX_DECOMPRESSED_MESH_BYTES {
        bail!(
            "UMB3/UMB4 metadata blob unpacked size {raw_len} exceeds limit {MAX_DECOMPRESSED_MESH_BYTES}"
        );
    }
    Ok(raw_len)
}

fn unpack_meta_sparse_vec3(payload: &[u8], allow_compact: bool, out: &mut Vec<u8>) -> Result<()> {
    if payload.len() < 8 {
        bail!("truncated UMB3/UMB4 SPARSE_VEC3 payload");
    }
    let verts = u32::from_le_bytes(payload[0..4].try_into().unwrap()) as usize;
    let nz = u32::from_le_bytes(payload[4..8].try_into().unwrap()) as usize;
    if nz > verts {
        bail!("UMB3/UMB4 SPARSE_VEC3 non-zero count {nz} exceeds vertex count {verts}");
    }
    let out_bytes = verts
        .checked_mul(12)
        .context("UMB3/UMB4 SPARSE_VEC3 output size overflow")?;
    if out_bytes > MAX_DECOMPRESSED_MESH_BYTES {
        bail!(
            "UMB3/UMB4 SPARSE_VEC3 unpacked size {out_bytes} exceeds limit {MAX_DECOMPRESSED_MESH_BYTES}"
        );
    }
    let base = out.len();
    out.resize(base + out_bytes, 0);
    if nz == 0 {
        if payload.len() != 8 {
            bail!(
                "UMB3/UMB4 SPARSE_VEC3 trailing bytes on zero frame (got {}, expected 8)",
                payload.len()
            );
        }
        return Ok(());
    }
    let mut pos = 8usize;
    let read_u32 = |pos: &mut usize| -> Result<u32> {
        let end = pos.checked_add(4).context("SPARSE_VEC3 offset overflow")?;
        let s = payload
            .get(*pos..end)
            .context("truncated SPARSE_VEC3 u32")?;
        *pos = end;
        Ok(u32::from_le_bytes(s.try_into().unwrap()))
    };
    let idx_len = read_u32(&mut pos)? as usize;
    let idx_end = pos
        .checked_add(idx_len)
        .context("SPARSE_VEC3 index slice overflow")?;
    let idx_bytes = payload
        .get(pos..idx_end)
        .context("truncated SPARSE_VEC3 index bytes")?;
    pos = idx_end;
    if nz > idx_bytes.len() {
        bail!(
            "UMB3/UMB4 SPARSE_VEC3 non-zero count {nz} exceeds varint byte length {}",
            idx_bytes.len()
        );
    }

    let mut indices = Vec::with_capacity(nz);
    let mut idx_pos = 0usize;
    let mut prev = 0u32;
    for i in 0..nz {
        let delta = read_varint_u32(idx_bytes, &mut idx_pos)?;
        let idx = if i == 0 {
            delta
        } else {
            prev.checked_add(1)
                .and_then(|n| n.checked_add(delta))
                .context("UMB3/UMB4 SPARSE_VEC3 index overflow")?
        };
        if (idx as usize) >= verts {
            bail!("UMB3/UMB4 SPARSE_VEC3 vertex index {idx} out of range {verts}");
        }
        indices.push(idx as usize);
        prev = idx;
    }
    if idx_pos != idx_bytes.len() {
        bail!(
            "UMB3/UMB4 SPARSE_VEC3 trailing index bytes (consumed {idx_pos} of {})",
            idx_bytes.len()
        );
    }

    let val_mode = *payload
        .get(pos)
        .context("truncated SPARSE_VEC3 value mode")?;
    pos += 1;
    let val_len = read_u32(&mut pos)? as usize;
    let val_end = pos
        .checked_add(val_len)
        .context("SPARSE_VEC3 value slice overflow")?;
    let val_payload = payload
        .get(pos..val_end)
        .context("truncated SPARSE_VEC3 value payload")?;
    pos = val_end;
    if pos != payload.len() {
        bail!(
            "UMB3/UMB4 SPARSE_VEC3 trailing bytes (consumed {pos} of {})",
            payload.len()
        );
    }

    let mut vals_with_len = Vec::with_capacity(4 + nz * 12);
    read_umb_attr_channel_into_umb1(val_mode, val_payload, 3, allow_compact, &mut vals_with_len)?;
    if vals_with_len.len() < 4 {
        bail!("UMB3/UMB4 SPARSE_VEC3 decoded empty value header");
    }
    let vals = &vals_with_len[4..];
    let expected_val_bytes = nz
        .checked_mul(12)
        .context("UMB3/UMB4 SPARSE_VEC3 value byte length overflow")?;
    if vals.len() != expected_val_bytes {
        bail!(
            "UMB3/UMB4 SPARSE_VEC3 value length mismatch (expected {expected_val_bytes}, got {})",
            vals.len()
        );
    }
    for (i, &v_idx) in indices.iter().enumerate() {
        let dst = base + v_idx * 12;
        out[dst..dst + 12].copy_from_slice(&vals[i * 12..i * 12 + 12]);
    }
    Ok(())
}

fn unpack_meta_compact_bone_weights(
    payload: &[u8],
    allow_compact: bool,
    out: &mut Vec<u8>,
) -> Result<()> {
    if payload.len() < 6 {
        bail!("truncated UMB3/UMB4 COMPACT_BONE_WEIGHTS header");
    }
    let verts = u32::from_le_bytes(payload[0..4].try_into().unwrap()) as usize;
    let idx_fmt = payload[4];
    let weight_fmt = payload[5];
    if idx_fmt > BONE_IDX_FMT_I32 {
        bail!("unsupported COMPACT_BONE_WEIGHTS index format {idx_fmt}");
    }
    if weight_fmt > BONE_WEIGHT_FMT_UNORM8 {
        bail!("unsupported COMPACT_BONE_WEIGHTS weight format {weight_fmt}");
    }
    if weight_fmt == BONE_WEIGHT_FMT_UNORM16 && !allow_compact {
        bail!("UMB3 forbids lossy COMPACT_BONE_WEIGHTS UNORM16 format");
    }
    let out_bytes = verts
        .checked_mul(32)
        .context("UMB3/UMB4 COMPACT_BONE_WEIGHTS output size overflow")?;
    if out_bytes > MAX_DECOMPRESSED_MESH_BYTES {
        bail!(
            "UMB3/UMB4 COMPACT_BONE_WEIGHTS unpacked size {out_bytes} exceeds limit {MAX_DECOMPRESSED_MESH_BYTES}"
        );
    }
    let mut pos = 6usize;
    let packed_tags_len = verts.div_ceil(2);
    let tags_end = pos
        .checked_add(packed_tags_len)
        .context("COMPACT_BONE_WEIGHTS tags slice overflow")?;
    let packed_tags = payload
        .get(pos..tags_end)
        .context("truncated COMPACT_BONE_WEIGHTS tags")?;
    pos = tags_end;

    let mut tags = Vec::with_capacity(verts);
    let mut total_indices = 0usize;
    let mut total_weights = 0usize;
    for v in 0..verts {
        let byte = packed_tags[v >> 1];
        let tag = if v & 1 == 0 { byte & 0x0f } else { byte >> 4 };
        if tag > 5 {
            bail!("invalid COMPACT_BONE_WEIGHTS vertex tag {tag}");
        }
        total_indices += bone_tag_index_count(tag);
        total_weights += bone_tag_weight_count(tag);
        tags.push(tag);
    }
    if verts & 1 == 1 && (packed_tags[packed_tags_len - 1] >> 4) != 0 {
        bail!("non-zero unused nibble in COMPACT_BONE_WEIGHTS tags");
    }

    let read_u32 = |pos: &mut usize| -> Result<u32> {
        let end = pos
            .checked_add(4)
            .context("COMPACT_BONE_WEIGHTS offset overflow")?;
        let s = payload
            .get(*pos..end)
            .context("truncated COMPACT_BONE_WEIGHTS u32")?;
        *pos = end;
        Ok(u32::from_le_bytes(s.try_into().unwrap()))
    };

    let idx_stream_len = read_u32(&mut pos)? as usize;
    let idx_stream_end = pos
        .checked_add(idx_stream_len)
        .context("COMPACT_BONE_WEIGHTS index stream overflow")?;
    let idx_stream = payload
        .get(pos..idx_stream_end)
        .context("truncated COMPACT_BONE_WEIGHTS index stream")?;
    pos = idx_stream_end;

    let weight_stream_len = read_u32(&mut pos)? as usize;
    let weight_stream_end = pos
        .checked_add(weight_stream_len)
        .context("COMPACT_BONE_WEIGHTS weight stream overflow")?;
    let weight_stream = payload
        .get(pos..weight_stream_end)
        .context("truncated COMPACT_BONE_WEIGHTS weight stream")?;
    pos = weight_stream_end;

    if pos != payload.len() {
        bail!(
            "COMPACT_BONE_WEIGHTS trailing bytes (consumed {pos} of {})",
            payload.len()
        );
    }

    let parse_submode = |b: u8| -> Result<bool> {
        match b {
            PACKED_SUBMODE_SHUF => Ok(false),
            PACKED_SUBMODE_ZZSUB => Ok(true),
            other => bail!("unsupported COMPACT_BONE_WEIGHTS packed submode {other}"),
        }
    };

    let mut decoded_indices: Vec<i32> = Vec::with_capacity(total_indices);
    if total_indices == 0 {
        if !idx_stream.is_empty() {
            bail!("COMPACT_BONE_WEIGHTS unexpected non-empty index stream");
        }
    } else {
        match idx_fmt {
            BONE_IDX_FMT_U8 => {
                let sub = *idx_stream
                    .first()
                    .context("truncated COMPACT_BONE_WEIGHTS u8 index stream")?;
                let zzsub = parse_submode(sub)?;
                let mut raw_u8 = Vec::new();
                unpack_u8_comp(&idx_stream[1..], 1, zzsub, &mut raw_u8)?;
                if raw_u8.len() != total_indices {
                    bail!(
                        "COMPACT_BONE_WEIGHTS u8 index count mismatch (expected {total_indices}, got {})",
                        raw_u8.len()
                    );
                }
                decoded_indices.extend(raw_u8.into_iter().map(i32::from));
            }
            BONE_IDX_FMT_U16 => {
                let sub = *idx_stream
                    .first()
                    .context("truncated COMPACT_BONE_WEIGHTS u16 index stream")?;
                let zzsub = parse_submode(sub)?;
                let mut raw_u16 = Vec::new();
                unpack_u16_comp(&idx_stream[1..], 1, zzsub, &mut raw_u16)?;
                if raw_u16.len() != total_indices {
                    bail!(
                        "COMPACT_BONE_WEIGHTS u16 index count mismatch (expected {total_indices}, got {})",
                        raw_u16.len()
                    );
                }
                decoded_indices.extend(raw_u16.into_iter().map(i32::from));
            }
            BONE_IDX_FMT_I32 => {
                if idx_stream.len() < 5 {
                    bail!("truncated COMPACT_BONE_WEIGHTS i32 index stream");
                }
                let mode = idx_stream[0];
                let len = u32::from_le_bytes(idx_stream[1..5].try_into().unwrap()) as usize;
                if len.checked_add(5) != Some(idx_stream.len()) {
                    bail!("COMPACT_BONE_WEIGHTS i32 index stream length mismatch");
                }
                let mut raw_i32 = Vec::with_capacity(len);
                read_umb3_attr_channel(mode, &idx_stream[5..], 1, &mut raw_i32)?;
                if raw_i32.len() != total_indices * 4 {
                    bail!(
                        "COMPACT_BONE_WEIGHTS i32 index byte length mismatch (expected {}, got {})",
                        total_indices * 4,
                        raw_i32.len()
                    );
                }
                for c in raw_i32.chunks_exact(4) {
                    decoded_indices.push(i32::from_le_bytes(c.try_into().unwrap()));
                }
            }
            other => bail!("unsupported COMPACT_BONE_WEIGHTS index format {other}"),
        }
    }

    let mut decoded_weights: Vec<[u8; 4]> = Vec::with_capacity(total_weights);
    if total_weights == 0 {
        if !weight_stream.is_empty() {
            bail!("COMPACT_BONE_WEIGHTS unexpected non-empty weight stream");
        }
    } else {
        match weight_fmt {
            BONE_WEIGHT_FMT_UNORM8 => {
                let sub = *weight_stream
                    .first()
                    .context("truncated COMPACT_BONE_WEIGHTS u8 weight stream")?;
                let zzsub = parse_submode(sub)?;
                let mut raw_u8 = Vec::new();
                unpack_u8_comp(&weight_stream[1..], 1, zzsub, &mut raw_u8)?;
                if raw_u8.len() != total_weights {
                    bail!(
                        "COMPACT_BONE_WEIGHTS u8 weight count mismatch (expected {total_weights}, got {})",
                        raw_u8.len()
                    );
                }
                decoded_weights.extend(
                    raw_u8
                        .into_iter()
                        .map(|b| (f32::from(b) / 255.0).to_le_bytes()),
                );
            }
            BONE_WEIGHT_FMT_UNORM16 => {
                let sub = *weight_stream
                    .first()
                    .context("truncated COMPACT_BONE_WEIGHTS u16 weight stream")?;
                let zzsub = parse_submode(sub)?;
                let mut raw_u16 = Vec::new();
                unpack_u16_comp(&weight_stream[1..], 1, zzsub, &mut raw_u16)?;
                if raw_u16.len() != total_weights {
                    bail!(
                        "COMPACT_BONE_WEIGHTS u16 weight count mismatch (expected {total_weights}, got {})",
                        raw_u16.len()
                    );
                }
                decoded_weights.extend(
                    raw_u16
                        .into_iter()
                        .map(|q| (f32::from(q) / 65535.0).to_le_bytes()),
                );
            }
            BONE_WEIGHT_FMT_F32 => {
                if weight_stream.len() < 5 {
                    bail!("truncated COMPACT_BONE_WEIGHTS f32 weight stream");
                }
                let mode = weight_stream[0];
                let len = u32::from_le_bytes(weight_stream[1..5].try_into().unwrap()) as usize;
                if len.checked_add(5) != Some(weight_stream.len()) {
                    bail!("COMPACT_BONE_WEIGHTS f32 weight stream length mismatch");
                }
                let mut raw_f32 = Vec::with_capacity(len);
                read_umb3_attr_channel(mode, &weight_stream[5..], 1, &mut raw_f32)?;
                if raw_f32.len() != total_weights * 4 {
                    bail!(
                        "COMPACT_BONE_WEIGHTS f32 weight byte length mismatch (expected {}, got {})",
                        total_weights * 4,
                        raw_f32.len()
                    );
                }
                for c in raw_f32.chunks_exact(4) {
                    decoded_weights.push(c.try_into().unwrap());
                }
            }
            other => bail!("unsupported COMPACT_BONE_WEIGHTS weight format {other}"),
        }
    }

    let base = out.len();
    out.resize(base + out_bytes, 0);
    let mut idx_cursor = 0usize;
    for slot in 0..4 {
        for (v, &tag) in tags.iter().enumerate() {
            if slot < bone_tag_index_count(tag) {
                let dst = base + v * 32 + slot * 4;
                out[dst..dst + 4].copy_from_slice(&decoded_indices[idx_cursor].to_le_bytes());
                idx_cursor += 1;
            }
        }
    }
    let mut w_cursor = 0usize;
    for slot in 0..4 {
        for (v, &tag) in tags.iter().enumerate() {
            if slot < bone_tag_weight_count(tag) {
                let dst = base + v * 32 + 16 + slot * 4;
                out[dst..dst + 4].copy_from_slice(&decoded_weights[w_cursor]);
                w_cursor += 1;
            }
        }
    }
    let one_bytes = 1.0f32.to_le_bytes();
    for (v, &tag) in tags.iter().enumerate() {
        if tag == 1 {
            let dst = base + v * 32 + 16;
            out[dst..dst + 4].copy_from_slice(&one_bytes);
        }
    }
    Ok(())
}

fn read_meta_blob_payload(
    mode: u8,
    payload: &[u8],
    comps: usize,
    allow_compact: bool,
    out: &mut Vec<u8>,
) -> Result<()> {
    match mode {
        ATTR_MODE_STRIDE4 | ATTR_MODE_COMP_SHUF | ATTR_MODE_COMP_ZZSUB => {
            read_umb3_attr_channel(mode, payload, comps, out)
        }
        ATTR_MODE_SPARSE_VEC3 => unpack_meta_sparse_vec3(payload, allow_compact, out),
        ATTR_MODE_COMPACT_BONE_WEIGHTS => {
            unpack_meta_compact_bone_weights(payload, allow_compact, out)
        }
        other => bail!("unsupported UMB3/UMB4 metadata blob mode {other}"),
    }
}

fn write_umb_submeshes_and_meta(
    dec: &DecodedBinaryMesh<'_>,
    compact_opts: Option<MeshEncodeOptions>,
    out: &mut Vec<u8>,
    scratch_a: &mut Vec<u8>,
    scratch_b: &mut Vec<u8>,
    lz4_scratch: &mut Vec<u8>,
) -> bool {
    out.extend_from_slice(&(dec.submeshes.len() as u32).to_le_bytes());
    let mut varint_scratch = Vec::new();
    for sm in &dec.submeshes {
        if sm.len().is_multiple_of(4) {
            varint_scratch.clear();
            varint_scratch.reserve(sm.len() / 2 + 16);
            pack_submesh_tri_zz_varint(sm, &mut varint_scratch);
            if varint_scratch.len() <= sm.len() {
                let idx_count = (sm.len() / 4) as u32;
                out.push(SUBMESH_MODE_TRI_ZZ_VARINT);
                out.extend_from_slice(&idx_count.to_le_bytes());
                out.extend_from_slice(&(varint_scratch.len() as u32).to_le_bytes());
                out.extend_from_slice(&varint_scratch);
                continue;
            }
        }
        out.push(SUBMESH_MODE_U32_SHUF);
        out.extend_from_slice(&(sm.len() as u32).to_le_bytes());
        shuffle_stride4(sm, out);
    }

    let mut any_lossy_meta = false;
    let (template, meta_blobs) = extract_meta_b64_blobs(dec.meta_json);
    if meta_blobs.is_empty() {
        out.extend_from_slice(&(dec.meta_json.len() as u32).to_le_bytes());
        out.extend_from_slice(dec.meta_json);
        out.extend_from_slice(&0u32.to_le_bytes());
    } else {
        out.extend_from_slice(&(template.len() as u32).to_le_bytes());
        out.extend_from_slice(&template);
        out.extend_from_slice(&(meta_blobs.len() as u32).to_le_bytes());
        for blob in &meta_blobs {
            out.extend_from_slice(&blob.template_offset.to_le_bytes());
            out.push(blob.comps);
            let emitted_compact = match blob.kind {
                MetaBlobKind::BlendShapeVec3 => try_write_meta_sparse_vec3(
                    &blob.raw,
                    compact_opts,
                    out,
                    scratch_a,
                    scratch_b,
                    lz4_scratch,
                ),
                MetaBlobKind::BoneWeights => try_write_meta_compact_bone_weights(
                    &blob.raw,
                    compact_opts,
                    out,
                    scratch_a,
                    scratch_b,
                    lz4_scratch,
                ),
                MetaBlobKind::Generic => None,
            };
            if let Some(lossy) = emitted_compact {
                any_lossy_meta |= lossy;
            } else {
                write_umb3_attr_channel(
                    &blob.raw,
                    blob.comps as usize,
                    out,
                    scratch_a,
                    scratch_b,
                    lz4_scratch,
                );
            }
        }
    }
    any_lossy_meta
}

/// Losslessly transforms a `UMB1` binary mesh payload into `UMB3` (adaptive component-deinterleaved
/// byte-plane shuffle / ZigZag-delta vertex attributes, triangle-aware ZigZag-varint submesh
/// indices, and lossless Base64 metadata blob compaction) while expanding back bit-for-bit
/// identically to `UMB1`.
fn pack_umb1_to_umb3(umb1: &[u8]) -> Option<Vec<u8>> {
    let dec = decode_binary_mesh(umb1).ok()?;
    let mut out = Vec::with_capacity(umb1.len());
    out.extend_from_slice(UMB3_MAGIC);

    let mut scratch_a = Vec::new();
    let mut scratch_b = Vec::new();
    let mut lz4_scratch = Vec::new();
    for (ch, comps) in [
        (dec.positions, 3usize),
        (dec.normals, 3usize),
        (dec.tangents, 4usize),
        (dec.colors, 4usize),
    ] {
        write_umb3_attr_channel(
            ch,
            comps,
            &mut out,
            &mut scratch_a,
            &mut scratch_b,
            &mut lz4_scratch,
        );
    }

    out.extend_from_slice(&(dec.uvs.len() as u32).to_le_bytes());
    for uv in &dec.uvs {
        write_umb3_attr_channel(
            uv,
            2,
            &mut out,
            &mut scratch_a,
            &mut scratch_b,
            &mut lz4_scratch,
        );
    }

    write_umb_submeshes_and_meta(
        &dec,
        None,
        &mut out,
        &mut scratch_a,
        &mut scratch_b,
        &mut lz4_scratch,
    );
    Some(out)
}

/// Transforms a `UMB1` binary mesh payload into a compact `UMB4` payload honoring
/// `VertexChannelCompressionMask` and `ModelImporter.meshCompression` on non-readable meshes.
/// Returns `None` when `opts` disables compression or no channel qualifies for compact encoding
/// (caller falls back to lossless `UMB3`).
fn pack_umb1_to_umb4(umb1: &[u8], opts: MeshEncodeOptions) -> Option<Vec<u8>> {
    if !opts.should_compress() {
        return None;
    }
    let dec = decode_binary_mesh(umb1).ok()?;
    let mut out = Vec::with_capacity(umb1.len() / 2 + 64);
    out.extend_from_slice(UMB4_MAGIC);

    let mut scratch_a = Vec::new();
    let mut scratch_b = Vec::new();
    let mut lz4_scratch = Vec::new();
    let mut any_compact = false;

    any_compact |= write_umb4_positions(
        dec.positions,
        opts,
        &mut out,
        &mut scratch_a,
        &mut scratch_b,
        &mut lz4_scratch,
    );
    any_compact |= write_umb4_normals(
        dec.normals,
        opts,
        &mut out,
        &mut scratch_a,
        &mut scratch_b,
        &mut lz4_scratch,
    );
    any_compact |= write_umb4_tangents(
        dec.tangents,
        opts,
        &mut out,
        &mut scratch_a,
        &mut scratch_b,
        &mut lz4_scratch,
    );
    any_compact |= write_umb4_colors(
        dec.colors,
        opts,
        &mut out,
        &mut scratch_a,
        &mut scratch_b,
        &mut lz4_scratch,
    );

    out.extend_from_slice(&(dec.uvs.len() as u32).to_le_bytes());
    for (ch, uv) in dec.uvs.iter().enumerate() {
        any_compact |= write_umb4_uv(
            uv,
            ch,
            opts,
            &mut out,
            &mut scratch_a,
            &mut scratch_b,
            &mut lz4_scratch,
        );
    }

    any_compact |= write_umb_submeshes_and_meta(
        &dec,
        Some(opts),
        &mut out,
        &mut scratch_a,
        &mut scratch_b,
        &mut lz4_scratch,
    );
    if !any_compact {
        return None;
    }
    Some(out)
}

/// Losslessly expands a `UMB3` payload back into canonical bit-exact `UMB1` bytes.
fn unpack_umb3_to_umb1(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() < 4 || &bytes[..4] != UMB3_MAGIC {
        bail!("invalid UMB3 magic");
    }
    unpack_umb3_or_umb4_to_umb1(bytes, false)
}

/// Expands a compact `UMB4` payload back into canonical `UMB1` (`f32`) bytes.
fn unpack_umb4_to_umb1(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() < 4 || &bytes[..4] != UMB4_MAGIC {
        bail!("invalid UMB4 magic");
    }
    unpack_umb3_or_umb4_to_umb1(bytes, true)
}

fn unpack_umb3_or_umb4_to_umb1(bytes: &[u8], allow_compact: bool) -> Result<Vec<u8>> {
    let mut pos = 4usize;
    let read_u8 = |pos: &mut usize| -> Result<u8> {
        let b = *bytes.get(*pos).context("truncated UMB3 u8")?;
        *pos += 1;
        Ok(b)
    };
    let read_u32 = |pos: &mut usize| -> Result<u32> {
        let end = pos.checked_add(4).context("UMB3 offset overflow")?;
        let slice = bytes.get(*pos..end).context("truncated UMB3 u32")?;
        *pos = end;
        Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
    };
    let read_slice = |pos: &mut usize, len: usize| -> Result<&[u8]> {
        let end = pos.checked_add(len).context("UMB3 slice overflow")?;
        let slice = bytes.get(*pos..end).context("truncated UMB3 slice")?;
        *pos = end;
        Ok(slice)
    };

    let mut out = Vec::with_capacity(
        bytes
            .len()
            .saturating_mul(if allow_compact { 2 } else { 1 })
            .saturating_add(bytes.len() / 2)
            .min(MAX_DECOMPRESSED_MESH_BYTES),
    );
    out.extend_from_slice(UMB1_MAGIC);

    for comps in [3usize, 3, 4, 4] {
        let mode = read_u8(&mut pos)?;
        let len = read_u32(&mut pos)? as usize;
        let ch = read_slice(&mut pos, len)?;
        read_umb_attr_channel_into_umb1(mode, ch, comps, allow_compact, &mut out)?;
    }

    let uv_count = read_u32(&mut pos)? as usize;
    if uv_count > 64 {
        bail!("UMB3 uv channel count {uv_count} exceeds limit");
    }
    out.extend_from_slice(&(uv_count as u32).to_le_bytes());
    for _ in 0..uv_count {
        let mode = read_u8(&mut pos)?;
        let len = read_u32(&mut pos)? as usize;
        let ch = read_slice(&mut pos, len)?;
        read_umb_attr_channel_into_umb1(mode, ch, 2, allow_compact, &mut out)?;
    }

    let sm_count = read_u32(&mut pos)? as usize;
    if sm_count > 65536 {
        bail!("UMB3 submesh count {sm_count} exceeds limit");
    }
    out.extend_from_slice(&(sm_count as u32).to_le_bytes());
    for _ in 0..sm_count {
        let mode = read_u8(&mut pos)?;
        if mode == SUBMESH_MODE_TRI_ZZ_VARINT {
            let idx_count = read_u32(&mut pos)? as usize;
            let varint_len = read_u32(&mut pos)? as usize;
            let varint_bytes = read_slice(&mut pos, varint_len)?;
            let out_bytes: u32 = idx_count
                .checked_mul(4)
                .and_then(|n| u32::try_from(n).ok())
                .context("UMB3 u32 submesh length overflow")?;
            out.extend_from_slice(&out_bytes.to_le_bytes());
            unpack_submesh_tri_zz_varint(varint_bytes, idx_count, &mut out)?;
        } else if mode == SUBMESH_MODE_U32_SHUF {
            let len = read_u32(&mut pos)? as usize;
            let ch = read_slice(&mut pos, len)?;
            let new_len = out
                .len()
                .checked_add(len)
                .context("UMB3 submesh output overflow")?;
            if new_len > MAX_DECOMPRESSED_MESH_BYTES {
                bail!(
                    "UMB3 unpacked mesh size {new_len} exceeds limit {MAX_DECOMPRESSED_MESH_BYTES}"
                );
            }
            out.extend_from_slice(&(len as u32).to_le_bytes());
            unshuffle_stride4(ch, &mut out);
        } else {
            bail!("unsupported UMB3 submesh encoding mode {mode}");
        }
    }

    let template_len = read_u32(&mut pos)? as usize;
    let template = read_slice(&mut pos, template_len)?;
    let blob_count = read_u32(&mut pos)? as usize;
    if blob_count > MAX_META_BLOBS {
        bail!("UMB3 metadata blob count {blob_count} exceeds limit {MAX_META_BLOBS}");
    }
    if blob_count == 0 {
        let new_len = out
            .len()
            .checked_add(template_len)
            .context("UMB3 meta_json output overflow")?;
        if new_len > MAX_DECOMPRESSED_MESH_BYTES {
            bail!("UMB3 unpacked mesh size {new_len} exceeds limit {MAX_DECOMPRESSED_MESH_BYTES}");
        }
        out.extend_from_slice(&(template_len as u32).to_le_bytes());
        out.extend_from_slice(template);
    } else {
        let mut specs: Vec<(usize, u8, u8, usize, &[u8])> = Vec::with_capacity(blob_count);
        let mut prev_off = 0usize;
        let mut total_meta_len = template_len;
        for _ in 0..blob_count {
            let off = read_u32(&mut pos)? as usize;
            if off < prev_off || off > template_len {
                bail!(
                    "UMB3 metadata blob offset {off} out of range (prev {prev_off}, template {template_len})"
                );
            }
            prev_off = off;
            let comps = read_u8(&mut pos)?;
            if comps == 0 || comps > 16 {
                bail!("UMB3 metadata blob component count {comps} out of range");
            }
            let mode = read_u8(&mut pos)?;
            let payload_len = read_u32(&mut pos)? as usize;
            let payload = read_slice(&mut pos, payload_len)?;
            let unpacked_len = meta_blob_unpacked_len(mode, payload)?;
            let b64_len = unpacked_len
                .div_ceil(3)
                .checked_mul(4)
                .context("UMB3 metadata Base64 length overflow")?;
            total_meta_len = total_meta_len
                .checked_add(b64_len)
                .context("UMB3 reconstructed meta_json length overflow")?;
            if total_meta_len > MAX_DECOMPRESSED_MESH_BYTES {
                bail!(
                    "UMB3 reconstructed meta_json size {total_meta_len} exceeds limit {MAX_DECOMPRESSED_MESH_BYTES}"
                );
            }
            specs.push((off, comps, mode, unpacked_len, payload));
        }
        let new_len = out
            .len()
            .checked_add(total_meta_len)
            .context("UMB3 output overflow")?;
        if new_len > MAX_DECOMPRESSED_MESH_BYTES {
            bail!("UMB3 unpacked mesh size {new_len} exceeds limit {MAX_DECOMPRESSED_MESH_BYTES}");
        }
        let meta_len_u32: u32 = total_meta_len
            .try_into()
            .context("UMB3 reconstructed meta_json exceeds 4 GiB")?;
        out.extend_from_slice(&meta_len_u32.to_le_bytes());
        let meta_start = out.len();
        out.reserve(total_meta_len);
        let mut raw_scratch = Vec::new();
        let mut cursor = 0usize;
        for (off, comps, mode, unpacked_len, payload) in specs {
            out.extend_from_slice(&template[cursor..off]);
            raw_scratch.clear();
            read_meta_blob_payload(
                mode,
                payload,
                comps as usize,
                allow_compact,
                &mut raw_scratch,
            )?;
            if raw_scratch.len() != unpacked_len {
                bail!(
                    "UMB3 metadata blob decoded size {} does not match expected {unpacked_len}",
                    raw_scratch.len()
                );
            }
            encode_base64_into(&raw_scratch, &mut out);
            cursor = off;
        }
        out.extend_from_slice(&template[cursor..]);
        debug_assert_eq!(out.len() - meta_start, total_meta_len);
    }
    if pos != bytes.len() {
        bail!(
            "UMB3 trailing bytes after metadata (consumed {pos} of {})",
            bytes.len()
        );
    }
    Ok(out)
}

/// Losslessly expands a legacy v4 `UMB2` payload back into canonical bit-exact `UMB1` bytes.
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

    let mut out = Vec::with_capacity(
        bytes
            .len()
            .saturating_add(bytes.len() / 4)
            .min(MAX_DECOMPRESSED_MESH_BYTES),
    );
    out.extend_from_slice(UMB1_MAGIC);

    for _ in 0..4 {
        let len = read_u32(&mut pos)? as usize;
        let ch = read_slice(&mut pos, len)?;
        if out.len().saturating_add(len) > MAX_DECOMPRESSED_MESH_BYTES {
            bail!("UMB2 unpacked mesh exceeds limit {MAX_DECOMPRESSED_MESH_BYTES}");
        }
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
        if out.len().saturating_add(len) > MAX_DECOMPRESSED_MESH_BYTES {
            bail!("UMB2 unpacked mesh exceeds limit {MAX_DECOMPRESSED_MESH_BYTES}");
        }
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
            if out.len().saturating_add(out_bytes as usize) > MAX_DECOMPRESSED_MESH_BYTES {
                bail!("UMB2 unpacked mesh exceeds limit {MAX_DECOMPRESSED_MESH_BYTES}");
            }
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
            if out.len().saturating_add(len) > MAX_DECOMPRESSED_MESH_BYTES {
                bail!("UMB2 unpacked mesh exceeds limit {MAX_DECOMPRESSED_MESH_BYTES}");
            }
            out.extend_from_slice(&(len as u32).to_le_bytes());
            unshuffle_stride4(ch, &mut out);
        } else {
            bail!("unsupported UMB2 submesh encoding mode {mode}");
        }
    }

    let meta_len = read_u32(&mut pos)? as usize;
    let meta = read_slice(&mut pos, meta_len)?;
    if out.len().saturating_add(meta_len) > MAX_DECOMPRESSED_MESH_BYTES {
        bail!("UMB2 unpacked mesh exceeds limit {MAX_DECOMPRESSED_MESH_BYTES}");
    }
    out.extend_from_slice(&(meta_len as u32).to_le_bytes());
    out.extend_from_slice(meta);
    Ok(out)
}

fn frame_raw_chunk(raw: &[u8]) -> Result<Vec<u8>> {
    let raw_len: u32 = raw
        .len()
        .try_into()
        .context("umesh uncompressed chunk exceeds 4 GiB")?;
    let mut out = Vec::with_capacity(5 + raw.len());
    out.extend_from_slice(&raw_len.to_le_bytes());
    out.push(CHUNK_CODEC_RAW);
    out.extend_from_slice(raw);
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
    if body.len() >= raw.len() {
        return frame_raw_chunk(raw);
    }
    let mut out = Vec::with_capacity(5 + body.len());
    out.extend_from_slice(&raw_len.to_le_bytes());
    out.push(codec);
    out.extend_from_slice(body);
    Ok(out)
}

fn decompress_v4_chunk(compressed: &[u8], max_bytes: usize, label: &str) -> Result<Vec<u8>> {
    if compressed.len() < 5 {
        bail!("truncated .umesh codec-tagged {label}");
    }
    let uncompressed_len = u32::from_le_bytes(compressed[..4].try_into()?) as usize;
    if uncompressed_len > max_bytes {
        bail!(".umesh {label} uncompressed size {uncompressed_len} exceeds limit {max_bytes}");
    }
    let codec = compressed[4];
    let body = &compressed[5..];
    match codec {
        CHUNK_CODEC_LZ4 => {
            check_lz4_expansion_bound(body.len(), uncompressed_len, label)?;
            lz4_flex::decompress(body, uncompressed_len)
                .map_err(|e| anyhow::anyhow!("decompressing .umesh LZ4 {label}: {e}"))
        }
        CHUNK_CODEC_DEFLATE => {
            let init_cap = uncompressed_len.min(
                body.len()
                    .saturating_mul(DEFLATE_PREALLOC_MULTIPLIER)
                    .max(DEFLATE_PREALLOC_MIN),
            );
            let mut out = Vec::with_capacity(init_cap);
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
        CHUNK_CODEC_RAW => {
            if body.len() != uncompressed_len {
                bail!(
                    ".umesh raw {label} length mismatch (expected {uncompressed_len}, got {})",
                    body.len()
                );
            }
            Ok(body.to_vec())
        }
        other => bail!("unsupported .umesh chunk codec {other} in {label}"),
    }
}

/// Returns `true` when `bytes` begins with the `UMC1` binary animation clip magic header.
pub fn is_binary_clip(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && &bytes[..4] == UMC1_MAGIC
}

#[inline]
fn all_zero_bytes(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| b == 0)
}

enum ParsedUmc1Record {
    Vec {
        kind: u8,
        comps: usize,
        path_idx: u32,
        time_idx: u32,
        key_count: usize,
        values: Vec<u8>,
        in_slopes: Vec<u8>,
        out_slopes: Vec<u8>,
    },
    Float {
        path_idx: u32,
        attr_idx: u32,
        class_id: [u8; 4],
        time_idx: u32,
        key_count: usize,
        values: Vec<u8>,
        in_slopes: Vec<u8>,
        out_slopes: Vec<u8>,
    },
    Parameter {
        path_idx: u32,
        attr_idx: u32,
        class_id: [u8; 4],
        pre_infinity: [u8; 4],
        post_infinity: [u8; 4],
        time_idx: u32,
        key_count: usize,
        fields: Vec<u8>,
    },
}

/// Losslessly packs a canonical `UMC1` binary animation clip payload into `UMC2` (deduplicated
/// string & time tables, bit-exact constant/zero-slope/symmetric-slope curve modes, and
/// component-deinterleaved ZigZag-delta byte-plane shuffling) while expanding back bit-for-bit
/// identically to `UMC1`.
fn pack_umc1_to_umc2<'a>(umc1: &'a [u8]) -> Option<Vec<u8>> {
    if umc1.len() < 8 || &umc1[..4] != UMC1_MAGIC {
        return None;
    }
    let record_count = u32::from_le_bytes(umc1[4..8].try_into().ok()?) as usize;
    if record_count > MAX_UMC2_RECORDS || record_count > umc1.len() {
        return None;
    }
    let mut pos = 8usize;
    let read_u8 = |pos: &mut usize| -> Option<u8> {
        let b = *umc1.get(*pos)?;
        *pos += 1;
        Some(b)
    };
    let read_u32 = |pos: &mut usize| -> Option<u32> {
        let end = pos.checked_add(4)?;
        let s = umc1.get(*pos..end)?;
        *pos = end;
        Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    };
    let read_arr4 = |pos: &mut usize| -> Option<[u8; 4]> {
        let end = pos.checked_add(4)?;
        let s = umc1.get(*pos..end)?;
        *pos = end;
        Some([s[0], s[1], s[2], s[3]])
    };
    let read_slice = |pos: &mut usize, len: usize| -> Option<&'a [u8]> {
        let end = pos.checked_add(len)?;
        let s = umc1.get(*pos..end)?;
        *pos = end;
        Some(s)
    };
    let read_str_bytes = |pos: &mut usize| -> Option<&'a [u8]> {
        let len = read_u32(pos)? as usize;
        read_slice(pos, len)
    };

    let mut strings: Vec<&'a [u8]> = Vec::new();
    let mut string_map: HashMap<&'a [u8], u32> = HashMap::new();
    let mut intern_str = |s: &'a [u8]| -> Option<u32> {
        if let Some(&idx) = string_map.get(s) {
            return Some(idx);
        }
        if strings.len() >= MAX_UMC2_STRINGS {
            return None;
        }
        let idx = u32::try_from(strings.len()).ok()?;
        strings.push(s);
        string_map.insert(s, idx);
        Some(idx)
    };

    let mut time_tables: Vec<Vec<u8>> = Vec::new();
    let mut time_map: HashMap<Vec<u8>, u32> = HashMap::new();
    let mut intern_times = |times: Vec<u8>| -> Option<u32> {
        if let Some(&idx) = time_map.get(&times) {
            return Some(idx);
        }
        if time_tables.len() >= MAX_UMC2_TIME_TABLES {
            return None;
        }
        let idx = u32::try_from(time_tables.len()).ok()?;
        time_map.insert(times.clone(), idx);
        time_tables.push(times);
        Some(idx)
    };

    let mut records = Vec::with_capacity(record_count.min(1024));
    for _ in 0..record_count {
        let kind = read_u8(&mut pos)?;
        let path_idx = intern_str(read_str_bytes(&mut pos)?)?;
        match kind {
            CURVE_KIND_POSITION | CURVE_KIND_ROTATION | CURVE_KIND_SCALE => {
                let comps = if kind == CURVE_KIND_ROTATION { 4 } else { 3 };
                let val_bytes = comps * 4;
                let key_stride = 4 + val_bytes * 3;
                let key_count = read_u32(&mut pos)? as usize;
                let raw_keys = read_slice(&mut pos, key_count.checked_mul(key_stride)?)?;
                let mut times = Vec::with_capacity(key_count * 4);
                let mut values = Vec::with_capacity(key_count * val_bytes);
                let mut in_slopes = Vec::with_capacity(key_count * val_bytes);
                let mut out_slopes = Vec::with_capacity(key_count * val_bytes);
                for key in raw_keys.chunks_exact(key_stride) {
                    times.extend_from_slice(&key[0..4]);
                    values.extend_from_slice(&key[4..4 + val_bytes]);
                    in_slopes.extend_from_slice(&key[4 + val_bytes..4 + val_bytes * 2]);
                    out_slopes.extend_from_slice(&key[4 + val_bytes * 2..4 + val_bytes * 3]);
                }
                let time_idx = intern_times(times)?;
                records.push(ParsedUmc1Record::Vec {
                    kind,
                    comps,
                    path_idx,
                    time_idx,
                    key_count,
                    values,
                    in_slopes,
                    out_slopes,
                });
            }
            CURVE_KIND_FLOAT => {
                let attr_idx = intern_str(read_str_bytes(&mut pos)?)?;
                let class_id = read_arr4(&mut pos)?;
                let key_count = read_u32(&mut pos)? as usize;
                let raw_keys = read_slice(&mut pos, key_count.checked_mul(16)?)?;
                let mut times = Vec::with_capacity(key_count * 4);
                let mut values = Vec::with_capacity(key_count * 4);
                let mut in_slopes = Vec::with_capacity(key_count * 4);
                let mut out_slopes = Vec::with_capacity(key_count * 4);
                for key in raw_keys.chunks_exact(16) {
                    times.extend_from_slice(&key[0..4]);
                    values.extend_from_slice(&key[4..8]);
                    in_slopes.extend_from_slice(&key[8..12]);
                    out_slopes.extend_from_slice(&key[12..16]);
                }
                let time_idx = intern_times(times)?;
                records.push(ParsedUmc1Record::Float {
                    path_idx,
                    attr_idx,
                    class_id,
                    time_idx,
                    key_count,
                    values,
                    in_slopes,
                    out_slopes,
                });
            }
            CURVE_KIND_PARAMETER => {
                let attr_idx = intern_str(read_str_bytes(&mut pos)?)?;
                let class_id = read_arr4(&mut pos)?;
                let pre_infinity = read_arr4(&mut pos)?;
                let post_infinity = read_arr4(&mut pos)?;
                let key_count = read_u32(&mut pos)? as usize;
                let raw_keys = read_slice(&mut pos, key_count.checked_mul(32)?)?;
                let mut times = Vec::with_capacity(key_count * 4);
                let mut fields = Vec::with_capacity(key_count * 28);
                for key in raw_keys.chunks_exact(32) {
                    times.extend_from_slice(&key[0..4]);
                    fields.extend_from_slice(&key[4..32]);
                }
                let time_idx = intern_times(times)?;
                records.push(ParsedUmc1Record::Parameter {
                    path_idx,
                    attr_idx,
                    class_id,
                    pre_infinity,
                    post_infinity,
                    time_idx,
                    key_count,
                    fields,
                });
            }
            _ => return None,
        }
    }
    if pos != umc1.len() {
        return None;
    }

    let mut out = Vec::with_capacity(umc1.len() / 2 + 64);
    out.extend_from_slice(UMC2_MAGIC);

    let mut scratch_a = Vec::new();
    let mut scratch_b = Vec::new();
    let mut lz4_scratch = Vec::new();

    write_varint_u32(strings.len() as u32, &mut out);
    for s in &strings {
        write_varint_u32(u32::try_from(s.len()).ok()?, &mut out);
        out.extend_from_slice(s);
    }

    write_varint_u32(time_tables.len() as u32, &mut out);
    for table in &time_tables {
        write_umb3_attr_channel(
            table,
            1,
            &mut out,
            &mut scratch_a,
            &mut scratch_b,
            &mut lz4_scratch,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn write_curve_channels(
        comps: usize,
        key_count: usize,
        values: &[u8],
        in_slopes: &[u8],
        out_slopes: &[u8],
        out: &mut Vec<u8>,
        scratch_a: &mut Vec<u8>,
        scratch_b: &mut Vec<u8>,
        lz4_scratch: &mut Vec<u8>,
    ) {
        if key_count == 0 {
            return;
        }
        let stride = comps * 4;
        let zero_slopes = all_zero_bytes(in_slopes) && all_zero_bytes(out_slopes);
        if zero_slopes
            && values
                .chunks_exact(stride)
                .all(|chunk| chunk == &values[..stride])
        {
            out.push(CURVE_FLAG_CONSTANT);
            out.extend_from_slice(&values[..stride]);
            return;
        }
        if zero_slopes {
            out.push(CURVE_FLAG_ZERO_SLOPES);
            write_umb3_attr_channel(values, comps, out, scratch_a, scratch_b, lz4_scratch);
            return;
        }
        if in_slopes == out_slopes {
            out.push(CURVE_FLAG_SYMMETRIC_SLOPES);
            write_umb3_attr_channel(values, comps, out, scratch_a, scratch_b, lz4_scratch);
            write_umb3_attr_channel(in_slopes, comps, out, scratch_a, scratch_b, lz4_scratch);
            return;
        }
        out.push(0);
        write_umb3_attr_channel(values, comps, out, scratch_a, scratch_b, lz4_scratch);
        write_umb3_attr_channel(in_slopes, comps, out, scratch_a, scratch_b, lz4_scratch);
        write_umb3_attr_channel(out_slopes, comps, out, scratch_a, scratch_b, lz4_scratch);
    }

    write_varint_u32(records.len() as u32, &mut out);
    for rec in &records {
        match rec {
            ParsedUmc1Record::Vec {
                kind,
                comps,
                path_idx,
                time_idx,
                key_count,
                values,
                in_slopes,
                out_slopes,
            } => {
                out.push(*kind);
                write_varint_u32(*path_idx, &mut out);
                write_varint_u32(*time_idx, &mut out);
                write_curve_channels(
                    *comps,
                    *key_count,
                    values,
                    in_slopes,
                    out_slopes,
                    &mut out,
                    &mut scratch_a,
                    &mut scratch_b,
                    &mut lz4_scratch,
                );
            }
            ParsedUmc1Record::Float {
                path_idx,
                attr_idx,
                class_id,
                time_idx,
                key_count,
                values,
                in_slopes,
                out_slopes,
            } => {
                out.push(CURVE_KIND_FLOAT);
                write_varint_u32(*path_idx, &mut out);
                write_varint_u32(*attr_idx, &mut out);
                out.extend_from_slice(class_id);
                write_varint_u32(*time_idx, &mut out);
                write_curve_channels(
                    1,
                    *key_count,
                    values,
                    in_slopes,
                    out_slopes,
                    &mut out,
                    &mut scratch_a,
                    &mut scratch_b,
                    &mut lz4_scratch,
                );
            }
            ParsedUmc1Record::Parameter {
                path_idx,
                attr_idx,
                class_id,
                pre_infinity,
                post_infinity,
                time_idx,
                key_count,
                fields,
            } => {
                out.push(CURVE_KIND_PARAMETER);
                write_varint_u32(*path_idx, &mut out);
                write_varint_u32(*attr_idx, &mut out);
                out.extend_from_slice(class_id);
                out.extend_from_slice(pre_infinity);
                out.extend_from_slice(post_infinity);
                write_varint_u32(*time_idx, &mut out);
                if *key_count > 0 {
                    write_umb3_attr_channel(
                        fields,
                        7,
                        &mut out,
                        &mut scratch_a,
                        &mut scratch_b,
                        &mut lz4_scratch,
                    );
                }
            }
        }
    }
    Some(out)
}

/// Losslessly expands a `UMC2` binary clip payload back into canonical bit-exact `UMC1` bytes.
fn unpack_umc2_to_umc1(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() < 4 || &bytes[..4] != UMC2_MAGIC {
        bail!("invalid UMC2 magic");
    }
    let mut pos = 4usize;
    let read_u8 = |pos: &mut usize| -> Result<u8> {
        let b = *bytes.get(*pos).context("truncated UMC2 u8")?;
        *pos += 1;
        Ok(b)
    };
    let read_u32 = |pos: &mut usize| -> Result<u32> {
        let end = pos.checked_add(4).context("UMC2 offset overflow")?;
        let slice = bytes.get(*pos..end).context("truncated UMC2 u32")?;
        *pos = end;
        Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
    };
    let read_slice = |pos: &mut usize, len: usize| -> Result<&[u8]> {
        let end = pos.checked_add(len).context("UMC2 slice overflow")?;
        let slice = bytes.get(*pos..end).context("truncated UMC2 slice")?;
        *pos = end;
        Ok(slice)
    };

    let string_count = read_varint_u32(bytes, &mut pos)? as usize;
    if string_count > MAX_UMC2_STRINGS || string_count > bytes.len().saturating_sub(pos) {
        bail!("UMC2 string table count {string_count} exceeds limit");
    }
    let mut strings: Vec<&[u8]> = Vec::with_capacity(string_count.min(4096));
    for _ in 0..string_count {
        let len = read_varint_u32(bytes, &mut pos)? as usize;
        strings.push(read_slice(&mut pos, len)?);
    }

    let time_table_count = read_varint_u32(bytes, &mut pos)? as usize;
    if time_table_count > MAX_UMC2_TIME_TABLES
        || time_table_count > bytes.len().saturating_sub(pos) / 5
    {
        bail!("UMC2 time table count {time_table_count} exceeds limit");
    }
    let mut time_tables: Vec<Vec<u8>> = Vec::with_capacity(time_table_count.min(1024));
    let mut total_time_bytes = 0usize;
    for _ in 0..time_table_count {
        let mode = read_u8(&mut pos)?;
        let len = read_u32(&mut pos)? as usize;
        if !len.is_multiple_of(4) {
            bail!("UMC2 time table byte length {len} is not a multiple of 4");
        }
        total_time_bytes = total_time_bytes
            .checked_add(len)
            .context("UMC2 time table byte total overflow")?;
        if total_time_bytes > MAX_DECOMPRESSED_CLIP_BYTES {
            bail!(
                "UMC2 time table total {total_time_bytes} exceeds limit {MAX_DECOMPRESSED_CLIP_BYTES}"
            );
        }
        let payload = read_slice(&mut pos, len)?;
        let mut table = Vec::with_capacity(len);
        read_umb3_attr_channel(mode, payload, 1, &mut table)?;
        time_tables.push(table);
    }

    let record_count = read_varint_u32(bytes, &mut pos)? as usize;
    if record_count > MAX_UMC2_RECORDS || record_count > bytes.len().saturating_sub(pos) / 3 {
        bail!("UMC2 record count {record_count} exceeds limit");
    }

    let mut out = Vec::with_capacity(
        bytes
            .len()
            .saturating_mul(2)
            .min(MAX_DECOMPRESSED_CLIP_BYTES),
    );
    out.extend_from_slice(UMC1_MAGIC);
    out.extend_from_slice(&(record_count as u32).to_le_bytes());

    let check_budget = |out_len: usize, add: usize| -> Result<()> {
        let new_len = out_len
            .checked_add(add)
            .context("UMC2 unpacked clip size overflow")?;
        if new_len > MAX_DECOMPRESSED_CLIP_BYTES {
            bail!("UMC2 unpacked clip size {new_len} exceeds limit {MAX_DECOMPRESSED_CLIP_BYTES}");
        }
        Ok(())
    };
    let write_umc1_str = |out: &mut Vec<u8>, s: &[u8]| -> Result<()> {
        check_budget(out.len(), 4usize.saturating_add(s.len()))?;
        let len: u32 = s.len().try_into().context("UMC2 string exceeds 4 GiB")?;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(s);
        Ok(())
    };

    let mut values_buf = Vec::new();
    let mut in_buf = Vec::new();
    let mut out_buf = Vec::new();
    let zero_block = [0u8; 32]; // max 4 floats * 2 slopes = 32 zero bytes

    for _ in 0..record_count {
        let kind = read_u8(&mut pos)?;
        let path_idx = read_varint_u32(bytes, &mut pos)? as usize;
        let path = *strings
            .get(path_idx)
            .context("UMC2 path index out of range")?;

        match kind {
            CURVE_KIND_POSITION | CURVE_KIND_ROTATION | CURVE_KIND_SCALE | CURVE_KIND_FLOAT => {
                let comps = match kind {
                    CURVE_KIND_ROTATION => 4usize,
                    CURVE_KIND_FLOAT => 1usize,
                    _ => 3usize,
                };
                let stride = comps * 4;
                let attr_and_class = if kind == CURVE_KIND_FLOAT {
                    let attr_idx = read_varint_u32(bytes, &mut pos)? as usize;
                    let attr = *strings
                        .get(attr_idx)
                        .context("UMC2 attribute index out of range")?;
                    let class_id = read_slice(&mut pos, 4)?;
                    Some((attr, class_id))
                } else {
                    None
                };
                let time_idx = read_varint_u32(bytes, &mut pos)? as usize;
                let times = time_tables
                    .get(time_idx)
                    .context("UMC2 time table index out of range")?;
                let key_count = times.len() / 4;
                let key_stride = 4 + stride * 3;
                let keys_bytes = key_count
                    .checked_mul(key_stride)
                    .context("UMC2 curve byte size overflow")?;
                let header_bytes =
                    1 + 4 + path.len() + attr_and_class.map_or(0, |(a, _)| 4 + a.len() + 4) + 4;
                check_budget(
                    out.len(),
                    header_bytes
                        .checked_add(keys_bytes)
                        .context("UMC2 curve total overflow")?,
                )?;

                out.push(kind);
                write_umc1_str(&mut out, path)?;
                if let Some((attr, class_id)) = attr_and_class {
                    write_umc1_str(&mut out, attr)?;
                    out.extend_from_slice(class_id);
                }
                out.extend_from_slice(&(key_count as u32).to_le_bytes());

                if key_count == 0 {
                    continue;
                }
                let expected_chan_len = key_count
                    .checked_mul(stride)
                    .context("UMC2 channel byte length overflow")?;
                let flags = read_u8(&mut pos)?;
                match flags {
                    CURVE_FLAG_CONSTANT => {
                        let const_val = read_slice(&mut pos, stride)?;
                        let zeros = &zero_block[..stride * 2];
                        out.reserve(keys_bytes);
                        for k in 0..key_count {
                            out.extend_from_slice(&times[k * 4..k * 4 + 4]);
                            out.extend_from_slice(const_val);
                            out.extend_from_slice(zeros);
                        }
                    }
                    CURVE_FLAG_ZERO_SLOPES => {
                        let mode = read_u8(&mut pos)?;
                        let len = read_u32(&mut pos)? as usize;
                        if len != expected_chan_len {
                            bail!(
                                "UMC2 values channel length {len} != expected {expected_chan_len}"
                            );
                        }
                        let ch = read_slice(&mut pos, len)?;
                        values_buf.clear();
                        read_umb3_attr_channel(mode, ch, comps, &mut values_buf)?;
                        let zeros = &zero_block[..stride * 2];
                        out.reserve(keys_bytes);
                        for k in 0..key_count {
                            out.extend_from_slice(&times[k * 4..k * 4 + 4]);
                            out.extend_from_slice(&values_buf[k * stride..(k + 1) * stride]);
                            out.extend_from_slice(zeros);
                        }
                    }
                    CURVE_FLAG_SYMMETRIC_SLOPES => {
                        let v_mode = read_u8(&mut pos)?;
                        let v_len = read_u32(&mut pos)? as usize;
                        if v_len != expected_chan_len {
                            bail!(
                                "UMC2 values channel length {v_len} != expected {expected_chan_len}"
                            );
                        }
                        let v_ch = read_slice(&mut pos, v_len)?;
                        values_buf.clear();
                        read_umb3_attr_channel(v_mode, v_ch, comps, &mut values_buf)?;

                        let s_mode = read_u8(&mut pos)?;
                        let s_len = read_u32(&mut pos)? as usize;
                        if s_len != expected_chan_len {
                            bail!(
                                "UMC2 symmetric slopes channel length {s_len} != expected {expected_chan_len}"
                            );
                        }
                        let s_ch = read_slice(&mut pos, s_len)?;
                        in_buf.clear();
                        read_umb3_attr_channel(s_mode, s_ch, comps, &mut in_buf)?;

                        out.reserve(keys_bytes);
                        for k in 0..key_count {
                            out.extend_from_slice(&times[k * 4..k * 4 + 4]);
                            out.extend_from_slice(&values_buf[k * stride..(k + 1) * stride]);
                            let slope = &in_buf[k * stride..(k + 1) * stride];
                            out.extend_from_slice(slope);
                            out.extend_from_slice(slope);
                        }
                    }
                    0 => {
                        let v_mode = read_u8(&mut pos)?;
                        let v_len = read_u32(&mut pos)? as usize;
                        if v_len != expected_chan_len {
                            bail!(
                                "UMC2 values channel length {v_len} != expected {expected_chan_len}"
                            );
                        }
                        let v_ch = read_slice(&mut pos, v_len)?;
                        values_buf.clear();
                        read_umb3_attr_channel(v_mode, v_ch, comps, &mut values_buf)?;

                        let in_mode = read_u8(&mut pos)?;
                        let in_len = read_u32(&mut pos)? as usize;
                        if in_len != expected_chan_len {
                            bail!(
                                "UMC2 in_slopes channel length {in_len} != expected {expected_chan_len}"
                            );
                        }
                        let in_ch = read_slice(&mut pos, in_len)?;
                        in_buf.clear();
                        read_umb3_attr_channel(in_mode, in_ch, comps, &mut in_buf)?;

                        let out_mode = read_u8(&mut pos)?;
                        let out_len = read_u32(&mut pos)? as usize;
                        if out_len != expected_chan_len {
                            bail!(
                                "UMC2 out_slopes channel length {out_len} != expected {expected_chan_len}"
                            );
                        }
                        let out_ch = read_slice(&mut pos, out_len)?;
                        out_buf.clear();
                        read_umb3_attr_channel(out_mode, out_ch, comps, &mut out_buf)?;

                        out.reserve(keys_bytes);
                        for k in 0..key_count {
                            out.extend_from_slice(&times[k * 4..k * 4 + 4]);
                            out.extend_from_slice(&values_buf[k * stride..(k + 1) * stride]);
                            out.extend_from_slice(&in_buf[k * stride..(k + 1) * stride]);
                            out.extend_from_slice(&out_buf[k * stride..(k + 1) * stride]);
                        }
                    }
                    other => bail!("unsupported UMC2 curve flags 0x{other:02x}"),
                }
            }
            CURVE_KIND_PARAMETER => {
                let attr_idx = read_varint_u32(bytes, &mut pos)? as usize;
                let attr = *strings
                    .get(attr_idx)
                    .context("UMC2 parameter attribute index out of range")?;
                let meta_12 = read_slice(&mut pos, 12)?;
                let time_idx = read_varint_u32(bytes, &mut pos)? as usize;
                let times = time_tables
                    .get(time_idx)
                    .context("UMC2 time table index out of range")?;
                let key_count = times.len() / 4;
                let keys_bytes = key_count
                    .checked_mul(32)
                    .context("UMC2 parameter curve byte size overflow")?;
                let header_bytes = 1 + 4 + path.len() + 4 + attr.len() + 12 + 4;
                check_budget(
                    out.len(),
                    header_bytes
                        .checked_add(keys_bytes)
                        .context("UMC2 parameter total overflow")?,
                )?;

                out.push(CURVE_KIND_PARAMETER);
                write_umc1_str(&mut out, path)?;
                write_umc1_str(&mut out, attr)?;
                out.extend_from_slice(meta_12);
                out.extend_from_slice(&(key_count as u32).to_le_bytes());

                if key_count == 0 {
                    continue;
                }
                let expected_fields_len = key_count
                    .checked_mul(28)
                    .context("UMC2 parameter fields length overflow")?;
                let mode = read_u8(&mut pos)?;
                let len = read_u32(&mut pos)? as usize;
                if len != expected_fields_len {
                    bail!("UMC2 parameter fields length {len} != expected {expected_fields_len}");
                }
                let ch = read_slice(&mut pos, len)?;
                values_buf.clear();
                read_umb3_attr_channel(mode, ch, 7, &mut values_buf)?;
                out.reserve(keys_bytes);
                for k in 0..key_count {
                    out.extend_from_slice(&times[k * 4..k * 4 + 4]);
                    out.extend_from_slice(&values_buf[k * 28..(k + 1) * 28]);
                }
            }
            other => bail!("unsupported UMC2 curve kind {other}"),
        }
    }

    if pos != bytes.len() {
        bail!(
            "UMC2 trailing bytes after curves (consumed {pos} of {})",
            bytes.len()
        );
    }
    Ok(out)
}

fn encode_container(
    main_file_id: i64,
    docs_blob: &[u8],
    mesh_jsons: &[Vec<u8>],
    clip_payloads: &[Vec<u8>],
    mesh_options: MeshEncodeOptions,
    for_zip_archive: bool,
) -> Result<Vec<u8>> {
    let compressed_docs = if for_zip_archive {
        frame_raw_chunk(docs_blob)?
    } else {
        compress_v4_chunk(docs_blob, true)?
    };
    let docs_len: u32 = compressed_docs
        .len()
        .try_into()
        .context("umesh compressed docs blob exceeds 4 GiB")?;
    let mesh_count: u32 = mesh_jsons
        .len()
        .try_into()
        .context("umesh mesh count exceeds u32::MAX")?;
    let clip_count: u32 = clip_payloads
        .len()
        .try_into()
        .context("umesh clip count exceeds u32::MAX")?;

    let mut compressed_meshes = Vec::with_capacity(mesh_jsons.len());
    for raw in mesh_jsons {
        let prepared = if is_binary_mesh(raw) {
            pack_umb1_to_umb4(raw, mesh_options).or_else(|| pack_umb1_to_umb3(raw))
        } else {
            None
        };
        let chunk = if for_zip_archive {
            match prepared.as_deref() {
                Some(umb) => frame_raw_chunk(umb)?,
                None => frame_raw_chunk(raw)?,
            }
        } else {
            match prepared.as_deref() {
                Some(umb) => compress_v4_chunk(umb, false)?,
                None => compress_v4_chunk(raw, true)?,
            }
        };
        compressed_meshes.push(chunk);
    }

    // Deduplicate identical clip payloads (e.g. partial-take humanoid clips that share the same
    // full-take curve data) so multiple clip directory entries point to one stored chunk.
    let mut unique_clip_chunks: Vec<Vec<u8>> = Vec::new();
    let mut clip_dedup: HashMap<&[u8], usize> = HashMap::new();
    let mut clip_to_unique: Vec<usize> = Vec::with_capacity(clip_payloads.len());
    for raw in clip_payloads {
        if let Some(&unique_idx) = clip_dedup.get(raw.as_slice()) {
            clip_to_unique.push(unique_idx);
            continue;
        }
        let prepared = if is_binary_clip(raw) {
            pack_umc1_to_umc2(raw)
        } else {
            None
        };
        let chunk = if for_zip_archive {
            match prepared.as_deref() {
                Some(umc2) => frame_raw_chunk(umc2)?,
                None => frame_raw_chunk(raw)?,
            }
        } else {
            match prepared.as_deref() {
                Some(umc2) => compress_v4_chunk(umc2, true)?,
                None => compress_v4_chunk(raw, true)?,
            }
        };
        let unique_idx = unique_clip_chunks.len();
        unique_clip_chunks.push(chunk);
        clip_dedup.insert(raw.as_slice(), unique_idx);
        clip_to_unique.push(unique_idx);
    }

    let has_clips = !clip_payloads.is_empty();
    let flags = HEADER_FLAG_CODEC_TAGGED | if has_clips { HEADER_FLAG_HAS_CLIPS } else { 0 };
    let dir_offset = HEADER_LEN
        .checked_add(compressed_docs.len())
        .context("umesh directory offset overflow")?;
    let mesh_dir_bytes = compressed_meshes
        .len()
        .checked_mul(8)
        .context("umesh mesh directory size overflow")?;
    let clip_dir_bytes = if has_clips {
        4usize
            .checked_add(
                clip_payloads
                    .len()
                    .checked_mul(8)
                    .context("umesh clip directory size overflow")?,
            )
            .context("umesh clip directory size overflow")?
    } else {
        0
    };
    let payload_start = dir_offset
        .checked_add(mesh_dir_bytes)
        .and_then(|n| n.checked_add(clip_dir_bytes))
        .context("umesh payload start overflow")?;
    let mut total_size = payload_start;
    for chunk in &compressed_meshes {
        total_size = total_size
            .checked_add(chunk.len())
            .context("umesh total size overflow")?;
    }
    for chunk in &unique_clip_chunks {
        total_size = total_size
            .checked_add(chunk.len())
            .context("umesh total size overflow")?;
    }

    let mut out = Vec::with_capacity(total_size);
    out.extend_from_slice(UMESH_MAGIC);
    out.extend_from_slice(&UMESH_FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&main_file_id.to_le_bytes());
    out.extend_from_slice(&docs_len.to_le_bytes());
    out.extend_from_slice(&mesh_count.to_le_bytes());
    out.extend_from_slice(&compressed_docs);

    let mut cursor = payload_start;
    for chunk in &compressed_meshes {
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

    if has_clips {
        let mut unique_entries: Vec<(u32, u32)> = Vec::with_capacity(unique_clip_chunks.len());
        for chunk in &unique_clip_chunks {
            let off: u32 = cursor
                .try_into()
                .context("umesh clip payload offset exceeds 4 GiB")?;
            let len: u32 = chunk
                .len()
                .try_into()
                .context("umesh compressed clip exceeds 4 GiB")?;
            unique_entries.push((off, len));
            cursor = cursor
                .checked_add(chunk.len())
                .context("umesh clip payload cursor overflow")?;
        }
        out.extend_from_slice(&clip_count.to_le_bytes());
        for &unique_idx in &clip_to_unique {
            let (off, len) = unique_entries[unique_idx];
            out.extend_from_slice(&off.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
        }
    }

    for chunk in &compressed_meshes {
        out.extend_from_slice(chunk);
    }
    for chunk in &unique_clip_chunks {
        out.extend_from_slice(chunk);
    }
    Ok(out)
}

/// Encodes a model's binary document blob and per-mesh payloads (`UMB1` binary or JSON) into a
/// `.umesh` v7 buffer for standalone disk/bundle storage (Deflate/LZ4HC docs + LZ4HC `UMB3`
/// lossless geometry chunks for multi-GB/s runtime decode).
pub fn encode(main_file_id: i64, docs_blob: &[u8], mesh_jsons: &[Vec<u8>]) -> Result<Vec<u8>> {
    encode_container(
        main_file_id,
        docs_blob,
        mesh_jsons,
        &[],
        MeshEncodeOptions::lossless(),
        false,
    )
}

/// Encodes a model's binary document blob, per-mesh payloads (`UMB1` binary or JSON), and
/// per-clip `UMC1` binary payloads into a `.umesh` v7 buffer for standalone disk/bundle storage.
pub fn encode_with_clips(
    main_file_id: i64,
    docs_blob: &[u8],
    mesh_jsons: &[Vec<u8>],
    clip_payloads: &[Vec<u8>],
) -> Result<Vec<u8>> {
    encode_container(
        main_file_id,
        docs_blob,
        mesh_jsons,
        clip_payloads,
        MeshEncodeOptions::lossless(),
        false,
    )
}

/// Encodes a model's binary document blob, per-mesh payloads, and per-clip `UMC1` payloads into a
/// `.umesh` v7 buffer for standalone disk/bundle storage, applying `UMB4` channel compression when
/// permitted by `mesh_options`.
pub fn encode_with_clips_and_options(
    main_file_id: i64,
    docs_blob: &[u8],
    mesh_jsons: &[Vec<u8>],
    clip_payloads: &[Vec<u8>],
    mesh_options: MeshEncodeOptions,
) -> Result<Vec<u8>> {
    encode_container(
        main_file_id,
        docs_blob,
        mesh_jsons,
        clip_payloads,
        mesh_options,
        false,
    )
}

/// Encodes a model's binary document blob and per-mesh payloads into a `.umesh` v7 buffer for
/// storage inside a DEFLATE-compressed archive (such as an Android APK): uses `UMB3` lossless
/// geometry transforms with `CHUNK_CODEC_RAW` framing so APK ZIP DEFLATE compresses once without
/// `DEFLATE(LZ4HC)` / `DEFLATE(DEFLATE)` double-compression or inner runtime decompression.
pub fn encode_for_zip_archive(
    main_file_id: i64,
    docs_blob: &[u8],
    mesh_jsons: &[Vec<u8>],
) -> Result<Vec<u8>> {
    encode_container(
        main_file_id,
        docs_blob,
        mesh_jsons,
        &[],
        MeshEncodeOptions::lossless(),
        true,
    )
}

/// Encodes a model's binary document blob, per-mesh payloads, and per-clip `UMC1` payloads into
/// a `.umesh` v7 buffer for storage inside a DEFLATE-compressed archive (such as an Android APK):
/// uses `UMB3` + `UMC2` lossless transforms with `CHUNK_CODEC_RAW` framing so outer ZIP DEFLATE
/// compresses once without double-compression.
pub fn encode_for_zip_archive_with_clips(
    main_file_id: i64,
    docs_blob: &[u8],
    mesh_jsons: &[Vec<u8>],
    clip_payloads: &[Vec<u8>],
) -> Result<Vec<u8>> {
    encode_container(
        main_file_id,
        docs_blob,
        mesh_jsons,
        clip_payloads,
        MeshEncodeOptions::lossless(),
        true,
    )
}

/// Encodes a model's binary document blob, per-mesh payloads, and per-clip `UMC1` payloads into
/// a `.umesh` v7 buffer for storage inside a DEFLATE-compressed archive (such as an Android APK),
/// applying `UMB4` channel compression when permitted by `mesh_options`.
pub fn encode_for_zip_archive_with_clips_and_options(
    main_file_id: i64,
    docs_blob: &[u8],
    mesh_jsons: &[Vec<u8>],
    clip_payloads: &[Vec<u8>],
    mesh_options: MeshEncodeOptions,
) -> Result<Vec<u8>> {
    encode_container(
        main_file_id,
        docs_blob,
        mesh_jsons,
        clip_payloads,
        mesh_options,
        true,
    )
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
    if !matches!(version, 2 | 3 | 4 | 5 | 6 | 7 | UMESH_FORMAT_VERSION) {
        bail!("unsupported .umesh format version {version}");
    }
    let flags = u16::from_le_bytes([header[6], header[7]]);
    if flags & HEADER_FLAG_HAS_CLIPS != 0 && version < 6 {
        bail!("unsupported .umesh clip flag on format version {version}");
    }
    let main_file_id = i64::from_le_bytes(header[8..16].try_into()?);
    let docs_len = u32::from_le_bytes(header[16..20].try_into()?) as usize;
    let mesh_count = u32::from_le_bytes(header[20..24].try_into()?) as usize;
    let dir_bytes = mesh_count
        .checked_mul(8)
        .context("umesh directory size overflow")?;
    let mut dir_end = (HEADER_LEN as u64)
        .checked_add(docs_len as u64)
        .and_then(|n| n.checked_add(dir_bytes as u64))
        .context("umesh header size overflow")?;
    if flags & HEADER_FLAG_HAS_CLIPS != 0 {
        dir_end = dir_end
            .checked_add(4)
            .context("umesh clip header size overflow")?;
    }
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

fn unpack_mesh_payload(raw: &[u8]) -> Result<Option<Vec<u8>>> {
    if raw.len() >= 4 && &raw[..4] == UMB4_MAGIC {
        Ok(Some(unpack_umb4_to_umb1(raw)?))
    } else if raw.len() >= 4 && &raw[..4] == UMB3_MAGIC {
        Ok(Some(unpack_umb3_to_umb1(raw)?))
    } else if raw.len() >= 4 && &raw[..4] == UMB2_MAGIC {
        Ok(Some(unpack_umb2_to_umb1(raw)?))
    } else {
        Ok(None)
    }
}

fn decompress_mesh_chunk(flags: u16, compressed: &[u8], index: usize) -> Result<Vec<u8>> {
    if flags & HEADER_FLAG_CODEC_TAGGED != 0 {
        if compressed.len() < 5 {
            bail!("truncated .umesh codec-tagged mesh {index}");
        }
        // Zero-copy fast path for CHUNK_CODEC_RAW: unpack UMB3/UMB2 directly from the borrowed
        // slice without allocating an intermediate raw copy.
        if compressed[4] == CHUNK_CODEC_RAW {
            let uncompressed_len = u32::from_le_bytes(compressed[..4].try_into()?) as usize;
            if uncompressed_len > MAX_DECOMPRESSED_MESH_BYTES {
                bail!(
                    ".umesh mesh {index} uncompressed size {uncompressed_len} exceeds limit {MAX_DECOMPRESSED_MESH_BYTES}"
                );
            }
            let body = &compressed[5..];
            if body.len() != uncompressed_len {
                bail!(
                    ".umesh raw mesh {index} length mismatch (expected {uncompressed_len}, got {})",
                    body.len()
                );
            }
            return match unpack_mesh_payload(body)? {
                Some(unpacked) => Ok(unpacked),
                None => Ok(body.to_vec()),
            };
        }
        let raw = decompress_v4_chunk(
            compressed,
            MAX_DECOMPRESSED_MESH_BYTES,
            &format!("mesh {index}"),
        )?;
        return match unpack_mesh_payload(&raw)? {
            Some(unpacked) => Ok(unpacked),
            None => Ok(raw),
        };
    }
    if compressed.len() < 4 {
        bail!("truncated .umesh compressed mesh {index}");
    }
    let uncompressed_len = u32::from_le_bytes(compressed[..4].try_into()?) as usize;
    if uncompressed_len > MAX_DECOMPRESSED_MESH_BYTES {
        bail!(
            ".umesh mesh {index} uncompressed size {uncompressed_len} exceeds limit {MAX_DECOMPRESSED_MESH_BYTES}"
        );
    }
    check_lz4_expansion_bound(
        compressed.len() - 4,
        uncompressed_len,
        &format!("mesh {index}"),
    )?;
    let raw = lz4_flex::decompress_size_prepended(compressed)
        .map_err(|e| anyhow::anyhow!("decompressing .umesh mesh {index}: {e}"))?;
    match unpack_mesh_payload(&raw)? {
        Some(unpacked) => Ok(unpacked),
        None => Ok(raw),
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
    check_lz4_expansion_bound(compressed.len() - 4, uncompressed_len, "docs blob")?;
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
    let mut out = Vec::with_capacity(bytes.len().div_ceil(3) * 4);
    encode_base64_into(bytes, &mut out);
    // Every byte is an ASCII Base64 character, so `out` is always valid UTF-8.
    String::from_utf8(out).expect("ASCII Base64 bytes are valid UTF-8")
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

/// Returns the number of meshes stored in a `.umesh` buffer.
pub fn read_mesh_count(bytes: &[u8]) -> Result<usize> {
    Ok(parse_header(bytes)?.mesh_count)
}

/// Reads the number of meshes stored in a `.umesh` file on disk.
pub fn read_mesh_count_from_file(path: &Path) -> Result<usize> {
    let mut file = File::open(path)?;
    let total_len = file.metadata()?.len();
    let mut header = [0u8; HEADER_LEN];
    file.read_exact(&mut header)?;
    Ok(parse_header_bytes(&header, total_len)?.mesh_count)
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

fn unpack_clip_payload(raw: &[u8]) -> Result<Option<Vec<u8>>> {
    if raw.len() >= 4 && &raw[..4] == UMC2_MAGIC {
        Ok(Some(unpack_umc2_to_umc1(raw)?))
    } else {
        Ok(None)
    }
}

fn decompress_clip_chunk(flags: u16, compressed: &[u8], index: usize) -> Result<Vec<u8>> {
    if flags & HEADER_FLAG_CODEC_TAGGED == 0 {
        bail!(".umesh clip {index} requires codec-tagged framing");
    }
    if compressed.len() < 5 {
        bail!("truncated .umesh codec-tagged clip {index}");
    }
    if compressed[4] == CHUNK_CODEC_RAW {
        let uncompressed_len = u32::from_le_bytes(compressed[..4].try_into()?) as usize;
        if uncompressed_len > MAX_DECOMPRESSED_CLIP_BYTES {
            bail!(
                ".umesh clip {index} uncompressed size {uncompressed_len} exceeds limit {MAX_DECOMPRESSED_CLIP_BYTES}"
            );
        }
        let body = &compressed[5..];
        if body.len() != uncompressed_len {
            bail!(
                ".umesh raw clip {index} length mismatch (expected {uncompressed_len}, got {})",
                body.len()
            );
        }
        return match unpack_clip_payload(body)? {
            Some(unpacked) => Ok(unpacked),
            None => Ok(body.to_vec()),
        };
    }
    let raw = decompress_v4_chunk(
        compressed,
        MAX_DECOMPRESSED_CLIP_BYTES,
        &format!("clip {index}"),
    )?;
    match unpack_clip_payload(&raw)? {
        Some(unpacked) => Ok(unpacked),
        None => Ok(raw),
    }
}

/// Returns the number of binary animation clips stored in a `.umesh` buffer (`0` for v2–v5 or
/// clip-less v6 containers).
pub fn read_clip_count(bytes: &[u8]) -> Result<usize> {
    let h = parse_header(bytes)?;
    if h.flags & HEADER_FLAG_HAS_CLIPS == 0 {
        return Ok(0);
    }
    let clip_off = HEADER_LEN + h.docs_len + h.mesh_count * 8;
    let clip_count = u32::from_le_bytes(
        bytes
            .get(clip_off..clip_off + 4)
            .context("truncated .umesh clip count")?
            .try_into()?,
    ) as usize;
    let clip_dir_end = clip_off
        .checked_add(4)
        .and_then(|n| clip_count.checked_mul(8).and_then(|b| n.checked_add(b)))
        .context("umesh clip directory overflow")?;
    if bytes.len() < clip_dir_end {
        bail!("truncated .umesh clip directory");
    }
    Ok(clip_count)
}

/// Reads the number of binary animation clips stored in a `.umesh` file on disk.
pub fn read_clip_count_from_file(path: &Path) -> Result<usize> {
    let mut file = File::open(path)?;
    let total_len = file.metadata()?.len();
    let mut header = [0u8; HEADER_LEN];
    file.read_exact(&mut header)?;
    let h = parse_header_bytes(&header, total_len)?;
    if h.flags & HEADER_FLAG_HAS_CLIPS == 0 {
        return Ok(0);
    }
    let clip_off = (HEADER_LEN as u64) + (h.docs_len as u64) + (h.mesh_count as u64) * 8;
    file.seek(SeekFrom::Start(clip_off))?;
    let mut count_buf = [0u8; 4];
    file.read_exact(&mut count_buf)?;
    let clip_count = u32::from_le_bytes(count_buf) as usize;
    let clip_dir_end = clip_off
        .checked_add(4)
        .and_then(|n| {
            (clip_count as u64)
                .checked_mul(8)
                .and_then(|b| n.checked_add(b))
        })
        .context("umesh clip directory overflow")?;
    if total_len < clip_dir_end {
        bail!("truncated .umesh clip directory");
    }
    Ok(clip_count)
}

/// Decompresses and expands the `UMC1` binary clip curve payload for clip `index`.
pub fn read_clip_payload(bytes: &[u8], index: usize) -> Result<Vec<u8>> {
    let h = parse_header(bytes)?;
    if h.flags & HEADER_FLAG_HAS_CLIPS == 0 {
        bail!("no such clip {index} (umesh has 0 clip(s))");
    }
    let clip_off = HEADER_LEN + h.docs_len + h.mesh_count * 8;
    let clip_count = u32::from_le_bytes(
        bytes
            .get(clip_off..clip_off + 4)
            .context("truncated .umesh clip count")?
            .try_into()?,
    ) as usize;
    let clip_dir_end = clip_off
        .checked_add(4)
        .and_then(|n| clip_count.checked_mul(8).and_then(|b| n.checked_add(b)))
        .context("umesh clip directory overflow")?;
    if bytes.len() < clip_dir_end {
        bail!("truncated .umesh clip directory");
    }
    if index >= clip_count {
        bail!("no such clip {index} (umesh has {clip_count} clip(s))");
    }
    let entry_off = clip_off + 4 + index * 8;
    let off = u32::from_le_bytes(bytes[entry_off..entry_off + 4].try_into()?) as usize;
    let len = u32::from_le_bytes(bytes[entry_off + 4..entry_off + 8].try_into()?) as usize;
    let end = off.checked_add(len).context("umesh clip slice overflow")?;
    let compressed = bytes
        .get(off..end)
        .context("truncated .umesh clip payload")?;
    decompress_clip_chunk(h.flags, compressed, index)
}

/// Seeks directly to the v6 clip directory entry and returns the expanded `UMC1` binary clip
/// curve payload for clip `index`.
pub fn read_clip_payload_from_file(path: &Path, index: usize) -> Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let total_len = file.metadata()?.len();
    let mut header = [0u8; HEADER_LEN];
    file.read_exact(&mut header)?;
    let h = parse_header_bytes(&header, total_len)?;
    if h.flags & HEADER_FLAG_HAS_CLIPS == 0 {
        bail!("no such clip {index} (umesh has 0 clip(s))");
    }
    let clip_off = (HEADER_LEN as u64) + (h.docs_len as u64) + (h.mesh_count as u64) * 8;
    file.seek(SeekFrom::Start(clip_off))?;
    let mut count_buf = [0u8; 4];
    file.read_exact(&mut count_buf)?;
    let clip_count = u32::from_le_bytes(count_buf) as usize;
    let clip_dir_end = clip_off
        .checked_add(4)
        .and_then(|n| {
            (clip_count as u64)
                .checked_mul(8)
                .and_then(|b| n.checked_add(b))
        })
        .context("umesh clip directory overflow")?;
    if total_len < clip_dir_end {
        bail!("truncated .umesh clip directory");
    }
    if index >= clip_count {
        bail!("no such clip {index} (umesh has {clip_count} clip(s))");
    }
    if index > 0 {
        file.seek(SeekFrom::Start(clip_off + 4 + (index as u64) * 8))?;
    }
    let mut entry = [0u8; 8];
    file.read_exact(&mut entry)?;
    let off = u32::from_le_bytes(entry[0..4].try_into()?) as u64;
    let len = u32::from_le_bytes(entry[4..8].try_into()?) as usize;
    if len > MAX_DECOMPRESSED_CLIP_BYTES.saturating_add(64) {
        bail!(
            ".umesh clip {index} stored chunk size {len} exceeds limit {MAX_DECOMPRESSED_CLIP_BYTES}"
        );
    }
    let end = off
        .checked_add(len as u64)
        .context("umesh clip slice overflow")?;
    if end > total_len {
        bail!("truncated .umesh clip payload");
    }
    file.seek(SeekFrom::Start(off))?;
    let mut compressed = vec![0u8; len];
    file.read_exact(&mut compressed)?;
    decompress_clip_chunk(h.flags, &compressed, index)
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

    fn deflate6(bytes: &[u8]) -> Vec<u8> {
        use std::io::Write as _;
        let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::new(6));
        enc.write_all(bytes).unwrap();
        enc.finish().unwrap()
    }

    /// Test-only legacy v4 `UMB2` builder to verify backwards compatibility and measure v5 gains.
    fn encode_legacy_v4_umb2(
        main_file_id: i64,
        docs_blob: &[u8],
        mesh_payloads: &[Vec<u8>],
    ) -> Vec<u8> {
        fn shuffle_stride2_legacy(src: &[u8], out: &mut Vec<u8>) {
            let count = src.len() / 2;
            let base = out.len();
            out.resize(base + src.len(), 0);
            let (p0, p1) = out[base..base + count * 2].split_at_mut(count);
            for (i, c) in src[..count * 2].chunks_exact(2).enumerate() {
                p0[i] = c[0];
                p1[i] = c[1];
            }
        }
        fn pack_umb2_legacy(umb1: &[u8]) -> Vec<u8> {
            let dec = decode_binary_mesh(umb1).unwrap();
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
                    && sm.chunks_exact(4).all(|c| {
                        u32::from_le_bytes([c[0], c[1], c[2], c[3]]) <= u32::from(u16::MAX)
                    });
                if can_u16 {
                    let idx_count = sm.len() / 4;
                    out.push(1u8);
                    out.extend_from_slice(&(idx_count as u32).to_le_bytes());
                    u16_scratch.clear();
                    for c in sm.chunks_exact(4) {
                        u16_scratch.push(c[0]);
                        u16_scratch.push(c[1]);
                    }
                    shuffle_stride2_legacy(&u16_scratch, &mut out);
                } else {
                    out.push(0u8);
                    out.extend_from_slice(&(sm.len() as u32).to_le_bytes());
                    shuffle_stride4(sm, &mut out);
                }
            }
            out.extend_from_slice(&(dec.meta_json.len() as u32).to_le_bytes());
            out.extend_from_slice(dec.meta_json);
            out
        }

        let compressed_docs = compress_v4_chunk(docs_blob, true).unwrap();
        let mut chunks = Vec::with_capacity(mesh_payloads.len());
        for raw in mesh_payloads {
            let umb2 = pack_umb2_legacy(raw);
            chunks.push(compress_v4_chunk(&umb2, false).unwrap());
        }
        let payload_start = HEADER_LEN + compressed_docs.len() + chunks.len() * 8;
        let mut out = Vec::new();
        out.extend_from_slice(UMESH_MAGIC);
        out.extend_from_slice(&4u16.to_le_bytes());
        out.extend_from_slice(&HEADER_FLAG_CODEC_TAGGED.to_le_bytes());
        out.extend_from_slice(&main_file_id.to_le_bytes());
        out.extend_from_slice(&(compressed_docs.len() as u32).to_le_bytes());
        out.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
        out.extend_from_slice(&compressed_docs);
        let mut cursor = payload_start;
        for c in &chunks {
            out.extend_from_slice(&(cursor as u32).to_le_bytes());
            out.extend_from_slice(&(c.len() as u32).to_le_bytes());
            cursor += c.len();
        }
        for c in &chunks {
            out.extend_from_slice(c);
        }
        out
    }

    #[test]
    fn umesh_v5_umb3_and_zip_archive_shrink_static_and_skinned_meshes_losslessly() {
        // 1. Realistic static mesh: 64x64 grid (4096 verts, 7938 tris = 23814 indices, 2 submeshes)
        let w = 64usize;
        let h = 64usize;
        let n_verts = w * h;
        let mut pos = Vec::with_capacity(n_verts);
        let mut norm = Vec::with_capacity(n_verts);
        let mut tan = Vec::with_capacity(n_verts);
        let mut col = Vec::with_capacity(n_verts);
        let mut uv0 = Vec::with_capacity(n_verts);
        let mut uv1 = Vec::with_capacity(n_verts);
        for z in 0..h {
            for x in 0..w {
                let fx = x as f32 * 0.25;
                let fz = z as f32 * 0.25;
                let fy = (fx * 0.35).sin() * (fz * 0.35).cos() * 2.0;
                pos.push([fx, fy, fz]);
                let nx = -0.7 * (fx * 0.35).cos() * (fz * 0.35).cos();
                let nz = 0.7 * (fx * 0.35).sin() * (fz * 0.35).sin();
                let len = (nx * nx + 1.0 + nz * nz).sqrt();
                norm.push([nx / len, 1.0 / len, nz / len]);
                tan.push([1.0, 0.0, 0.0, 1.0]);
                col.push([1.0, 0.95, 0.9, 1.0]);
                uv0.push([x as f32 / w as f32, z as f32 / h as f32]);
                uv1.push([x as f32 * 0.05, z as f32 * 0.05]);
            }
        }
        let mut sm0 = Vec::new();
        let mut sm1 = Vec::new();
        for z in 0..(h - 1) {
            for x in 0..(w - 1) {
                let i0 = (z * w + x) as u32;
                let i1 = i0 + 1;
                let i2 = i0 + w as u32;
                let i3 = i2 + 1;
                let dst = if z < h / 2 { &mut sm0 } else { &mut sm1 };
                dst.extend_from_slice(&[i0, i2, i1, i1, i2, i3]);
            }
        }
        let static_umb1 = encode_binary_mesh(&BinaryMeshInput {
            positions: &pos,
            normals: &norm,
            tangents: &tan,
            colors: &col,
            uvs: &[uv0.clone(), uv1],
            submeshes: &[sm0.clone(), sm1.clone()],
            meta_json: br#"{"name":"TerrainChunk","vertexCount":4096,"readable":false}"#,
        })
        .unwrap();

        // 2. Realistic skinned mesh with boneWeights, bindPoses, and blendShapes in meta_json.
        let mut bw_bytes = Vec::with_capacity(n_verts * 32);
        for i in 0..n_verts {
            let b0 = (i / 128) as i32;
            let b1 = (b0 + 1).min(31);
            let t = (i % 128) as f32 / 128.0;
            for f in [1.0 - t, t, 0.0f32, 0.0f32] {
                bw_bytes.extend_from_slice(&f.to_le_bytes());
            }
            for b in [b0, b1, 0i32, 0i32] {
                bw_bytes.extend_from_slice(&b.to_le_bytes());
            }
        }
        let mut bind_bytes = Vec::with_capacity(32 * 64);
        for b in 0..32usize {
            for k in 0..16usize {
                let v = if k % 5 == 0 {
                    1.0f32
                } else if k == 13 {
                    b as f32 * 0.1
                } else {
                    0.0
                };
                bind_bytes.extend_from_slice(&v.to_le_bytes());
            }
        }
        let mut bs_delta = Vec::with_capacity(n_verts * 12);
        for i in 0..n_verts {
            for f in [0.0f32, (i % 64) as f32 * 0.001, 0.0f32] {
                bs_delta.extend_from_slice(&f.to_le_bytes());
            }
        }
        let skinned_meta = serde_json::json!({
            "name": "HeroRig",
            "vertexCount": n_verts,
            "readable": false,
            "boneWeights": encode_base64_standard(&bw_bytes),
            "bindPoses": encode_base64_standard(&bind_bytes),
            "blendShapes": [{
                "name": "Blink",
                "frames": [{ "weight": 100.0, "deltaVertices": encode_base64_standard(&bs_delta) }]
            }]
        });
        let skinned_meta_bytes = serde_json::to_vec(&skinned_meta).unwrap();
        let skinned_umb1 = encode_binary_mesh(&BinaryMeshInput {
            positions: &pos,
            normals: &norm,
            tangents: &tan,
            colors: &[],
            uvs: &[uv0],
            submeshes: &[sm0, sm1],
            meta_json: &skinned_meta_bytes,
        })
        .unwrap();

        let mut docs_blob = b"UYB2".to_vec();
        for i in 0..128u32 {
            docs_blob.extend_from_slice(
                format!("Bone_{i:03}\0Transform\0m_LocalPosition\0m_LocalRotation\0").as_bytes(),
            );
        }

        let payloads = vec![static_umb1.clone(), skinned_umb1.clone()];
        let legacy_v4 = encode_legacy_v4_umb2(4300000, &docs_blob, &payloads);
        let v5_standalone = encode(4300000, &docs_blob, &payloads).unwrap();
        let v5_zip = encode_for_zip_archive(4300000, &docs_blob, &payloads).unwrap();

        // v5 standalone UMB3 + LZ4HC must be substantially smaller than v4 UMB2 + LZ4HC.
        assert!(
            v5_standalone.len() < legacy_v4.len() * 70 / 100,
            "expected v5 standalone ({}) < 70% of v4 UMB2 ({})",
            v5_standalone.len(),
            legacy_v4.len()
        );

        // ZIP_DEFLATE(v5_zip) must eliminate double-compression and crush ZIP_DEFLATE(legacy_v4).
        let apk_v4 = deflate6(&legacy_v4).len();
        let apk_v5_zip = deflate6(&v5_zip).len();
        assert!(
            apk_v5_zip < apk_v4 * 60 / 100,
            "expected ZIP_DEFLATE(v5_zip) ({apk_v5_zip} B) < 60% of ZIP_DEFLATE(v4 UMB2) ({apk_v4} B)"
        );

        // Bit-exact round-trip for legacy v4, v5 standalone, and v5 zip-archive (memory + file).
        for (label, container) in [
            ("v4_legacy", &legacy_v4),
            ("v5_standalone", &v5_standalone),
            ("v5_zip", &v5_zip),
        ] {
            assert_eq!(read_main_file_id(container).unwrap(), 4300000, "{label}");
            assert_eq!(read_docs_blob(container).unwrap(), docs_blob, "{label}");
            assert_eq!(
                read_mesh_payload(container, 0).unwrap(),
                static_umb1,
                "{label} static mesh bit-exact"
            );
            assert_eq!(
                read_mesh_payload(container, 1).unwrap(),
                skinned_umb1,
                "{label} skinned mesh bit-exact"
            );
            let json1 = read_mesh_json(container, 1).unwrap();
            let parsed: serde_json::Value = serde_json::from_slice(&json1).unwrap();
            assert_eq!(parsed["name"], "HeroRig");
            assert_eq!(
                parsed["boneWeights"].as_str().unwrap(),
                encode_base64_standard(&bw_bytes)
            );
        }

        // Verify disk-seek path on v5_zip (CHUNK_CODEC_RAW).
        let tmp = std::env::temp_dir().join(format!(
            "unbound_umesh_v5_zip_test_{}.umesh",
            std::process::id()
        ));
        std::fs::write(&tmp, &v5_zip).unwrap();
        assert_eq!(read_docs_blob_from_file(&tmp).unwrap(), docs_blob);
        assert_eq!(read_mesh_payload_from_file(&tmp, 0).unwrap(), static_umb1);
        assert_eq!(read_mesh_payload_from_file(&tmp, 1).unwrap(), skinned_umb1);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn umesh_v5_handles_edge_cases_and_rejects_corrupt_inputs() {
        // 1. Empty mesh (0 verts, 0 UVs, 0 submeshes, empty meta_json).
        let empty = encode_binary_mesh(&BinaryMeshInput {
            positions: &[],
            normals: &[],
            tangents: &[],
            colors: &[],
            uvs: &[],
            submeshes: &[],
            meta_json: b"",
        })
        .unwrap();

        // 2. Edge-case floats (NaN payloads, -0.0, +/-Inf, subnormals), >65535 u32 indices,
        //    non-multiple-of-3 submesh lengths (1, 2, 5), degenerate triangles, pathological random
        //    u32 indices (exercises SUBMESH_MODE_U32_SHUF fallback), random vertex order (exercises
        //    ATTR_MODE_COMP_SHUF), and non-canonical / escaped JSON strings in meta_json.
        let mut rng = 0x55aa_1234_9876_fedcu64;
        let mut next_u32 = || -> u32 {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng as u32
        };
        let mut rand_pos = Vec::with_capacity(64);
        for _ in 0..60 {
            rand_pos.push([
                f32::from_bits(next_u32()),
                f32::from_bits(next_u32()),
                f32::from_bits(next_u32()),
            ]);
        }
        rand_pos.push([f32::from_bits(0x7fc0_1234), -0.0f32, f32::INFINITY]);
        rand_pos.push([
            -f32::INFINITY,
            f32::from_bits(0x7f80_0001),
            f32::from_bits(1),
        ]);
        let mut pathological_u32 = Vec::with_capacity(128);
        for _ in 0..128 {
            pathological_u32.push(next_u32());
        }
        let raw_97: Vec<u8> = (0..97u8)
            .map(|i| i.wrapping_mul(37).wrapping_add(11))
            .collect();
        let b64_two_pad = encode_base64_standard(&raw_97);
        assert!(b64_two_pad.ends_with("=="));
        assert_eq!(
            decode_canonical_base64(b64_two_pad.as_bytes()).as_deref(),
            Some(raw_97.as_slice())
        );
        let non_canon_two_pad = "AAAA".repeat(32) + "AB=="; // low 4 bits of 'B' are non-zero
        assert!(decode_canonical_base64(non_canon_two_pad.as_bytes()).is_none());

        let non_canonical_meta = format!(
            "{{\"name\":\"Escaped\\\"Quote\",\"note\":\"{}\",\"twoPad\":\"{}\",\"nonCanon1\":\"{}\",\"nonCanon2\":\"{}\"}}",
            "A".repeat(140),
            b64_two_pad,
            "AAAA".repeat(32) + "AAB=", // non-zero trailing 2 padding bits -> must NOT be extracted
            non_canon_two_pad,          // non-zero trailing 4 padding bits -> must NOT be extracted
        );
        let tricky = encode_binary_mesh(&BinaryMeshInput {
            positions: &rand_pos,
            normals: &[],
            tangents: &[],
            colors: &[],
            uvs: &[],
            submeshes: &[
                vec![0, 0, 0],                             // degenerate triangle
                vec![70_000],                              // len 1 (> u16::MAX)
                vec![u32::MAX, 0],                         // len 2 wrap-around delta
                vec![10, 65_535, 65_536, 200_000, 99_999], // len 5 (> u16::MAX)
                pathological_u32, // huge random deltas -> U32_SHUF fallback
            ],
            meta_json: non_canonical_meta.as_bytes(),
        })
        .unwrap();

        for for_zip in [false, true] {
            let encoded = if for_zip {
                encode_for_zip_archive(42, b"UYB2", &[empty.clone(), tricky.clone()]).unwrap()
            } else {
                encode(42, b"UYB2", &[empty.clone(), tricky.clone()]).unwrap()
            };
            assert_eq!(read_mesh_payload(&encoded, 0).unwrap(), empty);
            assert_eq!(read_mesh_payload(&encoded, 1).unwrap(), tricky);
        }

        // 3. Corrupt UMB3 / chunk framing / OOM guards.
        assert!(unpack_umb3_to_umb1(b"BAD!").is_err());
        assert!(unpack_umb3_to_umb1(b"UMB3\x99").is_err());
        // Submesh varint claiming idx_count > varint_bytes.len() must fail without allocating.
        let mut bad_varint = Vec::new();
        bad_varint.extend_from_slice(UMB3_MAGIC);
        for _ in 0..4 {
            bad_varint.push(ATTR_MODE_STRIDE4);
            bad_varint.extend_from_slice(&0u32.to_le_bytes());
        }
        bad_varint.extend_from_slice(&0u32.to_le_bytes()); // uv_count = 0
        bad_varint.extend_from_slice(&1u32.to_le_bytes()); // sm_count = 1
        bad_varint.push(SUBMESH_MODE_TRI_ZZ_VARINT);
        bad_varint.extend_from_slice(&(10_000_000u32).to_le_bytes()); // huge idx_count
        bad_varint.extend_from_slice(&2u32.to_le_bytes()); // only 2 varint bytes
        bad_varint.extend_from_slice(&[0u8, 0u8]);
        assert!(unpack_umb3_to_umb1(&bad_varint).is_err());

        // Tiny LZ4 v5 chunk claiming 100 MiB must fail immediately via LZ4 expansion guard.
        let mut tiny_lz4 = Vec::new();
        tiny_lz4.extend_from_slice(&(100 * 1024 * 1024u32).to_le_bytes());
        tiny_lz4.push(CHUNK_CODEC_LZ4);
        tiny_lz4.extend_from_slice(&[0u8; 8]);
        assert!(decompress_v4_chunk(&tiny_lz4, MAX_DECOMPRESSED_MESH_BYTES, "test").is_err());

        // Tiny Deflate v5 chunk claiming 100 MiB must fail cleanly without preallocating 100 MiB.
        let mut tiny_def = Vec::new();
        tiny_def.extend_from_slice(&(100 * 1024 * 1024u32).to_le_bytes());
        tiny_def.push(CHUNK_CODEC_DEFLATE);
        tiny_def.extend_from_slice(&[3u8, 0]);
        assert!(decompress_v4_chunk(&tiny_def, MAX_DECOMPRESSED_MESH_BYTES, "test").is_err());

        // Raw chunk with mismatched length must fail.
        let mut bad_raw = Vec::new();
        bad_raw.extend_from_slice(&100u32.to_le_bytes());
        bad_raw.push(CHUNK_CODEC_RAW);
        bad_raw.extend_from_slice(&[0u8; 4]);
        assert!(decompress_v4_chunk(&bad_raw, MAX_DECOMPRESSED_MESH_BYTES, "test").is_err());

        // Unknown chunk codec must fail.
        let mut bad_codec = Vec::new();
        bad_codec.extend_from_slice(&4u32.to_le_bytes());
        bad_codec.push(99u8);
        bad_codec.extend_from_slice(&[0u8; 4]);
        assert!(decompress_v4_chunk(&bad_codec, MAX_DECOMPRESSED_MESH_BYTES, "test").is_err());

        // Helper for building a minimal UMB3 prefix with 4 empty channels + 0 UVs.
        let umb3_empty_attrs = || -> Vec<u8> {
            let mut v = UMB3_MAGIC.to_vec();
            for _ in 0..4 {
                v.push(ATTR_MODE_STRIDE4);
                v.extend_from_slice(&0u32.to_le_bytes());
            }
            v.extend_from_slice(&0u32.to_le_bytes()); // uv_count = 0
            v
        };

        // 5-byte varint overflow (top bits set in 5th byte) must fail.
        let mut overflow_varint = umb3_empty_attrs();
        overflow_varint.extend_from_slice(&1u32.to_le_bytes()); // sm_count = 1
        overflow_varint.push(SUBMESH_MODE_TRI_ZZ_VARINT);
        overflow_varint.extend_from_slice(&1u32.to_le_bytes()); // idx_count = 1
        overflow_varint.extend_from_slice(&5u32.to_le_bytes());
        overflow_varint.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF, 0x10]);
        assert!(unpack_umb3_to_umb1(&overflow_varint).is_err());

        // Trailing bytes inside submesh varint stream must fail.
        let mut trailing_varint = umb3_empty_attrs();
        trailing_varint.extend_from_slice(&1u32.to_le_bytes()); // sm_count = 1
        trailing_varint.push(SUBMESH_MODE_TRI_ZZ_VARINT);
        trailing_varint.extend_from_slice(&1u32.to_le_bytes()); // idx_count = 1
        trailing_varint.extend_from_slice(&2u32.to_le_bytes()); // 1 extra trailing byte
        trailing_varint.extend_from_slice(&[0x00, 0x00]);
        assert!(unpack_umb3_to_umb1(&trailing_varint).is_err());

        // Trailing bytes after metadata section must fail.
        let mut trailing_meta = umb3_empty_attrs();
        trailing_meta.extend_from_slice(&0u32.to_le_bytes()); // sm_count = 0
        trailing_meta.extend_from_slice(&2u32.to_le_bytes()); // meta_len = 2
        trailing_meta.extend_from_slice(b"{}");
        trailing_meta.extend_from_slice(&0u32.to_le_bytes()); // blob_count = 0
        trailing_meta.push(0xAA); // trailing garbage
        assert!(unpack_umb3_to_umb1(&trailing_meta).is_err());

        // Non-monotonic and out-of-bounds metadata template offsets must fail.
        for offsets in [[2u32, 1u32], [0u32, 99u32]] {
            let mut bad_meta = umb3_empty_attrs();
            bad_meta.extend_from_slice(&0u32.to_le_bytes()); // sm_count = 0
            bad_meta.extend_from_slice(&4u32.to_le_bytes()); // template len = 4
            bad_meta.extend_from_slice(b"{ab}");
            bad_meta.extend_from_slice(&2u32.to_le_bytes()); // blob_count = 2
            for off in offsets {
                bad_meta.extend_from_slice(&off.to_le_bytes());
                bad_meta.push(1u8); // comps
                bad_meta.push(ATTR_MODE_STRIDE4);
                bad_meta.extend_from_slice(&4u32.to_le_bytes());
                bad_meta.extend_from_slice(&[1, 2, 3, 4]);
            }
            assert!(unpack_umb3_to_umb1(&bad_meta).is_err());
        }

        // ATTR_MODE_COMP_SHUF and ATTR_MODE_COMP_ZZSUB with non-stride-aligned length must fail.
        for bad_mode in [ATTR_MODE_COMP_SHUF, ATTR_MODE_COMP_ZZSUB] {
            let mut unaligned = UMB3_MAGIC.to_vec();
            unaligned.push(bad_mode);
            unaligned.extend_from_slice(&10u32.to_le_bytes()); // positions comps=3 -> stride=12
            unaligned.extend_from_slice(&[0u8; 10]);
            for _ in 0..3 {
                unaligned.push(ATTR_MODE_STRIDE4);
                unaligned.extend_from_slice(&0u32.to_le_bytes());
            }
            unaligned.extend_from_slice(&0u32.to_le_bytes()); // uv_count
            unaligned.extend_from_slice(&0u32.to_le_bytes()); // sm_count
            unaligned.extend_from_slice(&0u32.to_le_bytes()); // meta_len
            unaligned.extend_from_slice(&0u32.to_le_bytes()); // blob_count
            assert!(unpack_umb3_to_umb1(&unaligned).is_err());
        }
    }

    fn build_umc1_curve_fixture() -> Vec<u8> {
        fn push_str(out: &mut Vec<u8>, s: &str) {
            out.extend_from_slice(&(s.len() as u32).to_le_bytes());
            out.extend_from_slice(s.as_bytes());
        }
        fn push_f32s(out: &mut Vec<u8>, vals: &[f32]) {
            for v in vals {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }

        let mut umc1 = Vec::new();
        umc1.extend_from_slice(UMC1_MAGIC);
        umc1.extend_from_slice(&10u32.to_le_bytes()); // 10 records covering all modes & edge cases

        let n_frames = 60usize;
        let times: Vec<f32> = (0..n_frames).map(|i| i as f32 / 30.0).collect();

        // 0: Constant Position (60 keys, identical value, +0.0 slopes -> CURVE_FLAG_CONSTANT)
        umc1.push(CURVE_KIND_POSITION);
        push_str(&mut umc1, "Root/Hips/Spine");
        umc1.extend_from_slice(&(n_frames as u32).to_le_bytes());
        for &t in &times {
            push_f32s(
                &mut umc1,
                &[t, 0.25, 1.5, -0.75, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            );
        }

        // 1: Constant-looking Position with -0.0 slope (MUST NOT collapse to CURVE_FLAG_CONSTANT)
        umc1.push(CURVE_KIND_POSITION);
        push_str(&mut umc1, "Root/Hips/NegZeroSlope");
        umc1.extend_from_slice(&2u32.to_le_bytes());
        for &t in &[0.0f32, 0.5] {
            push_f32s(
                &mut umc1,
                &[t, 1.0, 2.0, 3.0, -0.0, 0.0, 0.0, -0.0, 0.0, 0.0],
            );
        }

        // 2: Position with +0.0 vs -0.0 values (MUST NOT collapse to constant)
        umc1.push(CURVE_KIND_POSITION);
        push_str(&mut umc1, "Root/Hips/SignedZeroVal");
        umc1.extend_from_slice(&2u32.to_le_bytes());
        push_f32s(
            &mut umc1,
            &[0.0, 0.0, 1.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        );
        push_f32s(
            &mut umc1,
            &[1.0, -0.0, 1.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        );

        // 3: Symmetric-slope Rotation (60 keys, smooth animated quaternion -> CURVE_FLAG_SYMMETRIC_SLOPES)
        umc1.push(CURVE_KIND_ROTATION);
        push_str(&mut umc1, "Root/Hips/Spine");
        umc1.extend_from_slice(&(n_frames as u32).to_le_bytes());
        for (i, &t) in times.iter().enumerate() {
            let a = i as f32 * 0.05;
            let (s, c) = (a * 0.5).sin_cos();
            let ds = 0.5 * c * 0.05;
            let dc = -0.5 * s * 0.05;
            push_f32s(
                &mut umc1,
                &[t, 0.0, s, 0.0, c, 0.0, ds, 0.0, dc, 0.0, ds, 0.0, dc],
            );
        }

        // 4: Asymmetric-slope Rotation with NaN bit pattern & -0.0 (flags = 0)
        umc1.push(CURVE_KIND_ROTATION);
        push_str(&mut umc1, "Root/Hips/Asym");
        umc1.extend_from_slice(&3u32.to_le_bytes());
        let nan_payload = f32::from_bits(0x7fc0_4321);
        push_f32s(
            &mut umc1,
            &[
                0.0,
                nan_payload,
                -0.0,
                0.5,
                1.0,
                0.1,
                -0.0,
                0.3,
                0.4,
                -0.1,
                0.0,
                0.6,
                0.7,
            ],
        );
        push_f32s(
            &mut umc1,
            &[
                0.5, 0.2, 0.3, 0.4, 0.8, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0, 1.1, 1.2,
            ],
        );
        push_f32s(
            &mut umc1,
            &[
                1.0, 0.0, 0.0, 0.0, 1.0, -0.2, -0.3, -0.4, -0.5, 0.2, 0.3, 0.4, 0.5,
            ],
        );

        // 5: Zero-slope non-constant Scale (CURVE_FLAG_ZERO_SLOPES)
        umc1.push(CURVE_KIND_SCALE);
        push_str(&mut umc1, "Root/Hips/Spine");
        umc1.extend_from_slice(&4u32.to_le_bytes());
        for i in 0..4 {
            let s = 1.0 + i as f32 * 0.25;
            push_f32s(
                &mut umc1,
                &[i as f32 * 0.2, s, s, s, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            );
        }

        // 6: 0-key Scale (edge case: empty curve)
        umc1.push(CURVE_KIND_SCALE);
        push_str(&mut umc1, "Root/Empty");
        umc1.extend_from_slice(&0u32.to_le_bytes());

        // 7: 1-key Float curve
        umc1.push(CURVE_KIND_FLOAT);
        push_str(&mut umc1, "Mesh");
        push_str(&mut umc1, "blendShape.Blink");
        umc1.extend_from_slice(&137i32.to_le_bytes());
        umc1.extend_from_slice(&1u32.to_le_bytes());
        push_f32s(&mut umc1, &[0.25, 100.0, 0.0, 0.0]);

        // 8: Animated Float curve with asymmetric slopes
        umc1.push(CURVE_KIND_FLOAT);
        push_str(&mut umc1, "Mesh");
        push_str(&mut umc1, "blendShape.Smile");
        umc1.extend_from_slice(&137i32.to_le_bytes());
        umc1.extend_from_slice(&3u32.to_le_bytes());
        push_f32s(&mut umc1, &[0.0, 0.0, 0.0, 50.0]);
        push_f32s(&mut umc1, &[0.5, 80.0, 120.0, -40.0]);
        push_f32s(&mut umc1, &[1.0, 20.0, -90.0, 0.0]);

        // 9: Parameter curve (all 8 per-key fields + pre/post infinity)
        umc1.push(CURVE_KIND_PARAMETER);
        push_str(&mut umc1, "");
        push_str(&mut umc1, "FootstepWeight");
        umc1.extend_from_slice(&95i32.to_le_bytes());
        umc1.extend_from_slice(&1i32.to_le_bytes()); // pre_infinity = Loop
        umc1.extend_from_slice(&0i32.to_le_bytes()); // post_infinity = PingPong
        umc1.extend_from_slice(&2u32.to_le_bytes());
        push_f32s(&mut umc1, &[0.0, 0.0, 0.0, 1.5]);
        umc1.extend_from_slice(&136i32.to_le_bytes()); // tangent_mode
        umc1.extend_from_slice(&3i32.to_le_bytes()); // weighted_mode
        push_f32s(&mut umc1, &[0.33333334, 0.5]);
        push_f32s(&mut umc1, &[1.0, 1.0, -1.5, 0.0]);
        umc1.extend_from_slice(&68i32.to_le_bytes());
        umc1.extend_from_slice(&1i32.to_le_bytes());
        push_f32s(&mut umc1, &[0.25, 0.33333334]);

        umc1
    }

    #[test]
    fn umesh_v6_umc2_round_trips_bit_exact_and_deduplicates_clips() {
        let rich_clip = build_umc1_curve_fixture();
        let empty_clip = [UMC1_MAGIC.as_slice(), &0u32.to_le_bytes()].concat();

        // Direct UMC1 -> UMC2 -> UMC1 bit-exact round-trip + compression check.
        let umc2 = pack_umc1_to_umc2(&rich_clip).expect("pack rich UMC1 to UMC2");
        assert_eq!(&umc2[..4], UMC2_MAGIC);
        assert!(
            umc2.len() < rich_clip.len() * 65 / 100,
            "expected UMC2 ({}) < 65% of UMC1 ({})",
            umc2.len(),
            rich_clip.len()
        );
        assert_eq!(
            unpack_umc2_to_umc1(&umc2).unwrap(),
            rich_clip,
            "UMC2 -> UMC1 must be bit-for-bit identical (including -0.0 and NaN payloads)"
        );

        let empty_umc2 = pack_umc1_to_umc2(&empty_clip).expect("pack empty UMC1");
        assert_eq!(unpack_umc2_to_umc1(&empty_umc2).unwrap(), empty_clip);

        // Container with 4 clips where 3 share identical take data (e.g. partial-take humanoid
        // clips): clip_dir must deduplicate them to the exact same (off, len).
        let clips = vec![
            rich_clip.clone(),
            rich_clip.clone(),
            empty_clip.clone(),
            rich_clip.clone(),
        ];
        for for_zip in [false, true] {
            let one_clip_container = if for_zip {
                encode_for_zip_archive_with_clips(100, b"UYB2", &[], &[rich_clip.clone()]).unwrap()
            } else {
                encode_with_clips(100, b"UYB2", &[], &[rich_clip.clone()]).unwrap()
            };
            let multi_clip_container = if for_zip {
                encode_for_zip_archive_with_clips(100, b"UYB2", &[], &clips).unwrap()
            } else {
                encode_with_clips(100, b"UYB2", &[], &clips).unwrap()
            };

            // Adding 2 exact duplicates + 1 empty clip should add only directory entries + tiny
            // empty clip, NOT 2x rich_clip payload.
            assert!(
                multi_clip_container.len() < one_clip_container.len() + 128,
                "duplicate clips must be deduplicated in clip directory ({} vs {})",
                multi_clip_container.len(),
                one_clip_container.len()
            );

            assert_eq!(read_clip_count(&multi_clip_container).unwrap(), 4);
            for (idx, expected) in clips.iter().enumerate() {
                assert_eq!(
                    read_clip_payload(&multi_clip_container, idx).unwrap(),
                    *expected,
                    "for_zip={for_zip} clip[{idx}] in-memory mismatch"
                );
            }
            assert!(read_clip_payload(&multi_clip_container, 4).is_err());

            // Verify clip_dir entries 0, 1, 3 share identical (off, len).
            let docs_len =
                u32::from_le_bytes(multi_clip_container[16..20].try_into().unwrap()) as usize;
            let clip_dir = HEADER_LEN + docs_len + 4;
            let entry = |i: usize| -> (u32, u32) {
                let off = u32::from_le_bytes(
                    multi_clip_container[clip_dir + i * 8..clip_dir + i * 8 + 4]
                        .try_into()
                        .unwrap(),
                );
                let len = u32::from_le_bytes(
                    multi_clip_container[clip_dir + i * 8 + 4..clip_dir + i * 8 + 8]
                        .try_into()
                        .unwrap(),
                );
                (off, len)
            };
            assert_eq!(entry(0), entry(1));
            assert_eq!(entry(0), entry(3));
            assert_ne!(entry(0), entry(2));

            // Verify O(1) disk seek reader.
            let tmp = std::env::temp_dir().join(format!(
                "unbound_umesh_v6_clips_{}_{}.umesh",
                std::process::id(),
                u8::from(for_zip)
            ));
            std::fs::write(&tmp, &multi_clip_container).unwrap();
            assert_eq!(read_clip_count_from_file(&tmp).unwrap(), 4);
            for (idx, expected) in clips.iter().enumerate() {
                assert_eq!(
                    read_clip_payload_from_file(&tmp, idx).unwrap(),
                    *expected,
                    "for_zip={for_zip} clip[{idx}] file-seek mismatch"
                );
            }
            assert!(read_clip_payload_from_file(&tmp, 4).is_err());
            let _ = std::fs::remove_file(&tmp);
        }
    }

    #[test]
    fn umesh_v6_reads_legacy_v5_containers_and_rejects_corrupt_umc2() {
        // Legacy v5 container (version = 5, HEADER_FLAG_CODEC_TAGGED, no clip section).
        let mesh = encode_binary_mesh(&BinaryMeshInput {
            positions: &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: &[[0.0, 0.0, 1.0]; 3],
            tangents: &[],
            colors: &[],
            uvs: &[],
            submeshes: &[vec![0, 1, 2]],
            meta_json: br#"{"name":"LegacyV5","vertexCount":3}"#,
        })
        .unwrap();
        let mut v5 = encode(4300000, b"UYB2_v5", &[mesh.clone()]).unwrap();
        v5[4..6].copy_from_slice(&5u16.to_le_bytes());
        assert_eq!(read_docs_blob(&v5).unwrap(), b"UYB2_v5");
        assert_eq!(read_mesh_payload(&v5, 0).unwrap(), mesh);
        assert_eq!(read_clip_count(&v5).unwrap(), 0);
        assert!(read_clip_payload(&v5, 0).is_err());

        // Setting HEADER_FLAG_HAS_CLIPS on a v5 header must be rejected.
        let mut bad_v5 = v5.clone();
        bad_v5[6..8]
            .copy_from_slice(&(HEADER_FLAG_CODEC_TAGGED | HEADER_FLAG_HAS_CLIPS).to_le_bytes());
        assert!(read_docs_blob(&bad_v5).is_err());

        // Corrupt UMC2 inputs must fail cleanly without OOM/panic.
        assert!(unpack_umc2_to_umc1(b"BAD!").is_err());
        assert!(unpack_umc2_to_umc1(b"UMC2").is_err());

        // Huge string_count on tiny buffer.
        let mut huge_str = UMC2_MAGIC.to_vec();
        write_varint_u32(999_999, &mut huge_str);
        assert!(unpack_umc2_to_umc1(&huge_str).is_err());

        // Huge time_table_count on tiny buffer.
        let mut huge_tt = UMC2_MAGIC.to_vec();
        write_varint_u32(0, &mut huge_tt);
        write_varint_u32(999_999, &mut huge_tt);
        assert!(unpack_umc2_to_umc1(&huge_tt).is_err());

        // Non-4-aligned time table byte length.
        let mut bad_tt_len = UMC2_MAGIC.to_vec();
        write_varint_u32(0, &mut bad_tt_len);
        write_varint_u32(1, &mut bad_tt_len);
        bad_tt_len.push(ATTR_MODE_STRIDE4);
        bad_tt_len.extend_from_slice(&3u32.to_le_bytes());
        bad_tt_len.extend_from_slice(&[0u8; 3]);
        assert!(unpack_umc2_to_umc1(&bad_tt_len).is_err());

        // Trailing bytes after valid empty UMC2.
        let mut trailing =
            pack_umc1_to_umc2(&[UMC1_MAGIC.as_slice(), &0u32.to_le_bytes()].concat()).unwrap();
        trailing.push(0xFF);
        assert!(unpack_umc2_to_umc1(&trailing).is_err());

        // Invalid curve flag combination (CONSTANT | SYMMETRIC).
        let mut bad_flags = UMC2_MAGIC.to_vec();
        write_varint_u32(1, &mut bad_flags); // 1 string
        write_varint_u32(1, &mut bad_flags);
        bad_flags.push(b'a');
        write_varint_u32(1, &mut bad_flags); // 1 time table (1 key)
        bad_flags.push(ATTR_MODE_STRIDE4);
        bad_flags.extend_from_slice(&4u32.to_le_bytes());
        bad_flags.extend_from_slice(&0.0f32.to_le_bytes());
        write_varint_u32(1, &mut bad_flags); // 1 record
        bad_flags.push(CURVE_KIND_POSITION);
        write_varint_u32(0, &mut bad_flags); // path_idx
        write_varint_u32(0, &mut bad_flags); // time_idx
        bad_flags.push(CURVE_FLAG_CONSTANT | CURVE_FLAG_SYMMETRIC_SLOPES);
        bad_flags.extend_from_slice(&[0u8; 12]);
        assert!(unpack_umc2_to_umc1(&bad_flags).is_err());

        // Out-of-bounds clip directory count.
        let mut bad_clip_dir = encode_with_clips(
            1,
            b"UYB2",
            &[],
            &[[UMC1_MAGIC.as_slice(), &0u32.to_le_bytes()].concat()],
        )
        .unwrap();
        let docs_len = u32::from_le_bytes(bad_clip_dir[16..20].try_into().unwrap()) as usize;
        bad_clip_dir[HEADER_LEN + docs_len..HEADER_LEN + docs_len + 4]
            .copy_from_slice(&100_000u32.to_le_bytes());
        assert!(read_clip_count(&bad_clip_dir).is_err());
        assert!(read_clip_payload(&bad_clip_dir, 0).is_err());
    }

    #[test]
    fn umb3_extracts_blendshape_vertices_normals_tangents_with_3_components() {
        let n_verts = 512usize;
        let mut dv = Vec::with_capacity(n_verts * 12);
        let mut dn = Vec::with_capacity(n_verts * 12);
        let mut dt = Vec::with_capacity(n_verts * 12);
        for i in 0..n_verts {
            let t = i as f32 * 0.002;
            for f in [t, t * 0.5, -t * 0.25] {
                dv.extend_from_slice(&f.to_le_bytes());
            }
            for f in [0.0f32, 0.01 * (i % 16) as f32, 0.0] {
                dn.extend_from_slice(&f.to_le_bytes());
            }
            for f in [0.005 * (i % 8) as f32, 0.0, 0.0] {
                dt.extend_from_slice(&f.to_le_bytes());
            }
        }
        let meta = serde_json::json!({
            "name": "BlendShapeMesh",
            "vertexCount": n_verts,
            "blendShapes": [{
                "name": "Smile",
                "frames": [{
                    "weight": 100.0,
                    "vertices": encode_base64_standard(&dv),
                    "normals": encode_base64_standard(&dn),
                    "tangents": encode_base64_standard(&dt)
                }]
            }]
        });
        let meta_bytes = serde_json::to_vec(&meta).unwrap();
        let (_template, blobs) = extract_meta_b64_blobs(&meta_bytes);
        assert_eq!(blobs.len(), 3);
        assert!(
            blobs.iter().all(|b| b.comps == 3),
            "mesh_meta_json blendshape keys vertices/normals/tangents must use comps=3, got {:?}",
            blobs.iter().map(|b| b.comps).collect::<Vec<_>>()
        );

        let umb1 = encode_binary_mesh(&BinaryMeshInput {
            positions: &[[0.0, 0.0, 0.0]; 3],
            normals: &[],
            tangents: &[],
            colors: &[],
            uvs: &[],
            submeshes: &[vec![0, 1, 2]],
            meta_json: &meta_bytes,
        })
        .unwrap();
        let container = encode_for_zip_archive(4300000, b"UYB2", &[umb1.clone()]).unwrap();
        assert_eq!(read_mesh_payload(&container, 0).unwrap(), umb1);
    }

    fn deflate_bytes(data: &[u8]) -> usize {
        use std::io::Write as _;
        let mut enc =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(data).unwrap();
        enc.finish().unwrap().len()
    }

    fn read_f32_vec(bytes: &[u8]) -> Vec<f32> {
        bytes
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect()
    }

    #[test]
    fn umb4_vertex_channel_compression_roundtrip_and_accuracy() {
        let mut positions = Vec::new();
        let mut normals = Vec::new();
        let mut tangents = Vec::new();
        let mut colors = Vec::new();
        let mut uv0 = Vec::new();
        let mut uv1 = Vec::new();
        let mut uv2 = Vec::new();

        // Cover all 8 octants, axis-aligned poles, octahedral seams, and degenerate zero vectors.
        let special_normals: [[f32; 3]; 11] = [
            [1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, -1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
            [0.0, 0.0, 0.0],
            [0.57735026, 0.57735026, -0.57735026],
            [-0.57735026, -0.57735026, -0.57735026],
            [0.70710677, -0.70710677, 0.0],
            [0.0, 0.70710677, -0.70710677],
        ];
        let total = 256usize;
        for i in 0..total {
            let fi = i as f32;
            positions.push([fi * 0.125 - 16.0, (fi * 0.07).sin() * 4.5, fi * 0.05]);
            let n = if i < special_normals.len() {
                special_normals[i]
            } else {
                let theta = fi * 0.37;
                let phi = (fi * 0.19).sin() * 1.4;
                let nx = phi.cos() * theta.cos();
                let ny = phi.sin();
                let nz = phi.cos() * theta.sin();
                let inv = 1.0 / (nx * nx + ny * ny + nz * nz).sqrt();
                [nx * inv, ny * inv, nz * inv]
            };
            normals.push(n);

            let t = if i == 6 {
                [0.0, 0.0, 0.0, 0.0]
            } else if i == 7 {
                [0.0, 0.0, 0.0, 1.0]
            } else if i == 8 {
                [0.0, 0.0, 0.0, -1.0]
            } else {
                let a = fi * 0.51;
                let b = (fi * 0.23).cos();
                let tx = a.cos();
                let ty = b;
                let tz = a.sin();
                let inv = 1.0 / (tx * tx + ty * ty + tz * tz).sqrt();
                let w = if i % 2 == 0 { 1.0 } else { -1.0 };
                [tx * inv, ty * inv, tz * inv, w]
            };
            tangents.push(t);

            // Exact UNorm8 colors (matching imported FBX/OBJ vertex colors).
            colors.push([
                ((i * 3) % 256) as f32 / 255.0,
                ((i * 5) % 256) as f32 / 255.0,
                ((i * 7) % 256) as f32 / 255.0,
                255.0 / 255.0,
            ]);

            // UV0 in [-16, 16] (compressed by default mask 4054).
            uv0.push([
                -16.0 + 32.0 * (fi / (total - 1) as f32),
                16.0 - 32.0 * (((i * 13) % total) as f32 / (total - 1) as f32),
            ]);
            // UV1 (bit 5 = 0 in default mask 4054 -> must stay bit-exact f32).
            uv1.push([fi * 0.003_123_7, 1.0 - fi * 0.001_987_3]);
            // UV2 with huge coordinates > 2048 -> must fall back to bit-exact f32.
            uv2.push([5000.25 + fi * 0.125, -4096.75 - fi * 0.25]);
        }

        let mut indices = Vec::with_capacity((total - 2) * 3);
        for i in 0..(total - 2) as u32 {
            indices.extend_from_slice(&[0, i + 1, i + 2]);
        }
        let umb1 = encode_binary_mesh(&BinaryMeshInput {
            positions: &positions,
            normals: &normals,
            tangents: &tangents,
            colors: &colors,
            uvs: &[uv0.clone(), uv1.clone(), uv2.clone()],
            submeshes: &[indices],
            meta_json: br#"{"name":"AccuracyFixture","vertexCount":256}"#,
        })
        .unwrap();

        // 1. Non-readable with default Unity mask (4054) emits UMB4 with bounded error.
        let opts_4054 = MeshEncodeOptions {
            is_readable: false,
            vertex_channel_compression_mask: DEFAULT_VERTEX_CHANNEL_COMPRESSION_MASK,
            mesh_compression: 0,
        };
        let packed_4054 = encode_for_zip_archive_with_clips_and_options(
            4300000,
            b"UYB2",
            &[umb1.clone()],
            &[],
            opts_4054,
        )
        .unwrap();
        let docs_len = u32::from_le_bytes(packed_4054[16..20].try_into().unwrap()) as usize;
        let mesh_off = u32::from_le_bytes(
            packed_4054[24 + docs_len..28 + docs_len]
                .try_into()
                .unwrap(),
        ) as usize;
        assert_eq!(&packed_4054[mesh_off + 5..mesh_off + 9], UMB4_MAGIC);

        let decoded_umb1 = read_mesh_payload(&packed_4054, 0).unwrap();
        let dec = decode_binary_mesh(&decoded_umb1).unwrap();
        let orig = decode_binary_mesh(&umb1).unwrap();

        // Positions (bit 0 = 0), UV1 (bit 5 = 0), UV2 (> 2048 fallback), Colors (exact u8/255):
        // all bit-exact!
        assert_eq!(dec.positions, orig.positions);
        assert_eq!(dec.colors, orig.colors);
        assert_eq!(dec.uvs[1], orig.uvs[1]);
        assert_eq!(dec.uvs[2], orig.uvs[2]);
        assert_eq!(dec.submeshes, orig.submeshes);
        assert_eq!(dec.meta_json, orig.meta_json);

        // Normals: max component error < 1e-3, degenerate [0,0,0] exact.
        let dec_n = read_f32_vec(dec.normals);
        let mut max_n_err = 0.0f32;
        for (i, exp) in normals.iter().enumerate() {
            let got = [dec_n[i * 3], dec_n[i * 3 + 1], dec_n[i * 3 + 2]];
            if *exp == [0.0, 0.0, 0.0] {
                assert_eq!(got, [0.0, 0.0, 0.0], "zero normal must stay exact");
            } else {
                let len = (got[0] * got[0] + got[1] * got[1] + got[2] * got[2]).sqrt();
                assert!((len - 1.0).abs() < 1e-4, "normal[{i}] len={len}");
                for c in 0..3 {
                    max_n_err = max_n_err.max((got[c] - exp[c]).abs());
                }
            }
        }
        assert!(max_n_err < 1e-3, "normal max error {max_n_err} >= 1e-3");

        // Tangents: max xyz error < 1e-3 and exact handedness sign w.
        let dec_t = read_f32_vec(dec.tangents);
        let mut max_t_err = 0.0f32;
        for (i, exp) in tangents.iter().enumerate() {
            let got = [
                dec_t[i * 4],
                dec_t[i * 4 + 1],
                dec_t[i * 4 + 2],
                dec_t[i * 4 + 3],
            ];
            assert_eq!(got[3], exp[3], "tangent[{i}] handedness sign must be exact");
            if exp[0] == 0.0 && exp[1] == 0.0 && exp[2] == 0.0 {
                assert_eq!(&got[..3], &[0.0, 0.0, 0.0]);
            } else {
                for c in 0..3 {
                    max_t_err = max_t_err.max((got[c] - exp[c]).abs());
                }
            }
        }
        assert!(
            max_t_err < 1e-3,
            "tangent xyz max error {max_t_err} >= 1e-3"
        );

        // UV0 in [-16, 16]: max error < 1e-3.
        let dec_uv0 = read_f32_vec(dec.uvs[0]);
        let mut max_uv0_err = 0.0f32;
        for (i, exp) in uv0.iter().enumerate() {
            max_uv0_err = max_uv0_err
                .max((dec_uv0[i * 2] - exp[0]).abs())
                .max((dec_uv0[i * 2 + 1] - exp[1]).abs());
        }
        assert!(max_uv0_err < 1e-3, "uv0 max error {max_uv0_err} >= 1e-3");

        // 2. isReadable == true MUST stay bit-exact lossless UMB3.
        let opts_readable = MeshEncodeOptions {
            is_readable: true,
            vertex_channel_compression_mask: DEFAULT_VERTEX_CHANNEL_COMPRESSION_MASK,
            mesh_compression: 3,
        };
        let packed_readable = encode_for_zip_archive_with_clips_and_options(
            4300000,
            b"UYB2",
            &[umb1.clone()],
            &[],
            opts_readable,
        )
        .unwrap();
        let r_docs_len = u32::from_le_bytes(packed_readable[16..20].try_into().unwrap()) as usize;
        let r_off = u32::from_le_bytes(
            packed_readable[24 + r_docs_len..28 + r_docs_len]
                .try_into()
                .unwrap(),
        ) as usize;
        assert_eq!(&packed_readable[r_off + 5..r_off + 9], UMB3_MAGIC);
        assert_eq!(read_mesh_payload(&packed_readable, 0).unwrap(), umb1);

        // 3. Explicit color compression (UNorm8 on [0,1] + HDR FP16 on > 1.0) & NaN/Inf fallback.
        let hdr_colors = [
            [0.1234, 0.5678, 2.5, 1.0],
            [0.0, 3.75, 0.25, 0.5],
            [1.25, 0.0, 0.0, 1.0],
        ];
        let hdr_umb1 = encode_binary_mesh(&BinaryMeshInput {
            positions: &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: &[
                [f32::NAN, 0.0, 1.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, f32::INFINITY],
            ],
            tangents: &[],
            colors: &hdr_colors,
            uvs: &[vec![[0.5, f32::NAN], [0.0, 1.0], [1.0, 0.0]]],
            submeshes: &[vec![0, 1, 2]],
            meta_json: br#"{"name":"HdrAndNan"}"#,
        })
        .unwrap();
        let hdr_packed = encode_with_clips_and_options(
            4300000,
            b"UYB2",
            &[hdr_umb1.clone()],
            &[],
            MeshEncodeOptions {
                is_readable: false,
                vertex_channel_compression_mask: DEFAULT_VERTEX_CHANNEL_COMPRESSION_MASK
                    | VERTEX_CHANNEL_COLOR,
                mesh_compression: 0,
            },
        )
        .unwrap();
        let hdr_dec_bytes = read_mesh_payload(&hdr_packed, 0).unwrap();
        let hdr_dec = decode_binary_mesh(&hdr_dec_bytes).unwrap();
        let hdr_orig = decode_binary_mesh(&hdr_umb1).unwrap();
        // NaN/Inf channels fell back to bit-exact f32; HDR colors used FP16.
        assert_eq!(hdr_dec.normals, hdr_orig.normals);
        assert_eq!(hdr_dec.uvs[0], hdr_orig.uvs[0]);
        let dec_hdr_c = read_f32_vec(hdr_dec.colors);
        for (i, exp) in hdr_colors.iter().enumerate() {
            for c in 0..4 {
                assert!(
                    (dec_hdr_c[i * 4 + c] - exp[c]).abs() < 2e-3,
                    "hdr color[{i}][{c}] mismatch: got {} vs {}",
                    dec_hdr_c[i * 4 + c],
                    exp[c]
                );
            }
        }

        // 4. ModelImporter.meshCompression levels 1 (Low=16b), 2 (Medium=14b), 3 (High=12b).
        for (level, max_pos_err) in [(1u8, 1e-3f32), (2u8, 4e-3f32), (3u8, 1.5e-2f32)] {
            let packed = encode_for_zip_archive_with_clips_and_options(
                4300000,
                b"UYB2",
                &[umb1.clone()],
                &[],
                MeshEncodeOptions {
                    is_readable: false,
                    vertex_channel_compression_mask: 0,
                    mesh_compression: level,
                },
            )
            .unwrap();
            assert!(
                packed.len() < packed_readable.len(),
                "meshCompression={level} should shrink .umesh ({} vs {})",
                packed.len(),
                packed_readable.len()
            );
            let dec_bytes = read_mesh_payload(&packed, 0).unwrap();
            let dec_m = decode_binary_mesh(&dec_bytes).unwrap();
            let dec_p = read_f32_vec(dec_m.positions);
            let mut worst = 0.0f32;
            for (i, exp) in positions.iter().enumerate() {
                for c in 0..3 {
                    worst = worst.max((dec_p[i * 3 + c] - exp[c]).abs());
                }
            }
            assert!(
                worst <= max_pos_err,
                "meshCompression={level} pos max error {worst} > {max_pos_err}"
            );
        }
    }

    #[test]
    fn umesh_v7_decodes_legacy_v6_umb3_and_rejects_corrupt_umb4() {
        let mesh = encode_binary_mesh(&BinaryMeshInput {
            positions: &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: &[[0.0, 0.0, 1.0]; 3],
            tangents: &[[1.0, 0.0, 0.0, 1.0]; 3],
            colors: &[],
            uvs: &[vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]],
            submeshes: &[vec![0, 1, 2]],
            meta_json: br#"{"name":"LegacyV6","vertexCount":3}"#,
        })
        .unwrap();
        let clip = [UMC1_MAGIC.as_slice(), &0u32.to_le_bytes()].concat();

        // Synthetic UMSH v6 container (UMB3 + UMC2 clip) must decode bit-exact.
        let mut v6 =
            encode_with_clips(4300000, b"UYB2_v6", &[mesh.clone()], &[clip.clone()]).unwrap();
        v6[4..6].copy_from_slice(&6u16.to_le_bytes());
        assert_eq!(read_docs_blob(&v6).unwrap(), b"UYB2_v6");
        assert_eq!(read_mesh_payload(&v6, 0).unwrap(), mesh);
        assert_eq!(read_clip_count(&v6).unwrap(), 1);
        assert_eq!(read_clip_payload(&v6, 0).unwrap(), clip);

        // Corrupt UMB4 inputs must fail cleanly without panic or OOM.
        assert!(unpack_umb4_to_umb1(b"BAD!").is_err());
        assert!(unpack_umb4_to_umb1(b"UMB4").is_err());

        // Helper to wrap a single attribute mode+payload on the Position channel (comps=3).
        let make_pos_umb4 = |mode: u8, payload: &[u8]| -> Vec<u8> {
            let mut b = UMB4_MAGIC.to_vec();
            b.push(mode);
            b.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            b.extend_from_slice(payload);
            b
        };
        // Unsupported attribute mode.
        assert!(unpack_umb4_to_umb1(&make_pos_umb4(99, &[0])).is_err());
        // OCT16_NORMAL with invalid submode.
        assert!(
            unpack_umb4_to_umb1(&make_pos_umb4(ATTR_MODE_OCT16_NORMAL, &[77, 0, 0, 0, 0])).is_err()
        );
        // OCT16_TANGENT on comps=3 position channel.
        assert!(unpack_umb4_to_umb1(&make_pos_umb4(ATTR_MODE_OCT16_TANGENT, &[0; 8])).is_err());
        // UNORM16_AABB invalid bit depths 0 and 17.
        let mut bad_aabb = vec![0u8; 1 + 3 * 8 + 1];
        bad_aabb[0] = 0;
        assert!(unpack_umb4_to_umb1(&make_pos_umb4(ATTR_MODE_UNORM16_AABB, &bad_aabb)).is_err());
        bad_aabb[0] = 17;
        assert!(unpack_umb4_to_umb1(&make_pos_umb4(ATTR_MODE_UNORM16_AABB, &bad_aabb)).is_err());
        // UNORM16_AABB min > max.
        bad_aabb[0] = 16;
        bad_aabb[1..5].copy_from_slice(&5.0f32.to_le_bytes());
        bad_aabb[13..17].copy_from_slice(&1.0f32.to_le_bytes());
        assert!(unpack_umb4_to_umb1(&make_pos_umb4(ATTR_MODE_UNORM16_AABB, &bad_aabb)).is_err());
        // UNORM16_AABB NaN bound.
        bad_aabb[1..5].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(unpack_umb4_to_umb1(&make_pos_umb4(ATTR_MODE_UNORM16_AABB, &bad_aabb)).is_err());
        // UNORM16_AABB quantized value > max_q (bits=12 -> max_q=4095, pass q=5000).
        let mut bad_q = vec![0u8; 1 + 3 * 8 + 1 + 6];
        bad_q[0] = 12;
        for c in 0..3 {
            bad_q[1 + c * 4..5 + c * 4].copy_from_slice(&0.0f32.to_le_bytes());
            bad_q[13 + c * 4..17 + c * 4].copy_from_slice(&1.0f32.to_le_bytes());
        }
        bad_q[25] = PACKED_SUBMODE_SHUF;
        // 1 vertex, 3 components: lo bytes [0x88, 0, 0], hi bytes [0x13, 0, 0] -> q0 = 0x1388 = 5000.
        bad_q[26] = 0x88;
        bad_q[29] = 0x13;
        assert!(unpack_umb4_to_umb1(&make_pos_umb4(ATTR_MODE_UNORM16_AABB, &bad_q)).is_err());

        // UMB3 container must reject UMB4 compact modes.
        let mut umb3_with_compact = UMB3_MAGIC.to_vec();
        umb3_with_compact.push(ATTR_MODE_FP16);
        umb3_with_compact.extend_from_slice(&1u32.to_le_bytes());
        umb3_with_compact.push(PACKED_SUBMODE_SHUF);
        assert!(unpack_umb3_to_umb1(&umb3_with_compact).is_err());
    }

    #[test]
    fn umb4_50k_vertex_scene_compression_benchmark() {
        // Synthetic 50,000-vertex static scene (5 curved 100x100 grid meshes) with pos+norm+tan+uv0.
        let grid_w = 100usize;
        let grid_h = 100usize;
        let mesh_count = 5usize;
        let mut full_meshes = Vec::with_capacity(mesh_count);
        let mut stripped_meshes = Vec::with_capacity(mesh_count);

        for m in 0..mesh_count {
            let mut positions = Vec::with_capacity(grid_w * grid_h);
            let mut normals = Vec::with_capacity(grid_w * grid_h);
            let mut tangents = Vec::with_capacity(grid_w * grid_h);
            let mut uv0 = Vec::with_capacity(grid_w * grid_h);
            let m_off = m as f32 * 17.0;
            for y in 0..grid_h {
                for x in 0..grid_w {
                    let fx = x as f32 / (grid_w - 1) as f32;
                    let fy = y as f32 / (grid_h - 1) as f32;
                    let px = fx * 20.0 + m_off;
                    let pz = fy * 20.0;
                    let py = (px * 0.35).sin() * 1.2 + (pz * 0.41 + m as f32).cos() * 0.9;
                    positions.push([px, py, pz]);

                    let dpx = 0.35 * 1.2 * (px * 0.35).cos();
                    let dpz = -0.41 * 0.9 * (pz * 0.41 + m as f32).sin();
                    let n_len = (dpx * dpx + 1.0 + dpz * dpz).sqrt();
                    let n = [-dpx / n_len, 1.0 / n_len, -dpz / n_len];
                    normals.push(n);

                    // Realistic spatially varying tangent rotated around normal with mirrored UV seams.
                    let angle = (px * 0.73 + pz * 0.59).sin() * 1.1;
                    let raw_t = [angle.cos(), 0.0, angle.sin()];
                    let dot = raw_t[0] * n[0] + raw_t[1] * n[1] + raw_t[2] * n[2];
                    let ortho = [
                        raw_t[0] - n[0] * dot,
                        raw_t[1] - n[1] * dot,
                        raw_t[2] - n[2] * dot,
                    ];
                    let t_len =
                        (ortho[0] * ortho[0] + ortho[1] * ortho[1] + ortho[2] * ortho[2]).sqrt();
                    let w = if x < grid_w / 2 { 1.0 } else { -1.0 };
                    tangents.push([ortho[0] / t_len, ortho[1] / t_len, ortho[2] / t_len, w]);
                    uv0.push([
                        fx * 4.0 + (fy * 3.1).sin() * 0.08,
                        fy * 4.0 + (fx * 2.7).cos() * 0.08,
                    ]);
                }
            }
            let mut indices = Vec::with_capacity((grid_w - 1) * (grid_h - 1) * 6);
            for y in 0..(grid_h - 1) {
                for x in 0..(grid_w - 1) {
                    let i0 = (y * grid_w + x) as u32;
                    let i1 = i0 + 1;
                    let i2 = i0 + grid_w as u32;
                    let i3 = i2 + 1;
                    indices.extend_from_slice(&[i0, i2, i1, i1, i2, i3]);
                }
            }
            let meta = format!(
                r#"{{"name":"StaticChunk_{m}","vertexCount":{}}}"#,
                grid_w * grid_h
            );
            full_meshes.push(
                encode_binary_mesh(&BinaryMeshInput {
                    positions: &positions,
                    normals: &normals,
                    tangents: &tangents,
                    colors: &[],
                    uvs: &[uv0.clone()],
                    submeshes: &[indices.clone()],
                    meta_json: meta.as_bytes(),
                })
                .unwrap(),
            );
            stripped_meshes.push(
                encode_binary_mesh(&BinaryMeshInput {
                    positions: &positions,
                    normals: &normals,
                    tangents: &[],
                    colors: &[],
                    uvs: &[uv0],
                    submeshes: &[indices],
                    meta_json: meta.as_bytes(),
                })
                .unwrap(),
            );
        }

        let docs = b"UYB2_benchmark_docs_placeholder";
        let umb3_bytes = encode_for_zip_archive(4300000, docs, &full_meshes).unwrap();
        let opts_4054 = MeshEncodeOptions {
            is_readable: false,
            vertex_channel_compression_mask: DEFAULT_VERTEX_CHANNEL_COMPRESSION_MASK,
            mesh_compression: 0,
        };
        let umb4_bytes = encode_for_zip_archive_with_clips_and_options(
            4300000,
            docs,
            &full_meshes,
            &[],
            opts_4054,
        )
        .unwrap();
        let umb4_stripped_bytes = encode_for_zip_archive_with_clips_and_options(
            4300000,
            docs,
            &stripped_meshes,
            &[],
            opts_4054,
        )
        .unwrap();

        let umb3_deflate = deflate_bytes(&umb3_bytes);
        let umb4_deflate = deflate_bytes(&umb4_bytes);
        let umb4_stripped_deflate = deflate_bytes(&umb4_stripped_bytes);

        let raw_save_umb4 = 1.0 - (umb4_bytes.len() as f64 / umb3_bytes.len() as f64);
        let deflate_save_umb4 = 1.0 - (umb4_deflate as f64 / umb3_deflate as f64);
        let raw_save_stripped = 1.0 - (umb4_stripped_bytes.len() as f64 / umb3_bytes.len() as f64);
        let deflate_save_stripped = 1.0 - (umb4_stripped_deflate as f64 / umb3_deflate as f64);

        eprintln!(
            "50k-vert benchmark: UMB3 raw={} deflate={} | UMB4(4054) raw={} (-{:.1}%) deflate={} (-{:.1}%) | UMB4(4054)+stripTan raw={} (-{:.1}%) deflate={} (-{:.1}%)",
            umb3_bytes.len(),
            umb3_deflate,
            umb4_bytes.len(),
            raw_save_umb4 * 100.0,
            umb4_deflate,
            deflate_save_umb4 * 100.0,
            umb4_stripped_bytes.len(),
            raw_save_stripped * 100.0,
            umb4_stripped_deflate,
            deflate_save_stripped * 100.0,
        );

        assert!(
            raw_save_umb4 >= 0.40,
            "expected >= 40% raw savings from UMB4(4054), got {:.1}%",
            raw_save_umb4 * 100.0
        );
        assert!(
            deflate_save_umb4 >= 0.40,
            "expected >= 40% ZIP-DEFLATE savings from UMB4(4054), got {:.1}%",
            deflate_save_umb4 * 100.0
        );
        assert!(
            raw_save_stripped >= 0.48,
            "expected >= 48% raw savings from UMB4(4054)+stripTan, got {:.1}%",
            raw_save_stripped * 100.0
        );
        assert!(
            deflate_save_stripped >= 0.50,
            "expected >= 50% ZIP-DEFLATE savings from UMB4(4054)+stripTan, got {:.1}%",
            deflate_save_stripped * 100.0
        );
    }

    fn encode_bone_weights_b64(entries: &[([i32; 4], [f32; 4])]) -> String {
        let mut raw = Vec::with_capacity(entries.len() * 32);
        for &(bones, weights) in entries {
            for b in bones {
                raw.extend_from_slice(&b.to_le_bytes());
            }
            for w in weights {
                raw.extend_from_slice(&w.to_le_bytes());
            }
        }
        let mut b64 = Vec::new();
        encode_base64_into(&raw, &mut b64);
        String::from_utf8(b64).unwrap()
    }

    fn decode_bone_weights_from_umb1(umb1: &[u8]) -> Vec<([i32; 4], [f32; 4])> {
        let dec = decode_binary_mesh(umb1).unwrap();
        let meta: serde_json::Value = serde_json::from_slice(dec.meta_json).unwrap();
        let b64 = meta["boneWeights"].as_str().unwrap();
        let raw = decode_canonical_base64(b64.as_bytes()).unwrap();
        assert_eq!(raw.len() % 32, 0);
        raw.chunks_exact(32)
            .map(|c| {
                let mut bones = [0i32; 4];
                let mut weights = [0f32; 4];
                for s in 0..4 {
                    bones[s] = i32::from_le_bytes(c[s * 4..s * 4 + 4].try_into().unwrap());
                    weights[s] =
                        f32::from_le_bytes(c[16 + s * 4..16 + s * 4 + 4].try_into().unwrap());
                }
                (bones, weights)
            })
            .collect()
    }

    fn encode_vec3_b64(vecs: &[[f32; 3]]) -> String {
        let mut raw = Vec::with_capacity(vecs.len() * 12);
        for &[x, y, z] in vecs {
            raw.extend_from_slice(&x.to_le_bytes());
            raw.extend_from_slice(&y.to_le_bytes());
            raw.extend_from_slice(&z.to_le_bytes());
        }
        let mut b64 = Vec::new();
        encode_base64_into(&raw, &mut b64);
        String::from_utf8(b64).unwrap()
    }

    fn decode_vec3_from_json(meta: &serde_json::Value, key: &str) -> Vec<[f32; 3]> {
        let b64 = meta["blendShapes"][0]["frames"][0][key].as_str().unwrap();
        let raw = decode_canonical_base64(b64.as_bytes()).unwrap();
        assert_eq!(raw.len() % 12, 0);
        raw.chunks_exact(12)
            .map(|c| {
                [
                    f32::from_le_bytes(c[0..4].try_into().unwrap()),
                    f32::from_le_bytes(c[4..8].try_into().unwrap()),
                    f32::from_le_bytes(c[8..12].try_into().unwrap()),
                ]
            })
            .collect()
    }

    #[test]
    fn v8_compact_bone_weights_roundtrip_u8_u16_i32_and_shrinks() {
        let opts_umb4 = MeshEncodeOptions {
            is_readable: false,
            vertex_channel_compression_mask: DEFAULT_VERTEX_CHANNEL_COMPRESSION_MASK,
            mesh_compression: 0,
        };

        // Case 1: <= 255 bones (u8 index path), odd vertex count (513), mix of all-zero,
        // rigid 1-bone (w0=1.0), 2/3/4-bone smooth weights.
        let mut bw_u8 = Vec::with_capacity(513);
        for v in 0..513usize {
            let entry = match v % 5 {
                0 => ([0, 0, 0, 0], [0.0, 0.0, 0.0, 0.0]),
                1 => ([(v % 60) as i32, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
                2 => (
                    [(v % 60) as i32, ((v + 1) % 60) as i32, 0, 0],
                    [0.725, 0.275, 0.0, 0.0],
                ),
                3 => ([12, 24, 36, 0], [0.5, 0.333_333_34, 0.166_666_67, 0.0]),
                _ => ([1, 2, 3, 255], [0.4, 0.3, 0.2, 0.1]),
            };
            bw_u8.push(entry);
        }
        let pos: Vec<[f32; 3]> = (0..bw_u8.len()).map(|i| [i as f32, 0.0, 0.0]).collect();
        let meta = format!(
            r#"{{"name":"SkinnedU8","vertexCount":{},"boneWeights":"{}"}}"#,
            bw_u8.len(),
            encode_bone_weights_b64(&bw_u8)
        );
        let umb1 = encode_binary_mesh(&BinaryMeshInput {
            positions: &pos,
            normals: &[],
            tangents: &[],
            colors: &[],
            uvs: &[],
            submeshes: &[vec![0, 1, 2]],
            meta_json: meta.as_bytes(),
        })
        .unwrap();

        // Lossless UMB3 must be bit-exact AND dramatically smaller than raw UMB1.
        let umb3 = pack_umb1_to_umb3(&umb1).unwrap();
        assert_eq!(&umb3[..4], UMB3_MAGIC);
        assert_eq!(unpack_umb3_to_umb1(&umb3).unwrap(), umb1);
        assert!(
            umb3.len() < umb1.len() / 2,
            "expected UMB3 compact boneWeights to shrink >50% ({} vs {} B)",
            umb3.len(),
            umb1.len()
        );

        // Compact UMB4 uses UNORM16 weights (even smaller than UMB3) with <= 1e-5 weight error.
        let umb4 = pack_umb1_to_umb4(&umb1, opts_umb4).unwrap();
        assert_eq!(&umb4[..4], UMB4_MAGIC);
        assert!(
            umb4.len() < umb3.len(),
            "expected UMB4 UNORM16 boneWeights ({} B) < UMB3 ({} B)",
            umb4.len(),
            umb3.len()
        );
        let decoded_u8 = decode_bone_weights_from_umb1(&unpack_umb4_to_umb1(&umb4).unwrap());
        assert_eq!(decoded_u8.len(), bw_u8.len());
        for (v, (&(eb, ew), &(gb, gw))) in bw_u8.iter().zip(decoded_u8.iter()).enumerate() {
            assert_eq!(gb, eb, "bone index mismatch at vertex {v}");
            for s in 0..4 {
                assert!(
                    (gw[s] - ew[s]).abs() <= 1e-5,
                    "weight mismatch at v={v} s={s}: got {} expected {}",
                    gw[s],
                    ew[s]
                );
            }
        }

        // Case 2: > 255 bones (u16 fallback, max bone = 400) + exact u8/255 weights.
        let bw_u16: Vec<([i32; 4], [f32; 4])> = (0..128)
            .map(|v| {
                let b0 = (v * 3) as i32; // up to 381 > 255
                let b1 = 400;
                let q0 = (v % 256) as u8;
                let w0 = f32::from(q0) / 255.0;
                let w1 = f32::from(255 - q0) / 255.0;
                ([b0, b1, 0, 0], [w0, w1, 0.0, 0.0])
            })
            .collect();
        let meta_u16 = format!(
            r#"{{"name":"SkinnedU16","vertexCount":128,"boneWeights":"{}"}}"#,
            encode_bone_weights_b64(&bw_u16)
        );
        let umb1_u16 = encode_binary_mesh(&BinaryMeshInput {
            positions: &pos[..128],
            normals: &[],
            tangents: &[],
            colors: &[],
            uvs: &[],
            submeshes: &[vec![0, 1, 2]],
            meta_json: meta_u16.as_bytes(),
        })
        .unwrap();
        let umb3_u16 = pack_umb1_to_umb3(&umb1_u16).unwrap();
        assert_eq!(unpack_umb3_to_umb1(&umb3_u16).unwrap(), umb1_u16);
        // Full container round-trip (v8) for >255 bones in UMB4.
        let container_u16 = encode_for_zip_archive_with_clips_and_options(
            4300000,
            b"docs",
            &[umb1_u16.clone()],
            &[],
            opts_umb4,
        )
        .unwrap();
        let round_u16 =
            decode_bone_weights_from_umb1(&read_mesh_payload(&container_u16, 0).unwrap());
        assert_eq!(round_u16, bw_u16);

        // Case 3: > 65535 bones, negative bone index, and NaN / out-of-range weights (lossless
        // i32 + f32 fallback in BOTH UMB3 and UMB4).
        let bw_i32: Vec<([i32; 4], [f32; 4])> = (0..64)
            .map(|v| {
                if v == 0 {
                    ([-1, 70_000, 0, 0], [f32::NAN, 1.5, -0.25, -0.0])
                } else {
                    ([v as i32, 0, 0, 0], [1.0, 0.0, 0.0, 0.0])
                }
            })
            .collect();
        let meta_i32 = format!(
            r#"{{"name":"SkinnedI32","vertexCount":64,"boneWeights":"{}"}}"#,
            encode_bone_weights_b64(&bw_i32)
        );
        let umb1_i32 = encode_binary_mesh(&BinaryMeshInput {
            positions: &pos[..64],
            normals: &[],
            tangents: &[],
            colors: &[],
            uvs: &[],
            submeshes: &[vec![0, 1, 2]],
            meta_json: meta_i32.as_bytes(),
        })
        .unwrap();
        let umb3_i32 = pack_umb1_to_umb3(&umb1_i32).unwrap();
        assert_eq!(unpack_umb3_to_umb1(&umb3_i32).unwrap(), umb1_i32);
        // UMB4 must keep NaN/negative-zero/out-of-range weights bit-exact via F32 fallback.
        let umb4_i32 = pack_umb1_to_umb4(&umb1_i32, opts_umb4);
        let out_i32 = match umb4_i32 {
            Some(buf) => unpack_umb4_to_umb1(&buf).unwrap(),
            None => unpack_umb3_to_umb1(&umb3_i32).unwrap(),
        };
        assert_eq!(out_i32, umb1_i32);
    }

    #[test]
    fn v8_sparse_blend_shapes_roundtrip_zero_mixed_dense_and_degenerate() {
        let opts_umb4 = MeshEncodeOptions {
            is_readable: false,
            vertex_channel_compression_mask: DEFAULT_VERTEX_CHANNEL_COMPRESSION_MASK,
            mesh_compression: 0,
        };
        let n = 1000usize;
        let positions: Vec<[f32; 3]> = (0..n).map(|i| [i as f32 * 0.01, 0.0, 0.0]).collect();

        // 1. All-zero tangents (should compress to 8-byte sparse payload!).
        let zero_deltas = vec![[0.0f32; 3]; n];
        // 2. Sparse 5% non-zero vertices (including -0.0 on one vertex to verify bit-exact UMB3).
        let mut sparse_verts = vec![[0.0f32; 3]; n];
        for i in (0..n).step_by(20) {
            sparse_verts[i] = [
                (i as f32 * 0.001) - 0.5,
                (i as f32 * 0.002).sin() * 0.2,
                0.05,
            ];
        }
        sparse_verts[13] = [-0.0, 0.0, 0.0];
        // 3. Full dense normals (100% non-zero).
        let dense_normals: Vec<[f32; 3]> = (0..n)
            .map(|i| {
                let t = i as f32 * 0.01;
                [t.sin() * 0.1, t.cos() * 0.1, 0.05]
            })
            .collect();

        let meta = serde_json::json!({
            "name": "BlendMesh",
            "vertexCount": n,
            "blendShapes": [{
                "name": "Smile",
                "frames": [{
                    "weight": 100.0,
                    "vertices": encode_vec3_b64(&sparse_verts),
                    "normals": encode_vec3_b64(&dense_normals),
                    "tangents": encode_vec3_b64(&zero_deltas),
                }]
            }]
        });
        let meta_bytes = serde_json::to_vec(&meta).unwrap();
        let umb1 = encode_binary_mesh(&BinaryMeshInput {
            positions: &positions,
            normals: &[],
            tangents: &[],
            colors: &[],
            uvs: &[],
            submeshes: &[vec![0, 1, 2]],
            meta_json: &meta_bytes,
        })
        .unwrap();

        // UMB3 lossless round-trip must be bit-exact (including -0.0!) and much smaller than UMB1.
        let umb3 = pack_umb1_to_umb3(&umb1).unwrap();
        assert_eq!(unpack_umb3_to_umb1(&umb3).unwrap(), umb1);
        assert!(
            umb3.len() < umb1.len() / 2,
            "expected UMB3 sparse blendShapes to shrink >50% ({} vs {} B)",
            umb3.len(),
            umb1.len()
        );

        // UMB4 compact round-trip compresses sparse + dense non-zero deltas with UNorm16-AABB.
        let umb4 = pack_umb1_to_umb4(&umb1, opts_umb4).unwrap();
        assert!(
            umb4.len() < umb3.len(),
            "expected UMB4 blendShapes ({} B) < UMB3 ({} B)",
            umb4.len(),
            umb3.len()
        );
        let umb4_unpacked = unpack_umb4_to_umb1(&umb4).unwrap();
        let dec = decode_binary_mesh(&umb4_unpacked).unwrap();
        let out_meta: serde_json::Value = serde_json::from_slice(dec.meta_json).unwrap();
        let got_verts = decode_vec3_from_json(&out_meta, "vertices");
        let got_normals = decode_vec3_from_json(&out_meta, "normals");
        let got_tangents = decode_vec3_from_json(&out_meta, "tangents");
        assert_eq!(got_tangents, zero_deltas);
        for i in 0..n {
            for c in 0..3 {
                assert!(
                    (got_verts[i][c] - sparse_verts[i][c]).abs() <= 1e-4,
                    "vertex delta mismatch at {i}[{c}]: {} vs {}",
                    got_verts[i][c],
                    sparse_verts[i][c]
                );
                assert!(
                    (got_normals[i][c] - dense_normals[i][c]).abs() <= 1e-4,
                    "normal delta mismatch at {i}[{c}]: {} vs {}",
                    got_normals[i][c],
                    dense_normals[i][c]
                );
            }
        }

        // Degenerate / empty mesh (0 vertices) must round-trip cleanly in both UMB3 and UMB4.
        let empty_umb1 = encode_binary_mesh(&BinaryMeshInput {
            positions: &[],
            normals: &[],
            tangents: &[],
            colors: &[],
            uvs: &[],
            submeshes: &[],
            meta_json: br#"{"name":"Empty","vertexCount":0,"boneWeights":"","blendShapes":[]}"#,
        })
        .unwrap();
        let empty_container = encode_for_zip_archive_with_clips_and_options(
            4300000,
            b"docs",
            &[empty_umb1.clone()],
            &[],
            opts_umb4,
        )
        .unwrap();
        assert_eq!(read_mesh_payload(&empty_container, 0).unwrap(), empty_umb1);

        // NaN blendshape delta in UMB4 must fall back to lossless and survive round-trip.
        let mut nan_verts = vec![[0.0f32; 3]; 100];
        nan_verts[5] = [f32::NAN, 1.0, -2.0];
        let nan_meta = serde_json::json!({
            "name": "NanBlend",
            "vertexCount": 100,
            "blendShapes": [{
                "name": "Bad",
                "frames": [{
                    "weight": 100.0,
                    "vertices": encode_vec3_b64(&nan_verts),
                    "normals": "",
                    "tangents": "",
                }]
            }]
        });
        let nan_umb1 = encode_binary_mesh(&BinaryMeshInput {
            positions: &positions[..100],
            normals: &[],
            tangents: &[],
            colors: &[],
            uvs: &[],
            submeshes: &[vec![0, 1, 2]],
            meta_json: &serde_json::to_vec(&nan_meta).unwrap(),
        })
        .unwrap();
        let nan_container = encode_for_zip_archive_with_clips_and_options(
            4300000,
            b"docs",
            &[nan_umb1.clone()],
            &[],
            opts_umb4,
        )
        .unwrap();
        assert_eq!(read_mesh_payload(&nan_container, 0).unwrap(), nan_umb1);
    }

    #[test]
    fn v8_rejects_malformed_meta_blobs_and_reads_v7_headers() {
        // 1. SPARSE_VEC3 with nz > verts must error.
        let mut bad_sparse = Vec::new();
        bad_sparse.extend_from_slice(&4u32.to_le_bytes()); // verts = 4
        bad_sparse.extend_from_slice(&5u32.to_le_bytes()); // nz = 5 > 4
        let mut out = Vec::new();
        assert!(unpack_meta_sparse_vec3(&bad_sparse, true, &mut out).is_err());

        // 2. COMPACT_BONE_WEIGHTS forbids UNORM16 in UMB3 (allow_compact == false).
        let mut bad_bw = vec![
            1,
            0,
            0,
            0, // verts = 1
            BONE_IDX_FMT_U8,
            BONE_WEIGHT_FMT_UNORM16,
            0, // tag = 0
            0,
            0,
            0,
            0, // idx_len = 0
            0,
            0,
            0,
            0, // weight_len = 0
        ];
        assert!(unpack_meta_compact_bone_weights(&bad_bw, false, &mut out).is_err());
        // Odd vertex count with non-zero unused high nibble must error.
        bad_bw[5] = BONE_WEIGHT_FMT_F32;
        bad_bw[6] = 0x10;
        assert!(unpack_meta_compact_bone_weights(&bad_bw, true, &mut out).is_err());
        // Unknown idx_fmt / weight_fmt must error even when total_indices == total_weights == 0.
        bad_bw[6] = 0x00;
        bad_bw[4] = 99;
        assert!(unpack_meta_compact_bone_weights(&bad_bw, true, &mut out).is_err());
        bad_bw[4] = BONE_IDX_FMT_U8;
        bad_bw[5] = 99;
        assert!(unpack_meta_compact_bone_weights(&bad_bw, true, &mut out).is_err());

        // 3. Backwards-compatibility: a v7 header must still parse and read payloads cleanly.
        let umb1 = encode_binary_mesh(&BinaryMeshInput {
            positions: &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: &[],
            tangents: &[],
            colors: &[],
            uvs: &[],
            submeshes: &[vec![0, 1, 2]],
            meta_json: br#"{"name":"Tri","vertexCount":3}"#,
        })
        .unwrap();
        let mut v7 = encode_for_zip_archive(4300000, b"docs", &[umb1.clone()]).unwrap();
        v7[4..6].copy_from_slice(&7u16.to_le_bytes());
        assert_eq!(read_main_file_id(&v7).unwrap(), 4300000);
        assert_eq!(read_mesh_payload(&v7, 0).unwrap(), umb1);
    }
}
