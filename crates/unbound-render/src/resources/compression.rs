use super::formats::{FormatFallback, report_fallback};
use crate::protocol::{owned, texture_format};
use std::sync::atomic::{AtomicU64, Ordering};

/// Counts how many times [`decode_blocks_mobile`] expanded a non-HDR compressed texture to CPU
/// RGBA8 (a 4x-9x memory expansion). Used for diagnostics and regression gates.
static MOBILE_NON_HDR_BLOCK_DECODE_COUNT: AtomicU64 = AtomicU64::new(0);

/// Returns the cumulative number of non-HDR compressed textures expanded to CPU RGBA8 by
/// [`decode_blocks_mobile`] in this process.
#[allow(dead_code)]
pub fn mobile_non_hdr_block_decode_count() -> u64 {
    MOBILE_NON_HDR_BLOCK_DECODE_COUNT.load(Ordering::Relaxed)
}

/// A block-compressed packet as RGBA8, decoded as a GPU samples it (BC3 colour always in
/// four-colour mode; colour codes sampled through an sRGB view in linear projects, the others
/// linear; BC6H clamped to 0..1).
#[cfg(feature = "desktop")]
pub(super) fn decode_blocks(t: &owned::Texture) -> owned::Texture {
    use unbound_assets::texture::{BlockFormat, decode_level_as_gpu};
    let format = match t.format {
        c if texture_format::astc_unity(c).is_some() => {
            BlockFormat::from_unity_format(texture_format::astc_unity(c).unwrap()).unwrap()
        }
        texture_format::BC1_COLOR | texture_format::BC1_DATA => BlockFormat::Bc1,
        texture_format::BC3_COLOR | texture_format::BC3_DATA => BlockFormat::Bc3,
        texture_format::BC4 => BlockFormat::Bc4,
        texture_format::BC5 => BlockFormat::Bc5,
        texture_format::BC6H => BlockFormat::Bc6h,
        c if texture_format::etc_unity(c).is_some() => {
            BlockFormat::from_unity_format(texture_format::etc_unity(c).unwrap()).unwrap()
        }
        _ => BlockFormat::Bc7,
    };
    report_fallback(
        t.format,
        &FormatFallback::Unsupported(if format.is_astc() {
            "ASTC blocks decoded because the device lacks their format".to_string()
        } else if format.is_etc() {
            "ETC blocks decoded because the device lacks ETC2 or non-multiple ETC2 upload support"
                .to_string()
        } else if format == BlockFormat::Bc6h {
            "the device has no BC formats: the blocks are decoded, HDR colour clamped to 0..1"
                .to_string()
        } else {
            "the device has no BC formats: the blocks are decoded".to_string()
        }),
    );
    let (width, height) = (t.width.max(1) as u32, t.height.max(1) as u32);
    let mut data = Vec::new();
    let mut offset = 0;
    // A cubemap's faces one after another, each its chain of levels; a volume's levels each
    // with its depth slices.
    'faces: for _ in 0..packet_images(t) {
        for level in 0..t.mip_count.max(1) as u32 {
            let (w, h) = ((width >> level).max(1), (height >> level).max(1));
            let depth = if t.dimension == 3 {
                (t.layers.max(1) as u32 >> level).max(1)
            } else {
                1
            };
            let len = format.level_size(w, h);
            for _ in 0..depth {
                let Some(blocks) = t.data.get(offset..offset + len) else {
                    break 'faces;
                };
                offset += len;
                if format.is_astc_hdr() {
                    data.extend(
                        unbound_assets::texture::decode_blocks_f32(blocks, w, h, format)
                            .into_iter()
                            .flat_map(f32::to_le_bytes),
                    );
                } else {
                    data.extend(decode_level_as_gpu(format, blocks, w, h));
                }
            }
        }
    }
    owned::Texture {
        format: if format.is_astc_hdr() {
            texture_format::RGBA_HALF
        } else if texture_format::block_color(t.format) {
            texture_format::SRGB_RGBA8
        } else {
            texture_format::LINEAR_RGBA8
        },
        data,
        ..t.clone()
    }
}

/// Lightweight mobile block-compressed texture fallback using `texture2ddecoder` +
/// `unbound-bundle` pure-Rust BC6H and ASTC HDR decoders (no `unbound-assets` C++ dependency).
/// Preserves HDR float values (`> 1.0`) for BC6H and ASTC_HDR in `texture_format::RGBA_HALF`
/// and fails loudly with explicit diagnostics on malformed blocks or unknown formats instead of
/// silently zero-filling.
#[allow(dead_code)]
pub(crate) fn decode_blocks_mobile(t: &owned::Texture) -> anyhow::Result<owned::Texture> {
    fn block_dims_bytes(code: i32) -> anyhow::Result<(u32, u32, usize)> {
        if let Some(u) = texture_format::astc_unity(code) {
            let (bw, bh) = match u {
                48 | 54 | 66 => (4, 4),
                49 | 55 | 67 => (5, 5),
                50 | 56 | 68 => (6, 6),
                51 | 57 | 69 => (8, 8),
                52 | 58 | 70 => (10, 10),
                53 | 59 | 71 => (12, 12),
                _ => anyhow::bail!("unsupported ASTC Unity format {u} (packet code {code})"),
            };
            return Ok((bw, bh, 16));
        }
        if let Some(u) = texture_format::etc_unity(code) {
            let bytes = match u {
                34 | 45 | 46 | 41 | 42 => 8,
                47 | 43 | 44 => 16,
                _ => anyhow::bail!("unsupported ETC Unity format {u} (packet code {code})"),
            };
            return Ok((4, 4, bytes));
        }
        match code {
            texture_format::BC1_COLOR | texture_format::BC1_DATA | texture_format::BC4 => {
                Ok((4, 4, 8))
            }
            texture_format::BC3_COLOR
            | texture_format::BC3_DATA
            | texture_format::BC5
            | texture_format::BC6H
            | texture_format::BC7_COLOR
            | texture_format::BC7_DATA => Ok((4, 4, 16)),
            other => anyhow::bail!("unsupported compressed texture packet format code {other}"),
        }
    }

    let is_astc_hdr = texture_format::astc_unity(t.format).is_some_and(|u| (66..=71).contains(&u));
    let is_hdr = t.format == texture_format::BC6H || is_astc_hdr;
    let (bw, bh, bpb) = block_dims_bytes(t.format)?;
    let (width, height) = (t.width.max(1) as u32, t.height.max(1) as u32);
    let mut data = Vec::new();
    let mut offset = 0usize;
    let images = packet_images(t);
    let mips = t.mip_count.max(1) as u32;

    for image in 0..images {
        for level in 0..mips {
            let (w, h) = ((width >> level).max(1), (height >> level).max(1));
            let depth = if t.dimension == 3 {
                (t.layers.max(1) as u32 >> level).max(1)
            } else {
                1
            };
            let len = (w.div_ceil(bw) as usize)
                .checked_mul(h.div_ceil(bh) as usize)
                .and_then(|n| n.checked_mul(bpb))
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "compressed texture size overflow for format {} ({w}x{h})",
                        t.format
                    )
                })?;
            for slice in 0..depth {
                let blocks = t.data.get(offset..offset + len).ok_or_else(|| {
                    anyhow::anyhow!(
                        "truncated compressed texture payload for format {} at image {image} mip {level} slice {slice} (need {len} bytes at offset {offset}, total {})",
                        t.format,
                        t.data.len()
                    )
                })?;
                offset += len;

                if t.format == texture_format::BC6H {
                    let f32s = unbound_bundle::bundle::decode_bc6h_to_rgba_f32(
                        blocks, w as usize, h as usize, false,
                    )?;
                    data.extend_from_slice(&f32s);
                    continue;
                }
                if is_astc_hdr {
                    let f32s = unbound_bundle::astc_hdr::decode_astc_hdr_to_rgba_f32(
                        blocks,
                        w as usize,
                        h as usize,
                        bw as usize,
                        bh as usize,
                    )?;
                    data.extend_from_slice(&f32s);
                    continue;
                }

                let mut bgra = vec![0u32; (w * h) as usize];
                let res = if texture_format::astc_unity(t.format).is_some() {
                    texture2ddecoder::decode_astc(
                        blocks,
                        w as usize,
                        h as usize,
                        bw as usize,
                        bh as usize,
                        &mut bgra,
                    )
                } else if let Some(u) = texture_format::etc_unity(t.format) {
                    match u {
                        34 => {
                            texture2ddecoder::decode_etc1(blocks, w as usize, h as usize, &mut bgra)
                        }
                        45 => texture2ddecoder::decode_etc2_rgb(
                            blocks, w as usize, h as usize, &mut bgra,
                        ),
                        46 => texture2ddecoder::decode_etc2_rgba1(
                            blocks, w as usize, h as usize, &mut bgra,
                        ),
                        47 => texture2ddecoder::decode_etc2_rgba8(
                            blocks, w as usize, h as usize, &mut bgra,
                        ),
                        41 => {
                            texture2ddecoder::decode_eacr(blocks, w as usize, h as usize, &mut bgra)
                        }
                        42 => texture2ddecoder::decode_eacr_signed(
                            blocks, w as usize, h as usize, &mut bgra,
                        ),
                        43 => texture2ddecoder::decode_eacrg(
                            blocks, w as usize, h as usize, &mut bgra,
                        ),
                        44 => texture2ddecoder::decode_eacrg_signed(
                            blocks, w as usize, h as usize, &mut bgra,
                        ),
                        other => anyhow::bail!("unsupported ETC Unity format {other}"),
                    }
                } else {
                    match t.format {
                        texture_format::BC1_COLOR | texture_format::BC1_DATA => {
                            texture2ddecoder::decode_bc1(blocks, w as usize, h as usize, &mut bgra)
                        }
                        texture_format::BC3_COLOR | texture_format::BC3_DATA => {
                            texture2ddecoder::decode_bc3(blocks, w as usize, h as usize, &mut bgra)
                        }
                        texture_format::BC4 => {
                            texture2ddecoder::decode_bc4(blocks, w as usize, h as usize, &mut bgra)
                        }
                        texture_format::BC5 => {
                            texture2ddecoder::decode_bc5(blocks, w as usize, h as usize, &mut bgra)
                        }
                        texture_format::BC7_COLOR | texture_format::BC7_DATA => {
                            texture2ddecoder::decode_bc7(blocks, w as usize, h as usize, &mut bgra)
                        }
                        other => anyhow::bail!("unsupported compressed texture format {other}"),
                    }
                };
                if let Err(err) = res {
                    anyhow::bail!(
                        "failed decoding compressed texture format {} ({w}x{h}) at image {image} mip {level} slice {slice}: {err}",
                        t.format
                    );
                }
                data.reserve((w * h * 4) as usize);
                for px in bgra {
                    let [b, g, r, a] = px.to_le_bytes();
                    data.extend_from_slice(&[r, g, b, a]);
                }
            }
        }
    }

    if !is_hdr {
        let total = MOBILE_NON_HDR_BLOCK_DECODE_COUNT.fetch_add(1, Ordering::Relaxed) + 1;
        let expanded_bytes = data.len();
        tracing::warn!(
            format = t.format,
            width,
            height,
            mips,
            compressed_bytes = t.data.len(),
            expanded_rgba8_bytes = expanded_bytes,
            total_non_hdr_decodes = total,
            "decode_blocks_mobile: software-decoding non-HDR compressed texture to RGBA8"
        );
    }

    Ok(owned::Texture {
        format: if is_hdr {
            texture_format::RGBA_HALF
        } else if texture_format::block_color(t.format) {
            texture_format::SRGB_RGBA8
        } else {
            texture_format::LINEAR_RGBA8
        },
        data,
        ..t.clone()
    })
}

