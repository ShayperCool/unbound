//! Packed GPU-compressed texture container (`.utex`) for standalone mobile builds.
//!
//! Stores host-compressed ETC2 (`Etc2Rgb8`, `Etc2Rgba8`) or ASTC 4×4 (`Astc4x4`) blocks in
//! Unity's bottom-up row layout so the mobile GPU uploads blocks directly with zero CPU image
//! decoding, while retaining a pure-Rust `texture2ddecoder` RGBA8 fallback for devices missing
//! a compressed format or CPU `Texture2D.GetPixels` reads.

use anyhow::{Context, Result, bail};

pub const UTEX_MAGIC: &[u8; 4] = b"UTEX";
pub const UTEX_FORMAT_VERSION: u16 = 1;
const HEADER_LEN: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum UtexFormat {
    /// ETC2 RGB8 (4×4 block, 8 bytes/block = 4 bpp, Unity `TextureFormat.ETC2_RGB` = 45).
    Etc2Rgb8 = 1,
    /// ETC2 RGBA8 (4×4 block, 16 bytes/block = 8 bpp, Unity `TextureFormat.ETC2_RGBA8` = 47).
    Etc2Rgba8 = 2,
    /// ASTC 4×4 LDR (4×4 block, 16 bytes/block = 8 bpp, Unity `TextureFormat.ASTC_4x4` = 48).
    Astc4x4 = 3,
}

impl UtexFormat {
    pub fn from_u8(v: u8) -> Result<Self> {
        match v {
            1 => Ok(Self::Etc2Rgb8),
            2 => Ok(Self::Etc2Rgba8),
            3 => Ok(Self::Astc4x4),
            other => bail!("unsupported .utex format code {other}"),
        }
    }

    pub const fn block_dim(self) -> u32 {
        4
    }

    pub const fn bytes_per_block(self) -> u32 {
        match self {
            Self::Etc2Rgb8 => 8,
            Self::Etc2Rgba8 | Self::Astc4x4 => 16,
        }
    }

    /// Matching Unity `TextureFormat` enum integer value.
    pub const fn unity_texture_format(self) -> i32 {
        match self {
            Self::Etc2Rgb8 => 45,
            Self::Etc2Rgba8 => 47,
            Self::Astc4x4 => 48,
        }
    }

    /// Maps a Unity `TextureFormat` enum integer value to a `.utex` compressed format, if supported.
    pub const fn from_unity_texture_format(format: i32) -> Option<Self> {
        match format {
            34 | 45 => Some(Self::Etc2Rgb8), // ETC_RGB4 | ETC2_RGB
            47 => Some(Self::Etc2Rgba8),     // ETC2_RGBA8
            48 => Some(Self::Astc4x4),       // ASTC_4x4
            _ => None,
        }
    }

    /// Maps a renderer `TexturePacket.format` code (from `BlockFormats.GpuCode`) to `(format, srgb)`.
    pub const fn from_gpu_packet_format(code: i32) -> Option<(Self, bool)> {
        match code {
            65 => Some((Self::Etc2Rgb8, true)),
            66 => Some((Self::Etc2Rgb8, false)),
            67 => Some((Self::Etc2Rgba8, true)),
            68 => Some((Self::Etc2Rgba8, false)),
            47 => Some((Self::Astc4x4, true)),
            53 => Some((Self::Astc4x4, false)),
            _ => None,
        }
    }

