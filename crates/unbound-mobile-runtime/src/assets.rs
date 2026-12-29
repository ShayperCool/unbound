//! Shared mobile path resolution and RGBA8 image helpers (`flip_rows_rgba8`,
//! `dilate_transparent_edges_rgba8`).
//!
//! Binary `.utex` and `.umesh` container encoding/decoding lives exclusively in
//! `crates/unbound-bundle` (`unbound_bundle::utex` and `unbound_bundle::umesh`).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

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

/// Flips pixel rows vertically in place given row count `height` and any fixed bytes-per-pixel
/// (e.g. 4 for RGBA8, 16 for expanded RGBA32F).
pub fn flip_rows_by_height(data: &mut [u8], height: usize) {
    if height < 2 || data.is_empty() {
        return;
    }
    let row_bytes = data.len() / height;
    if row_bytes == 0 || row_bytes * height != data.len() {
        return;
    }
    for y in 0..(height / 2) {
        let top = y * row_bytes;
        let bot = (height - 1 - y) * row_bytes;
        let (left, right) = data.split_at_mut(bot);
        left[top..top + row_bytes].swap_with_slice(&mut right[..row_bytes]);
    }
}

/// Flips RGBA8 pixel rows vertically in place (converting top-down image rows to Unity bottom-up
/// texture coordinates).
pub fn flip_rows_rgba8(data: &mut [u8], width: usize, height: usize) {
    let row_bytes = width * 4;
    if row_bytes == 0 || height < 2 || data.len() < row_bytes * height {
        return;
    }
    flip_rows_by_height(&mut data[..row_bytes * height], height);
}