#[cfg(not(feature = "desktop"))]
pub(super) fn decode_blocks(t: &owned::Texture) -> owned::Texture {
    match decode_blocks_mobile(t) {
        Ok(decoded) => decoded,
        Err(err) => {
            tracing::error!(
                "mobile block texture decode failed (format={}, {}x{}, mips={}, layers={}): {err:#}",
                t.format,
                t.width,
                t.height,
                t.mip_count,
                t.layers
            );
            report_fallback(
                t.format,
                &FormatFallback::Unsupported(format!(
                    "mobile block texture decode failed: {err:#}"
                )),
            );
            // Return an explicit 1x1 diagnostic magenta pixel instead of silently zero-filling.
            owned::Texture {
                width: 1,
                height: 1,
                mip_count: 1,
                layers: 1,
                dimension: 2,
                format: texture_format::LINEAR_RGBA8,
                data: vec![0xFF, 0x00, 0xFF, 0xFF],
                ..t.clone()
            }
        }
    }
}

/// The GPU format of a block-compressed packet code (linear; a colour code samples through
/// [`wgpu::TextureFormat::add_srgb_suffix`]).
pub fn block_format(code: i32) -> Option<wgpu::TextureFormat> {
    use wgpu::TextureFormat as F;
    Some(match code {
        texture_format::BC7_COLOR | texture_format::BC7_DATA => F::Bc7RgbaUnorm,
        texture_format::BC1_COLOR | texture_format::BC1_DATA => F::Bc1RgbaUnorm,
        texture_format::BC3_COLOR | texture_format::BC3_DATA => F::Bc3RgbaUnorm,
        texture_format::BC4 => F::Bc4RUnorm,
        texture_format::BC5 => F::Bc5RgUnorm,
        texture_format::BC6H => F::Bc6hRgbUfloat,
        c if texture_format::etc_unity(c).is_some() => {
            if texture_format::etc_unity(c) == Some(45) {
                F::Etc2Rgb8Unorm
            } else {
                F::Etc2Rgba8Unorm
            }
        }
        c if texture_format::astc_unity(c).is_some() => {
            let index = (c - texture_format::ASTC_COLOR_FIRST) % 6;
            let block = [
                wgpu::AstcBlock::B4x4,
                wgpu::AstcBlock::B5x5,
                wgpu::AstcBlock::B6x6,
                wgpu::AstcBlock::B8x8,
                wgpu::AstcBlock::B10x10,
                wgpu::AstcBlock::B12x12,
            ][index as usize];
            F::Astc {
                block,
                channel: if c >= texture_format::ASTC_HDR_FIRST {
                    wgpu::AstcChannel::Hdr
                } else {
                    wgpu::AstcChannel::Unorm
                },
            }
        }
        _ => return None,
    })
}

/// Whether `format` is an ETC2 or EAC block-compressed texture format.
pub fn is_etc_format(format: wgpu::TextureFormat) -> bool {
    matches!(
        format,
        wgpu::TextureFormat::Etc2Rgb8Unorm
            | wgpu::TextureFormat::Etc2Rgb8UnormSrgb
            | wgpu::TextureFormat::Etc2Rgb8A1Unorm
            | wgpu::TextureFormat::Etc2Rgb8A1UnormSrgb
            | wgpu::TextureFormat::Etc2Rgba8Unorm
            | wgpu::TextureFormat::Etc2Rgba8UnormSrgb
            | wgpu::TextureFormat::EacR11Unorm
            | wgpu::TextureFormat::EacR11Snorm
            | wgpu::TextureFormat::EacRg11Unorm
            | wgpu::TextureFormat::EacRg11Snorm
    )
}

/// Whether native blocks can retain their logical dimensions on this device.
///
/// Both ASTC and ETC2/EAC natively support arbitrary positive texture dimensions on Vulkan, Metal,
/// and OpenGL ES (including POT sizes like 256/512/1024/2048 with 5x5, 6x6, 10x10, and 12x12 ASTC
/// block footprints, as well as NPOT ETC2/ASTC sprites like 137x91), while BCn still requires
/// block-aligned dimensions.
pub fn can_upload_blocks(code: i32, width: i32, height: i32, features: wgpu::Features) -> bool {
    can_upload_blocks_with_policy(code, width, height, features, true)
}

pub(super) fn can_upload_blocks_with_policy(
    code: i32,
    width: i32,
    height: i32,
    features: wgpu::Features,
    allow_non_multiple_etc: bool,
) -> bool {
    block_format(code).is_some_and(|format| {
        let aligned = if format.is_astc() || (allow_non_multiple_etc && is_etc_format(format)) {
            true
        } else {
            let (bw, bh) = format.block_dimensions();
            width % bw as i32 == 0 && height % bh as i32 == 0
        };
        width > 0 && height > 0 && aligned && features.contains(format.required_features())
    })
}

/// Whether the device keeps a volume of the block format: BC and ASTC blocks need their
/// sliced-3D features; ETC2 and EAC have no 3D form (a volume of them is decoded).
pub(super) fn volume_blocks(code: i32, features: wgpu::Features) -> bool {
    block_format(code).is_some_and(|format| {
        use wgpu::TextureFormat as F;
        match format {
            F::Bc1RgbaUnorm
            | F::Bc1RgbaUnormSrgb
            | F::Bc2RgbaUnorm
            | F::Bc2RgbaUnormSrgb
            | F::Bc3RgbaUnorm
            | F::Bc3RgbaUnormSrgb
            | F::Bc4RUnorm
            | F::Bc4RSnorm
            | F::Bc5RgUnorm
            | F::Bc5RgSnorm
            | F::Bc6hRgbUfloat
            | F::Bc6hRgbFloat
            | F::Bc7RgbaUnorm
            | F::Bc7RgbaUnormSrgb => {
                features.contains(wgpu::Features::TEXTURE_COMPRESSION_BC_SLICED_3D)
            }
            F::Astc { .. } => features.contains(wgpu::Features::TEXTURE_COMPRESSION_ASTC_SLICED_3D),
            _ => false,
        }
    })
}

/// The images of a compressed packet: a cubemap's six faces (and a cube array's), else one.
pub(super) fn packet_images(t: &owned::Texture) -> u32 {
    if t.dimension == 3 {
        1
    } else {
        t.layers.max(1) as u32
    }
}