    pub fn expected_byte_len(self, width: u32, height: u32) -> usize {
        let bx = (width.max(1) as usize).div_ceil(self.block_dim() as usize);
        let by = (height.max(1) as usize).div_ceil(self.block_dim() as usize);
        bx.saturating_mul(by)
            .saturating_mul(self.bytes_per_block() as usize)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UtexImage {
    pub format: UtexFormat,
    pub srgb: bool,
    pub width: u32,
    pub height: u32,
    pub blocks: Vec<u8>,
}

/// Encodes compressed texture blocks into a `.utex` byte buffer.
pub fn encode(
    format: UtexFormat,
    srgb: bool,
    width: u32,
    height: u32,
    blocks: &[u8],
) -> Result<Vec<u8>> {
    if width == 0 || height == 0 {
        bail!("cannot encode empty .utex ({width}x{height})");
    }
    let expected = format.expected_byte_len(width, height);
    if blocks.len() != expected {
        bail!(
            ".utex block length mismatch for {format:?} {width}x{height}: got {}, expected {expected}",
            blocks.len()
        );
    }
    let data_len: u32 = blocks
        .len()
        .try_into()
        .context(".utex payload exceeds 4 GiB")?;

    let mut out = Vec::with_capacity(HEADER_LEN + blocks.len());
    out.extend_from_slice(UTEX_MAGIC);
    out.extend_from_slice(&UTEX_FORMAT_VERSION.to_le_bytes());
    out.push(format as u8);
    out.push(u8::from(srgb));
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(blocks);
    Ok(out)
}

/// Returns true when `bytes` starts with the `.utex` magic header.
pub fn is_utex(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && &bytes[..4] == UTEX_MAGIC
}

/// Parses a `.utex` byte buffer into its header and compressed blocks.
pub fn decode(bytes: &[u8]) -> Result<UtexImage> {
    if bytes.len() < HEADER_LEN {
        bail!("truncated .utex header ({} bytes)", bytes.len());
    }
    if &bytes[..4] != UTEX_MAGIC {
        bail!("invalid .utex magic");
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version != UTEX_FORMAT_VERSION {
        bail!("unsupported .utex format version {version}");
    }
    let format = UtexFormat::from_u8(bytes[6])?;
    let srgb = bytes[7] != 0;
    let width = u32::from_le_bytes(bytes[8..12].try_into()?);
    let height = u32::from_le_bytes(bytes[12..16].try_into()?);
    let data_len = u32::from_le_bytes(bytes[16..20].try_into()?) as usize;
    if width == 0 || height == 0 {
        bail!("invalid .utex dimensions {width}x{height}");
    }
    let expected = format.expected_byte_len(width, height);
    if data_len != expected {
        bail!(
            ".utex payload length {data_len} does not match {format:?} {width}x{height} (expected {expected})"
        );
    }
    let end = HEADER_LEN
        .checked_add(data_len)
        .context(".utex size overflow")?;
    let blocks = bytes
        .get(HEADER_LEN..end)
        .context("truncated .utex block data")?;
    Ok(UtexImage {
        format,
        srgb,
        width,
        height,
        blocks: blocks.to_vec(),
    })
}

/// Decodes compressed `.utex` blocks to tightly packed RGBA8 pixels (same row orientation as
/// stored in the `.utex`, i.e., bottom-up) for CPU `GetPixels` or non-compressed GPU fallback.
pub fn decode_to_rgba8(
    format: UtexFormat,
    width: u32,
    height: u32,
    blocks: &[u8],
) -> Result<Vec<u8>> {
    use texture2ddecoder as t;
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        bail!("empty texture dimensions {w}x{h}");
    }
    let expected = format.expected_byte_len(width, height);
    if blocks.len() < expected {
        bail!(
            "truncated {format:?} blocks for {w}x{h}: got {} bytes, need {expected}",
            blocks.len()
        );
    }
    let pixel_count = w.checked_mul(h).context("texture pixel count overflow")?;
    let rgba_len = pixel_count
        .checked_mul(4)
        .context("texture RGBA8 byte length overflow")?;
    let mut bgra = vec![0u32; pixel_count];
    let res = match format {
        UtexFormat::Etc2Rgb8 => t::decode_etc2_rgb(blocks, w, h, &mut bgra),
        UtexFormat::Etc2Rgba8 => t::decode_etc2_rgba8(blocks, w, h, &mut bgra),
        UtexFormat::Astc4x4 => t::decode_astc_4_4(blocks, w, h, &mut bgra),
    };
    res.map_err(|e| anyhow::anyhow!("decoding {format:?} {w}x{h}: {e}"))?;
    let mut out = Vec::with_capacity(rgba_len);
    for p in bgra {
        let [b, g, r, a] = p.to_le_bytes();
        out.extend_from_slice(&[r, g, b, a]);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utex_round_trips_and_decodes_etc2_and_astc() {
        let blocks_rgb = vec![0u8; UtexFormat::Etc2Rgb8.expected_byte_len(8, 8)];
        let raw = encode(UtexFormat::Etc2Rgb8, true, 8, 8, &blocks_rgb).unwrap();
        assert!(is_utex(&raw));
        let parsed = decode(&raw).unwrap();
        assert_eq!(parsed.format, UtexFormat::Etc2Rgb8);
        assert!(parsed.srgb);
        assert_eq!((parsed.width, parsed.height), (8, 8));
        assert_eq!(parsed.blocks, blocks_rgb);
        let rgba =
            decode_to_rgba8(parsed.format, parsed.width, parsed.height, &parsed.blocks).unwrap();
        assert_eq!(rgba.len(), 8 * 8 * 4);

        let blocks_rgba = vec![0u8; UtexFormat::Etc2Rgba8.expected_byte_len(4, 4)];
        let raw2 = encode(UtexFormat::Etc2Rgba8, false, 4, 4, &blocks_rgba).unwrap();
        let p2 = decode(&raw2).unwrap();
        assert_eq!(
            decode_to_rgba8(p2.format, p2.width, p2.height, &p2.blocks)
                .unwrap()
                .len(),
            4 * 4 * 4
        );

        let blocks_astc = vec![0u8; UtexFormat::Astc4x4.expected_byte_len(4, 4)];
        let raw3 = encode(UtexFormat::Astc4x4, true, 4, 4, &blocks_astc).unwrap();
        let p3 = decode(&raw3).unwrap();
        assert_eq!(
            decode_to_rgba8(p3.format, p3.width, p3.height, &p3.blocks)
                .unwrap()
                .len(),
            4 * 4 * 4
        );
    }

    #[test]
    fn utex_rejects_mismatched_length_or_bad_version() {
        assert!(encode(UtexFormat::Etc2Rgb8, true, 8, 8, &[0u8; 4]).is_err());
        let mut raw = encode(
            UtexFormat::Etc2Rgb8,
            true,
            4,
            4,
            &vec![0u8; UtexFormat::Etc2Rgb8.expected_byte_len(4, 4)],
        )
        .unwrap();
        raw[4] = 9;
        assert!(decode(&raw).is_err());
        assert!(decode_to_rgba8(UtexFormat::Etc2Rgb8, 8, 8, &[0u8; 4]).is_err());
        assert!(decode_to_rgba8(UtexFormat::Etc2Rgba8, u32::MAX, u32::MAX, &[]).is_err());
    }
}
