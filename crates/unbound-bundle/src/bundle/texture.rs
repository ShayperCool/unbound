//! Compressed texture mip-chain sizing and block-compressed texture decoders (BCn, ETC, EAC,
//! ASTC, PVRTC, Crunch, BC6H HDR float, and ASTC HDR float).

use anyhow::{Context, Result, bail};

/// Validates a plain block-compressed mip chain and returns its total byte length, or `None` when
/// `format` is not a plain block-compressed format handled by [`compressed_mip_size`].
pub(super) fn compressed_mip_chain_len(
    format: i32,
    data: &[u8],
    width: usize,
    height: usize,
    mips: usize,
) -> Result<Option<usize>> {
    if compressed_mip_size(format, width, height).is_none() {
        return Ok(None);
    }
    let full_chain = usize::BITS - width.max(height).leading_zeros();
    anyhow::ensure!(
        width > 0 && height > 0 && mips > 0 && mips <= full_chain as usize,
        "compressed texture format {format}: invalid {width}x{height} / {mips} mip levels"
    );
    let mut offset = 0usize;
    for mip in 0..mips {
        let w = (width >> mip).max(1);
        let h = (height >> mip).max(1);
        let size = compressed_mip_size(format, w, h).unwrap();
        anyhow::ensure!(
            offset
                .checked_add(size)
                .is_some_and(|end| end <= data.len()),
            "compressed texture format {format}: missing data for mip {mip} ({w}x{h})"
        );
        offset += size;
    }
    Ok(Some(offset))
}

/// The compressed size of a mip, including the padding of sub-block levels.
fn compressed_mip_size(format: i32, width: usize, height: usize) -> Option<usize> {
    let (block, bytes) = match format {
        10 | 26 | 34 | 41 | 45 | 46 => (4, 8),
        12 | 24 | 25 | 27 | 43 | 47 => (4, 16),
        48 | 66 => (4, 16),
        49 | 67 => (5, 16),
        50 | 68 => (6, 16),
        51 | 69 => (8, 16),
        52 | 70 => (10, 16),
        53 | 71 => (12, 16),
        _ => return None,
    };
    Some(width.div_ceil(block).max(1) * height.div_ceil(block).max(1) * bytes)
}

fn is_crunch_format(format: i32) -> bool {
    matches!(format, 28 | 29 | 64 | 65)
}

/// Byte size of one PVRTC mip level (Unity pads sub-minimum levels to 2x2 blocks = 32 bytes).
fn pvrtc_mip_size(format: i32, width: usize, height: usize) -> Option<usize> {
    let (min_w, block_w) = match format {
        30 | 31 => (16usize, 8usize),
        32 | 33 => (8usize, 4usize),
        _ => return None,
    };
    width
        .max(min_w)
        .div_ceil(block_w)
        .checked_mul(height.max(8).div_ceil(4))?
        .checked_mul(8)
}

pub(super) fn pvrtc_mip_chain_len(
    format: i32,
    width: usize,
    height: usize,
    mips: usize,
) -> Result<Option<usize>> {
    if !matches!(format, 30..=33) {
        return Ok(None);
    }
    let full_chain = usize::BITS - width.max(height).leading_zeros();
    anyhow::ensure!(
        width > 0 && height > 0 && mips > 0 && mips <= full_chain as usize,
        "PVRTC texture format {format}: invalid {width}x{height} / {mips} mip levels"
    );
    let mut total = 0usize;
    for mip in 0..mips {
        let w = (width >> mip).max(1);
        let h = (height >> mip).max(1);
        let size = pvrtc_mip_size(format, w, h).ok_or_else(|| {
            anyhow::anyhow!("PVRTC texture format {format}: mip {mip} ({w}x{h}) size overflow")
        })?;
        total = total.checked_add(size).ok_or_else(|| {
            anyhow::anyhow!("PVRTC texture format {format}: mip chain size overflow")
        })?;
    }
    Ok(Some(total))
}