/// Selects compressed storage only after the render device exists. Imported ETC packets
/// retain the prior BC7 fallback; runtime ETC packets use their decoded RGBA pixels instead.
#[allow(dead_code)]
pub(super) fn resolve_block_packet(
    t: &owned::Texture,
    features: wgpu::Features,
) -> Option<owned::Texture> {
    resolve_block_packet_for_device(t, features, true)
}

pub(super) fn resolve_block_packet_for_device(
    t: &owned::Texture,
    features: wgpu::Features,
    allow_non_multiple_etc: bool,
) -> Option<owned::Texture> {
    let upload = |code: i32| {
        can_upload_blocks_with_policy(code, t.width, t.height, features, allow_non_multiple_etc)
            && (t.dimension != 3 || volume_blocks(code, features))
    };
    if texture_format::etc_bc7_fallback(t.format) {
        let etc_bpb = match texture_format::etc_unity(t.format).unwrap_or(47) {
            34 | 45 | 46 | 41 | 42 => 8usize,
            _ => 16usize,
        };
        let size = |bpb: usize| {
            packet_images(t) as usize
                * (0..t.mip_count.max(1) as u32)
                    .map(|level| {
                        let w = (t.width.max(1) as u32 >> level).max(1);
                        let h = (t.height.max(1) as u32 >> level).max(1);
                        w.div_ceil(4) as usize * h.div_ceil(4) as usize * bpb
                    })
                    .sum::<usize>()
        };
        let native_size = size(etc_bpb);
        if upload(t.format) {
            let mut packet = t.clone();
            packet.format -= texture_format::ETC_BC7_OFFSET;
            packet.data.truncate(native_size);
            return Some(packet);
        }
        let bc7 = if texture_format::block_color(t.format) {
            texture_format::BC7_COLOR
        } else {
            texture_format::BC7_DATA
        };
        if let Some(fallback) = t.data.get(native_size..)
            && fallback.len() == size(16)
            && upload(bc7)
        {
            return Some(owned::Texture {
                format: bc7,
                data: fallback.to_vec(),
                ..t.clone()
            });
        }
    } else if upload(t.format) {
        return None;
    }
    if (texture_format::ASTC_COLOR_FIRST..texture_format::ASTC_HDR_FIRST).contains(&t.format)
        && !t.render_target
        && !t.random_write
        && t.dimension != 3
        && features.contains(wgpu::Features::TEXTURE_COMPRESSION_ETC2)
        && can_upload_blocks_with_policy(
            texture_format::ETC_RGB_DATA,
            t.width,
            t.height,
            features,
            allow_non_multiple_etc,
        )
        && let Some(transcoded) = try_transcode_ldr_astc_to_etc2(t)
    {
        return Some(transcoded);
    }
    Some(decode_blocks(t))
}

/// Transcodes an LDR ASTC texture packet (`ASTC_COLOR_FIRST..ASTC_HDR_FIRST`) to hardware ETC2
/// (`Etc2Rgb8Unorm` / `Etc2Rgb8UnormSrgb` for opaque textures, `Etc2Rgba8Unorm` /
/// `Etc2Rgba8UnormSrgb` when any texel has alpha `< 255`). Returns `None` on malformed or
/// truncated payloads so the caller falls back cleanly to [`decode_blocks`].
fn try_transcode_ldr_astc_to_etc2(t: &owned::Texture) -> Option<owned::Texture> {
    if t.width <= 0 || t.height <= 0 || t.data.is_empty() {
        return None;
    }
    let idx = usize::try_from((t.format - texture_format::ASTC_COLOR_FIRST) % 6).ok()?;
    let side = [4u32, 5, 6, 8, 10, 12][idx];
    let (width, height) = (t.width as u32, t.height as u32);
    let images = packet_images(t);
    let mips = t.mip_count.max(1) as u32;

    // Pre-validate slice layout and compute total decoded RGBA8 size before allocating.
    // Every valid ASTC slice occupies at least one 16-byte block, so bound `slice_count` before
    // pre-allocating to prevent oversized allocations from malformed headers.
    let slice_count = usize::try_from(images.checked_mul(mips)?).ok()?;
    if slice_count > t.data.len() / 16 {
        return None;
    }
    let mut slices: Vec<(u32, u32, usize, usize)> = Vec::with_capacity(slice_count);
    let mut src_offset = 0usize;
    let mut total_rgba = 0usize;
    for _ in 0..images {
        for level in 0..mips {
            let w = width.checked_shr(level).unwrap_or(0).max(1);
            let h = height.checked_shr(level).unwrap_or(0).max(1);
            let src_len = (w.div_ceil(side) as usize)
                .checked_mul(h.div_ceil(side) as usize)?
                .checked_mul(16)?;
            if src_offset.checked_add(src_len)? > t.data.len() {
                return None;
            }
            let dst_len = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
            total_rgba = total_rgba.checked_add(dst_len)?;
            slices.push((w, h, src_offset, src_len));
            src_offset += src_len;
        }
    }

    let mut rgba_all = Vec::with_capacity(total_rgba);
    let mut bgra = vec![0u32; (width as usize).checked_mul(height as usize)?];
    let mut has_alpha = false;
    let mut rgba_ranges: Vec<(u32, u32, usize, usize)> = Vec::with_capacity(slices.len());

    for &(w, h, off, len) in &slices {
        let px_count = (w as usize) * (h as usize);
        let bgra_slice = &mut bgra[..px_count];
        texture2ddecoder::decode_astc(
            &t.data[off..off + len],
            w as usize,
            h as usize,
            side as usize,
            side as usize,
            bgra_slice,
        )
        .ok()?;
        let start = rgba_all.len();
        for &px in bgra_slice.iter() {
            let [b, g, r, a] = px.to_le_bytes();
            has_alpha |= a != 255;
            rgba_all.extend_from_slice(&[r, g, b, a]);
        }
        rgba_ranges.push((w, h, start, rgba_all.len()));
    }
    drop(bgra);

    let is_color = texture_format::block_color(t.format);
    let (etc_code, with_alpha, bpb) = match (is_color, has_alpha) {
        (true, false) => (texture_format::ETC_RGB_COLOR, false, 8usize),
        (false, false) => (texture_format::ETC_RGB_DATA, false, 8usize),
        (true, true) => (texture_format::ETC_RGBA_COLOR, true, 16usize),
        (false, true) => (texture_format::ETC_RGBA_DATA, true, 16usize),
    };

    let mut total_etc = 0usize;
    for &(w, h, _, _) in &rgba_ranges {
        let level_bytes = (w.div_ceil(4) as usize)
            .checked_mul(h.div_ceil(4) as usize)?
            .checked_mul(bpb)?;
        total_etc = total_etc.checked_add(level_bytes)?;
    }

    let mut etc_data = vec![0u8; total_etc];
    let mut dst_offset = 0usize;
    for &(w, h, start, end) in &rgba_ranges {
        let level_bytes = w.div_ceil(4) as usize * h.div_ceil(4) as usize * bpb;
        etc2_fast::encode_level(
            &rgba_all[start..end],
            w,
            h,
            with_alpha,
            &mut etc_data[dst_offset..dst_offset + level_bytes],
        );
        dst_offset += level_bytes;
    }

    report_fallback(
        t.format,
        &FormatFallback::Transcoded(format!(
            "ASTC {side}x{side} blocks transcoded to hardware {} because the device lacks ASTC",
            if with_alpha {
                "ETC2 RGBA8"
            } else {
                "ETC2 RGB8"
            }
        )),
    );

    Some(owned::Texture {
        format: etc_code,
        data: etc_data,
        ..t.clone()
    })
}

/// Pure-Rust, zero-external-dependency fast ETC2 RGB8 / ETC2 RGBA8 block encoder for runtime
/// ASTC -> ETC2 transcoding on adapters that support ETC2 but lack ASTC (e.g. GLES 3.0).
pub(super) mod etc2_fast {
    /// EAC modifier tables (negative half; positive half is `-m - 1`), per the ETC2 spec.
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

    const EAC_MODS: [[i32; 8]; 16] = {
        let mut out = [[0i32; 8]; 16];
        let mut t = 0;
        while t < 16 {
            let n = EAC_TABLES[t];
            out[t] = [
                n[0],
                n[1],
                n[2],
                n[3],
                -n[0] - 1,
                -n[1] - 1,
                -n[2] - 1,
                -n[3] - 1,
            ];
            t += 1;
        }
        out
    };

    const EAC_MODS_MUL: [[[i16; 8]; 16]; 16] = {
        let mut out = [[[0i16; 8]; 16]; 16];
        let mut t = 0;
        while t < 16 {
            let mut mul = 0;
            while mul < 16 {
                let mut k = 0;
                while k < 8 {
                    out[t][mul][k] = (EAC_MODS[t][k] * mul as i32) as i16;
                    k += 1;
                }
                mul += 1;
            }
            t += 1;
        }
        out
    };

    /// ETC1 luminance modifier tables (+a, +b, -a, -b).
    const ETC1_MODIFIERS: [[i32; 4]; 8] = [
        [2, 8, -2, -8],
        [5, 17, -5, -17],
        [9, 29, -9, -29],
        [13, 42, -13, -42],
        [18, 60, -18, -60],
        [24, 80, -24, -80],
        [33, 106, -33, -106],
        [47, 183, -47, -183],
    ];

