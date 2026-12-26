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
/// Current `.umesh` container version. Version 5 adds lossless `UMB3` (per-channel component-
/// deinterleaved byte-plane shuffle with adaptive ZigZag-delta filtering, triangle-aware
/// ZigZag-varint submesh index coding, and lossless Base64 metadata blob compaction for skinned
/// `boneWeights`/`bindPoses`/`blendShapes`) plus `CHUNK_CODEC_RAW` (`encode_for_zip_archive`) to
/// eliminate double-compression inside DEFLATE-compressed Android APKs. Readers remain 100%
/// backwards-compatible with versions 2 (JSON), 3 (`UMB1` LZ4), and 4 (`UMB2` LZ4/Deflate).
pub const UMESH_FORMAT_VERSION: u16 = 5;
/// Magic prefix for a binary mesh chunk inside a `.umesh` container (`UMB1`).
pub const UMB1_MAGIC: &[u8; 4] = b"UMB1";
/// Legacy v4 wire magic for byte-plane-shuffled + `u16`-index-compacted binary mesh chunks.
const UMB2_MAGIC: &[u8; 4] = b"UMB2";
/// Current v5 wire magic for adaptive component-delta + triangle-varint + Base64-compacted chunks.
pub const UMB3_MAGIC: &[u8; 4] = b"UMB3";
/// Header flag indicating codec-tagged chunk framing (`[u32 uncompressed_len][u8 codec][payload]`).
pub const HEADER_FLAG_CODEC_TAGGED: u16 = 1;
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
/// Theoretical upper bound on LZ4 block expansion (`<= 255x` per length byte, padded to 256x + 64B)
/// so tiny corrupted chunks claiming huge uncompressed lengths fail immediately without OOM.
const LZ4_MAX_EXPANSION_RATIO: usize = 256;
const LZ4_MAX_EXPANSION_SLACK: usize = 64;
const DEFLATE_PREALLOC_MULTIPLIER: usize = 16;
const DEFLATE_PREALLOC_MIN: usize = 4096;

const ATTR_MODE_STRIDE4: u8 = 0;
const ATTR_MODE_COMP_SHUF: u8 = 1;
const ATTR_MODE_COMP_ZZSUB: u8 = 2;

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

struct MetaB64Blob {
    template_offset: u32,
    comps: u8,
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
                    let comps: u8 = match key {
                        b"boneWeights" => 8,
                        b"bindPoses" => 16,
                        b"deltaVertices" | b"deltaNormals" | b"deltaTangents" => 3,
                        _ => 1,
                    };
                    if let Ok(offset) = u32::try_from(template.len() + (v_start - copy_cursor)) {
                        template.extend_from_slice(&meta_json[copy_cursor..v_start]);
                        blobs.push(MetaB64Blob {
                            template_offset: offset,
                            comps,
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
        shuffle_stride4(sm, &mut out);
    }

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
            write_umb3_attr_channel(
                &blob.raw,
                blob.comps as usize,
                &mut out,
                &mut scratch_a,
                &mut scratch_b,
                &mut lz4_scratch,
            );
        }
    }
    Some(out)
}

/// Losslessly expands a `UMB3` payload back into canonical bit-exact `UMB1` bytes.
fn unpack_umb3_to_umb1(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() < 4 || &bytes[..4] != UMB3_MAGIC {
        bail!("invalid UMB3 magic");
    }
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
            .saturating_add(bytes.len() / 2)
            .min(MAX_DECOMPRESSED_MESH_BYTES),
    );
    out.extend_from_slice(UMB1_MAGIC);

    for comps in [3usize, 3, 4, 4] {
        let mode = read_u8(&mut pos)?;
        let len = read_u32(&mut pos)? as usize;
        let ch = read_slice(&mut pos, len)?;
        out.extend_from_slice(&(len as u32).to_le_bytes());
        read_umb3_attr_channel(mode, ch, comps, &mut out)?;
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
        out.extend_from_slice(&(len as u32).to_le_bytes());
        read_umb3_attr_channel(mode, ch, 2, &mut out)?;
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
        let mut specs: Vec<(usize, u8, u8, &[u8])> = Vec::with_capacity(blob_count);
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
            let raw_len = read_u32(&mut pos)? as usize;
            let payload = read_slice(&mut pos, raw_len)?;
            let b64_len = raw_len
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
            specs.push((off, comps, mode, payload));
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
        for (off, comps, mode, payload) in specs {
            out.extend_from_slice(&template[cursor..off]);
            raw_scratch.clear();
            read_umb3_attr_channel(mode, payload, comps as usize, &mut raw_scratch)?;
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

fn encode_container(
    main_file_id: i64,
    docs_blob: &[u8],
    mesh_jsons: &[Vec<u8>],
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

    let mut compressed = Vec::with_capacity(mesh_jsons.len());
    for raw in mesh_jsons {
        let prepared = if is_binary_mesh(raw) {
            pack_umb1_to_umb3(raw)
        } else {
            None
        };
        let chunk = if for_zip_archive {
            match prepared.as_deref() {
                Some(umb3) => frame_raw_chunk(umb3)?,
                None => frame_raw_chunk(raw)?,
            }
        } else {
            match prepared.as_deref() {
                Some(umb3) => compress_v4_chunk(umb3, false)?,
                None => compress_v4_chunk(raw, true)?,
            }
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

/// Encodes a model's binary document blob and per-mesh payloads (`UMB1` binary or JSON) into a
/// `.umesh` v5 buffer for standalone disk/bundle storage (Deflate/LZ4HC docs + LZ4HC `UMB3`
/// geometry chunks for multi-GB/s runtime decode).
pub fn encode(main_file_id: i64, docs_blob: &[u8], mesh_jsons: &[Vec<u8>]) -> Result<Vec<u8>> {
    encode_container(main_file_id, docs_blob, mesh_jsons, false)
}

/// Encodes a model's binary document blob and per-mesh payloads into a `.umesh` v5 buffer for
/// storage inside a DEFLATE-compressed archive (such as an Android APK): uses `UMB3` lossless
/// geometry transforms with `CHUNK_CODEC_RAW` framing so APK ZIP DEFLATE compresses once without
/// `DEFLATE(LZ4HC)` / `DEFLATE(DEFLATE)` double-compression or inner runtime decompression.
pub fn encode_for_zip_archive(
    main_file_id: i64,
    docs_blob: &[u8],
    mesh_jsons: &[Vec<u8>],
) -> Result<Vec<u8>> {
    encode_container(main_file_id, docs_blob, mesh_jsons, true)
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
    if !matches!(version, 2 | 3 | 4 | UMESH_FORMAT_VERSION) {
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

fn unpack_mesh_payload(raw: &[u8]) -> Result<Option<Vec<u8>>> {
    if raw.len() >= 4 && &raw[..4] == UMB3_MAGIC {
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
}