pub(super) fn decode_pvrtc_to_rgba8(
    format: i32,
    data: &[u8],
    width: usize,
    height: usize,
) -> Option<Vec<u8>> {
    use texture2ddecoder as t;
    let is_2bpp = match format {
        30 | 31 => true,
        32 | 33 => false,
        _ => return None,
    };
    let opaque = matches!(format, 30 | 32);
    if width == 0 || height == 0 {
        return None;
    }
    let min_w = if is_2bpp { 16 } else { 8 };
    let block_w = if is_2bpp { 8 } else { 4 };
    let pw = width.max(min_w);
    let ph = height.max(8);
    // PVRTC requires exact power-of-two padded dimensions (and block-aligned multiples).
    if !pw.is_power_of_two() || !ph.is_power_of_two() {
        return None;
    }
    let blocks_x = pw / block_w;
    let blocks_y = ph / 4;
    let required_bytes = blocks_x.checked_mul(blocks_y)?.checked_mul(8)?;
    if data.len() < required_bytes {
        return None;
    }
    let padded_pixels = pw.checked_mul(ph)?;
    let mut image = vec![0u32; padded_pixels];
    let res = if is_2bpp {
        t::decode_pvrtc_2bpp(data, pw, ph, &mut image)
    } else {
        t::decode_pvrtc_4bpp(data, pw, ph, &mut image)
    };
    res.ok()?;
    let rgba_len = width.checked_mul(height)?.checked_mul(4)?;
    let mut out = Vec::with_capacity(rgba_len);
    for y in 0..height {
        let row = &image[y * pw..y * pw + width];
        for &p in row {
            let [b, g, r, a] = p.to_le_bytes();
            out.extend_from_slice(&[r, g, b, if opaque { 255 } else { a }]);
        }
    }
    Some(out)
}

fn downsample_rgba8_2x2(prev: &[u8], width: usize, height: usize) -> (Vec<u8>, usize, usize) {
    let nw = (width >> 1).max(1);
    let nh = (height >> 1).max(1);
    let mut out = Vec::with_capacity(nw * nh * 4);
    for y in 0..nh {
        let sy0 = (y * 2).min(height - 1);
        let sy1 = (sy0 + 1).min(height - 1);
        for x in 0..nw {
            let sx0 = (x * 2).min(width - 1);
            let sx1 = (sx0 + 1).min(width - 1);
            let i00 = (sy0 * width + sx0) * 4;
            let i10 = (sy0 * width + sx1) * 4;
            let i01 = (sy1 * width + sx0) * 4;
            let i11 = (sy1 * width + sx1) * 4;
            for c in 0..4 {
                let sum = u32::from(prev[i00 + c])
                    + u32::from(prev[i10 + c])
                    + u32::from(prev[i01 + c])
                    + u32::from(prev[i11 + c]);
                out.push(((sum + 2) >> 2) as u8);
            }
        }
    }
    (out, nw, nh)
}

fn decode_crunch_base_rgba8(
    format: i32,
    data: &[u8],
    width: usize,
    height: usize,
) -> Option<Vec<u8>> {
    use texture2ddecoder as t;
    if !is_crunch_format(format) || width == 0 || height == 0 || data.is_empty() {
        return None;
    }
    let pixel_count = width.checked_mul(height)?;
    let rgba_len = pixel_count.checked_mul(4)?;
    let mut image = vec![0u32; pixel_count];
    t::decode_unity_crunch(data, width, height, &mut image)
        .or_else(|_| t::decode_crunch(data, width, height, &mut image))
        .ok()?;
    // Only ETC_RGB4Crunched (64) is strictly RGB-only; DXT1Crunched (28) preserves BC1 1-bit alpha.
    let opaque = format == 64;
    let mut out = Vec::with_capacity(rgba_len);
    for p in image {
        let [b, g, r, a] = p.to_le_bytes();
        out.extend_from_slice(&[r, g, b, if opaque { 255 } else { a }]);
    }
    Some(out)
}