    /// ETC2 T-mode and H-mode distance table from the OpenGL ES 3.0 ETC2 specification.
    const ETC2_DISTANCES: [i32; 8] = [3, 6, 11, 16, 23, 32, 41, 64];

    const HALF_TEXEL_IDX: [[[usize; 8]; 2]; 2] = [
        [[0, 1, 4, 5, 8, 9, 12, 13], [2, 3, 6, 7, 10, 11, 14, 15]],
        [[0, 1, 2, 3, 4, 5, 6, 7], [8, 9, 10, 11, 12, 13, 14, 15]],
    ];

    const HALF_BIT_POS: [[[u32; 8]; 2]; 2] = [
        [[0, 4, 1, 5, 2, 6, 3, 7], [8, 12, 9, 13, 10, 14, 11, 15]],
        [[0, 4, 8, 12, 1, 5, 9, 13], [2, 6, 10, 14, 3, 7, 11, 15]],
    ];

    /// Squared-error threshold below which ETC1 (Individual/Differential) is already near-lossless
    /// (avg RGB RMSE <= 1.4/255 per channel), skipping Planar/T/H evaluation for speed.
    const ETC1_EARLY_EXIT_ERR: i64 = 96;
    /// Squared-error threshold below which ETC1 or Planar is already accurate (avg RGB RMSE <=
    /// 2.3/255 per channel), skipping 2-means T/H search on smooth blocks.
    const PLANAR_EARLY_EXIT_ERR: i64 = 256;
    /// Squared-error threshold below which EAC alpha search terminates early (MAE <= 0.25/255).
    const EAC_EARLY_EXIT_ERR: i64 = 16;
    /// Minimum block count (256x256) before spawning worker threads across block rows.
    const PARALLEL_BLOCK_THRESHOLD: usize = 4096;

    #[inline]
    fn expand4(v: u8) -> i32 {
        let v = i32::from(v & 0x0f);
        (v << 4) | v
    }

    #[inline]
    fn expand6(v: u8) -> i32 {
        let v = i32::from(v & 0x3f);
        (v << 2) | (v >> 4)
    }

    #[inline]
    fn expand7(v: u8) -> i32 {
        let v = i32::from(v & 0x7f);
        (v << 1) | (v >> 6)
    }

    #[inline]
    fn quant_u8(v: f32, max: i32) -> u8 {
        ((v * max as f32 / 255.0).round() as i32).clamp(0, max) as u8
    }

    #[inline]
    fn quant8_31(sum: usize) -> i32 {
        ((sum * 31 + 1020) / 2040) as i32
    }

    #[inline]
    fn quant8_15(sum: usize) -> i32 {
        ((sum * 15 + 1020) / 2040) as i32
    }

    /// Encodes one RGBA8 mip level into ETC2 RGB8 (`with_alpha == false`, 8 bytes/block) or
    /// ETC2 RGBA8 (`with_alpha == true`, 16 bytes/block). Edge blocks for non-multiple-of-4
    /// dimensions clamp coordinates to `(w - 1, h - 1)`.
    pub(crate) fn encode_level(rgba: &[u8], w: u32, h: u32, with_alpha: bool, out: &mut [u8]) {
        let w = w as usize;
        let h = h as usize;
        let bx = w.div_ceil(4);
        let by = h.div_ceil(4);
        let bpb = if with_alpha { 16usize } else { 8usize };
        let row_bytes = bx * bpb;
        debug_assert_eq!(out.len(), bx * by * bpb);

        let total_blocks = bx * by;
        let threads = if total_blocks >= PARALLEL_BLOCK_THRESHOLD && by >= 4 {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
                .clamp(1, 8)
                .min(by)
        } else {
            1
        };

        if threads <= 1 {
            encode_block_rows(rgba, w, h, bx, 0, by, with_alpha, out);
            return;
        }

        let rows_per_chunk = by.div_ceil(threads);
        std::thread::scope(|scope| {
            for (chunk_idx, chunk) in out.chunks_mut(rows_per_chunk * row_bytes).enumerate() {
                let start_by = chunk_idx * rows_per_chunk;
                let end_by = (start_by + rows_per_chunk).min(by);
                scope.spawn(move || {
                    encode_block_rows(rgba, w, h, bx, start_by, end_by, with_alpha, chunk);
                });
            }
        });
    }

    fn encode_block_rows(
        rgba: &[u8],
        w: usize,
        h: usize,
        bx: usize,
        start_by: usize,
        end_by: usize,
        with_alpha: bool,
        out: &mut [u8],
    ) {
        let bpb = if with_alpha { 16usize } else { 8usize };
        let mut cursor = 0usize;
        for by_i in start_by..end_by {
            let py = by_i * 4;
            let full_y = py + 4 <= h;
            for bx_i in 0..bx {
                let px = bx_i * 4;
                let block = if full_y && px + 4 <= w {
                    extract_full_block(rgba, w, px, py)
                } else {
                    extract_clamped_block(rgba, w, h, px, py)
                };
                if with_alpha {
                    let eac = encode_eac_alpha(&block);
                    let rgb = encode_etc2_rgb(&block);
                    out[cursor..cursor + 8].copy_from_slice(&eac);
                    out[cursor + 8..cursor + 16].copy_from_slice(&rgb);
                } else {
                    let rgb = encode_etc2_rgb(&block);
                    out[cursor..cursor + 8].copy_from_slice(&rgb);
                }
                cursor += bpb;
            }
        }
    }

    #[inline]
    fn extract_full_block(rgba: &[u8], w: usize, px: usize, py: usize) -> [[u8; 4]; 16] {
        let mut block = [[0u8; 4]; 16];
        for y in 0..4 {
            let row = ((py + y) * w + px) * 4;
            let src = &rgba[row..row + 16];
            for x in 0..4 {
                let o = x * 4;
                block[y * 4 + x] = [src[o], src[o + 1], src[o + 2], src[o + 3]];
            }
        }
        block
    }

    #[inline]
    fn extract_clamped_block(
        rgba: &[u8],
        w: usize,
        h: usize,
        px: usize,
        py: usize,
    ) -> [[u8; 4]; 16] {
        let mut block = [[0u8; 4]; 16];
        let max_x = w - 1;
        let max_y = h - 1;
        for y in 0..4 {
            let sy = (py + y).min(max_y);
            let row = sy * w;
            for x in 0..4 {
                let sx = (px + x).min(max_x);
                let o = (row + sx) * 4;
                block[y * 4 + x] = [rgba[o], rgba[o + 1], rgba[o + 2], rgba[o + 3]];
            }
        }
        block
    }

    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    #[inline(always)]
    unsafe fn eac_palette_error_neon(
        a: core::arch::aarch64::uint8x16_t,
        base: i16,
        mods_mul: core::arch::aarch64::int16x8_t,
    ) -> i64 {
        use core::arch::aarch64::*;
        // SAFETY: Caller guarantees aarch64 NEON; `vqmovun_s16` saturates `< 0` to `0` and
        // `> 255` to `255`, matching `(base + mod * mul).clamp(0, 255) as u8` exactly.
        unsafe {
            let sum16 = vaddq_s16(vdupq_n_s16(base), mods_mul);
            let pal = vqmovun_s16(sum16);
            let mut best = vabdq_u8(a, vdupq_lane_u8::<0>(pal));
            best = vminq_u8(best, vabdq_u8(a, vdupq_lane_u8::<1>(pal)));
            best = vminq_u8(best, vabdq_u8(a, vdupq_lane_u8::<2>(pal)));
            best = vminq_u8(best, vabdq_u8(a, vdupq_lane_u8::<3>(pal)));
            best = vminq_u8(best, vabdq_u8(a, vdupq_lane_u8::<4>(pal)));
            best = vminq_u8(best, vabdq_u8(a, vdupq_lane_u8::<5>(pal)));
            best = vminq_u8(best, vabdq_u8(a, vdupq_lane_u8::<6>(pal)));
            best = vminq_u8(best, vabdq_u8(a, vdupq_lane_u8::<7>(pal)));
            let sq_lo = vmull_u8(vget_low_u8(best), vget_low_u8(best));
            let sq_hi = vmull_high_u8(best, best);
            let sum32 = vaddq_u32(vpaddlq_u16(sq_lo), vpaddlq_u16(sq_hi));
            i64::from(vaddvq_u32(sum32))
        }
    }

    #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
    #[inline]
    fn eac_palette_error_scalar(alpha: &[u8; 16], base: i32, mods_mul: &[i16; 8]) -> i64 {
        let pal = mods_mul.map(|mm| (base + i32::from(mm)).clamp(0, 255) as u8);
        let mut min_d = [255u8; 16];
        for p in pal {
            for i in 0..16 {
                let d = alpha[i].abs_diff(p);
                if d < min_d[i] {
                    min_d[i] = d;
                }
            }
        }
        let mut sum = 0u32;
        for d in min_d {
            let d = u32::from(d);
            sum += d * d;
        }
        i64::from(sum)
    }

