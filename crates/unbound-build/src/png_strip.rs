//! Lossless, zero-reencode PNG metadata chunk stripper for standalone player builds.
//!
//! Parses PNG chunk framing (`length: u32 BE`, `type: [u8; 4]`, `data`, `crc: u32 BE`)
//! using checked arithmetic and copies kept chunks byte-for-byte without decoding or
//! re-encoding `IDAT` streams.
//!
//! Kept chunks:
//! - All critical chunks (bit 5 of byte 0 == 0: `IHDR`, `PLTE`, `IDAT`, `IEND`, plus any
//!   unknown critical chunk).
//! - All rendering, transparency, color-management, HDR, and APNG ancillary chunks:
//!   `tRNS`, `sRGB`, `gAMA`, `cHRM`, `iCCP`, `sBIT`, `cICP`, `mDCV`, `cLLI`,
//!   `acTL`, `fcTL`, `fdAT`.
//!
//! Stripped chunks:
//! - Non-rendering ancillary metadata such as `iTXt` (XMP edit history), `tEXt`, `zTXt`,
//!   `eXIf`, `tIME`, `pHYs`, `bKGD`, `hIST`, `sPLT`, `oFFs`, `pCAL`, `sCAL`, `dSIG`, and
//!   other non-rendering/private ancillary chunks.
//!
//! Malformed, truncated, trailing-garbage, or already-clean PNGs return `None` with zero
//! heap allocations so original bytes remain completely untouched.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Standard 8-byte PNG file signature (`\x89PNG\r\n\x1a\n`).
pub const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Format version for cached metadata-stripped PNG files.
/// Bump whenever the chunk allowlist or validation rules change.
pub const PNG_STRIP_CACHE_VERSION: u32 = 1;

/// Maximum valid PNG chunk data length per ISO/IEC 15948 / W3C PNG (`2^31 - 1`).
const MAX_PNG_CHUNK_LEN: u32 = 0x7FFF_FFFF;

/// Required data length of the `IHDR` chunk per the PNG specification.
const IHDR_DATA_LEN: u32 = 13;

/// Returns `true` when `chunk_type` must be preserved in the stripped PNG.
#[inline]
pub fn should_keep_chunk(chunk_type: [u8; 4]) -> bool {
    // Keep all critical chunks (bit 5 of first byte == 0: uppercase ASCII A..=Z).
    if (chunk_type[0] & 0x20) == 0 {
        return true;
    }
    // Keep all rendering, transparency, color-management, HDR, and APNG ancillary chunks.
    matches!(
        &chunk_type,
        b"tRNS"
            | b"sRGB"
            | b"gAMA"
            | b"cHRM"
            | b"iCCP"
            | b"sBIT"
            | b"cICP"
            | b"mDCV"
            | b"cLLI"
            | b"acTL"
            | b"fcTL"
            | b"fdAT"
    )
}

