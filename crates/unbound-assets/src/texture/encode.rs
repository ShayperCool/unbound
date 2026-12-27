//! Block compression, Crunch transcoding, lighting encoding, and single-texel block decoding.

use super::{
    BlockFormat, Blocks, ImportedTexture, MipLevel, ProjectCompression, TextureFormat,
    TextureShape, TextureType, astc, bcn, crunch, etc, flip_rows, rgbm, usage_mode,
};
use anyhow::Result;

/// Compresses `texture` to `format` and replaces its pixels by what the blocks decode to (BC6H
/// and ASTC HDR to floats, BC6H with alpha 1).
pub(super) fn decode_block_level(
    format: BlockFormat,
    blocks: &[u8],
    width: u32,
    height: u32,
    flip_top_down: bool,
) -> Vec<u8> {
    let mut data = if format == BlockFormat::Bc6h {
        let floats = bcn::decode_bc6h_f32(blocks, width, height);
        let mut out = Vec::with_capacity(floats.len() * 4);
        for v in floats {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    } else if format.is_astc_hdr() {
        let floats = astc::decode_f32(blocks, width, height, format);
        let mut out = Vec::with_capacity(floats.len() * 4);
        for v in floats {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    } else {
        bcn::decode_level(format, blocks, width, height)
    };
    if flip_top_down {
        let row = data.len() / height.max(1) as usize;
        flip_rows(&mut data, row);
    }
    data
}

pub(super) fn decode_block_mips(
    blocks: &Blocks,
    width: u32,
    height: u32,
    layers: u32,
    mip_count: usize,
    flip_top_down: bool,
) -> Vec<MipLevel> {
    let layers = layers.max(1) as usize;
    let mut mips = Vec::with_capacity(blocks.mips.len());
    let mut idx = 0;
    for _ in 0..layers {
        let mut w = width.max(1);
        let mut h = height.max(1);
        for _ in 0..mip_count {
            let Some(level_blocks) = blocks.mips.get(idx) else {
                break;
            };
            idx += 1;
            let data = decode_block_level(blocks.format, level_blocks, w, h, flip_top_down);
            mips.push(MipLevel {
                width: w,
                height: h,
                data,
            });
            w = (w / 2).max(1);
            h = (h / 2).max(1);
        }
    }
    mips
}

pub(super) fn encode_crunch(
    texture: &ImportedTexture,
    format: crunch::CrunchFormat,
) -> Result<(Vec<u8>, crunch::Transcoded)> {
    let archive = crunch::encode(
        &texture.mips,
        format,
        texture.settings.compression_quality,
        texture.settings.texture_type != TextureType::NormalMap,
    )?;
    let transcoded = crunch::transcode(&archive)?;
    anyhow::ensure!(
        transcoded.width == texture.width
            && transcoded.height == texture.height
            && transcoded.format == format
            && transcoded.blocks.mips.len() == texture.mips.len(),
        "Crunch output does not match the source texture"
    );
    Ok((archive, transcoded))
}

pub(super) fn compress_blocks(
    texture: &mut ImportedTexture,
    format: BlockFormat,
    project: &ProjectCompression,
    decode_mips: bool,
) {
    let astc = format.is_astc().then(|| {
        let channel = if texture.settings.texture_type == TextureType::SingleChannel {
            if texture.settings.single_channel_component == 1 {
                1
            } else {
                2
            }
        } else {
            0
        };
        astc::Encoder::new(format, texture.settings.compression_quality, channel)
    });
    // A cubemap's faces are stored, compressed and uploaded with their rows top-down, as the GPU
    // addresses a face (the import keeps them bottom-up: they are turned for the blocks and
    // back for the decoded pixels).
    let cube = texture.settings.shape == TextureShape::Cube;
    let compression_quality = texture.settings.compression_quality;
    let srgb = texture.srgb;
    let encode_mip = |m: &mut MipLevel| -> serde_bytes::ByteBuf {
        if cube {
            let row = m.data.len() / m.height.max(1) as usize;
            // Both `decode_mips` (which replaces `m.data` immediately below) and `!decode_mips`
            // (which drops `m`) discard the original uncompressed bytes, so flip in place.
            flip_rows(&mut m.data, row);
        }
        serde_bytes::ByteBuf::from(if let Some(encoder) = &astc {
            encoder.compress(&m.data, m.width, m.height)
        } else if project.encoders.measured_import_encoders {
            bcn::compress_import_level(
                format,
                &m.data,
                m.width,
                m.height,
                compression_quality,
                srgb,
                project.bc7_compressor,
            )
        } else if format == BlockFormat::Bc6h {
            bcn::compress_level_f32(&m.data, m.width, m.height)
        } else {
            bcn::compress_level(format, &m.data, m.width, m.height)
        })
    };
    texture.blocks_top_down = cube;
    let mips: Vec<serde_bytes::ByteBuf> = if decode_mips {
        let mut encoded = Vec::with_capacity(texture.mips.len());
        for mip in &mut texture.mips {
            let blocks = encode_mip(mip);
            mip.data = decode_block_level(format, &blocks, mip.width, mip.height, cube);
            encoded.push(blocks);
        }
        encoded
    } else {
        // Drain each uncompressed mip as soon as it is compressed so mip 0's RGBA buffer is
        // freed before compressing mips 1..N.
        texture.stored_mip_count = texture.mip_count() as u32;
        let mut encoded = Vec::with_capacity(texture.mips.len());
        for mut mip in texture.mips.drain(..) {
            encoded.push(encode_mip(&mut mip));
        }
        texture.mips.shrink_to_fit();
        encoded
    };
    if format.approximates_editor() {
        texture.approximation = Some(format!(
            "{format:?} textures are compressed by Unbound's own encoder: their format and sizes \
             are the Editor's; exact blocks are not guaranteed for every input"
        ));
    }
    texture.blocks = Some(Blocks { format, mips });
}

/// Encodes an RGBA8 2D image into LDR ASTC blocks (`block_side` in `{4, 5, 6, 8, 10, 12}`),
/// clamping partial edge blocks when dimensions are not multiples of `block_side`, using the
/// requested ASTC channel swizzle (`0` = RGBA, `1` = SingleChannel Red `RRR1`,
/// `2` = SingleChannel Alpha `000A`).
/// Used by standalone mobile player packers (`unbound build ios`, `unbound build android`) on the
/// host.
pub fn compress_astc_rgba_channel(
    rgba: &[u8],
    width: u32,
    height: u32,
    block_side: u32,
    quality: i32,
    channel: u8,
) -> Option<Vec<u8>> {
    let format = match block_side {
        4 => BlockFormat::Astc4x4,
        5 => BlockFormat::Astc5x5,
        6 => BlockFormat::Astc6x6,
        8 => BlockFormat::Astc8x8,
        10 => BlockFormat::Astc10x10,
        12 => BlockFormat::Astc12x12,
        _ => return None,
    };
    let expected = (width.max(1) as usize)
        .checked_mul(height.max(1) as usize)
        .and_then(|px| px.checked_mul(4))?;
    if rgba.len() < expected {
        return None;
    }
    Some(
        astc::Encoder::new(format, quality.clamp(0, 100), u32::from(channel))
            .compress(rgba, width, height),
    )
}

/// Encodes an RGBA8 2D image into LDR ASTC blocks (`block_side` in `{4, 5, 6, 8, 10, 12}`),
/// clamping partial edge blocks when dimensions are not multiples of `block_side`.
/// Used by standalone mobile player packers (`unbound build ios`, `unbound build android`) on the
/// host.
pub fn compress_astc_rgba(
    rgba: &[u8],
    width: u32,
    height: u32,
    block_side: u32,
    quality: i32,
) -> Option<Vec<u8>> {
    compress_astc_rgba_channel(rgba, width, height, block_side, quality, 0)
}

/// Encodes an RGBA32F 2D image (packed little-endian `f32` RGBA bytes) into HDR ASTC blocks
/// (`block_side` in `{4, 5, 6, 8, 10, 12}`), clamping partial edge blocks when dimensions are not
/// multiples of `block_side`.
pub fn compress_astc_hdr_rgba_f32(
    rgba_f32_bytes: &[u8],
    width: u32,
    height: u32,
    block_side: u32,
    quality: i32,
) -> Option<Vec<u8>> {
    let format = match block_side {
        4 => BlockFormat::AstcHdr4x4,
        5 => BlockFormat::AstcHdr5x5,
        6 => BlockFormat::AstcHdr6x6,
        8 => BlockFormat::AstcHdr8x8,
        10 => BlockFormat::AstcHdr10x10,
        12 => BlockFormat::AstcHdr12x12,
        _ => return None,
    };
    let expected = (width.max(1) as usize)
        .checked_mul(height.max(1) as usize)
        .and_then(|px| px.checked_mul(16))?;
    if rgba_f32_bytes.len() < expected {
        return None;
    }
    Some(
        astc::Encoder::new(format, quality.clamp(0, 100), 0).compress(
            rgba_f32_bytes,
            width,
            height,
        ),
    )
}

/// The mips of a 2D RGBA8 texture whose size is divisible by 4, compressed to BC7 (levels below 4
/// pixels padded with their edge, as the GPU's 4x4 blocks need); `None` for any other texture.
/// Arrays and volumes stay RGBA8 even with a single slice: the renderer binds them through
/// RGBA8 array and volume views. One-channel imports ([`ImportedTexture::gpu_channel`]) upload
/// that channel alone instead.
pub fn compress_bc7(texture: &ImportedTexture) -> Option<Vec<serde_bytes::ByteBuf>> {
    use rayon::prelude::*;
    if texture.format != TextureFormat::Rgba8
        || texture.settings.shape != TextureShape::Texture2D
        || texture.layers != 1
        || texture.width % 4 != 0
        || texture.height % 4 != 0
        || texture.gpu_channel().is_some()
    {
        return None;
    }
    let settings = if texture.has_alpha {
        intel_tex_2::bc7::alpha_fast_settings()
    } else {
        intel_tex_2::bc7::opaque_fast_settings()
    };
    Some(
        texture
            .mips
            .iter()
            .map(|mip| {
                let (w, h) = (mip.width.max(1) as usize, mip.height.max(1) as usize);
                let (pw, ph) = (w.next_multiple_of(4), h.next_multiple_of(4));
                let padded;
                let data: &[u8] = if (pw, ph) == (w, h) {
                    &mip.data
                } else {
                    let mut out = vec![0u8; pw * ph * 4];
                    let src_row_bytes = w * 4;
                    let dst_row_bytes = pw * 4;
                    for y in 0..ph {
                        let sy = y.min(h - 1);
                        let src_row = &mip.data[sy * src_row_bytes..(sy + 1) * src_row_bytes];
                        let dst_row = &mut out[y * dst_row_bytes..(y + 1) * dst_row_bytes];
                        dst_row[..src_row_bytes].copy_from_slice(src_row);
                        if pw > w {
                            let last = &src_row[src_row_bytes - 4..src_row_bytes];
                            for pad in dst_row[src_row_bytes..].chunks_exact_mut(4) {
                                pad.copy_from_slice(last);
                            }
                        }
                    }
                    padded = out;
                    &padded
                };
                // Strips of 16 block rows compress in parallel directly into the output buffer.
                let strip = 64.min(ph);
                let bw = pw / 4;
                let bh = ph / 4;
                let mut blocks = vec![0u8; bw * bh * 16];
                let strip_block_bytes = (strip / 4) * bw * 16;
                data.par_chunks(pw * 4 * strip)
                    .zip(blocks.par_chunks_mut(strip_block_bytes))
                    .for_each(|(rows, dst_blocks)| {
                        let surface = intel_tex_2::RgbaSurface {
                            data: rows,
                            width: pw as u32,
                            height: (rows.len() / (pw * 4)) as u32,
                            stride: (pw * 4) as u32,
                        };
                        intel_tex_2::bc7::compress_blocks_into(&settings, &surface, dst_blocks);
                    });
                serde_bytes::ByteBuf::from(blocks)
            })
            .collect(),
    )
}

/// Stores a lightmap or a float HDR cubemap as the build target's encoding gives
/// ([`super::TextureSettings::hdr_encoding`]), each level from its filtered linear radiance: RGBM bytes
/// ([`rgbm::encode`]) or double LDR bytes ([`rgbm::encode_double_ldr`]), with the usage mode
/// that tells shaders how to decode them (an 8-bit lightmap was read as floats, import_texture).
/// Matches the Unity 6000.0.71f1 Editor, tests/projects/lightmapencoding. The target's
/// compression then applies to the bytes.
pub fn encode_lighting(texture: &mut ImportedTexture) {
    use unbound_compat::HdrEncoding;
    let encoding = texture.settings.hdr_encoding;
    if encoding == HdrEncoding::Native || texture.format != TextureFormat::Rgba32F {
        return;
    }
    let lightmap = texture.settings.texture_type == TextureType::Lightmap;
    // A linear-flagged source is gamma-decoded first, as the 2D RGBM path measured
    // (texturecompression); lightmaps and HDR cubemaps were measured sRGB-flagged alone.
    let decode_gamma = !texture.settings.srgb_flag;
    for mip in &mut texture.mips {
        mip.data = match encoding {
            HdrEncoding::Rgbm => rgbm::encode(&mip.data, decode_gamma),
            HdrEncoding::DoubleLdr => rgbm::encode_double_ldr(&mip.data, decode_gamma),
            HdrEncoding::Native => unreachable!(),
        };
    }
    let usage = match (encoding, lightmap) {
        (HdrEncoding::DoubleLdr, true) => usage_mode::LIGHTMAP_DOUBLE_LDR,
        (HdrEncoding::Rgbm, true) => usage_mode::LIGHTMAP_RGBM,
        (HdrEncoding::Rgbm, false) => usage_mode::RGBM,
        _ => usage_mode::DOUBLE_LDR,
    };
    stored_as_bytes(texture, usage, encoding == HdrEncoding::Rgbm);
}

/// Marks float radiance just encoded into the mips' bytes: their usage mode, sRGB data as the
/// source's colour flag says, with alpha (RGBM's multiplier) or without.
pub(super) fn stored_as_bytes(texture: &mut ImportedTexture, usage: i32, alpha: bool) {
    texture.usage_mode = usage;
    texture.format = TextureFormat::Rgba8;
    texture.srgb = texture.settings.srgb_flag;
    texture.has_alpha = alpha;
    texture.settings.format_alpha = Some(alpha);
    texture.import_settings_hash = texture.settings.hash();
}

/// Compresses an RGBA8 image into ETC2 RGB8 blocks (4×4, 8 bytes/block), clamping partial
/// boundary blocks to `(width - 1, height - 1)` for NPOT safety.
pub fn compress_etc2_rgb8(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    etc::compress_level_clamped(rgba, width, height, bcn::BlockFormat::Etc2Rgb)
}

/// Compresses an RGBA8 image into ETC2 RGBA8 blocks (4×4, 16 bytes/block), clamping partial
/// boundary blocks to `(width - 1, height - 1)` for NPOT safety.
pub fn compress_etc2_rgba8(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    etc::compress_level_clamped(rgba, width, height, bcn::BlockFormat::Etc2Rgba8)
}

/// Compresses an RGBA8 image into ASTC 4×4 LDR blocks (4×4, 16 bytes/block).
pub fn compress_astc_4x4(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    astc::compress(rgba, width, height, bcn::BlockFormat::Astc4x4)
}

/// Compresses one RGBA8 2D mip level into the requested LDR mobile block format
/// (LDR ASTC 4×4..12×12, ETC1, ETC2 RGB/RGBA1/RGBA8, or EAC R/RG).
/// Returns `None` for non-LDR or desktop BC formats or if `rgba` is too short.
pub fn compress_ldr_block_level(
    rgba: &[u8],
    width: u32,
    height: u32,
    format: BlockFormat,
    quality: i32,
) -> Option<Vec<u8>> {
    let expected = (width.max(1) as usize)
        .checked_mul(height.max(1) as usize)
        .and_then(|px| px.checked_mul(4))?;
    if rgba.len() < expected {
        return None;
    }
    if format.is_astc() && !format.is_astc_hdr() {
        return Some(
            astc::Encoder::new(format, quality.clamp(0, 100), 0).compress(rgba, width, height),
        );
    }
    if format.is_etc() {
        return Some(etc::compress_level(rgba, width, height, format));
    }
    None
}

/// Compresses one RGBA8 2D mip level into a desktop LDR BCn block format (`Bc1`, `Bc3`, `Bc4`,
/// `Bc5`, or `Bc7`). Returns `None` for non-LDR-BC formats or if `rgba` is too short.
pub fn compress_bcn_level(
    rgba: &[u8],
    width: u32,
    height: u32,
    format: BlockFormat,
) -> Option<Vec<u8>> {
    let expected = (width.max(1) as usize)
        .checked_mul(height.max(1) as usize)
        .and_then(|px| px.checked_mul(4))?;
    if rgba.len() < expected {
        return None;
    }
    if matches!(
        format,
        BlockFormat::Bc1
            | BlockFormat::Bc3
            | BlockFormat::Bc4
            | BlockFormat::Bc5
            | BlockFormat::Bc7
    ) {
        return Some(bcn::compress_level(format, rgba, width, height));
    }
    None
}

/// One compressed texel, with caller-owned input and no per-read allocation.
pub fn decode_block_texel(format: BlockFormat, block: &[u8], index: usize) -> Option<[f32; 4]> {
    if block.len() < format.block_bytes()
        || index >= (format.footprint() * format.footprint()) as usize
    {
        return None;
    }
    if format.is_eac() {
        return Some(etc::decode_eac_texel(format, block, index).map(|v| f32::from(v) / 255.0));
    }
    if format.is_astc_hdr() {
        const MAX_ASTC_COMPONENTS: usize = 12 * 12 * 4;
        let mut texels = [0.0; MAX_ASTC_COMPONENTS];
        let count = (format.footprint() * format.footprint() * 4) as usize;
        if astc::decode_hdr_block(
            format,
            block[..16].try_into().unwrap(),
            &mut texels[..count],
        ) {
            return Some(texels[index * 4..index * 4 + 4].try_into().unwrap());
        }
    }
    if format.is_astc() {
        let mut texels = [0u8; 12 * 12 * 4];
        let count = (format.footprint() * format.footprint() * 4) as usize;
        if !astc::decode_byte_block(
            format,
            block[..16].try_into().unwrap(),
            &mut texels[..count],
        ) {
            return None;
        }
        return Some(std::array::from_fn(|c| {
            f32::from(texels[index * 4 + c]) / 255.0
        }));
    }
    if format == BlockFormat::Bc6h {
        // Floats (RGB; alpha 1), unclamped.
        let mut texels = [0.0f32; 16 * 3];
        bcn::bc6h_block_f32(block, &mut texels);
        let [r, g, b] = texels[index * 3..index * 3 + 3].try_into().unwrap();
        return Some([r, g, b, 1.0]);
    }
    let mut texels = [[0; 4]; 16];
    bcn::decode_block_into(format, block, false, &mut texels);
    Some(texels[index].map(|v| f32::from(v) / 255.0))
}
