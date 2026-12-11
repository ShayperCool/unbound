//! Shared mobile binary asset decoders (`.utex`, `.umesh`), path resolution, and RGBA8 image
//! helpers (`flip_rows_rgba8`, `dilate_transparent_edges_rgba8`).

use anyhow::{Result, bail};
use std::path::{Path, PathBuf};

use crate::render_state::MobileVertex;

pub const UTEX_MAGIC: &[u8; 4] = b"UTEX";
pub const UTEX_VERSION: u32 = 1;
pub const UTEX_FMT_RGBA8_SRGB: u32 = 0;
pub const UTEX_FMT_RGBA8_UNORM: u32 = 1;
pub const UTEX_FMT_ASTC_4X4_SRGB: u32 = 2;
pub const UTEX_FMT_ASTC_4X4_UNORM: u32 = 3;
pub const UTEX_FMT_ASTC_6X6_SRGB: u32 = 4;
pub const UTEX_FMT_ASTC_6X6_UNORM: u32 = 5;
pub const UTEX_FMT_ASTC_8X8_SRGB: u32 = 6;
pub const UTEX_FMT_ASTC_8X8_UNORM: u32 = 7;

pub const UMESH_MAGIC: &[u8; 4] = b"UMSH";
pub const UMESH_VERSION_V1: u32 = 1;
pub const UMESH_VERSION: u32 = 2;

/// Per-vertex 4-bone skinning influence matching `UnityEngine.BoneWeight`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MobileBoneWeight {
    pub weights: [f32; 4],
    pub bones: [i32; 4],
}

/// Full decoded `.umesh` payload (v1 or v2) including submeshes, bone weights, and bindposes.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedUmesh {
    pub vertices: Vec<MobileVertex>,
    pub submeshes: Vec<Vec<u32>>,
    pub bone_weights: Vec<MobileBoneWeight>,
    pub bindposes: Vec<[f32; 16]>,
}

/// Decoded binary `.utex` payload (ASTC or RGBA8 with mip chain).
pub struct DecodedUtex {
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub wrap_mode: u32,
    pub filter_mode: u32,
    pub mips: Vec<(u32, u32, Vec<u8>)>,
}

