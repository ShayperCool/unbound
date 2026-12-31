//! Pure-Rust Unity Crunch and legacy Crunch block unpacker.
//!
//! Adapted from the dual-licensed (MIT / Apache-2.0) `texture2ddecoder` crate's
//! `crnlib`, `crunch`, and `unitycrunch` modules so AssetBundle textures in Crunch
//! formats (`DXT1Crunched` 28, `DXT5Crunched` 29, `ETC_RGB4Crunched` 64,
//! `ETC2_RGBA8Crunched` 65) can unpack directly to native GPU compressed blocks
//! (`DXT1` 10, `DXT5` 12, `ETC_RGB4` 34, `ETC2_RGB` 45, `ETC2_RGBA8` 47) across
//! all mip levels on both desktop and mobile targets without expanding to RGBA32.

#[allow(dead_code, clippy::all, warnings)]
mod macros {
    macro_rules! CRND_HUFF_DECODE {
        ($codec: expr, $model: expr, $symbol: expr) => {
            $symbol = match $codec.decode($model) {
                Ok(s) => s,
                Err(_) => return false,
            }
        };
    }

    macro_rules! WRITE_TO_INT_BUFFER {
        ($buf: expr, $index: expr, $val: expr) => {
            let t_index = ($index * 4) as usize;
            #[cfg(target_endian = "little")]
            let tiles = $val.to_le_bytes();
            #[cfg(target_endian = "big")]
            let tiles = $val.to_be_bytes();
            $buf[t_index] = tiles[0];
            $buf[t_index + 1] = tiles[1];
            $buf[t_index + 2] = tiles[2];
            $buf[t_index + 3] = tiles[3]
        };
    }

    macro_rules! WRITE_OR_U8_INTO_U16_BUFFER {
        ($buf: expr, $index: expr, $val: expr) => {
            let t_index = ($index >> 1) as usize;
            let t_val = $buf[t_index].to_be_bytes();
            if $index & 1 != 1 {
                $buf[t_index] = ((t_val[0] as u16) << 8) | ((t_val[1] as u16) | $val as u16);
            } else {
                $buf[t_index] = (((t_val[0] as u16) | ($val as u16)) << 8) | (t_val[1] as u16);
            }
        };
    }

    pub(super) use {CRND_HUFF_DECODE, WRITE_OR_U8_INTO_U16_BUFFER, WRITE_TO_INT_BUFFER};
}

#[allow(dead_code, clippy::all, warnings)]
mod crnlib;

#[allow(dead_code, clippy::all, warnings)]
mod legacy {
    pub(crate) use super::crnlib::CrnFormat;
    pub(crate) mod crn_consts;
    pub(crate) mod crn_decomp;
    pub(crate) mod crn_static_huffman_data_model;
    pub(crate) mod crn_symbol_codec;
    pub(crate) mod crn_unpacker;
    pub(crate) mod crn_utils;
}

#[allow(dead_code, clippy::all, warnings)]
mod unity {
    pub(crate) mod crn_decomp;
    pub(crate) mod crn_unpacker;
}

use crnlib::{CrnFormat, CrnTextureInfo};

fn target_block_format(
    expected_crunch_format: i32,
    crn_format: &CrnFormat,
) -> Option<(i32, usize)> {
    match (expected_crunch_format, crn_format) {
        (28, CrnFormat::Dxt1) => Some((10, 8)),
        (
            29,
            CrnFormat::CCrnfmtDxt5
            | CrnFormat::Dxt5CcxY
            | CrnFormat::Dxt5XGxR
            | CrnFormat::Dxt5XGbr
            | CrnFormat::Dxt5Agbr,
        ) => Some((12, 16)),
        (64, CrnFormat::Etc1 | CrnFormat::Etc1s) => Some((34, 8)),
        (64, CrnFormat::Etc2) => Some((45, 8)),
        (65, CrnFormat::Etc2a | CrnFormat::Etc2as) => Some((47, 16)),
        _ => None,
    }
}