/// Ensures decoded `.utex` subresource pixels are in the importer's bottom-up `texture-pixels`
/// row order (which `Cubemap.cs` flips to top-left for `Cubemap.GetPixels`): block-compressed
/// cubemaps are stored top-down for direct GPU upload, so CPU readback flips them back to
/// bottom-up, whereas 2D/array/volume and uncompressed cubemaps are already bottom-up.
pub fn orient_decoded_utex_subresource_cpu_bottom_up(
    dimension: unbound_bundle::utex::UtexDimension,
    format: unbound_bundle::utex::UtexFormat,
    height: u32,
    data: &mut [u8],
) {
    if dimension == unbound_bundle::utex::UtexDimension::Cube
        && format.is_compressed()
        && height > 1
    {
        flip_rows_by_height(data, height as usize);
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

/// Maps a packed `.utex` pixel format and color space to the `unbound_render::protocol::texture_format`
/// wire code shared by iOS and Android unified renderers.
pub fn utex_to_protocol_format(fmt: unbound_bundle::utex::UtexFormat, srgb: bool) -> i32 {
    fmt.to_gpu_packet_format(srgb)
}

fn packed_gpu_byte_len(
    format: unbound_bundle::utex::UtexFormat,
    mips: &[unbound_bundle::utex::UtexMip],
) -> usize {
    use unbound_bundle::utex::UtexFormat as U;
    match format {
        U::Rgba16F => mips.iter().map(|m| m.data.len().saturating_mul(2)).sum(),
        U::R11G11B10F => mips.iter().map(|m| m.data.len().saturating_mul(4)).sum(),
        _ => mips.iter().map(|m| m.data.len()).sum(),
    }
}

fn append_utex_mip(format: unbound_bundle::utex::UtexFormat, data: &[u8], buf: &mut Vec<u8>) {
    use unbound_bundle::utex::UtexFormat as U;
    match format {
        U::Rgba16F => unbound_bundle::utex::extend_rgba16f_as_rgba32f(data, buf),
        U::R11G11B10F => unbound_bundle::utex::extend_r11g11b10f_as_rgba32f(data, buf),
        _ => buf.extend_from_slice(data),
    }
}

/// Flattens a decoded `.utex` v3 image into `(dimension, layers, mip_count, payload_bytes)` in
/// the exact layout expected by `unbound_render::resources::upload_texture_with_packed`:
///
/// - `Tex2D`, `Cube` (6 distinct faces), and `Tex2DArray`: layer-major, mip-minor.
/// - `Tex3D`: mip-major, depth-slice-minor.
/// - Uncompressed `Cube` faces are stored bottom-up in `.utex` (matching `import_cubemap` /
///   `texture-pixels` order) and flipped in place to top-down GPU cubemap order on upload;
///   block-compressed `Cube` faces are already oriented top-down at pack time.
/// - `Rgba16F` and `R11G11B10F` expand to tightly packed `f32` RGBA (`16` bytes/texel) for
///   `texture_format::RGBA_HALF`, preserving unclamped HDR values `> 1.0`.
pub fn pack_utex_for_gpu(utex: &unbound_bundle::utex::UtexImage) -> (i32, i32, i32, Vec<u8>) {
    let dimension = utex.dimension.unity_dimension();
    let layers = utex.layer_count.max(1) as i32;
    let mip_count = i32::from(utex.mip_count.max(1));
    let flip_uncompressed_cube =
        utex.dimension == unbound_bundle::utex::UtexDimension::Cube && !utex.format.is_compressed();

    let mut buf = Vec::with_capacity(packed_gpu_byte_len(utex.format, &utex.mips));
    for mip in &utex.mips {
        let start = buf.len();
        append_utex_mip(utex.format, &mip.data, &mut buf);
        if flip_uncompressed_cube && mip.height > 1 {
            flip_rows_by_height(&mut buf[start..], mip.height as usize);
        }
    }
    (dimension, layers, mip_count, buf)
}

/// Owned counterpart to [`pack_utex_for_gpu`] that avoids duplicating decoded texture pixel
/// buffers in RAM during GPU upload:
///
/// - Single-mip non-HDR non-cubemap `.utex` images move their backing `Vec<u8>` directly with
///   zero copy.
/// - Multi-mip, HDR, and uncompressed cubemap `.utex` images drop each source mip buffer as it is
///   packed/expanded (and, for uncompressed cubemaps, flipped in place to top-down GPU face order)
///   into the contiguous GPU upload payload.
pub fn pack_utex_into_gpu(mut utex: unbound_bundle::utex::UtexImage) -> (i32, i32, i32, Vec<u8>) {
    use unbound_bundle::utex::UtexFormat as U;
    let dimension = utex.dimension.unity_dimension();
    let layers = utex.layer_count.max(1) as i32;
    let mip_count = i32::from(utex.mip_count.max(1));
    let flip_uncompressed_cube =
        utex.dimension == unbound_bundle::utex::UtexDimension::Cube && !utex.format.is_compressed();

    if utex.mips.len() == 1
        && !flip_uncompressed_cube
        && !matches!(utex.format, U::Rgba16F | U::R11G11B10F)
    {
        let data = utex.mips.pop().map_or_else(Vec::new, |m| m.data);
        return (dimension, layers, mip_count, data);
    }

    let mut buf = Vec::with_capacity(packed_gpu_byte_len(utex.format, &utex.mips));
    for mip in utex.mips {
        let start = buf.len();
        append_utex_mip(utex.format, &mip.data, &mut buf);
        if flip_uncompressed_cube && mip.height > 1 {
            flip_rows_by_height(&mut buf[start..], mip.height as usize);
        }
    }
    (dimension, layers, mip_count, buf)
}

/// Returns the full Unity 2D mipmap count (`floor(log2(max(width, height))) + 1`).
pub fn full_mip_count_2d(width: u32, height: u32) -> i32 {
    let max_dim = width.max(height).max(1);
    (32 - max_dim.leading_zeros()) as i32
}

const INV_255: f32 = 1.0 / 255.0;

fn srgb_to_linear_lut() -> &'static [f32; 256] {
    static LUT: OnceLock<[f32; 256]> = OnceLock::new();
    LUT.get_or_init(|| {
        std::array::from_fn(|i| {
            let v = i as f32 * INV_255;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        })
    })
}

#[inline]
fn linear_to_srgb_channel(v: f32) -> f32 {
    // Matches `unbound_assets::texture::mipmaps::linear_to_gamma` LDR exponent.
    const LDR_EXP: f32 = f32::from_bits(0x3ed5_5556);
    if v <= 0.0 {
        0.0
    } else if v <= 0.003_130_8 {
        v * 12.92
    } else if v < 1.0 {
        v.powf(LDR_EXP) * 1.055 - 0.055
    } else {
        1.0
    }
}

#[inline]
fn quantize_unorm_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5).clamp(0.0, 255.0) as u8
}