pub(super) fn decode_texture_mips(
    format: i32,
    data: &[u8],
    width: usize,
    height: usize,
    mips: usize,
) -> Result<Option<Vec<u8>>> {
    if is_crunch_format(format) {
        if data.is_empty() || width == 0 || height == 0 {
            return Ok(None);
        }
        let full_chain = usize::BITS - width.max(height).leading_zeros();
        anyhow::ensure!(
            mips > 0 && mips <= full_chain as usize,
            "crunched texture format {format}: invalid {width}x{height} / {mips} mip levels"
        );
        let mut cur = decode_crunch_base_rgba8(format, data, width, height).with_context(|| {
            format!("crunched texture format {format}: decoding {width}x{height} failed")
        })?;
        let mut out = Vec::with_capacity(cur.len().saturating_mul(4) / 3 + 16);
        out.extend_from_slice(&cur);
        let mut cw = width;
        let mut ch = height;
        for _ in 1..mips {
            let (next, nw, nh) = downsample_rgba8_2x2(&cur, cw, ch);
            out.extend_from_slice(&next);
            cur = next;
            cw = nw;
            ch = nh;
        }
        return Ok(Some(out));
    }
    if pvrtc_mip_size(format, width, height).is_some() {
        if data.is_empty() || width == 0 || height == 0 {
            return Ok(None);
        }
        let full_chain = usize::BITS - width.max(height).leading_zeros();
        anyhow::ensure!(
            mips > 0 && mips <= full_chain as usize,
            "PVRTC texture format {format}: invalid {width}x{height} / {mips} mip levels"
        );
        let mut out = Vec::new();
        let mut offset = 0usize;
        for mip in 0..mips {
            let w = (width >> mip).max(1);
            let h = (height >> mip).max(1);
            let size = pvrtc_mip_size(format, w, h).ok_or_else(|| {
                anyhow::anyhow!("PVRTC texture format {format}: mip {mip} ({w}x{h}) size overflow")
            })?;
            let end = offset.checked_add(size).ok_or_else(|| {
                anyhow::anyhow!("PVRTC texture format {format}: offset overflow at mip {mip}")
            })?;
            let bytes = data.get(offset..end).with_context(|| {
                format!("PVRTC texture format {format}: missing data for mip {mip} ({w}x{h})")
            })?;
            let decoded = decode_pvrtc_to_rgba8(format, bytes, w, h).with_context(|| {
                format!("PVRTC texture format {format}: decoding mip {mip} ({w}x{h}) failed")
            })?;
            out.extend(decoded);
            offset = end;
        }
        return Ok(Some(out));
    }
    if compressed_mip_size(format, width, height).is_none() {
        return Ok(None);
    }
    let full_chain = usize::BITS - width.max(height).leading_zeros();
    anyhow::ensure!(
        width > 0 && height > 0 && mips > 0 && mips <= full_chain as usize,
        "compressed texture format {format}: invalid {width}x{height} / {mips} mip levels"
    );
    let mut out = Vec::new();
    let mut offset = 0;
    for mip in 0..mips {
        let w = (width >> mip).max(1);
        let h = (height >> mip).max(1);
        let size = compressed_mip_size(format, w, h).unwrap();
        let bytes = data.get(offset..offset + size).with_context(|| {
            format!("compressed texture format {format}: missing data for mip {mip} ({w}x{h})")
        })?;
        let decoded = decode_texture(format, bytes, w, h).with_context(|| {
            format!("compressed texture format {format}: decoding mip {mip} failed")
        })?;
        out.extend(decoded);
        offset += size;
    }
    Ok(Some(out))
}

/// One compressed level as RGBA32 bytes (None for unsupported formats or malformed data).
pub fn decode_unity_blocks_to_rgba8(
    format: i32,
    data: &[u8],
    width: usize,
    height: usize,
) -> Option<Vec<u8>> {
    use texture2ddecoder as t;
    if width == 0 || height == 0 {
        return None;
    }
    if is_crunch_format(format) {
        return decode_crunch_base_rgba8(format, data, width, height);
    }
    if pvrtc_mip_size(format, width, height).is_some() {
        return decode_pvrtc_to_rgba8(format, data, width, height);
    }
    let pixel_count = width.checked_mul(height)?;
    let rgba_len = pixel_count.checked_mul(4)?;
    let mut image = vec![0u32; pixel_count];
    let result = match format {
        10 => t::decode_bc1(data, width, height, &mut image),
        12 => t::decode_bc3(data, width, height, &mut image),
        26 => t::decode_bc4(data, width, height, &mut image),
        27 => t::decode_bc5(data, width, height, &mut image),
        24 => t::decode_bc6_unsigned(data, width, height, &mut image),
        25 => t::decode_bc7(data, width, height, &mut image),
        34 => t::decode_etc1(data, width, height, &mut image),
        45 => t::decode_etc2_rgb(data, width, height, &mut image),
        46 => t::decode_etc2_rgba1(data, width, height, &mut image),
        47 => t::decode_etc2_rgba8(data, width, height, &mut image),
        41 => t::decode_eacr(data, width, height, &mut image),
        43 => t::decode_eacrg(data, width, height, &mut image),
        48 | 54 | 66 => t::decode_astc_4_4(data, width, height, &mut image),
        49 | 55 | 67 => t::decode_astc_5_5(data, width, height, &mut image),
        50 | 56 | 68 => t::decode_astc_6_6(data, width, height, &mut image),
        51 | 57 | 69 => t::decode_astc_8_8(data, width, height, &mut image),
        52 | 58 | 70 => t::decode_astc_10_10(data, width, height, &mut image),
        53 | 59 | 71 => t::decode_astc_12_12(data, width, height, &mut image),
        _ => return None,
    };
    result.ok()?;
    // The decoder's pixels are B, G, R, A in memory.
    let mut out = Vec::with_capacity(rgba_len);
    for p in image {
        let [b, g, r, a] = p.to_le_bytes();
        out.extend_from_slice(&[r, g, b, a]);
    }
    Some(out)
}