#[inline]
fn read_u32(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

#[inline]
fn read_i32(bytes: &[u8], off: usize) -> i32 {
    i32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

#[inline]
fn read_f32(bytes: &[u8], off: usize) -> f32 {
    f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

/// Decodes a binary `.utex` payload produced by mobile asset packing.
pub fn parse_utex(bytes: &[u8]) -> Result<DecodedUtex> {
    if bytes.len() < 32 || &bytes[0..4] != UTEX_MAGIC {
        bail!("invalid .utex magic header");
    }
    let version = read_u32(bytes, 4);
    if version != UTEX_VERSION {
        bail!("unsupported .utex version {version}");
    }
    let width = read_u32(bytes, 8).max(1);
    let height = read_u32(bytes, 12).max(1);
    let format = read_u32(bytes, 16);
    let wrap_mode = read_u32(bytes, 20);
    let filter_mode = read_u32(bytes, 24);
    let mip_count = read_u32(bytes, 28) as usize;
    if mip_count == 0 || mip_count > 16 {
        bail!("invalid .utex mip count {mip_count}");
    }
    let mut offset = 32usize;
    let mut mips = Vec::with_capacity(mip_count);
    for _ in 0..mip_count {
        if offset + 12 > bytes.len() {
            bail!("truncated .utex mip header");
        }
        let mw = read_u32(bytes, offset).max(1);
        let mh = read_u32(bytes, offset + 4).max(1);
        let len = read_u32(bytes, offset + 8) as usize;
        offset += 12;
        if offset + len > bytes.len() {
            bail!("truncated .utex mip payload");
        }
        mips.push((mw, mh, bytes[offset..offset + len].to_vec()));
        offset += len;
    }
    Ok(DecodedUtex {
        width,
        height,
        format,
        wrap_mode,
        filter_mode,
        mips,
    })
}

fn read_umesh_vertices(bytes: &[u8], mut off: usize, vcount: usize) -> (Vec<MobileVertex>, usize) {
    let mut vertices = Vec::with_capacity(vcount);
    for _ in 0..vcount {
        vertices.push(MobileVertex {
            position: [
                read_f32(bytes, off),
                read_f32(bytes, off + 4),
                read_f32(bytes, off + 8),
            ],
            normal: [
                read_f32(bytes, off + 12),
                read_f32(bytes, off + 16),
                read_f32(bytes, off + 20),
            ],
            uv: [read_f32(bytes, off + 24), read_f32(bytes, off + 28)],
            color: [
                read_f32(bytes, off + 32),
                read_f32(bytes, off + 36),
                read_f32(bytes, off + 40),
                read_f32(bytes, off + 44),
            ],
        });
        off += 48;
    }
    (vertices, off)
}

/// Decodes a binary `.umesh` (v1 or v2) payload preserving submeshes, bone weights, and bindposes.
pub fn parse_umesh_full(bytes: &[u8]) -> Result<DecodedUmesh> {
    if bytes.len() < 16 || &bytes[0..4] != UMESH_MAGIC {
        bail!("invalid .umesh magic header");
    }
    let version = read_u32(bytes, 4);
    match version {
        UMESH_VERSION_V1 => {
            let vcount = read_u32(bytes, 8) as usize;
            let icount = read_u32(bytes, 12) as usize;
            let expected = 16usize
                .saturating_add(vcount.saturating_mul(48))
                .saturating_add(icount.saturating_mul(4));
            if bytes.len() < expected {
                bail!("truncated .umesh v1 payload");
            }
            let (vertices, mut off) = read_umesh_vertices(bytes, 16, vcount);
            let mut indices = Vec::with_capacity(icount);
            for _ in 0..icount {
                indices.push(read_u32(bytes, off));
                off += 4;
            }
            Ok(DecodedUmesh {
                vertices,
                submeshes: vec![indices],
                bone_weights: Vec::new(),
                bindposes: Vec::new(),
            })
        }
        UMESH_VERSION => {
            if bytes.len() < 24 {
                bail!("truncated .umesh v2 header");
            }
            let vcount = read_u32(bytes, 8) as usize;
            let submesh_count = read_u32(bytes, 12) as usize;
            let bw_count = read_u32(bytes, 16) as usize;
            let bp_count = read_u32(bytes, 20) as usize;
            let verts_end = 24usize.saturating_add(vcount.saturating_mul(48));
            if bytes.len() < verts_end {
                bail!("truncated .umesh v2 vertex payload");
            }
            let (vertices, mut off) = read_umesh_vertices(bytes, 24, vcount);
            let mut submeshes = Vec::with_capacity(submesh_count);
            for _ in 0..submesh_count {
                if off + 4 > bytes.len() {
                    bail!("truncated .umesh v2 submesh header");
                }
                let icount = read_u32(bytes, off) as usize;
                off += 4;
                let sub_end = off.saturating_add(icount.saturating_mul(4));
                if bytes.len() < sub_end {
                    bail!("truncated .umesh v2 submesh indices");
                }
                let mut indices = Vec::with_capacity(icount);
                for _ in 0..icount {
                    indices.push(read_u32(bytes, off));
                    off += 4;
                }
                submeshes.push(indices);
            }
            let skin_end = off
                .saturating_add(bw_count.saturating_mul(32))
                .saturating_add(bp_count.saturating_mul(64));
            if bytes.len() < skin_end {
                bail!("truncated .umesh v2 skinning payload");
            }
            let mut bone_weights = Vec::with_capacity(bw_count);
            for _ in 0..bw_count {
                bone_weights.push(MobileBoneWeight {
                    weights: [
                        read_f32(bytes, off),
                        read_f32(bytes, off + 4),
                        read_f32(bytes, off + 8),
                        read_f32(bytes, off + 12),
                    ],
                    bones: [
                        read_i32(bytes, off + 16),
                        read_i32(bytes, off + 20),
                        read_i32(bytes, off + 24),
                        read_i32(bytes, off + 28),
                    ],
                });
                off += 32;
            }
            let mut bindposes = Vec::with_capacity(bp_count);
            for _ in 0..bp_count {
                let mut m = [0.0f32; 16];
                for slot in &mut m {
                    *slot = read_f32(bytes, off);
                    off += 4;
                }
                bindposes.push(m);
            }
            Ok(DecodedUmesh {
                vertices,
                submeshes,
                bone_weights,
                bindposes,
            })
        }
        other => bail!("unsupported .umesh version {other}"),
    }
}

/// Decodes a binary `.umesh` (v1 or v2) payload into flat GPU buffers.
pub fn parse_umesh(bytes: &[u8]) -> Result<(Vec<MobileVertex>, Vec<u32>)> {
    let full = parse_umesh_full(bytes)?;
    let total_indices: usize = full.submeshes.iter().map(Vec::len).sum();
    let mut indices = Vec::with_capacity(total_indices);
    for sub in full.submeshes {
        indices.extend_from_slice(&sub);
    }
    Ok((full.vertices, indices))
}

/// Resolves a packed relative asset path under `<data_dir>/unbound/<rel_path>` with fallback to
/// `<data_dir>/<rel_path>`.
pub fn resolve_unbound_path(data_dir: &Path, rel_path: &str) -> PathBuf {
    let clean = rel_path.trim_start_matches('/');
    let under_unbound = data_dir.join("unbound").join(clean);
    if under_unbound.is_file() {
        under_unbound
    } else {
        data_dir.join(clean)
    }
}

/// Flips RGBA8 pixel rows vertically in place (converting top-down image rows to Unity bottom-up
/// texture coordinates).
pub fn flip_rows_rgba8(data: &mut [u8], width: usize, height: usize) {
    let row_bytes = width * 4;
    if row_bytes == 0 || height < 2 || data.len() < row_bytes * height {
        return;
    }
    for y in 0..(height / 2) {
        let top = y * row_bytes;
        let bot = (height - 1 - y) * row_bytes;
        let (left, right) = data.split_at_mut(bot);
        left[top..top + row_bytes].swap_with_slice(&mut right[..row_bytes]);
    }
}

/// Dilates opaque RGB colors into adjacent `alpha == 0` pixels (2-pass 8-neighbor bleed) for
/// uncompressed straight-alpha sprites so GPU bilinear filtering does not bleed black halos.
pub fn dilate_transparent_edges_rgba8(rgba: &mut [u8], width: u32, height: u32) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return;
    }
    let mut has_transparent = false;
    let mut has_opaque = false;
    for px in rgba.chunks_exact(4) {
        if px[3] == 0 {
            has_transparent = true;
        } else {
            has_opaque = true;
        }
        if has_transparent && has_opaque {
            break;
        }
    }
    if !has_transparent || !has_opaque {
        return;
    }
    let mut filled = vec![false; w * h];
    for i in 0..(w * h) {
        filled[i] = rgba[i * 4 + 3] != 0;
    }
    let mut next_filled = filled.clone();
    let mut src_rgb = vec![0u8; w * h * 3];
    for _pass in 0..2 {
        for i in 0..(w * h) {
            src_rgb[i * 3] = rgba[i * 4];
            src_rgb[i * 3 + 1] = rgba[i * 4 + 1];
            src_rgb[i * 3 + 2] = rgba[i * 4 + 2];
        }
        let mut changed = false;
        for y in 0..h {
            let y0 = y.saturating_sub(1);
            let y1 = (y + 1).min(h - 1);
            for x in 0..w {
                let idx = y * w + x;
                if filled[idx] {
                    continue;
                }
                let x0 = x.saturating_sub(1);
                let x1 = (x + 1).min(w - 1);
                let (mut sr, mut sg, mut sb, mut count) = (0u32, 0u32, 0u32, 0u32);
                for ny in y0..=y1 {
                    for nx in x0..=x1 {
                        let nidx = ny * w + nx;
                        if filled[nidx] {
                            sr += u32::from(src_rgb[nidx * 3]);
                            sg += u32::from(src_rgb[nidx * 3 + 1]);
                            sb += u32::from(src_rgb[nidx * 3 + 2]);
                            count += 1;
                        }
                    }
                }
                if count > 0 {
                    rgba[idx * 4] = (sr / count) as u8;
                    rgba[idx * 4 + 1] = (sg / count) as u8;
                    rgba[idx * 4 + 2] = (sb / count) as u8;
                    next_filled[idx] = true;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
        filled.copy_from_slice(&next_filled);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flip_rows_swaps_top_and_bottom_rows() {
        let mut img = vec![
            1, 2, 3, 4, // row 0
            5, 6, 7, 8, // row 1
        ];
        flip_rows_rgba8(&mut img, 1, 2);
        assert_eq!(img, vec![5, 6, 7, 8, 1, 2, 3, 4]);
    }

    #[test]
    fn dilate_transparent_edges_bleeds_adjacent_opaque_rgb() {
        // 2x1: pixel 0 is opaque red, pixel 1 is transparent black.
        let mut rgba = vec![200, 100, 50, 255, 0, 0, 0, 0];
        dilate_transparent_edges_rgba8(&mut rgba, 2, 1);
        assert_eq!(&rgba[4..8], &[200, 100, 50, 0]);
    }
}