#[inline]
fn decode_pixel_linear(px: &[u8], srgb_lut: Option<&[f32; 256]>) -> [f32; 4] {
    if let Some(lut) = srgb_lut {
        [
            lut[px[0] as usize],
            lut[px[1] as usize],
            lut[px[2] as usize],
            px[3] as f32 * INV_255,
        ]
    } else {
        [
            px[0] as f32 * INV_255,
            px[1] as f32 * INV_255,
            px[2] as f32 * INV_255,
            px[3] as f32 * INV_255,
        ]
    }
}

fn downsample_rgba_fn<F>(src_w: u32, src_h: u32, sample: F) -> (u32, u32, Vec<[f32; 4]>)
where
    F: Fn(usize, usize) -> [f32; 4],
{
    let sw = src_w as usize;
    let sh = src_h as usize;
    let dw = (sw / 2).max(1);
    let dh = (sh / 2).max(1);
    let mut dst = Vec::with_capacity(dw * dh);

    let even_x = sw == 1 || sw.is_multiple_of(2);
    let even_y = sh == 1 || sh.is_multiple_of(2);
    if even_x && even_y {
        let step_x = usize::from(sw > 1);
        let step_y = usize::from(sh > 1);
        for y in 0..dh {
            let y0 = y * 2;
            let y1 = y0 + step_y;
            for x in 0..dw {
                let x0 = x * 2;
                let x1 = x0 + step_x;
                let p00 = sample(x0, y0);
                let p10 = sample(x1, y0);
                let p01 = sample(x0, y1);
                let p11 = sample(x1, y1);
                dst.push([
                    (p00[0] + p10[0] + p01[0] + p11[0]) * 0.25,
                    (p00[1] + p10[1] + p01[1] + p11[1]) * 0.25,
                    (p00[2] + p10[2] + p01[2] + p11[2]) * 0.25,
                    (p00[3] + p10[3] + p01[3] + p11[3]) * 0.25,
                ]);
            }
        }
    } else {
        // Area-weighted box filter for odd / NPOT dimensions (matches GPU mipmaps.rs).
        let scale_x = sw as f32 / dw as f32;
        let scale_y = sh as f32 / dh as f32;
        let inv_area = 1.0 / (scale_x * scale_y);
        for y in 0..dh {
            let ly = y as f32 * scale_y;
            let uy = (y + 1) as f32 * scale_y;
            let fy = ly.floor() as usize;
            let ty = (uy.ceil() as usize).min(sh);
            for x in 0..dw {
                let lx = x as f32 * scale_x;
                let ux = (x + 1) as f32 * scale_x;
                let fx = lx.floor() as usize;
                let tx = (ux.ceil() as usize).min(sw);
                let mut acc = [0.0f32; 4];
                for sy in fy..ty {
                    let wy = (uy.min((sy + 1) as f32) - ly.max(sy as f32)).max(0.0);
                    for sx in fx..tx {
                        let wx = (ux.min((sx + 1) as f32) - lx.max(sx as f32)).max(0.0);
                        let w = wx * wy * inv_area;
                        let p = sample(sx, sy);
                        acc[0] += p[0] * w;
                        acc[1] += p[1] * w;
                        acc[2] += p[2] * w;
                        acc[3] += p[3] * w;
                    }
                }
                dst.push(acc);
            }
        }
    }

    (dw as u32, dh as u32, dst)
}

fn append_encoded_rgba8(floats: &[[f32; 4]], srgb: bool, out: &mut Vec<u8>) {
    out.reserve(floats.len() * 4);
    if srgb {
        for p in floats {
            out.push(quantize_unorm_u8(linear_to_srgb_channel(p[0])));
            out.push(quantize_unorm_u8(linear_to_srgb_channel(p[1])));
            out.push(quantize_unorm_u8(linear_to_srgb_channel(p[2])));
            out.push(quantize_unorm_u8(p[3]));
        }
    } else {
        for p in floats {
            out.push(quantize_unorm_u8(p[0]));
            out.push(quantize_unorm_u8(p[1]));
            out.push(quantize_unorm_u8(p[2]));
            out.push(quantize_unorm_u8(p[3]));
        }
    }
}