    /// Encodes the 16 alpha bytes of a 4x4 block into an 8-byte EAC block.
    /// Constant blocks encode bit-exact in O(1) using `mul = 1, table = 13, index = 4` (mod `0`).
    pub(crate) fn encode_eac_alpha(block: &[[u8; 4]; 16]) -> [u8; 8] {
        let mut alpha = [0u8; 16];
        let mut lo = block[0][3];
        let mut hi = lo;
        for i in 0..16 {
            let a = block[i][3];
            alpha[i] = a;
            if a < lo {
                lo = a;
            }
            if a > hi {
                hi = a;
            }
        }
        if lo == hi {
            // EAC_MODS[13][4] == 0 with mul = 1: exact `lo` for all 16 texels (`0b100` repeated).
            return [lo, 0x1D, 0x92, 0x49, 0x24, 0x92, 0x49, 0x24];
        }

        let (lo_i, hi_i) = (i32::from(lo), i32::from(hi));
        let mut best = (i64::MAX, 0usize, 1i32, lo_i);
        #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
        // SAFETY: `target_feature = "neon"` is enabled and `alpha` is 16 bytes.
        let alpha_vec = unsafe { core::arch::aarch64::vld1q_u8(alpha.as_ptr()) };

        'search: for (table, mods) in EAC_MODS.iter().enumerate() {
            let (low, high) = (mods[3], mods[7]);
            let span = high - low;
            let fit = ((hi_i - lo_i + span - 1) / span).clamp(1, 15);
            for mul in (fit - 1).max(1)..=(fit + 1).min(15) {
                let centre = ((lo_i - low * mul) + (hi_i - high * mul)) / 2;
                let mods_mul = &EAC_MODS_MUL[table][mul as usize];
                #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
                // SAFETY: `target_feature = "neon"` is enabled and `mods_mul` is 8 `i16`s.
                let mods_mul_vec = unsafe { core::arch::aarch64::vld1q_s16(mods_mul.as_ptr()) };
                let mut prev_base = -1;
                for raw_base in centre - 1..=centre + 1 {
                    let base = raw_base.clamp(0, 255);
                    if base == prev_base {
                        continue;
                    }
                    prev_base = base;
                    let pal_min = (base + low * mul).clamp(0, 255);
                    let pal_max = (base + high * mul).clamp(0, 255);
                    let d_lo = (pal_min - lo_i).max(0);
                    let d_hi = (hi_i - pal_max).max(0);
                    let lb = i64::from(d_lo * d_lo + d_hi * d_hi);
                    if lb >= best.0 {
                        continue;
                    }
                    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
                    // SAFETY: `target_feature = "neon"` is enabled.
                    let e = unsafe { eac_palette_error_neon(alpha_vec, base as i16, mods_mul_vec) };
                    #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
                    let e = eac_palette_error_scalar(&alpha, base, mods_mul);
                    if e < best.0 {
                        best = (e, table, mul, base);
                        if e <= EAC_EARLY_EXIT_ERR {
                            break 'search;
                        }
                    }
                }
            }
        }

