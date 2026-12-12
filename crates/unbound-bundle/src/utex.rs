//! Unified mobile texture container (`.utex`) shared by Android and iOS builds.
//!
//! Stores host-packed GPU-compressed blocks (ETC2 RGB8/RGBA8, ASTC 4×4/6×6/8×8) or uncompressed
//! RGBA8 pixels with full mip chains and sampler metadata (`wrap_mode`, `filter_mode`, `srgb`)
//! in Unity's bottom-up row orientation, with a pure-Rust `texture2ddecoder` RGBA8 fallback for
//! devices missing a compressed format or CPU `Texture2D.GetPixels` reads.

use anyhow::{Context, Result, bail};

pub const UTEX_MAGIC: &[u8; 4] = b"UTEX";
pub const UTEX_FORMAT_VERSION: u16 = 2;
const HEADER_LEN: usize = 24;
const MIP_HEADER_LEN: usize = 12;
const MAX_MIP_COUNT: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum UtexFormat {
    /// ETC2 RGB8 (4×4 block, 8 bytes/block = 4 bpp, Unity `TextureFormat.ETC2_RGB` = 45).
    Etc2Rgb8 = 1,
    /// ETC2 RGBA8 (4×4 block, 16 bytes/block = 8 bpp, Unity `TextureFormat.ETC2_RGBA8` = 47).
    Etc2Rgba8 = 2,
    /// ASTC 4×4 LDR (4×4 block, 16 bytes/block = 8 bpp, Unity `TextureFormat.ASTC_4x4` = 48).
    Astc4x4 = 3,
    /// ASTC 6×6 LDR (6×6 block, 16 bytes/block = 3.56 bpp, Unity `TextureFormat.ASTC_6x6` = 50).
    Astc6x6 = 4,
    /// ASTC 8×8 LDR (8×8 block, 16 bytes/block = 2 bpp, Unity `TextureFormat.ASTC_8x8` = 52).
    Astc8x8 = 5,
    /// Uncompressed RGBA8 (1×1 pixel, 4 bytes/pixel = 32 bpp, Unity `TextureFormat.RGBA32` = 4).
    Rgba8 = 6,
}

impl UtexFormat {
    pub fn from_u8(v: u8) -> Result<Self> {
        match v {
            1 => Ok(Self::Etc2Rgb8),
            2 => Ok(Self::Etc2Rgba8),
            3 => Ok(Self::Astc4x4),
            4 => Ok(Self::Astc6x6),
            5 => Ok(Self::Astc8x8),
            6 => Ok(Self::Rgba8),
            other => bail!("unsupported .utex format code {other}"),
        }
    }

    pub const fn block_dim(self) -> u32 {
        match self {
            Self::Etc2Rgb8 | Self::Etc2Rgba8 | Self::Astc4x4 => 4,
            Self::Astc6x6 => 6,
            Self::Astc8x8 => 8,
            Self::Rgba8 => 1,
        }
    }

    pub const fn bytes_per_block(self) -> u32 {
        match self {
            Self::Etc2Rgb8 => 8,
            Self::Etc2Rgba8 | Self::Astc4x4 | Self::Astc6x6 | Self::Astc8x8 => 16,
            Self::Rgba8 => 4,
        }
    }

    pub const fn is_compressed(self) -> bool {
        !matches!(self, Self::Rgba8)
    }

    /// Matching Unity `TextureFormat` enum integer value.
    pub const fn unity_texture_format(self) -> i32 {
        match self {
            Self::Etc2Rgb8 => 45,
            Self::Etc2Rgba8 => 47,
            Self::Astc4x4 => 48,
            Self::Astc6x6 => 50,
            Self::Astc8x8 => 52,
            Self::Rgba8 => 4,
        }
    }

    /// Maps a Unity `TextureFormat` enum integer value to a `.utex` format, if supported.
    pub const fn from_unity_texture_format(format: i32) -> Option<Self> {
        match format {
            4 => Some(Self::Rgba8),          // RGBA32
            34 | 45 => Some(Self::Etc2Rgb8), // ETC_RGB4 | ETC2_RGB
            47 => Some(Self::Etc2Rgba8),     // ETC2_RGBA8
            48 => Some(Self::Astc4x4),       // ASTC_4x4
            50 => Some(Self::Astc6x6),       // ASTC_6x6
            52 => Some(Self::Astc8x8),       // ASTC_8x8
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
            49 => Some((Self::Astc6x6, true)),
            55 => Some((Self::Astc6x6, false)),
            50 => Some((Self::Astc8x8, true)),
            56 => Some((Self::Astc8x8, false)),
            _ => None,
        }
    }