/// Appends mips `1..mip_count` directly onto bottom-up RGBA8 `level0` in GPU upload layout
/// (mip 0 followed by mip 1..N down to `1x1`), filtering sRGB textures in linear light and linear
/// textures directly in linear space. Returns `(mip_count, contiguous_mip_chain)`.
pub fn append_rgba8_mip_chain(
    mut level0: Vec<u8>,
    width: u32,
    height: u32,
    srgb: bool,
) -> (i32, Vec<u8>) {
    let expected0 = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if width == 0 || height == 0 || level0.len() < expected0 || (width == 1 && height == 1) {
        return (1, level0);
    }

    let mip_count = full_mip_count_2d(width, height);
    let mut total_bytes = expected0;
    let (mut mw, mut mh) = (width, height);
    while mw > 1 || mh > 1 {
        mw = (mw / 2).max(1);
        mh = (mh / 2).max(1);
        total_bytes = total_bytes.saturating_add((mw as usize) * (mh as usize) * 4);
    }
    if level0.len() > expected0 {
        level0.truncate(expected0);
    }
    level0.reserve(total_bytes.saturating_sub(level0.len()));

    let srgb_lut = srgb.then(srgb_to_linear_lut);
    let sw0 = width as usize;
    let (mut cur_w, mut cur_h, mut cur_floats) = downsample_rgba_fn(width, height, |x, y| {
        let off = (y * sw0 + x) * 4;
        decode_pixel_linear(&level0[off..off + 4], srgb_lut)
    });
    append_encoded_rgba8(&cur_floats, srgb, &mut level0);

    while cur_w > 1 || cur_h > 1 {
        let prev_w = cur_w as usize;
        let (next_w, next_h, next_floats) =
            downsample_rgba_fn(cur_w, cur_h, |x, y| cur_floats[y * prev_w + x]);
        append_encoded_rgba8(&next_floats, srgb, &mut level0);
        cur_w = next_w;
        cur_h = next_h;
        cur_floats = next_floats;
    }

    (mip_count, level0)
}