        let (_, table, mul, base) = best;
        let mods_mul = &EAC_MODS_MUL[table][mul as usize];
        let pal = mods_mul.map(|mm| (base + i32::from(mm)).clamp(0, 255) as u8);
        let mut bits = 0u64;
        for x in 0..4 {
            for y in 0..4 {
                let a = alpha[y * 4 + x];
                let mut best_err = u16::MAX;
                let mut index = 0u64;
                for (i, &p) in pal.iter().enumerate() {
                    let d = u16::from(a.abs_diff(p));
                    if d < best_err {
                        best_err = d;
                        index = i as u64;
                    }
                }
                bits = (bits << 3) | index;
            }
        }
        let mut out = [0u8; 8];
        out[0] = base as u8;
        out[1] = ((mul as u8) << 4) | table as u8;
        out[2..].copy_from_slice(&bits.to_be_bytes()[2..]);
        out
    }

    #[inline]
    fn is_solid_rgb(block: &[[u8; 4]; 16]) -> bool {
        let [r, g, b, _] = block[0];
        block[1..]
            .iter()
            .all(|p| p[0] == r && p[1] == g && p[2] == b)
    }

    fn fit_half_bounded(
        block: &[[u8; 4]; 16],
        flip: bool,
        second: bool,
        base: [i32; 3],
        bound: i64,
    ) -> (i64, u32, [u32; 8]) {
        let idxs = HALF_TEXEL_IDX[usize::from(flip)][usize::from(second)];
        let mut tr = [0i32; 8];
        let mut tg = [0i32; 8];
        let mut tb = [0i32; 8];
        let mut sum_d = [0i32; 8];
        let mut base_err_sum = 0i64;
        for i in 0..8 {
            let t = block[idxs[i]];
            let r = i32::from(t[0]);
            let g = i32::from(t[1]);
            let b = i32::from(t[2]);
            tr[i] = r;
            tg[i] = g;
            tb[i] = b;
            let dr = r - base[0];
            let dg = g - base[1];
            let db = b - base[2];
            sum_d[i] = dr + dg + db;
            base_err_sum += i64::from(dr * dr + dg * dg + db * db);
        }
        let min_base = base[0].min(base[1]).min(base[2]);
        let max_base = base[0].max(base[1]).max(base[2]);

        let mut best_err = bound;
        let mut best_table = 0usize;
        let mut found = false;

        for (table, mods) in ETC1_MODIFIERS.iter().enumerate() {
            let a = mods[0];
            let b = mods[1];
            if min_base >= b && max_base <= 255 - b {
                let thresh = 3 * (a + b);
                let ca = 3 * a * a;
                let cb = 3 * b * b;
                let a2 = 2 * a;
                let b2 = 2 * b;
                let mut delta = 0i32;
                for i in 0..8 {
                    let abs_s = sum_d[i].abs();
                    delta += if 2 * abs_s > thresh {
                        cb - b2 * abs_s
                    } else {
                        ca - a2 * abs_s
                    };
                }
                let sum = base_err_sum + i64::from(delta);
                if sum < best_err {
                    best_err = sum;
                    best_table = table;
                    found = true;
                }
            } else {
                let pal = mods.map(|m| {
                    [
                        (base[0] + m).clamp(0, 255),
                        (base[1] + m).clamp(0, 255),
                        (base[2] + m).clamp(0, 255),
                    ]
                });
                let mut sum = 0i64;
                for i in 0..8 {
                    let (r, g, b) = (tr[i], tg[i], tb[i]);
                    let mut e = i32::MAX;
                    for p in &pal {
                        let d0 = p[0] - r;
                        let d1 = p[1] - g;
                        let d2 = p[2] - b;
                        let err = d0 * d0 + d1 * d1 + d2 * d2;
                        if err < e {
                            e = err;
                        }
                    }
                    sum += i64::from(e);
                    if sum >= best_err {
                        break;
                    }
                }
                if sum < best_err {
                    best_err = sum;
                    best_table = table;
                    found = true;
                }
            }
        }

        if !found {
            return (bound, 0, [0; 8]);
        }

        let mods = ETC1_MODIFIERS[best_table];
        let mut indices = [0u32; 8];
        let a = mods[0];
        let b = mods[1];
        if min_base >= b && max_base <= 255 - b {
            let thresh = 3 * (a + b);
            for i in 0..8 {
                let s = sum_d[i];
                indices[i] = if s >= 0 {
                    if 2 * s > thresh { 1 } else { 0 }
                } else if -2 * s > thresh {
                    3
                } else {
                    2
                };
            }
        } else {
            let pal = mods.map(|m| {
                [
                    (base[0] + m).clamp(0, 255),
                    (base[1] + m).clamp(0, 255),
                    (base[2] + m).clamp(0, 255),
                ]
            });
            for i in 0..8 {
                let (r, g, b) = (tr[i], tg[i], tb[i]);
                let (mut e, mut pick) = (i32::MAX, 0u32);
                for (k, p) in pal.iter().enumerate() {
                    let d0 = p[0] - r;
                    let d1 = p[1] - g;
                    let d2 = p[2] - b;
                    let err = d0 * d0 + d1 * d1 + d2 * d2;
                    if err < e {
                        (e, pick) = (err, k as u32);
                    }
                }
                indices[i] = pick;
            }
        }
        (best_err, best_table as u32, indices)
    }

    fn encode_etc1_solid(rgb: [u8; 3]) -> (i64, [u8; 8]) {
        let c = [
            quant8_31(usize::from(rgb[0]) * 8),
            quant8_31(usize::from(rgb[1]) * 8),
            quant8_31(usize::from(rgb[2]) * 8),
        ];
        let base = c.map(|v| (v << 3) | (v >> 2));
        let (r, g, b) = (i32::from(rgb[0]), i32::from(rgb[1]), i32::from(rgb[2]));
        let mut best_e = i32::MAX;
        let mut best_table = 0u32;
        let mut best_idx = 0u32;
        for (table, mods) in ETC1_MODIFIERS.iter().enumerate() {
            for (k, &m) in mods.iter().enumerate() {
                let d0 = (base[0] + m).clamp(0, 255) - r;
                let d1 = (base[1] + m).clamp(0, 255) - g;
                let d2 = (base[2] + m).clamp(0, 255) - b;
                let err = d0 * d0 + d1 * d1 + d2 * d2;
                if err < best_e {
                    best_e = err;
                    best_table = table as u32;
                    best_idx = k as u32;
                }
            }
        }
        let mut word = 1u64 << 33; // diff = 1, flip = 0
        for ch in 0..3 {
            word |= (c[ch] as u64) << (59 - 8 * ch);
        }
        word |= u64::from(best_table) << 37 | u64::from(best_table) << 34;
        if (best_idx >> 1) != 0 {
            word |= 0xffffu64 << 16;
        }
        if (best_idx & 1) != 0 {
            word |= 0xffffu64;
        }
        (i64::from(best_e) * 16, word.to_be_bytes())
    }

    fn encode_etc1_with_error(block: &[[u8; 4]; 16]) -> (i64, [u8; 8]) {
        let quad_sum = |idxs: [usize; 4]| -> [usize; 3] {
            let mut s = [0usize; 3];
            for i in idxs {
                let t = block[i];
                s[0] += usize::from(t[0]);
                s[1] += usize::from(t[1]);
                s[2] += usize::from(t[2]);
            }
            s
        };
        let q00 = quad_sum([0, 1, 4, 5]);
        let q10 = quad_sum([2, 3, 6, 7]);
        let q01 = quad_sum([8, 9, 12, 13]);
        let q11 = quad_sum([10, 11, 14, 15]);

        let mut best = (i64::MAX, 0u64);
        for flip in [false, true] {
            let (s1, s2) = if flip {
                (
                    [q00[0] + q10[0], q00[1] + q10[1], q00[2] + q10[2]],
                    [q01[0] + q11[0], q01[1] + q11[1], q01[2] + q11[2]],
                )
            } else {
                (
                    [q00[0] + q01[0], q00[1] + q01[1], q00[2] + q01[2]],
                    [q10[0] + q11[0], q10[1] + q11[1], q10[2] + q11[2]],
                )
            };
            let c1 = [quant8_31(s1[0]), quant8_31(s1[1]), quant8_31(s1[2])];
            let c2 = [quant8_31(s2[0]), quant8_31(s2[1]), quant8_31(s2[2])];
            let diff = [c2[0] - c1[0], c2[1] - c1[1], c2[2] - c1[2]];
            let mut word = 0u64;
            let (b1, b2) = if (-4..=3).contains(&diff[0])
                && (-4..=3).contains(&diff[1])
                && (-4..=3).contains(&diff[2])
            {
                word |= 1 << 33;
                for c in 0..3 {
                    word |= (c1[c] as u64) << (59 - 8 * c);
                    word |= ((diff[c] & 7) as u64) << (56 - 8 * c);
                }
                let e = |v: i32| (v << 3) | (v >> 2);
                (c1.map(e), c2.map(e))
            } else {
                let c1 = [quant8_15(s1[0]), quant8_15(s1[1]), quant8_15(s1[2])];
                let c2 = [quant8_15(s2[0]), quant8_15(s2[1]), quant8_15(s2[2])];
                for c in 0..3 {
                    word |= (c1[c] as u64) << (60 - 8 * c);
                    word |= (c2[c] as u64) << (56 - 8 * c);
                }
                let e = |v: i32| (v << 4) | v;
                (c1.map(e), c2.map(e))
            };
            let (e1, t1, i1) = fit_half_bounded(block, flip, false, b1, best.0);
            if e1 >= best.0 {
                continue;
            }
            let (e2, t2, i2) = fit_half_bounded(block, flip, true, b2, best.0 - e1);
            if e1 + e2 >= best.0 {
                continue;
            }
            word |= u64::from(t1) << 37 | u64::from(t2) << 34 | u64::from(flip) << 32;
            let bits0 = HALF_BIT_POS[usize::from(flip)][0];
            let bits1 = HALF_BIT_POS[usize::from(flip)][1];
            for k in 0..8 {
                let idx0 = i1[k];
                let bit0 = bits0[k];
                word |= u64::from(idx0 >> 1) << (16 + bit0);
                word |= u64::from(idx0 & 1) << bit0;
                let idx1 = i2[k];
                let bit1 = bits1[k];
                word |= u64::from(idx1 >> 1) << (16 + bit1);
                word |= u64::from(idx1 & 1) << bit1;
            }
            best = (e1 + e2, word);
            if best.0 == 0 {
                break;
            }
        }
        (best.0, best.1.to_be_bytes())
    }

    #[inline]
    fn pack_etc2_planar(o_q: [u8; 3], h_q: [u8; 3], v_q: [u8; 3]) -> [u8; 8] {
        let (ro, go, bo) = (o_q[0], o_q[1], o_q[2]);
        let (rh, gh, bh) = (h_q[0], h_q[1], h_q[2]);
        let (rv, gv, bv) = (v_q[0], v_q[1], v_q[2]);

        let d0_lo = ((ro & 0x3f) << 1) | ((go >> 6) & 1);
        let d0 = if (d0_lo & 4) != 0 { 0x80u8 } else { 0x00u8 } | d0_lo;

        let d1_lo = ((go & 0x3f) << 1) | ((bo >> 5) & 1);
        let d1 = if (d1_lo & 4) != 0 { 0x80u8 } else { 0x00u8 } | d1_lo;

        let bo_hi = (bo >> 3) & 3;
        let bo_mid = (bo >> 1) & 3;
        let d2 = if bo_hi + bo_mid < 4 {
            (bo_hi << 3) | 4 | bo_mid
        } else {
            0xe0 | (bo_hi << 3) | bo_mid
        };

        let d3 = ((bo & 1) << 7) | ((rh & 0x3e) << 1) | 2 | (rh & 1);
        let d4 = ((gh & 0x7f) << 1) | ((bh >> 5) & 1);
        let d5 = ((bh & 0x1f) << 3) | ((rv >> 3) & 7);
        let d6 = ((rv & 7) << 5) | ((gv >> 2) & 0x1f);
        let d7 = ((gv & 3) << 6) | (bv & 0x3f);

        [d0, d1, d2, d3, d4, d5, d6, d7]
    }

    fn fit_etc2_planar_bounded(block: &[[u8; 4]; 16], bound: i64) -> Option<(i64, [u8; 8])> {
        let mut row_sum = [[0i32; 3]; 4];
        let mut col_sum = [[0i32; 3]; 4];
        for y in 0..4 {
            for x in 0..4 {
                let t = block[y * 4 + x];
                for c in 0..3 {
                    let v = i32::from(t[c]);
                    row_sum[y][c] += v;
                    col_sum[x][c] += v;
                }
            }
        }
        let mut o_q = [0u8; 3];
        let mut h_q = [0u8; 3];
        let mut v_q = [0u8; 3];
        let max_bits = [63, 127, 63];
        for c in 0..3 {
            let mean = (row_sum[0][c] + row_sum[1][c] + row_sum[2][c] + row_sum[3][c]) as f32;
            let sx = (-3 * col_sum[0][c] - col_sum[1][c] + col_sum[2][c] + 3 * col_sum[3][c])
                as f32
                * 0.5;
            let sy = (-3 * row_sum[0][c] - row_sum[1][c] + row_sum[2][c] + 3 * row_sum[3][c])
                as f32
                * 0.5;
            let m = mean / 16.0;
            let gx = sx / 20.0;
            let gy = sy / 20.0;
            let o = m - 1.5 * gx - 1.5 * gy;
            let h = o + 4.0 * gx;
            let v = o + 4.0 * gy;
            o_q[c] = quant_u8(o, max_bits[c]);
            h_q[c] = quant_u8(h, max_bits[c]);
            v_q[c] = quant_u8(v, max_bits[c]);
        }

        let o_exp = [expand6(o_q[0]), expand7(o_q[1]), expand6(o_q[2])];
        let dh = [
            expand6(h_q[0]) - o_exp[0],
            expand7(h_q[1]) - o_exp[1],
            expand6(h_q[2]) - o_exp[2],
        ];
        let dv = [
            expand6(v_q[0]) - o_exp[0],
            expand7(v_q[1]) - o_exp[1],
            expand6(v_q[2]) - o_exp[2],
        ];

        let mut err = 0i64;
        let mut row_base = [4 * o_exp[0] + 2, 4 * o_exp[1] + 2, 4 * o_exp[2] + 2];
        for y in 0..4 {
            let mut cur = row_base;
            for x in 0..4 {
                let t = block[y * 4 + x];
                let d0 = (cur[0] >> 2).clamp(0, 255) - i32::from(t[0]);
                let d1 = (cur[1] >> 2).clamp(0, 255) - i32::from(t[1]);
                let d2 = (cur[2] >> 2).clamp(0, 255) - i32::from(t[2]);
                err += i64::from(d0 * d0 + d1 * d1 + d2 * d2);
                cur[0] += dh[0];
                cur[1] += dh[1];
                cur[2] += dh[2];
            }
            if err >= bound {
                return None;
            }
            row_base[0] += dv[0];
            row_base[1] += dv[1];
            row_base[2] += dv[2];
        }
        Some((err, pack_etc2_planar(o_q, h_q, v_q)))
    }

    fn pack_etc2_indices(indices: &[u32; 16]) -> [u8; 4] {
        let mut msb = 0u16;
        let mut lsb = 0u16;
        for y in 0..4 {
            for x in 0..4 {
                let idx = indices[y * 4 + x];
                let bit = x * 4 + y;
                msb |= (((idx >> 1) & 1) as u16) << bit;
                lsb |= ((idx & 1) as u16) << bit;
            }
        }
        let m = msb.to_be_bytes();
        let l = lsb.to_be_bytes();
        [m[0], m[1], l[0], l[1]]
    }

    fn fit_palette4(block: &[[u8; 4]; 16], pal: &[[i32; 3]; 4]) -> [u32; 16] {
        let mut indices = [0u32; 16];
        for (i, t) in block.iter().enumerate() {
            let (r, g, b) = (i32::from(t[0]), i32::from(t[1]), i32::from(t[2]));
            let (mut best_e, mut pick) = (i32::MAX, 0u32);
            for (k, p) in pal.iter().enumerate() {
                let d0 = p[0] - r;
                let d1 = p[1] - g;
                let d2 = p[2] - b;
                let err = d0 * d0 + d1 * d1 + d2 * d2;
                if err < best_e {
                    best_e = err;
                    pick = k as u32;
                }
            }
            indices[i] = pick;
        }
        indices
    }

    fn cluster_two_colors_4bit(block: &[[u8; 4]; 16]) -> ([u8; 3], [u8; 3]) {
        let mut min_c = [255u8; 3];
        let mut max_c = [0u8; 3];
        let mut tf = [[0.0f32; 3]; 16];
        for (i, t) in block.iter().enumerate() {
            for c in 0..3 {
                let v = t[c];
                if v < min_c[c] {
                    min_c[c] = v;
                }
                if v > max_c[c] {
                    max_c[c] = v;
                }
                tf[i][c] = f32::from(v);
            }
        }
        let span = [
            max_c[0] - min_c[0],
            max_c[1] - min_c[1],
            max_c[2] - min_c[2],
        ];
        let axis = if span[0] >= span[1] && span[0] >= span[2] {
            0
        } else if span[1] >= span[2] {
            1
        } else {
            2
        };
        let mid = ((u16::from(min_c[axis]) + u16::from(max_c[axis])) / 2) as u8;
        let mut c0 = [0.0f32; 3];
        let mut c1 = [0.0f32; 3];
        let mut n0 = 0u32;
        let mut n1 = 0u32;
        for (i, t) in block.iter().enumerate() {
            if t[axis] <= mid {
                c0[0] += tf[i][0];
                c0[1] += tf[i][1];
                c0[2] += tf[i][2];
                n0 += 1;
            } else {
                c1[0] += tf[i][0];
                c1[1] += tf[i][1];
                c1[2] += tf[i][2];
                n1 += 1;
            }
        }
        if n0 > 0 {
            let inv = n0 as f32;
            c0[0] /= inv;
            c0[1] /= inv;
            c0[2] /= inv;
        }
        if n1 > 0 {
            let inv = n1 as f32;
            c1[0] /= inv;
            c1[1] /= inv;
            c1[2] /= inv;
        } else {
            c1 = c0;
        }

        for _ in 0..2 {
            let mut s0 = [0.0f32; 3];
            let mut s1 = [0.0f32; 3];
            let mut k0 = 0u32;
            let mut k1 = 0u32;
            for p in &tf {
                let d0 = (p[0] - c0[0]).powi(2) + (p[1] - c0[1]).powi(2) + (p[2] - c0[2]).powi(2);
                let d1 = (p[0] - c1[0]).powi(2) + (p[1] - c1[1]).powi(2) + (p[2] - c1[2]).powi(2);
                if d0 <= d1 {
                    s0[0] += p[0];
                    s0[1] += p[1];
                    s0[2] += p[2];
                    k0 += 1;
                } else {
                    s1[0] += p[0];
                    s1[1] += p[1];
                    s1[2] += p[2];
                    k1 += 1;
                }
            }
            if k0 > 0 && k1 > 0 {
                let ik0 = k0 as f32;
                let ik1 = k1 as f32;
                for c in 0..3 {
                    c0[c] = s0[c] / ik0;
                    c1[c] = s1[c] / ik1;
                }
            } else {
                break;
            }
        }
        (
            [
                quant_u8(c0[0], 15),
                quant_u8(c0[1], 15),
                quant_u8(c0[2], 15),
            ],
            [
                quant_u8(c1[0], 15),
                quant_u8(c1[1], 15),
                quant_u8(c1[2], 15),
            ],
        )
    }

    fn pack_etc2_t(c0: [u8; 3], c1: [u8; 3], dist_idx: usize, indices: &[u32; 16]) -> [u8; 8] {
        let r0_hi = (c0[0] >> 2) & 3;
        let r0_lo = c0[0] & 3;
        let d0 = if r0_hi + r0_lo < 4 {
            (r0_hi << 3) | 4 | r0_lo
        } else {
            0xe0 | (r0_hi << 3) | r0_lo
        };
        let d1 = ((c0[1] & 0x0f) << 4) | (c0[2] & 0x0f);
        let d2 = ((c1[0] & 0x0f) << 4) | (c1[1] & 0x0f);
        let d3 = ((c1[2] & 0x0f) << 4) | (((dist_idx as u8) & 6) << 1) | 2 | ((dist_idx as u8) & 1);
        let idx = pack_etc2_indices(indices);
        [d0, d1, d2, d3, idx[0], idx[1], idx[2], idx[3]]
    }

    fn pack_etc2_h(c0: [u8; 3], c1: [u8; 3], dist_idx: usize, indices: &[u32; 16]) -> [u8; 8] {
        let d0_lo = ((c0[0] & 0x0f) << 3) | ((c0[1] >> 1) & 7);
        let d0 = if (d0_lo & 4) != 0 { 0x80u8 } else { 0x00u8 } | d0_lo;
        let g_lo = ((c0[1] & 1) << 1) | ((c0[2] >> 3) & 1);
        let b_mid = (c0[2] >> 1) & 3;
        let d1 = if g_lo + b_mid < 4 {
            (g_lo << 3) | 4 | b_mid
        } else {
            0xe0 | (g_lo << 3) | b_mid
        };
        let d2 = ((c0[2] & 1) << 7) | ((c1[0] & 0x0f) << 3) | ((c1[1] >> 1) & 7);
        let d3 = ((c1[1] & 1) << 7)
            | ((c1[2] & 0x0f) << 3)
            | ((dist_idx as u8) & 4)
            | 2
            | (((dist_idx as u8) >> 1) & 1);
        let idx = pack_etc2_indices(indices);
        [d0, d1, d2, d3, idx[0], idx[1], idx[2], idx[3]]
    }

    fn fit_etc2_t_and_h(
        block: &[[u8; 4]; 16],
        ca: [u8; 3],
        cb: [u8; 3],
        mut bound: i64,
    ) -> Option<[u8; 8]> {
        let pa = [expand4(ca[0]), expand4(ca[1]), expand4(ca[2])];
        let pb = [expand4(cb[0]), expand4(cb[1]), expand4(cb[2])];

        let mut tr = [0i32; 16];
        let mut tg = [0i32; 16];
        let mut tb = [0i32; 16];
        let mut ea = [0i32; 16];
        let mut eb = [0i32; 16];
        let mut sa = [0i32; 16];
        let mut sb = [0i32; 16];
        let mut base_min = [0i32; 16];
        for i in 0..16 {
            let t = block[i];
            let (r, g, b) = (i32::from(t[0]), i32::from(t[1]), i32::from(t[2]));
            tr[i] = r;
            tg[i] = g;
            tb[i] = b;
            let dra = r - pa[0];
            let dga = g - pa[1];
            let dba = b - pa[2];
            ea[i] = dra * dra + dga * dga + dba * dba;
            sa[i] = (dra + dga + dba).abs();
            let drb = r - pb[0];
            let dgb = g - pb[1];
            let dbb = b - pb[2];
            eb[i] = drb * drb + dgb * dgb + dbb * dbb;
            sb[i] = (drb + dgb + dbb).abs();
            base_min[i] = ea[i].min(eb[i]);
        }

        let pa_min = pa[0].min(pa[1]).min(pa[2]);
        let pa_max = pa[0].max(pa[1]).max(pa[2]);
        let pb_min = pb[0].min(pb[1]).min(pb[2]);
        let pb_max = pb[0].max(pb[1]).max(pb[2]);

        let mut best_t: Option<([u8; 3], [u8; 3], usize)> = None;
        let same = ca == cb;
        let orderings: &[([u8; 3], [u8; 3], [i32; 3], i32, i32, &[i32; 16], &[i32; 16])] = if same {
            &[(ca, cb, pb, pb_min, pb_max, &eb, &sb)]
        } else {
            &[
                (ca, cb, pb, pb_min, pb_max, &eb, &sb),
                (cb, ca, pa, pa_min, pa_max, &ea, &sa),
            ]
        };
        for &(c0, c1, p1, p1_min, p1_max, e1, s1) in orderings {
            for (dist_idx, &d) in ETC2_DISTANCES.iter().enumerate() {
                let err: i64 = if p1_min >= d && p1_max <= 255 - d {
                    let c3 = 3 * d * d;
                    let d2 = 2 * d;
                    let mut sum = 0i32;
                    for i in 0..16 {
                        sum += base_min[i].min(e1[i] + c3 - d2 * s1[i]);
                    }
                    i64::from(sum)
                } else {
                    let pp = [
                        (p1[0] + d).clamp(0, 255),
                        (p1[1] + d).clamp(0, 255),
                        (p1[2] + d).clamp(0, 255),
                    ];
                    let pm = [
                        (p1[0] - d).clamp(0, 255),
                        (p1[1] - d).clamp(0, 255),
                        (p1[2] - d).clamp(0, 255),
                    ];
                    let mut sum = 0i32;
                    for i in 0..16 {
                        let (r, g, b) = (tr[i], tg[i], tb[i]);
                        let ep = (pp[0] - r).pow(2) + (pp[1] - g).pow(2) + (pp[2] - b).pow(2);
                        let em = (pm[0] - r).pow(2) + (pm[1] - g).pow(2) + (pm[2] - b).pow(2);
                        sum += base_min[i].min(ep).min(em);
                    }
                    i64::from(sum)
                };
                if err < bound {
                    bound = err;
                    best_t = Some((c0, c1, dist_idx));
                }
            }
        }

        let (hi, lo) = if ca >= cb { (ca, cb) } else { (cb, ca) };
        let both_min = pa_min.min(pb_min);
        let both_max = pa_max.max(pb_max);
        let mut best_h: Option<([u8; 3], [u8; 3], usize)> = None;
        if bound > 0 {
            for (dist_idx, &d) in ETC2_DISTANCES.iter().enumerate() {
                let need_ge = (dist_idx & 1) == 1;
                if same && !need_ge {
                    continue;
                }
                let err: i64 = if both_min >= d && both_max <= 255 - d {
                    let d2 = 2 * d;
                    let mut sum = 16 * 3 * d * d;
                    for i in 0..16 {
                        sum += (ea[i] - d2 * sa[i]).min(eb[i] - d2 * sb[i]);
                    }
                    i64::from(sum)
                } else {
                    let pap = [
                        (pa[0] + d).clamp(0, 255),
                        (pa[1] + d).clamp(0, 255),
                        (pa[2] + d).clamp(0, 255),
                    ];
                    let pam = [
                        (pa[0] - d).clamp(0, 255),
                        (pa[1] - d).clamp(0, 255),
                        (pa[2] - d).clamp(0, 255),
                    ];
                    let pbp = [
                        (pb[0] + d).clamp(0, 255),
                        (pb[1] + d).clamp(0, 255),
                        (pb[2] + d).clamp(0, 255),
                    ];
                    let pbm = [
                        (pb[0] - d).clamp(0, 255),
                        (pb[1] - d).clamp(0, 255),
                        (pb[2] - d).clamp(0, 255),
                    ];
                    let mut sum = 0i32;
                    for i in 0..16 {
                        let (r, g, b) = (tr[i], tg[i], tb[i]);
                        let e0 = (pap[0] - r).pow(2) + (pap[1] - g).pow(2) + (pap[2] - b).pow(2);
                        let e1 = (pam[0] - r).pow(2) + (pam[1] - g).pow(2) + (pam[2] - b).pow(2);
                        let e2 = (pbp[0] - r).pow(2) + (pbp[1] - g).pow(2) + (pbp[2] - b).pow(2);
                        let e3 = (pbm[0] - r).pow(2) + (pbm[1] - g).pow(2) + (pbm[2] - b).pow(2);
                        sum += e0.min(e1).min(e2.min(e3));
                    }
                    i64::from(sum)
                };
                if err < bound {
                    bound = err;
                    let (c0, c1) = if need_ge { (hi, lo) } else { (lo, hi) };
                    best_h = Some((c0, c1, dist_idx));
                }
            }
        }

        if let Some((c0, c1, dist_idx)) = best_h {
            let p0 = [expand4(c0[0]), expand4(c0[1]), expand4(c0[2])];
            let p1 = [expand4(c1[0]), expand4(c1[1]), expand4(c1[2])];
            let d = ETC2_DISTANCES[dist_idx];
            let pal = [
                [
                    (p0[0] + d).clamp(0, 255),
                    (p0[1] + d).clamp(0, 255),
                    (p0[2] + d).clamp(0, 255),
                ],
                [
                    (p0[0] - d).clamp(0, 255),
                    (p0[1] - d).clamp(0, 255),
                    (p0[2] - d).clamp(0, 255),
                ],
                [
                    (p1[0] + d).clamp(0, 255),
                    (p1[1] + d).clamp(0, 255),
                    (p1[2] + d).clamp(0, 255),
                ],
                [
                    (p1[0] - d).clamp(0, 255),
                    (p1[1] - d).clamp(0, 255),
                    (p1[2] - d).clamp(0, 255),
                ],
            ];
            let indices = fit_palette4(block, &pal);
            return Some(pack_etc2_h(c0, c1, dist_idx, &indices));
        }

        if let Some((c0, c1, dist_idx)) = best_t {
            let p0 = [expand4(c0[0]), expand4(c0[1]), expand4(c0[2])];
            let p1 = [expand4(c1[0]), expand4(c1[1]), expand4(c1[2])];
            let d = ETC2_DISTANCES[dist_idx];
            let pal = [
                p0,
                [
                    (p1[0] + d).clamp(0, 255),
                    (p1[1] + d).clamp(0, 255),
                    (p1[2] + d).clamp(0, 255),
                ],
                p1,
                [
                    (p1[0] - d).clamp(0, 255),
                    (p1[1] - d).clamp(0, 255),
                    (p1[2] - d).clamp(0, 255),
                ],
            ];
            let indices = fit_palette4(block, &pal);
            return Some(pack_etc2_t(c0, c1, dist_idx, &indices));
        }

        None
    }

    /// Encodes a 4x4 RGBA block's RGB channels into an 8-byte ETC2 RGB8 block.
    pub(crate) fn encode_etc2_rgb(block: &[[u8; 4]; 16]) -> [u8; 8] {
        if is_solid_rgb(block) {
            let rgb = [block[0][0], block[0][1], block[0][2]];
            let (etc1_err, etc1_bytes) = encode_etc1_solid(rgb);
            if etc1_err == 0 {
                return etc1_bytes;
            }
            let o_q = [
                quant_u8(f32::from(rgb[0]), 63),
                quant_u8(f32::from(rgb[1]), 127),
                quant_u8(f32::from(rgb[2]), 63),
            ];
            let o_exp = [expand6(o_q[0]), expand7(o_q[1]), expand6(o_q[2])];
            let planar_err = i64::from(
                (o_exp[0] - i32::from(rgb[0])).pow(2)
                    + (o_exp[1] - i32::from(rgb[1])).pow(2)
                    + (o_exp[2] - i32::from(rgb[2])).pow(2),
            ) * 16;
            return if planar_err < etc1_err {
                pack_etc2_planar(o_q, o_q, o_q)
            } else {
                etc1_bytes
            };
        }

        let (mut best_err, mut best_bytes) = encode_etc1_with_error(block);
        if best_err <= ETC1_EARLY_EXIT_ERR {
            return best_bytes;
        }
        if let Some((planar_err, planar_bytes)) = fit_etc2_planar_bounded(block, best_err) {
            best_err = planar_err;
            best_bytes = planar_bytes;
        }
        if best_err <= PLANAR_EARLY_EXIT_ERR {
            return best_bytes;
        }
        let (ca, cb) = cluster_two_colors_4bit(block);
        fit_etc2_t_and_h(block, ca, cb, best_err).unwrap_or(best_bytes)
    }
}

/// A whole compressed mip copies its physical blocks, including a partial edge. Regions
/// keep their requested extent and must align both origins and dimensions to the footprint.
pub fn copy_extent(
    format: wgpu::TextureFormat,
    whole_mip: bool,
    source: [u32; 2],
    destination: [u32; 2],
    size: [u32; 2],
) -> Option<wgpu::Extent3d> {
    let (bw, bh) = format.block_dimensions();
    if source[0] % bw != 0
        || destination[0] % bw != 0
        || source[1] % bh != 0
        || destination[1] % bh != 0
        || (!whole_mip && (size[0] % bw != 0 || size[1] % bh != 0))
    {
        return None;
    }
    Some(wgpu::Extent3d {
        width: size[0].div_ceil(bw) * bw,
        height: size[1].div_ceil(bh) * bh,
        depth_or_array_layers: 1,
    })
}