/// Decodes BC6H (unsigned `signed == false` or signed `signed == true`) compressed blocks into
/// tightly packed RGBA32F little-endian bytes (`width * height * 16` bytes, alpha = `1.0`),
/// preserving unclamped HDR values `> 1.0` (and negative values when `signed == true`).
pub fn decode_bc6h_to_rgba_f32(
    blocks: &[u8],
    width: usize,
    height: usize,
    signed: bool,
) -> Result<Vec<u8>> {
    if width == 0 || height == 0 {
        bail!("BC6H decode: empty dimensions {width}x{height}");
    }
    let bx = width.div_ceil(4);
    let by = height.div_ceil(4);
    let expected = bx
        .checked_mul(by)
        .and_then(|n| n.checked_mul(16))
        .ok_or_else(|| anyhow::anyhow!("BC6H decode: block count overflow"))?;
    if blocks.len() < expected {
        bail!(
            "BC6H decode: truncated input ({} bytes, need {expected} for {width}x{height})",
            blocks.len()
        );
    }
    let pixel_count = width
        .checked_mul(height)
        .ok_or_else(|| anyhow::anyhow!("BC6H decode: pixel count overflow"))?;
    let out_bytes = pixel_count
        .checked_mul(16)
        .ok_or_else(|| anyhow::anyhow!("BC6H decode: output size overflow"))?;
    let mut out = vec![0u8; out_bytes];
    let mut rgb = [0.0f32; 16 * 3];
    for ty in 0..by {
        for tx in 0..bx {
            let block_idx = ty * bx + tx;
            let block = &blocks[block_idx * 16..(block_idx + 1) * 16];
            bcdec_rs::bc6h_float(block, &mut rgb, 4 * 3, signed);
            let max_y = 4.min(height - ty * 4);
            let max_x = 4.min(width - tx * 4);
            for y in 0..max_y {
                let dst_row = ((ty * 4 + y) * width + tx * 4) * 16;
                for x in 0..max_x {
                    let src = (y * 4 + x) * 3;
                    let off = dst_row + x * 16;
                    out[off..off + 4].copy_from_slice(&rgb[src].to_le_bytes());
                    out[off + 4..off + 8].copy_from_slice(&rgb[src + 1].to_le_bytes());
                    out[off + 8..off + 12].copy_from_slice(&rgb[src + 2].to_le_bytes());
                    out[off + 12..off + 16].copy_from_slice(&1.0f32.to_le_bytes());
                }
            }
        }
    }
    Ok(out)
}

/// Decodes one HDR block-compressed Unity `TextureFormat` level (`BC6H` = 24, `ASTC_HDR_4x4..12x12`
/// = 66..=71) into tightly packed RGBA32F little-endian bytes (`width * height * 16`), preserving
/// HDR radiance above `1.0`.
pub fn decode_unity_blocks_to_rgba_f32(
    format: i32,
    blocks: &[u8],
    width: usize,
    height: usize,
) -> Result<Vec<u8>> {
    match format {
        24 => decode_bc6h_to_rgba_f32(blocks, width, height, false),
        66 => crate::astc_hdr::decode_astc_hdr_to_rgba_f32(blocks, width, height, 4, 4),
        67 => crate::astc_hdr::decode_astc_hdr_to_rgba_f32(blocks, width, height, 5, 5),
        68 => crate::astc_hdr::decode_astc_hdr_to_rgba_f32(blocks, width, height, 6, 6),
        69 => crate::astc_hdr::decode_astc_hdr_to_rgba_f32(blocks, width, height, 8, 8),
        70 => crate::astc_hdr::decode_astc_hdr_to_rgba_f32(blocks, width, height, 10, 10),
        71 => crate::astc_hdr::decode_astc_hdr_to_rgba_f32(blocks, width, height, 12, 12),
        other => bail!("unsupported HDR block format {other} for float decoding"),
    }
}