fn unpack_all_mips_unity(
    data: &[u8],
    data_size: u32,
    width: usize,
    height: usize,
    mips: usize,
    bytes_per_block: usize,
) -> Option<Vec<u8>> {
    let mut ctx = unity::crn_decomp::crnd_unpack_begin(data, data_size).ok()?;
    let mut total_bytes = 0usize;
    for mip in 0..mips {
        let shift = u32::try_from(mip).unwrap_or(u32::MAX);
        let w = width.checked_shr(shift).unwrap_or(0).max(1);
        let h = height.checked_shr(shift).unwrap_or(0).max(1);
        let level_bytes = w
            .div_ceil(4)
            .checked_mul(h.div_ceil(4))?
            .checked_mul(bytes_per_block)?;
        total_bytes = total_bytes.checked_add(level_bytes)?;
    }
    let mut out = Vec::with_capacity(total_bytes);
    for mip in 0..mips {
        let shift = u32::try_from(mip).unwrap_or(u32::MAX);
        let w = width.checked_shr(shift).unwrap_or(0).max(1);
        let h = height.checked_shr(shift).unwrap_or(0).max(1);
        let blocks_x = w.div_ceil(4);
        let blocks_y = h.div_ceil(4);
        let row_pitch = u32::try_from(blocks_x.checked_mul(bytes_per_block)?).ok()?;
        let level_bytes = u32::try_from(
            blocks_x
                .checked_mul(blocks_y)?
                .checked_mul(bytes_per_block)?,
        )
        .ok()?;
        let level = ctx
            .crnd_unpack_level(level_bytes, row_pitch, mip as u32)
            .ok()?;
        if level.len() != level_bytes as usize {
            return None;
        }
        out.extend_from_slice(&level);
    }
    Some(out)
}

fn unpack_all_mips_legacy(
    data: &[u8],
    data_size: u32,
    width: usize,
    height: usize,
    mips: usize,
    bytes_per_block: usize,
) -> Option<Vec<u8>> {
    let mut ctx = legacy::crn_decomp::crnd_unpack_begin(data, data_size).ok()?;
    let mut total_bytes = 0usize;
    for mip in 0..mips {
        let shift = u32::try_from(mip).unwrap_or(u32::MAX);
        let w = width.checked_shr(shift).unwrap_or(0).max(1);
        let h = height.checked_shr(shift).unwrap_or(0).max(1);
        let level_bytes = w
            .div_ceil(4)
            .checked_mul(h.div_ceil(4))?
            .checked_mul(bytes_per_block)?;
        total_bytes = total_bytes.checked_add(level_bytes)?;
    }
    let mut out = Vec::with_capacity(total_bytes);
    for mip in 0..mips {
        let shift = u32::try_from(mip).unwrap_or(u32::MAX);
        let w = width.checked_shr(shift).unwrap_or(0).max(1);
        let h = height.checked_shr(shift).unwrap_or(0).max(1);
        let blocks_x = w.div_ceil(4);
        let blocks_y = h.div_ceil(4);
        let row_pitch = u32::try_from(blocks_x.checked_mul(bytes_per_block)?).ok()?;
        let level_bytes = u32::try_from(
            blocks_x
                .checked_mul(blocks_y)?
                .checked_mul(bytes_per_block)?,
        )
        .ok()?;
        let level = ctx
            .crnd_unpack_level(level_bytes, row_pitch, mip as u32)
            .ok()?;
        if level.len() != level_bytes as usize {
            return None;
        }
        out.extend_from_slice(&level);
    }
    Some(out)
}

/// Unpacks a Crunch texture archive (`28` DXT1Crunched, `29` DXT5Crunched, `64` ETC_RGB4Crunched,
/// `65` ETC2_RGBA8Crunched) directly into its native GPU block mip chain (`10` DXT1, `12` DXT5,
/// `34` ETC_RGB4, `45` ETC2_RGB, `47` ETC2_RGBA8) for all `mips` levels.
///
/// Returns `None` if the archive header does not match `expected_crunch_format`/`width`/`height`,
/// contains fewer levels than `mips`, has multiple faces, or cannot be unpacked cleanly (allowing
/// callers to fall back to CPU RGBA32 decoding).
pub(crate) fn unpack_crunch_blocks(
    expected_crunch_format: i32,
    data: &[u8],
    width: usize,
    height: usize,
    mips: usize,
) -> Option<(i32, Vec<u8>)> {
    if !matches!(expected_crunch_format, 28 | 29 | 64 | 65)
        || data.is_empty()
        || width == 0
        || height == 0
        || mips == 0
    {
        return None;
    }
    let data_size = u32::try_from(data.len()).ok()?;
    let mut info = CrnTextureInfo::default();
    if !info.crnd_get_texture_info(data, data_size) {
        return None;
    }
    if info.faces != 1
        || info.width as usize != width
        || info.height as usize != height
        || (info.levels as usize) < mips
    {
        return None;
    }
    let (block_format, bytes_per_block) =
        target_block_format(expected_crunch_format, &info.format)?;
    let blocks = unpack_all_mips_unity(data, data_size, width, height, mips, bytes_per_block)
        .or_else(|| {
            matches!(expected_crunch_format, 28 | 29)
                .then(|| {
                    unpack_all_mips_legacy(data, data_size, width, height, mips, bytes_per_block)
                })
                .flatten()
        })?;
    Some((block_format, blocks))
}