    /// Computes the exact expected payload length in bytes for a single mip of `(width, height)`,
    /// returning `None` on arithmetic overflow.
    pub fn checked_expected_byte_len(self, width: u32, height: u32) -> Option<usize> {
        let bd = u64::from(self.block_dim());
        let bx = u64::from(width.max(1)).div_ceil(bd);
        let by = u64::from(height.max(1)).div_ceil(bd);
        let bytes = bx
            .checked_mul(by)?
            .checked_mul(u64::from(self.bytes_per_block()))?;
        usize::try_from(bytes).ok()
    }

    pub fn expected_byte_len(self, width: u32, height: u32) -> usize {
        self.checked_expected_byte_len(width, height)
            .unwrap_or(usize::MAX)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UtexMip {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UtexImage {
    pub format: UtexFormat,
    pub srgb: bool,
    pub width: u32,
    pub height: u32,
    /// Unity wrap mode: `0` = Repeat, `1` = Clamp.
    pub wrap_mode: u32,
    /// Unity filter mode: `0` = Point, `1` = Bilinear, `2` = Trilinear.
    pub filter_mode: u32,
    /// Non-empty mip chain starting at base level `(width, height)`.
    pub mips: Vec<UtexMip>,
}

impl UtexImage {
    /// Returns the base mip (level 0) block/pixel data.
    pub fn blocks(&self) -> &[u8] {
        self.mips.first().map(|m| m.data.as_slice()).unwrap_or(&[])
    }

    /// Consumes the image and returns the base mip (level 0) block/pixel buffer.
    pub fn into_base_blocks(mut self) -> Vec<u8> {
        if self.mips.is_empty() {
            Vec::new()
        } else {
            self.mips.swap_remove(0).data
        }
    }
}

/// Encodes a single-mip texture payload into a `.utex` v2 buffer (default Repeat + Bilinear).
pub fn encode(
    format: UtexFormat,
    srgb: bool,
    width: u32,
    height: u32,
    blocks: &[u8],
) -> Result<Vec<u8>> {
    encode_mips(
        format,
        srgb,
        width,
        height,
        0,
        1,
        &[(width, height, blocks)],
    )
}

/// Encodes a full mip chain with sampler metadata into a `.utex` v2 buffer.
pub fn encode_mips<T: AsRef<[u8]>>(
    format: UtexFormat,
    srgb: bool,
    width: u32,
    height: u32,
    wrap_mode: u32,
    filter_mode: u32,
    mips: &[(u32, u32, T)],
) -> Result<Vec<u8>> {
    if width == 0 || height == 0 {
        bail!("cannot encode empty .utex ({width}x{height})");
    }
    if mips.is_empty() || mips.len() > MAX_MIP_COUNT {
        bail!(
            "invalid .utex mip count {} (must be 1..={MAX_MIP_COUNT})",
            mips.len()
        );
    }
    if mips[0].0 != width || mips[0].1 != height {
        bail!(
            ".utex base mip dimensions {}x{} do not match header {width}x{height}",
            mips[0].0,
            mips[0].1
        );
    }

    let mut total_size = HEADER_LEN;
    for (level, (mw, mh, data)) in mips.iter().enumerate() {
        if *mw == 0 || *mh == 0 {
            bail!("cannot encode empty .utex mip {level} ({mw}x{mh})");
        }
        let bytes = data.as_ref();
        let expected = format
            .checked_expected_byte_len(*mw, *mh)
            .with_context(|| {
                format!(".utex mip {level} byte length overflow for {format:?} {mw}x{mh}")
            })?;
        if bytes.len() != expected {
            bail!(
                ".utex mip {level} length mismatch for {format:?} {mw}x{mh}: got {}, expected {expected}",
                bytes.len()
            );
        }
        let _: u32 = bytes
            .len()
            .try_into()
            .context(".utex mip payload exceeds 4 GiB")?;
        total_size = total_size
            .checked_add(MIP_HEADER_LEN)
            .and_then(|n| n.checked_add(bytes.len()))
            .context(".utex total size overflow")?;
    }

    let mut out = Vec::with_capacity(total_size);
    out.extend_from_slice(UTEX_MAGIC);
    out.extend_from_slice(&UTEX_FORMAT_VERSION.to_le_bytes());
    out.push(format as u8);
    out.push(u8::from(srgb));
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.push(wrap_mode.min(u8::MAX as u32) as u8);
    out.push(filter_mode.min(u8::MAX as u32) as u8);
    out.extend_from_slice(&(mips.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    for (mw, mh, data) in mips {
        let bytes = data.as_ref();
        out.extend_from_slice(&mw.to_le_bytes());
        out.extend_from_slice(&mh.to_le_bytes());
        out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(bytes);
    }
    Ok(out)
}

/// Returns true when `bytes` starts with the `.utex` magic header.
pub fn is_utex(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && &bytes[..4] == UTEX_MAGIC
}

/// Parses a `.utex` v2 byte buffer into its header and validated mip chain.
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
    let wrap_mode = u32::from(bytes[16]);
    let filter_mode = u32::from(bytes[17]);
    let mip_count = u16::from_le_bytes([bytes[18], bytes[19]]) as usize;
    if width == 0 || height == 0 {
        bail!("invalid .utex dimensions {width}x{height}");
    }
    if mip_count == 0 || mip_count > MAX_MIP_COUNT {
        bail!("invalid .utex mip count {mip_count}");
    }

    let mut offset = HEADER_LEN;
    let mut mips = Vec::with_capacity(mip_count);
    for level in 0..mip_count {
        let header_end = offset
            .checked_add(MIP_HEADER_LEN)
            .context(".utex mip header overflow")?;
        if header_end > bytes.len() {
            bail!("truncated .utex mip {level} header");
        }
        let mw = u32::from_le_bytes(bytes[offset..offset + 4].try_into()?);
        let mh = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into()?);
        let data_len = u32::from_le_bytes(bytes[offset + 8..offset + 12].try_into()?) as usize;
        offset = header_end;
        if mw == 0 || mh == 0 {
            bail!("invalid .utex mip {level} dimensions {mw}x{mh}");
        }
        if level == 0 && (mw != width || mh != height) {
            bail!(".utex base mip dimensions {mw}x{mh} do not match header {width}x{height}");
        }
        let expected = format.checked_expected_byte_len(mw, mh).with_context(|| {
            format!(".utex mip {level} byte length overflow for {format:?} {mw}x{mh}")
        })?;
        if data_len != expected {
            bail!(
                ".utex mip {level} payload length {data_len} does not match {format:?} {mw}x{mh} (expected {expected})"
            );
        }
        let end = offset
            .checked_add(data_len)
            .context(".utex mip payload overflow")?;
        let data = bytes
            .get(offset..end)
            .context("truncated .utex mip payload")?;
        mips.push(UtexMip {
            width: mw,
            height: mh,
            data: data.to_vec(),
        });
        offset = end;
    }

    Ok(UtexImage {
        format,
        srgb,
        width,
        height,
        wrap_mode,
        filter_mode,
        mips,
    })
}

/// Decodes `.utex` blocks or RGBA8 pixels into tightly packed RGBA8 pixels (same bottom-up row
/// orientation as stored in the `.utex`) for CPU `GetPixels` or non-compressed GPU fallback.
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
    let expected = format
        .checked_expected_byte_len(width, height)
        .with_context(|| format!("{format:?} byte length overflow for {w}x{h}"))?;
    if blocks.len() < expected {
        bail!(
            "truncated {format:?} blocks for {w}x{h}: got {} bytes, need {expected}",
            blocks.len()
        );
    }
    if format == UtexFormat::Rgba8 {
        return Ok(blocks[..expected].to_vec());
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
        UtexFormat::Astc6x6 => t::decode_astc_6_6(blocks, w, h, &mut bgra),
        UtexFormat::Astc8x8 => t::decode_astc_8_8(blocks, w, h, &mut bgra),
        UtexFormat::Rgba8 => unreachable!(),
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
    fn utex_round_trips_and_decodes_etc2_astc_and_rgba8() {
        // Valid 16-byte ASTC 2D LDR void-extent block encoding constant RGBA=(0xFF, 0x80, 0x40, 0xFF).
        let astc_void_block: [u8; 16] = [
            0xFC, 0xFD, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x80, 0x80, 0x40, 0x40,
            0xFF, 0xFF,
        ];
        for (fmt, srgb, w, h) in [
            (UtexFormat::Etc2Rgb8, true, 8u32, 8u32),
            (UtexFormat::Etc2Rgba8, false, 4, 4),
            (UtexFormat::Astc4x4, true, 8, 8),
            (UtexFormat::Astc6x6, true, 12, 12),
            (UtexFormat::Astc8x8, false, 16, 16),
            (UtexFormat::Rgba8, true, 4, 4),
        ] {
            let expected_len = fmt.expected_byte_len(w, h);
            let blocks: Vec<u8> = match fmt {
                UtexFormat::Astc4x4 | UtexFormat::Astc6x6 | UtexFormat::Astc8x8 => astc_void_block
                    .iter()
                    .copied()
                    .cycle()
                    .take(expected_len)
                    .collect(),
                UtexFormat::Rgba8 => vec![0x5Au8; expected_len],
                UtexFormat::Etc2Rgb8 | UtexFormat::Etc2Rgba8 => vec![0u8; expected_len],
            };
            let raw = encode(fmt, srgb, w, h, &blocks).unwrap();
            assert!(is_utex(&raw));
            let parsed = decode(&raw).unwrap();
            assert_eq!(parsed.format, fmt);
            assert_eq!(parsed.srgb, srgb);
            assert_eq!((parsed.width, parsed.height), (w, h));
            assert_eq!(parsed.mips.len(), 1);
            assert_eq!(parsed.blocks(), blocks.as_slice());
            let rgba = decode_to_rgba8(parsed.format, parsed.width, parsed.height, parsed.blocks())
                .unwrap();
            assert_eq!(rgba.len(), (w as usize) * (h as usize) * 4);
            match fmt {
                UtexFormat::Rgba8 => assert_eq!(rgba, blocks),
                UtexFormat::Astc4x4 | UtexFormat::Astc6x6 | UtexFormat::Astc8x8 => {
                    assert_eq!(&rgba[..4], &[0xFF, 0x80, 0x40, 0xFF]);
                }
                _ => {}
            }
        }
    }

    #[test]
    fn utex_round_trips_mip_chain_and_sampler_metadata() {
        let m0 = vec![0xAAu8; UtexFormat::Astc4x4.expected_byte_len(16, 16)];
        let m1 = vec![0xBBu8; UtexFormat::Astc4x4.expected_byte_len(8, 8)];
        let m2 = vec![0xCCu8; UtexFormat::Astc4x4.expected_byte_len(4, 4)];
        let raw = encode_mips(
            UtexFormat::Astc4x4,
            false,
            16,
            16,
            1,
            2,
            &[(16, 16, &m0[..]), (8, 8, &m1[..]), (4, 4, &m2[..])],
        )
        .unwrap();

        let parsed = decode(&raw).unwrap();
        assert_eq!(parsed.format, UtexFormat::Astc4x4);
        assert!(!parsed.srgb);
        assert_eq!((parsed.width, parsed.height), (16, 16));
        assert_eq!(parsed.wrap_mode, 1);
        assert_eq!(parsed.filter_mode, 2);
        assert_eq!(parsed.mips.len(), 3);
        assert_eq!((parsed.mips[0].width, parsed.mips[0].height), (16, 16));
        assert_eq!(parsed.mips[0].data, m0);
        assert_eq!((parsed.mips[1].width, parsed.mips[1].height), (8, 8));
        assert_eq!(parsed.mips[1].data, m1);
        assert_eq!((parsed.mips[2].width, parsed.mips[2].height), (4, 4));
        assert_eq!(parsed.mips[2].data, m2);
    }

    #[test]
    fn utex_rejects_mismatched_length_bad_version_or_bad_mips() {
        assert!(encode(UtexFormat::Etc2Rgb8, true, 8, 8, &[0u8; 4]).is_err());
        assert!(encode_mips::<&[u8]>(UtexFormat::Rgba8, true, 4, 4, 0, 1, &[]).is_err());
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
        #[cfg(target_pointer_width = "32")]
        assert_eq!(
            UtexFormat::Rgba8.checked_expected_byte_len(65536, 65536),
            None
        );
        assert!(encode(UtexFormat::Rgba8, true, u32::MAX, u32::MAX, &[]).is_err());
    }
}