/// Losslessly strips non-rendering ancillary metadata chunks from a PNG byte slice.
///
/// Returns `Some(stripped_bytes)` only when `bytes` is a structurally valid PNG ending
/// cleanly at `IEND` AND stripping strictly reduces the byte count.
/// Returns `None` (without allocating) if `bytes` is not a PNG, is malformed/truncated,
/// has trailing bytes after `IEND`, or already contains no strippable chunks.
pub fn strip_png_metadata(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < PNG_SIGNATURE.len() || bytes[..PNG_SIGNATURE.len()] != PNG_SIGNATURE {
        return None;
    }

    // Pass 1: validate framing and measure kept size with zero allocations.
    let mut offset = PNG_SIGNATURE.len();
    let mut chunk_index: usize = 0;
    let mut saw_idat = false;
    let mut saw_iend = false;
    let mut stripped_any = false;
    let mut kept_bytes: usize = PNG_SIGNATURE.len();

    while offset < bytes.len() {
        let header_end = offset.checked_add(8)?;
        if header_end > bytes.len() {
            return None;
        }
        let chunk_len = u32::from_be_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ]);
        if chunk_len > MAX_PNG_CHUNK_LEN {
            return None;
        }
        let chunk_type = [
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ];
        if !chunk_type.iter().all(u8::is_ascii_alphabetic) {
            return None;
        }

        let data_len = usize::try_from(chunk_len).ok()?;
        let chunk_end = header_end.checked_add(data_len)?.checked_add(4)?;
        if chunk_end > bytes.len() {
            return None;
        }

        if chunk_index == 0 {
            if &chunk_type != b"IHDR" || chunk_len != IHDR_DATA_LEN {
                return None;
            }
        } else if &chunk_type == b"IHDR" {
            return None;
        }

        if &chunk_type == b"IDAT" {
            saw_idat = true;
        }

        let is_iend = &chunk_type == b"IEND";
        if is_iend {
            if chunk_len != 0 || chunk_end != bytes.len() || !saw_idat {
                return None;
            }
            saw_iend = true;
        }

        let total_chunk_bytes = chunk_end - offset;
        if should_keep_chunk(chunk_type) {
            kept_bytes = kept_bytes.checked_add(total_chunk_bytes)?;
        } else {
            stripped_any = true;
        }

        offset = chunk_end;
        chunk_index = chunk_index.checked_add(1)?;
        if is_iend {
            break;
        }
    }

    if !saw_iend || !stripped_any || kept_bytes >= bytes.len() {
        return None;
    }

    // Pass 2: assemble output with exact capacity, copying kept chunks verbatim.
    let mut out = Vec::with_capacity(kept_bytes);
    out.extend_from_slice(&PNG_SIGNATURE);

    let mut offset = PNG_SIGNATURE.len();
    while offset < bytes.len() {
        let chunk_len = u32::from_be_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ]) as usize;
        let chunk_type = [
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ];
        let chunk_end = offset + 8 + chunk_len + 4;
        if should_keep_chunk(chunk_type) {
            out.extend_from_slice(&bytes[offset..chunk_end]);
        }
        offset = chunk_end;
        if &chunk_type == b"IEND" {
            break;
        }
    }

    debug_assert_eq!(out.len(), kept_bytes);
    Some(out)
}

/// Returns `true` when `bytes` is a PNG containing a color-management, HDR, or APNG
/// ancillary chunk (`iCCP`, `gAMA`, `cHRM`, `cICP`, `mDCV`, `cLLI`, `acTL`) that re-encoding
/// through a plain RGBA8/RGB8 encoder would drop, OR when a PNG-signature buffer has
/// malformed/truncated/overflowing chunk framing (fail closed so suspect PNGs are never
/// re-encoded). Returns `false` for non-PNG inputs and structurally valid PNGs without those
/// chunks.
pub fn has_color_profile_or_apng_chunk(bytes: &[u8]) -> bool {
    if bytes.len() < PNG_SIGNATURE.len() || bytes[..PNG_SIGNATURE.len()] != PNG_SIGNATURE {
        return false;
    }
    let mut offset = PNG_SIGNATURE.len();
    while offset < bytes.len() {
        let Some(header_end) = offset.checked_add(8) else {
            return true;
        };
        if header_end > bytes.len() {
            return true;
        }
        let chunk_len = u32::from_be_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ]);
        if chunk_len > MAX_PNG_CHUNK_LEN {
            return true;
        }
        let chunk_type = [
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ];
        if !chunk_type.iter().all(u8::is_ascii_alphabetic) {
            return true;
        }
        let Ok(data_len) = usize::try_from(chunk_len) else {
            return true;
        };
        let Some(next) = header_end
            .checked_add(data_len)
            .and_then(|n| n.checked_add(4))
        else {
            return true;
        };
        if next > bytes.len() {
            return true;
        }
        if matches!(
            &chunk_type,
            b"iCCP" | b"gAMA" | b"cHRM" | b"cICP" | b"mDCV" | b"cLLI" | b"acTL"
        ) {
            return true;
        }
        if &chunk_type == b"IEND" {
            return chunk_len != 0 || next != bytes.len();
        }
        offset = next;
    }
    // Reached EOF without an IEND chunk -> fail closed.
    true
}

/// Minimum byte length of a valid PNG (`8`-byte signature + `25`-byte `IHDR` + `12`-byte
/// empty `IDAT` + `12`-byte `IEND`).
const MIN_VALID_PNG_LEN: u64 = 8 + (12 + 13) + 12 + 12;