/// Decodes one unsigned EAC (`EAC_R` = 41 or `EAC_RG` = 43) level into normalized RGBA `f32`
/// little-endian bytes (`[r, g, 0.0, 1.0]` per texel), matching `unbound-assets::texture::etc`'s
/// 11-bit EAC GPU upload precision.
pub fn decode_eac_norm_rgba_f32(
    format: i32,
    blocks: &[u8],
    width: usize,
    height: usize,
    measured: bool,
) -> Option<Vec<u8>> {
    const EAC_TABLES: [[i32; 4]; 16] = [
        [-3, -6, -9, -15],
        [-3, -7, -10, -13],
        [-2, -5, -8, -13],
        [-2, -4, -6, -13],
        [-3, -6, -8, -12],
        [-3, -7, -9, -11],
        [-4, -7, -8, -11],
        [-3, -5, -8, -11],
        [-2, -6, -8, -10],
        [-2, -5, -8, -10],
        [-2, -4, -8, -10],
        [-2, -5, -7, -10],
        [-3, -4, -7, -10],
        [-1, -2, -3, -10],
        [-4, -6, -8, -9],
        [-3, -5, -7, -9],
    ];
    let channels = match format {
        41 => 1usize, // TextureFormat.EAC_R
        43 => 2usize, // TextureFormat.EAC_RG
        _ => return None,
    };
    if width == 0 || height == 0 {
        return None;
    }
    let block_bytes = channels * 8;
    let columns = width.div_ceil(4);
    let rows = height.div_ceil(4);
    if blocks.len() < columns.checked_mul(rows)?.checked_mul(block_bytes)? {
        return None;
    }
    let eac_11 = |block: &[u8], x: usize, y: usize| -> u16 {
        let table = usize::from(block[1] & 0x0f);
        let multiplier = i32::from(block[1] >> 4);
        let bits = u64::from_be_bytes([
            0, 0, block[2], block[3], block[4], block[5], block[6], block[7],
        ]);
        let index = ((bits >> ((15 - (x * 4 + y)) * 3)) & 7) as usize;
        let neg = EAC_TABLES[table];
        let modifier = if index < 4 {
            neg[index]
        } else {
            -neg[index - 4] - 1
        };
        let base = i32::from(block[0]);
        let raw = (base * 8 + 4 + modifier * if multiplier == 0 { 1 } else { multiplier * 8 })
            .clamp(0, 2047) as u32;
        if measured {
            const SCALE_NUMERATOR: u32 = 65567;
            const SCALE_DENOMINATOR: u32 = 2048;
            ((raw * SCALE_NUMERATOR + SCALE_DENOMINATOR / 2) / SCALE_DENOMINATOR) as u16
        } else {
            ((raw * 65535 + 1023) / 2047) as u16
        }
    };

    let pixel_count = width.checked_mul(height)?;
    let mut out = vec![0u8; pixel_count.checked_mul(16)?];
    for (i, block) in blocks.chunks_exact(block_bytes).enumerate() {
        let bx = (i % columns) * 4;
        let by = (i / columns) * 4;
        if by >= height {
            break;
        }
        for y in 0..4.min(height - by) {
            for x in 0..4.min(width - bx) {
                let red = f32::from(eac_11(&block[0..8], x, y)) / 65535.0;
                let green = if channels == 2 {
                    f32::from(eac_11(&block[8..16], x, y)) / 65535.0
                } else {
                    0.0
                };
                let at = ((by + y) * width + bx + x) * 16;
                out[at..at + 4].copy_from_slice(&red.to_le_bytes());
                out[at + 4..at + 8].copy_from_slice(&green.to_le_bytes());
                out[at + 8..at + 12].copy_from_slice(&0.0f32.to_le_bytes());
                out[at + 12..at + 16].copy_from_slice(&1.0f32.to_le_bytes());
            }
        }
    }
    Some(out)
}

fn decode_texture(format: i32, data: &[u8], width: usize, height: usize) -> Option<Vec<u8>> {
    decode_unity_blocks_to_rgba8(format, data, width, height)
}
