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
    Some(decode_blocks(t))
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