/// Validates that `path` exists, meets the minimum PNG byte length, and begins with the PNG signature.
pub fn is_valid_png_cache_file(path: &Path) -> Option<u64> {
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    if len < MIN_VALID_PNG_LEN {
        return None;
    }
    let mut sig = [0u8; 8];
    f.read_exact(&mut sig).ok()?;
    (sig == PNG_SIGNATURE).then_some(len)
}

/// Cached output of [`strip_png_file_cached`].
#[derive(Debug, Clone)]
pub struct StrippedPngFile {
    pub path: PathBuf,
    pub source_bytes: u64,
    pub stripped_bytes: u64,
    pub cache_hit: bool,
}

/// Content-hash-cached PNG metadata stripper on disk under `cache_dir`.
///
/// Keyed by `(PNG_STRIP_CACHE_VERSION, blake3(source_path))` with negative `.clean` markers
/// so already-clean or malformed PNGs skip re-reading on repeat builds.
/// Returns `None` when the file needs no stripping, is malformed, or cannot be read.
pub fn strip_png_file_cached(source_path: &Path, cache_dir: &Path) -> Option<StrippedPngFile> {
    let source_hash = crate::incremental::blake3_file_hex(source_path).ok()?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"unbound-png-strip\0");
    hasher.update(&PNG_STRIP_CACHE_VERSION.to_le_bytes());
    hasher.update(source_hash.as_bytes());
    let key = hasher.finalize().to_hex().to_string();

    let clean_marker_bytes = format!("v{PNG_STRIP_CACHE_VERSION}-clean");
    let clean_marker = cache_dir.join(format!("png-strip-{key}.clean"));
    let stripped_file = cache_dir.join(format!("png-strip-{key}.png"));

    if fs::read(&clean_marker)
        .ok()
        .is_some_and(|b| b == clean_marker_bytes.as_bytes())
    {
        return None;
    }

    if let Some(stripped_bytes) = is_valid_png_cache_file(&stripped_file) {
        let source_bytes = fs::metadata(source_path)
            .map(|m| m.len())
            .unwrap_or(stripped_bytes);
        return Some(StrippedPngFile {
            path: stripped_file,
            source_bytes,
            stripped_bytes,
            cache_hit: true,
        });
    }

    let source_bytes = fs::read(source_path).ok()?;
    match strip_png_metadata(&source_bytes) {
        Some(stripped) => {
            fs::create_dir_all(cache_dir).ok()?;
            crate::incremental::write_cache_bytes_atomic(&stripped_file, &stripped).ok()?;
            Some(StrippedPngFile {
                path: stripped_file,
                source_bytes: source_bytes.len() as u64,
                stripped_bytes: stripped.len() as u64,
                cache_hit: false,
            })
        }
        None => {
            if fs::create_dir_all(cache_dir).is_ok() {
                let _ = crate::incremental::write_cache_bytes_atomic(
                    &clean_marker,
                    clean_marker_bytes.as_bytes(),
                );
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Computes standard IEEE 802.3 CRC-32 for constructing valid synthetic PNG chunks in tests.
    fn png_crc32(chunk_type: &[u8; 4], data: &[u8]) -> u32 {
        let mut crc: u32 = 0xFFFF_FFFF;
        for &b in chunk_type.iter().chain(data.iter()) {
            crc ^= u32::from(b);
            for _ in 0..8 {
                if (crc & 1) != 0 {
                    crc = (crc >> 1) ^ 0xEDB8_8320;
                } else {
                    crc >>= 1;
                }
            }
        }
        !crc
    }

    /// Builds a valid raw PNG chunk (`length + type + data + crc`).
    fn make_chunk(chunk_type: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(12 + data.len());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(chunk_type);
        out.extend_from_slice(data);
        out.extend_from_slice(&png_crc32(chunk_type, data).to_be_bytes());
        out
    }

    /// Inserts extra PNG chunks immediately after `IHDR` (before `IDAT`) in a valid PNG.
    fn inject_chunks_after_ihdr(png: &[u8], extra_chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        assert!(png.len() >= 8 + 12 + 13);
        assert_eq!(&png[..8], &PNG_SIGNATURE);
        assert_eq!(&png[12..16], b"IHDR");
        let ihdr_len = u32::from_be_bytes(png[8..12].try_into().unwrap()) as usize;
        let ihdr_end = 8 + 8 + ihdr_len + 4;
        let mut out = Vec::new();
        out.extend_from_slice(&png[..ihdr_end]);
        for (ty, data) in extra_chunks {
            out.extend_from_slice(&make_chunk(ty, data));
        }
        out.extend_from_slice(&png[ihdr_end..]);
        out
    }

    /// Encodes a deterministic `1x37` RGBA8 gradient PNG via `image`.
    fn encode_1x37_gradient_png() -> Vec<u8> {
        use image::codecs::png::PngEncoder;
        use image::{ColorType, ImageEncoder};

        let mut rgba = Vec::with_capacity(37 * 4);
        for y in 0..37u8 {
            rgba.extend_from_slice(&[y * 6, 255 - y * 5, 40 + y * 4, 100 + y * 4]);
        }
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(&rgba, 1, 37, ColorType::Rgba8.into())
            .unwrap();
        out
    }

    /// Lists all 4-byte chunk type tags in a PNG byte stream.
    fn list_chunk_types(png: &[u8]) -> Vec<[u8; 4]> {
        let mut out = Vec::new();
        let mut off = 8usize;
        while off + 12 <= png.len() {
            let len = u32::from_be_bytes(png[off..off + 4].try_into().unwrap()) as usize;
            let ty: [u8; 4] = png[off + 4..off + 8].try_into().unwrap();
            out.push(ty);
            off += 12 + len;
        }
        out
    }

    #[test]
    fn strips_1_1_mb_xmp_itxt_from_1x37_png_with_bit_exact_pixels() {
        let clean = encode_1x37_gradient_png();
        let mut xmp_payload = b"XML:com.adobe.xmp\0\0\0\0\0".to_vec();
        xmp_payload.resize(1_135_000, b'X');
        let bloated = inject_chunks_after_ihdr(
            &clean,
            &[
                (b"iTXt", &xmp_payload),
                (b"tEXt", b"Software\0Image Editor"),
                (b"eXIf", b"MM\0*\0\0\0\x08"),
                (b"tIME", &[0x07, 0xEA, 12, 26, 12, 0, 0]),
                (b"pHYs", &[0, 0, 0x0B, 0x13, 0, 0, 0x0B, 0x13, 1]),
            ],
        );
        assert!(
            bloated.len() > 1_100_000,
            "bloated PNG must exceed 1.1 MB (got {})",
            bloated.len()
        );

        let stripped = strip_png_metadata(&bloated).expect("metadata must be stripped");
        assert!(
            stripped.len() < 1024,
            "stripped 1x37 PNG must be < 1 KB (got {} bytes from {} bytes)",
            stripped.len(),
            bloated.len()
        );
        assert_eq!(
            stripped, clean,
            "stripped output must match clean PNG byte-for-byte"
        );

        // Decode both via `image::load_from_memory` and assert 100% bit-exact RGBA8 pixels.
        let orig_rgba = image::load_from_memory(&bloated).unwrap().to_rgba8();
        let stripped_rgba = image::load_from_memory(&stripped).unwrap().to_rgba8();
        assert_eq!(orig_rgba.dimensions(), (1, 37));
        assert_eq!(stripped_rgba.dimensions(), (1, 37));
        assert_eq!(orig_rgba.as_raw(), stripped_rgba.as_raw());

        // Idempotent: stripping an already-stripped PNG returns None (0 bytes saved).
        assert!(strip_png_metadata(&stripped).is_none());
    }

    #[test]
    fn preserves_plte_trns_color_hdr_and_apng_chunks_while_stripping_metadata() {
        // Build a minimal indexed-color (color_type=3) 2x2 PNG with PLTE + tRNS + color chunks +
        // HDR + APNG chunks mixed with strippable metadata chunks.
        let mut ihdr = [0u8; 13];
        ihdr[0..4].copy_from_slice(&2u32.to_be_bytes());
        ihdr[4..8].copy_from_slice(&2u32.to_be_bytes());
        ihdr[8] = 8; // bit depth
        ihdr[9] = 3; // indexed color (PLTE)
        let plte = [255u8, 0, 0, 0, 255, 0];
        let trns = [128u8, 255];
        let srgb = [0u8];
        let gama = 45455u32.to_be_bytes();
        let chrm = [0u8; 32];
        let iccp = b"TestICC\0\0\x78\x9c\x03\x00\x00\x00\x00\x01";
        let sbit = [8u8, 8, 8];
        let cicp = [1u8, 13, 0, 1];
        let mdcv = [0u8; 24];
        let clli = [0u8; 8];
        let actl = [0u8, 0, 0, 2, 0, 0, 0, 0];
        let fctl = [0u8; 26];
        let fdat = [0u8, 0, 0, 1, 0x78, 0x9c];

        // Compress valid 2x2 indexed scanlines (filter byte 0 + 2 index bytes per row).
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut encoder, &[0, 0, 1, 0, 1, 0]).unwrap();
        let idat = encoder.finish().unwrap();

        let mut png = Vec::new();
        png.extend_from_slice(&PNG_SIGNATURE);
        png.extend_from_slice(&make_chunk(b"IHDR", &ihdr));
        png.extend_from_slice(&make_chunk(b"sRGB", &srgb));
        png.extend_from_slice(&make_chunk(b"gAMA", &gama));
        png.extend_from_slice(&make_chunk(b"cHRM", &chrm));
        png.extend_from_slice(&make_chunk(b"iCCP", iccp));
        png.extend_from_slice(&make_chunk(b"sBIT", &sbit));
        png.extend_from_slice(&make_chunk(b"cICP", &cicp));
        png.extend_from_slice(&make_chunk(b"mDCV", &mdcv));
        png.extend_from_slice(&make_chunk(b"cLLI", &clli));
        png.extend_from_slice(&make_chunk(b"acTL", &actl));
        png.extend_from_slice(&make_chunk(b"PLTE", &plte));
        png.extend_from_slice(&make_chunk(b"tRNS", &trns));
        // Strippable metadata chunks interleaved throughout.
        png.extend_from_slice(&make_chunk(b"iTXt", b"XML:com.adobe.xmp\0\0\0\0\0<xmp/>"));
        png.extend_from_slice(&make_chunk(b"tEXt", b"Author\0Test"));
        png.extend_from_slice(&make_chunk(b"zTXt", b"Comment\0\0\x78\x9c"));
        png.extend_from_slice(&make_chunk(b"eXIf", b"II*\0"));
        png.extend_from_slice(&make_chunk(b"tIME", &[0x07, 0xEA, 1, 2, 3, 4, 5]));
        png.extend_from_slice(&make_chunk(b"pHYs", &[0, 0, 0, 1, 0, 0, 0, 1, 0]));
        png.extend_from_slice(&make_chunk(b"bKGD", &[0]));
        png.extend_from_slice(&make_chunk(b"hIST", &[0, 1, 0, 2]));
        png.extend_from_slice(&make_chunk(b"sPLT", b"pal\0\x08"));
        png.extend_from_slice(&make_chunk(b"oFFs", &[0; 9]));
        png.extend_from_slice(&make_chunk(b"pCAL", b"cal\0"));
        png.extend_from_slice(&make_chunk(b"sCAL", &[1, b'1', 0, b'1']));
        png.extend_from_slice(&make_chunk(b"dSIG", b"sig"));
        png.extend_from_slice(&make_chunk(b"vpAg", &[0; 9]));
        // Unknown critical chunk (uppercase first byte -> bit 5 == 0) must be kept.
        png.extend_from_slice(&make_chunk(b"XcrT", b"crit"));
        png.extend_from_slice(&make_chunk(b"fcTL", &fctl));
        png.extend_from_slice(&make_chunk(b"IDAT", &idat));
        png.extend_from_slice(&make_chunk(b"fdAT", &fdat));
        png.extend_from_slice(&make_chunk(b"IEND", &[]));

        let stripped = strip_png_metadata(&png).expect("metadata chunks should be stripped");
        let kept = list_chunk_types(&stripped);
        assert_eq!(
            kept,
            vec![
                *b"IHDR", *b"sRGB", *b"gAMA", *b"cHRM", *b"iCCP", *b"sBIT", *b"cICP", *b"mDCV",
                *b"cLLI", *b"acTL", *b"PLTE", *b"tRNS", *b"XcrT", *b"fcTL", *b"IDAT", *b"fdAT",
                *b"IEND",
            ]
        );
        // Verify palette + tRNS alpha still decode accurately on a clean indexed PNG with tRNS.
        let mut indexed = Vec::new();
        indexed.extend_from_slice(&PNG_SIGNATURE);
        indexed.extend_from_slice(&make_chunk(b"IHDR", &ihdr));
        indexed.extend_from_slice(&make_chunk(b"PLTE", &plte));
        indexed.extend_from_slice(&make_chunk(b"tRNS", &trns));
        indexed.extend_from_slice(&make_chunk(b"tEXt", b"Comment\0strip-me"));
        indexed.extend_from_slice(&make_chunk(b"IDAT", &idat));
        indexed.extend_from_slice(&make_chunk(b"IEND", &[]));
        let indexed_stripped = strip_png_metadata(&indexed).unwrap();
        let before_px = image::load_from_memory(&indexed).unwrap().to_rgba8();
        let after_px = image::load_from_memory(&indexed_stripped)
            .unwrap()
            .to_rgba8();
        assert_eq!(before_px.as_raw(), after_px.as_raw());
        assert_eq!(after_px.get_pixel(0, 0).0, [255, 0, 0, 128]);
        assert_eq!(after_px.get_pixel(1, 0).0, [0, 255, 0, 255]);
    }

    #[test]
    fn preserves_malformed_truncated_and_overflow_pngs_without_panicking() {
        // Non-PNG / too short.
        assert!(strip_png_metadata(b"").is_none());
        assert!(strip_png_metadata(b"not a png").is_none());
        assert!(strip_png_metadata(&PNG_SIGNATURE).is_none());

        let clean = encode_1x37_gradient_png();
        let bloated = inject_chunks_after_ihdr(&clean, &[(b"tEXt", b"Key\0Value")]);

        // Truncated before IEND (missing final bytes).
        assert!(strip_png_metadata(&bloated[..bloated.len() - 1]).is_none());
        assert!(strip_png_metadata(&bloated[..bloated.len() - 12]).is_none());

        // Trailing bytes after IEND -> preserve untouched.
        let mut with_trailing = bloated.clone();
        with_trailing.extend_from_slice(b"EXTRA_DATA");
        assert!(strip_png_metadata(&with_trailing).is_none());

        // Overflowing chunk length (u32::MAX / > 2^31 - 1) -> checked arithmetic returns None.
        let mut overflow = Vec::new();
        overflow.extend_from_slice(&PNG_SIGNATURE);
        overflow.extend_from_slice(&u32::MAX.to_be_bytes());
        overflow.extend_from_slice(b"IHDR");
        overflow.extend_from_slice(&[0u8; 20]);
        assert!(strip_png_metadata(&overflow).is_none());

        // Length 0x8000_0000 (just over PNG spec max 2^31 - 1) -> returns None.
        let mut over_spec = Vec::new();
        over_spec.extend_from_slice(&PNG_SIGNATURE);
        over_spec.extend_from_slice(&0x8000_0000u32.to_be_bytes());
        over_spec.extend_from_slice(b"IHDR");
        assert!(strip_png_metadata(&over_spec).is_none());

        // Non-ASCII chunk type -> returns None.
        let mut bad_type = clean.clone();
        bad_type[12] = 0xFF;
        assert!(strip_png_metadata(&bad_type).is_none());

        // First chunk is not IHDR -> returns None.
        let mut wrong_first = Vec::new();
        wrong_first.extend_from_slice(&PNG_SIGNATURE);
        wrong_first.extend_from_slice(&make_chunk(b"tEXt", b"A\0B"));
        wrong_first.extend_from_slice(&make_chunk(b"IEND", &[]));
        assert!(strip_png_metadata(&wrong_first).is_none());

        // Missing IDAT (only IHDR + tEXt + IEND) -> returns None.
        let mut no_idat = Vec::new();
        no_idat.extend_from_slice(&PNG_SIGNATURE);
        no_idat.extend_from_slice(&make_chunk(b"IHDR", &[0u8; 13]));
        no_idat.extend_from_slice(&make_chunk(b"tEXt", b"A\0B"));
        no_idat.extend_from_slice(&make_chunk(b"IEND", &[]));
        assert!(strip_png_metadata(&no_idat).is_none());
    }

    #[test]
    fn cached_file_stripper_caches_hits_and_clean_markers() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_png_strip_cache_test_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cache_dir = dir.join("cache");

        let clean_bytes = encode_1x37_gradient_png();
        let mut xmp = b"XML:com.adobe.xmp\0\0\0\0\0".to_vec();
        xmp.resize(200_000, b'M');
        let bloated_bytes = inject_chunks_after_ihdr(&clean_bytes, &[(b"iTXt", &xmp)]);

        let bloated_path = dir.join("bloated.png");
        let clean_path = dir.join("clean.png");
        fs::write(&bloated_path, &bloated_bytes).unwrap();
        fs::write(&clean_path, &clean_bytes).unwrap();

        let first = strip_png_file_cached(&bloated_path, &cache_dir).unwrap();
        assert!(!first.cache_hit);
        assert_eq!(first.source_bytes, bloated_bytes.len() as u64);
        assert_eq!(first.stripped_bytes, clean_bytes.len() as u64);
        assert_eq!(fs::read(&first.path).unwrap(), clean_bytes);

        let second = strip_png_file_cached(&bloated_path, &cache_dir).unwrap();
        assert!(second.cache_hit);
        assert_eq!(second.path, first.path);
        assert_eq!(second.stripped_bytes, first.stripped_bytes);

        // Clean PNG returns None and writes a negative `.clean` marker.
        assert!(strip_png_file_cached(&clean_path, &cache_dir).is_none());
        let clean_markers: Vec<_> = fs::read_dir(&cache_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("clean"))
            .collect();
        assert_eq!(clean_markers.len(), 1);
        assert!(strip_png_file_cached(&clean_path, &cache_dir).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_color_profile_apng_and_fails_closed_on_malformed_png() {
        // Non-PNG returns false.
        assert!(!has_color_profile_or_apng_chunk(b""));
        assert!(!has_color_profile_or_apng_chunk(b"not a png"));

        let clean = encode_1x37_gradient_png();
        assert!(!has_color_profile_or_apng_chunk(&clean));

        // sRGB / tEXt without ICC/HDR/APNG chunks return false.
        let with_srgb = inject_chunks_after_ihdr(&clean, &[(b"sRGB", &[0u8]), (b"tEXt", b"K\0V")]);
        assert!(!has_color_profile_or_apng_chunk(&with_srgb));

        // Each color-management / HDR / APNG chunk returns true.
        for chunk_type in [
            b"iCCP", b"gAMA", b"cHRM", b"cICP", b"mDCV", b"cLLI", b"acTL",
        ] {
            let injected = inject_chunks_after_ihdr(&clean, &[(chunk_type, &[0u8; 4])]);
            assert!(
                has_color_profile_or_apng_chunk(&injected),
                "expected {:?} to be flagged",
                std::str::from_utf8(chunk_type)
            );
        }

        // Malformed / truncated / overflowing / trailing-data PNGs fail closed (return true).
        assert!(has_color_profile_or_apng_chunk(&PNG_SIGNATURE));
        assert!(has_color_profile_or_apng_chunk(&clean[..clean.len() - 1]));
        assert!(has_color_profile_or_apng_chunk(&clean[..clean.len() - 12]));

        let mut with_trailing = clean.clone();
        with_trailing.extend_from_slice(b"EXTRA");
        assert!(has_color_profile_or_apng_chunk(&with_trailing));

        let mut overflow = Vec::new();
        overflow.extend_from_slice(&PNG_SIGNATURE);
        overflow.extend_from_slice(&u32::MAX.to_be_bytes());
        overflow.extend_from_slice(b"IHDR");
        overflow.extend_from_slice(&[0u8; 20]);
        assert!(has_color_profile_or_apng_chunk(&overflow));

        let mut bad_type = clean.clone();
        bad_type[12] = 0xFF;
        assert!(has_color_profile_or_apng_chunk(&bad_type));
    }
}