/// Computes a single mip level (`mip_index`, 0-based) from bottom-up RGBA8 `level0`.
/// Returns `None` if `mip_index` is out of range for `(width, height)`.
pub fn extract_rgba8_mip_level(
    level0: &[u8],
    width: u32,
    height: u32,
    srgb: bool,
    mip_index: u16,
) -> Option<(u32, u32, Vec<u8>)> {
    if width == 0 || height == 0 {
        return None;
    }
    let expected0 = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if level0.len() < expected0 {
        return None;
    }
    let mip_count = full_mip_count_2d(width, height);
    if i32::from(mip_index) >= mip_count {
        return None;
    }
    if mip_index == 0 {
        return Some((width, height, level0[..expected0].to_vec()));
    }

    let srgb_lut = srgb.then(srgb_to_linear_lut);
    let sw0 = width as usize;
    let (mut cur_w, mut cur_h, mut cur_floats) = downsample_rgba_fn(width, height, |x, y| {
        let off = (y * sw0 + x) * 4;
        decode_pixel_linear(&level0[off..off + 4], srgb_lut)
    });
    for _ in 1..mip_index {
        let prev_w = cur_w as usize;
        let (next_w, next_h, next_floats) =
            downsample_rgba_fn(cur_w, cur_h, |x, y| cur_floats[y * prev_w + x]);
        cur_w = next_w;
        cur_h = next_h;
        cur_floats = next_floats;
    }
    let mut out = Vec::with_capacity((cur_w as usize) * (cur_h as usize) * 4);
    append_encoded_rgba8(&cur_floats, srgb, &mut out);
    Some((cur_w, cur_h, out))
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

    #[test]
    fn pack_utex_for_gpu_preserves_six_distinct_cubemap_faces_and_hdr_values() {
        use unbound_bundle::utex::{UtexDimension, UtexFormat, encode_layered, f32_to_f16};
        let mut subs = Vec::new();
        for face in 0u32..6 {
            let val = 1.5 + face as f32 * 3.0;
            let mut m0 = Vec::with_capacity(4 * 4 * 8);
            for _ in 0..16 {
                for c in [val, 0.5, 2.0, 1.0] {
                    m0.extend_from_slice(&f32_to_f16(c).to_le_bytes());
                }
            }
            subs.push((4u32, 4u32, m0));
        }
        let encoded = encode_layered(
            UtexFormat::Rgba16F,
            false,
            UtexDimension::Cube,
            4,
            4,
            6,
            1,
            1,
            1,
            1,
            1,
            &subs,
        )
        .unwrap();
        let decoded = unbound_bundle::utex::decode(&encoded).unwrap();
        let (dim, layers, mips, gpu_bytes) = pack_utex_for_gpu(&decoded);
        assert_eq!((dim, layers, mips), (4, 6, 1));
        assert_eq!(utex_to_protocol_format(decoded.format, decoded.srgb), 2);
        let face_stride = 4 * 4 * 16;
        assert_eq!(gpu_bytes.len(), 6 * face_stride);
        for face in 0..6 {
            let off = face * face_stride;
            let r = f32::from_le_bytes(gpu_bytes[off..off + 4].try_into().unwrap());
            let expected = 1.5 + face as f32 * 3.0;
            assert!(
                (r - expected).abs() < 1e-3,
                "face {face} r={r} != {expected}"
            );
        }
    }

    #[test]
    fn pack_utex_into_gpu_moves_single_mip_without_copy_and_matches_multi_mip_and_hdr() {
        use unbound_bundle::utex::{UtexDimension, UtexFormat, encode_layered, f32_to_f16};

        // Single-mip non-HDR RGBA8 `.utex` transfers the decoded Vec allocation directly (0 copy).
        let single_pixels = vec![0xABu8; 64 * 64 * 4];
        let encoded_single = encode_layered(
            UtexFormat::Rgba8,
            true,
            UtexDimension::Tex2D,
            64,
            64,
            1,
            1,
            1,
            1,
            1,
            1,
            &[(64, 64, single_pixels.clone())],
        )
        .unwrap();
        let decoded_single = unbound_bundle::utex::decode(&encoded_single).unwrap();
        let orig_ptr = decoded_single.mips[0].data.as_ptr();
        let orig_cap = decoded_single.mips[0].data.capacity();
        let (dim, layers, mips, moved) = pack_utex_into_gpu(decoded_single);
        assert_eq!((dim, layers, mips), (2, 1, 1));
        assert_eq!(
            moved.as_ptr(),
            orig_ptr,
            "single-mip non-HDR must move without copying"
        );
        assert_eq!(moved.capacity(), orig_cap);
        assert_eq!(moved, single_pixels);

        // Multi-mip and HDR cubemap controls match `pack_utex_for_gpu` byte-for-byte.
        let encoded_mips = encode_layered(
            UtexFormat::Rgba8,
            false,
            UtexDimension::Tex2D,
            4,
            4,
            1,
            2,
            1,
            1,
            1,
            1,
            &[(4, 4, vec![1u8; 64]), (2, 2, vec![2u8; 16])],
        )
        .unwrap();
        let decoded_a = unbound_bundle::utex::decode(&encoded_mips).unwrap();
        let expected_mips = pack_utex_for_gpu(&decoded_a);
        let owned_mips = pack_utex_into_gpu(decoded_a);
        assert_eq!(owned_mips, expected_mips);

        let mut hdr_mip = Vec::with_capacity(4 * 4 * 8);
        for _ in 0..16 {
            for c in [2.5f32, 0.5, 4.0, 1.0] {
                hdr_mip.extend_from_slice(&f32_to_f16(c).to_le_bytes());
            }
        }
        let encoded_hdr = encode_layered(
            UtexFormat::Rgba16F,
            false,
            UtexDimension::Tex2D,
            4,
            4,
            1,
            1,
            1,
            1,
            1,
            1,
            &[(4, 4, hdr_mip)],
        )
        .unwrap();
        let decoded_hdr = unbound_bundle::utex::decode(&encoded_hdr).unwrap();
        let expected_hdr = pack_utex_for_gpu(&decoded_hdr);
        let owned_hdr = pack_utex_into_gpu(decoded_hdr);
        assert_eq!(owned_hdr, expected_hdr);

        // 6-face cubemap control matches `pack_utex_for_gpu` byte-for-byte.
        let cube_faces: Vec<(u32, u32, Vec<u8>)> = (0u8..6)
            .map(|face| (2, 2, vec![face.wrapping_add(1); 2 * 2 * 4]))
            .collect();
        let encoded_cube = encode_layered(
            UtexFormat::Rgba8,
            true,
            UtexDimension::Cube,
            2,
            2,
            6,
            1,
            1,
            1,
            1,
            1,
            &cube_faces,
        )
        .unwrap();
        let decoded_cube = unbound_bundle::utex::decode(&encoded_cube).unwrap();
        let expected_cube = pack_utex_for_gpu(&decoded_cube);
        let owned_cube = pack_utex_into_gpu(decoded_cube);
        assert_eq!(owned_cube, expected_cube);
        assert_eq!(owned_cube.0, 4); // Unity TextureDimension.Cube
        assert_eq!(owned_cube.1, 6);
    }

    #[test]
    fn pack_utex_flips_uncompressed_cubemap_faces_and_cpu_readback_flips_compressed_cubemap_faces()
    {
        use unbound_bundle::utex::{UtexDimension, UtexFormat, encode_layered, f32_to_f16};

        // 1) Multi-mip uncompressed RGBA8 cubemap (4x4 + 2x2 per face) stored bottom-up in `.utex`.
        // Bottom row (y=0 in bottom-up) is blue; top row (y=h-1 in bottom-up) is red.
        let mut rgba_subs: Vec<(u32, u32, Vec<u8>)> = Vec::with_capacity(12);
        for face in 0u8..6 {
            for size in [4u32, 2u32] {
                let mut buf = Vec::with_capacity((size * size * 4) as usize);
                for y in 0..size {
                    let color = if y < size / 2 {
                        [face * 20, 10, 240, 255] // lower half (bottom-up y=0..h/2)
                    } else {
                        [240, face * 20, 10, 255] // upper half (bottom-up y=h/2..h)
                    };
                    for _x in 0..size {
                        buf.extend_from_slice(&color);
                    }
                }
                rgba_subs.push((size, size, buf));
            }
        }
        let encoded_cube = encode_layered(
            UtexFormat::Rgba8,
            true,
            UtexDimension::Cube,
            4,
            4,
            6,
            2,
            1,
            1,
            1,
            1,
            &rgba_subs,
        )
        .unwrap();
        let decoded_cube = unbound_bundle::utex::decode(&encoded_cube).unwrap();
        let (dim_ref, layers_ref, mips_ref, gpu_ref) = pack_utex_for_gpu(&decoded_cube);
        let (dim_own, layers_own, mips_own, gpu_own) = pack_utex_into_gpu(decoded_cube);
        assert_eq!((dim_ref, layers_ref, mips_ref), (4, 6, 2));
        assert_eq!((dim_own, layers_own, mips_own), (4, 6, 2));
        assert_eq!(gpu_ref, gpu_own);

        let mut off = 0usize;
        for face in 0u8..6 {
            for size in [4usize, 2usize] {
                let row_bytes = size * 4;
                let mip_bytes = size * row_bytes;
                let slice = &gpu_ref[off..off + mip_bytes];
                // After flipping bottom-up -> top-down for GPU cubemap sampling:
                // GPU row 0 must be the upper half (red), GPU last row must be the lower half (blue).
                assert_eq!(
                    &slice[0..4],
                    &[240, face * 20, 10, 255],
                    "face {face} {size}x{size} GPU top row should be upper-hemisphere red"
                );
                assert_eq!(
                    &slice[(size - 1) * row_bytes..(size - 1) * row_bytes + 4],
                    &[face * 20, 10, 240, 255],
                    "face {face} {size}x{size} GPU bottom row should be lower-hemisphere blue"
                );
                off += mip_bytes;
            }
        }
        assert_eq!(off, gpu_ref.len());

        // 2) HDR RGBA16F cubemap (2x2 per face) also flips top-down on GPU upload after f16->f32 expansion.
        let mut hdr_subs: Vec<(u32, u32, Vec<u8>)> = Vec::with_capacity(6);
        for face in 0u32..6 {
            let mut m0 = Vec::with_capacity(2 * 2 * 8);
            // y=0 (bottom-up lower row): 0.25, y=1 (bottom-up upper row): 4.0 + face
            for y in 0..2 {
                let r = if y == 0 { 0.25f32 } else { 4.0 + face as f32 };
                for _x in 0..2 {
                    for c in [r, 0.5, 1.0, 1.0] {
                        m0.extend_from_slice(&f32_to_f16(c).to_le_bytes());
                    }
                }
            }
            hdr_subs.push((2, 2, m0));
        }
        let encoded_hdr_cube = encode_layered(
            UtexFormat::Rgba16F,
            false,
            UtexDimension::Cube,
            2,
            2,
            6,
            1,
            1,
            1,
            1,
            1,
            &hdr_subs,
        )
        .unwrap();
        let decoded_hdr_cube = unbound_bundle::utex::decode(&encoded_hdr_cube).unwrap();
        let (_, _, _, hdr_gpu_ref) = pack_utex_for_gpu(&decoded_hdr_cube);
        let (_, _, _, hdr_gpu_own) = pack_utex_into_gpu(decoded_hdr_cube);
        assert_eq!(hdr_gpu_ref, hdr_gpu_own);
        let hdr_face_stride = 2 * 2 * 16;
        for face in 0..6 {
            let foff = face * hdr_face_stride;
            let top_r = f32::from_le_bytes(hdr_gpu_ref[foff..foff + 4].try_into().unwrap());
            let bot_r = f32::from_le_bytes(
                hdr_gpu_ref[foff + 2 * 16..foff + 2 * 16 + 4]
                    .try_into()
                    .unwrap(),
            );
            assert!(
                (top_r - (4.0 + face as f32)).abs() < 1e-2,
                "HDR face {face} GPU top_r={top_r}"
            );
            assert!(
                (bot_r - 0.25).abs() < 1e-2,
                "HDR face {face} GPU bot_r={bot_r}"
            );
        }

        // 3) Control: 2D uncompressed RGBA8 texture must NOT be flipped.
        let mut tex2d = Vec::with_capacity(2 * 2 * 4);
        tex2d.extend_from_slice(&[10, 20, 240, 255, 10, 20, 240, 255]); // y=0
        tex2d.extend_from_slice(&[240, 20, 10, 255, 240, 20, 10, 255]); // y=1
        let encoded_2d = encode_layered(
            UtexFormat::Rgba8,
            true,
            UtexDimension::Tex2D,
            2,
            2,
            1,
            1,
            1,
            1,
            1,
            1,
            &[(2, 2, tex2d.clone())],
        )
        .unwrap();
        let decoded_2d = unbound_bundle::utex::decode(&encoded_2d).unwrap();
        assert_eq!(pack_utex_for_gpu(&decoded_2d).3, tex2d);
        assert_eq!(pack_utex_into_gpu(decoded_2d).3, tex2d);

        // 4) Control: block-compressed cubemap payload bytes are already top-down and must NOT be flipped on GPU upload.
        let comp_subs: Vec<(u32, u32, Vec<u8>)> = (0u8..6)
            .map(|face| (4, 4, vec![face, 1, 2, 3, 4, 5, 6, 7]))
            .collect();
        let encoded_comp = encode_layered(
            UtexFormat::Etc2Rgb8,
            true,
            UtexDimension::Cube,
            4,
            4,
            6,
            1,
            1,
            1,
            1,
            1,
            &comp_subs,
        )
        .unwrap();
        let decoded_comp = unbound_bundle::utex::decode(&encoded_comp).unwrap();
        let expected_comp: Vec<u8> = comp_subs
            .iter()
            .flat_map(|(_, _, d)| d.iter().copied())
            .collect();
        assert_eq!(pack_utex_for_gpu(&decoded_comp).3, expected_comp);
        assert_eq!(pack_utex_into_gpu(decoded_comp).3, expected_comp);

        // 5) CPU readback helper flips ONLY block-compressed cubemap subresources back to bottom-up.
        let top_down_2x2 = vec![
            240, 0, 0, 255, 240, 0, 0, 255, // row 0 (top)
            0, 0, 240, 255, 0, 0, 240, 255, // row 1 (bottom)
        ];
        let bottom_up_2x2 = vec![
            0, 0, 240, 255, 0, 0, 240, 255, // row 0 (bottom)
            240, 0, 0, 255, 240, 0, 0, 255, // row 1 (top)
        ];
        let mut etc_cube = top_down_2x2.clone();
        orient_decoded_utex_subresource_cpu_bottom_up(
            UtexDimension::Cube,
            UtexFormat::Etc2Rgb8,
            2,
            &mut etc_cube,
        );
        assert_eq!(etc_cube, bottom_up_2x2);

        let mut astc_cube = top_down_2x2.clone();
        orient_decoded_utex_subresource_cpu_bottom_up(
            UtexDimension::Cube,
            UtexFormat::Astc4x4,
            2,
            &mut astc_cube,
        );
        assert_eq!(astc_cube, bottom_up_2x2);

        // Uncompressed cubemap and compressed 2D control remain untouched.
        let mut raw_cube = bottom_up_2x2.clone();
        orient_decoded_utex_subresource_cpu_bottom_up(
            UtexDimension::Cube,
            UtexFormat::Rgba8,
            2,
            &mut raw_cube,
        );
        assert_eq!(raw_cube, bottom_up_2x2);

        let mut etc_2d = bottom_up_2x2.clone();
        orient_decoded_utex_subresource_cpu_bottom_up(
            UtexDimension::Tex2D,
            UtexFormat::Etc2Rgb8,
            2,
            &mut etc_2d,
        );
        assert_eq!(etc_2d, bottom_up_2x2);
    }

    #[test]
    fn append_rgba8_mip_chain_handles_srgb_linear_and_odd_dimensions() {
        assert_eq!(full_mip_count_2d(1, 1), 1);
        assert_eq!(full_mip_count_2d(2, 1), 2);
        assert_eq!(full_mip_count_2d(4, 4), 3);
        assert_eq!(full_mip_count_2d(64, 32), 7);
        assert_eq!(full_mip_count_2d(93, 71), 7);
        assert_eq!(full_mip_count_2d(512, 512), 10);

        // 4x4 black/white checkerboard (bottom-up RGBA8).
        let mut checker = Vec::with_capacity(4 * 4 * 4);
        for y in 0..4 {
            for x in 0..4 {
                let c = if (x + y) % 2 == 0 { 0u8 } else { 255u8 };
                checker.extend_from_slice(&[c, c, c, 255]);
            }
        }

        // sRGB filters in linear light: 0.5 linear -> ~188 sRGB.
        let (srgb_mips, srgb_chain) = append_rgba8_mip_chain(checker.clone(), 4, 4, true);
        assert_eq!(srgb_mips, 3);
        assert_eq!(srgb_chain.len(), (16 + 4 + 1) * 4);
        let srgb_mip1 = &srgb_chain[16 * 4..20 * 4];
        for px in srgb_mip1.chunks_exact(4) {
            assert!(
                (186..=190).contains(&px[0]) && px[0] == px[1] && px[1] == px[2] && px[3] == 255,
                "expected sRGB linear-light average ~188, got {px:?}"
            );
        }
        let (mw, mh, extracted) = extract_rgba8_mip_level(&checker, 4, 4, true, 1).unwrap();
        assert_eq!((mw, mh), (2, 2));
        assert_eq!(extracted.as_slice(), srgb_mip1);
        assert!(extract_rgba8_mip_level(&checker, 4, 4, true, 3).is_none());

        // Linear filters directly: 0.5 linear -> 128.
        let (lin_mips, lin_chain) = append_rgba8_mip_chain(checker.clone(), 4, 4, false);
        assert_eq!(lin_mips, 3);
        assert_eq!(lin_chain.len(), (16 + 4 + 1) * 4);
        let lin_mip1 = &lin_chain[16 * 4..20 * 4];
        for px in lin_mip1.chunks_exact(4) {
            assert_eq!(px, &[128, 128, 128, 255]);
        }

        // Odd / NPOT dimensions (5x3 -> 2x1 -> 1x1) preserve exact color and byte layout.
        let mut odd = Vec::with_capacity(5 * 3 * 4);
        for _ in 0..(5 * 3) {
            odd.extend_from_slice(&[64, 128, 200, 240]);
        }
        let (odd_mips, odd_chain) = append_rgba8_mip_chain(odd, 5, 3, true);
        assert_eq!(odd_mips, 3);
        assert_eq!(odd_chain.len(), (15 + 2 + 1) * 4);
        let odd_last = &odd_chain[(15 + 2) * 4..];
        assert!((i32::from(odd_last[0]) - 64).abs() <= 1);
        assert!((i32::from(odd_last[1]) - 128).abs() <= 1);
        assert!((i32::from(odd_last[2]) - 200).abs() <= 1);
        assert!((i32::from(odd_last[3]) - 240).abs() <= 1);
    }
}
