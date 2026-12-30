//! Image header sniffing, Git LFS pointer detection, PNG gamma handling, and image decoding.

use super::{Image, TextureFormat, cubemap, psd, tiff_samples};
use anyhow::{Result, bail};
use std::path::Path;

/// File extensions Unity's TextureImporter handles that this importer decodes.
pub const EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "tga", "bmp", "gif", "psd", "tif", "tiff", "hdr", "exr",
];

/// Prefix of every Git LFS v1 pointer file (`https://github.com/git-lfs/git-lfs/blob/main/docs/spec.md`).
pub const GIT_LFS_POINTER_PREFIX: &[u8] = b"version https://git-lfs.github.com/spec/v1";

/// Maximum byte length of a Git LFS v1 pointer file per the Git LFS specification.
const GIT_LFS_POINTER_MAX_BYTES: u64 = 1024;

/// Header read size covering [`GIT_LFS_POINTER_PREFIX`] plus `\r\n` (44 bytes) and the 18-byte TGA
/// header check.
const IMAGE_HEADER_PROBE_BYTES: usize = 44;

/// Classification of an image file's header without decoding pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageHeaderKind {
    /// Recognized image container magic (or valid-length TGA / IFF / PICT header).
    Valid,
    /// Unpulled Git LFS v1 pointer stub (`version https://git-lfs.github.com/spec/v1`).
    GitLfsPointer,
    /// Empty, unreadable, or unrecognized image header.
    Invalid,
}

/// Typed error returned when a texture source file is an unpulled Git LFS v1 pointer stub.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GitLfsPointerError;

impl std::fmt::Display for GitLfsPointerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("file is an unpulled Git LFS pointer (run `git lfs pull`)")
    }
}

impl std::error::Error for GitLfsPointerError {}

fn has_git_lfs_pointer_header(head: &[u8], file_len: u64) -> bool {
    if file_len > GIT_LFS_POINTER_MAX_BYTES {
        return false;
    }
    let Some(rest) = head.strip_prefix(GIT_LFS_POINTER_PREFIX) else {
        return false;
    };
    rest.starts_with(b"\n") || rest.starts_with(b"\r\n")
}

/// Returns `true` when `bytes` is a Git LFS v1 pointer stub rather than image data.
pub fn is_git_lfs_pointer(bytes: &[u8]) -> bool {
    has_git_lfs_pointer_header(bytes, bytes.len() as u64)
}

/// Returns `true` when `err` (or any source in its chain) is [`GitLfsPointerError`].
pub fn is_git_lfs_pointer_error(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| cause.is::<GitLfsPointerError>())
}

/// Lightweight header inspection for image files imported by `TextureImporter`: opens `path` once,
/// reads at most 44 bytes, and classifies valid image headers, unpulled Git LFS v1 pointer stubs,
/// and empty/unrecognized headers without decoding pixels. Invalid source images import as
/// `DefaultAsset` in Unity 6000.0.71f1 (`tests/projects/maintypeunloaded` `Corrupt.png`). Any
/// recognized image container magic is accepted regardless of file extension (matching `decode`,
/// which sniffs content first for e.g. JPEGs saved with a `.png` extension).
pub fn inspect_image_header(path: &Path) -> ImageHeaderKind {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(path) else {
        return ImageHeaderKind::Invalid;
    };
    let file_len = file.metadata().map_or(u64::MAX, |m| m.len());
    let mut buf = [0u8; IMAGE_HEADER_PROBE_BYTES];
    let mut n = 0;
    while n < buf.len() {
        let Ok(read) = file.read(&mut buf[n..]) else {
            return ImageHeaderKind::Invalid;
        };
        if read == 0 {
            break;
        }
        n += read;
    }
    if n == 0 {
        return ImageHeaderKind::Invalid;
    }
    let head = &buf[..n];
    if has_git_lfs_pointer_header(head, file_len) {
        return ImageHeaderKind::GitLfsPointer;
    }
    if has_recognized_image_magic(head) {
        return ImageHeaderKind::Valid;
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "tga" if n >= 18 => ImageHeaderKind::Valid,
        "iff" | "pict" => ImageHeaderKind::Valid,
        _ => ImageHeaderKind::Invalid,
    }
}

/// Lightweight header check for image files imported by `TextureImporter`: returns `true` when
/// [`inspect_image_header`] classifies `path` as [`ImageHeaderKind::Valid`].
pub fn has_valid_image_header(path: &Path) -> bool {
    inspect_image_header(path) == ImageHeaderKind::Valid
}

fn has_recognized_image_magic(head: &[u8]) -> bool {
    head.starts_with(PNG_SIGNATURE)
        || head.starts_with(&[0xFF, 0xD8, 0xFF])
        || head.starts_with(b"GIF87a")
        || head.starts_with(b"GIF89a")
        || head.starts_with(b"BM")
        || head.starts_with(b"II*\0")
        || head.starts_with(b"MM\0*")
        || head.starts_with(b"8BPS")
        || head.starts_with(&[0x76, 0x2F, 0x31, 0x01])
        || head.starts_with(b"#?RADIANCE")
        || head.starts_with(b"#?RGBE")
        || head.starts_with(b"FORM")
}

/// A 16-bit sample as the byte nearest v / 257, as the Editor narrows deep channels
/// (tests/projects/textureimport Psd16*, TiffDeepExtra).
pub(super) fn narrow_u16(v: u16) -> u8 {
    ((u32::from(v) + 128) / 257) as u8
}

/// How much of an image [`guid_only_image_size`] reads first: its first MiB, a TIFF whole (its
/// directory may follow the image data); `None` for the whole file.
pub fn guid_only_header_len(source: &Path) -> Option<usize> {
    let tiff = source
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("tif") || e.eq_ignore_ascii_case("tiff"));
    (!tiff).then_some(1 << 20)
}

/// Standard 8-byte PNG signature (`\x89PNG\r\n\x1a\n`).
const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// Byte offset immediately after a PNG's mandatory leading `IHDR` chunk:
/// 8-byte signature + 4-byte length (`13`) + 4-byte type (`IHDR`) + 13-byte data + 4-byte CRC.
const PNG_IHDR_CHUNK_END: usize = 33;

/// Reads a PNG's `(width, height)` directly from its mandatory leading `IHDR` chunk without
/// scanning subsequent ancillary chunks (`iTXt`, `zTXt`, `iCCP`, `eXIf`, ...).
///
/// Validates the 8-byte PNG signature, 13-byte `IHDR` data length, `IHDR` chunk type, positive
/// spec-bounded dimensions (`1..=2^31 - 1`), valid PNG IHDR bit-depth/color-type/compression/
/// filter/interlace fields, and the 4-byte `IHDR` CRC32 (33 bytes total).
fn png_ihdr_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const PNG_MAX_DIM: u32 = 0x7FFF_FFFF;

    let head = bytes.get(..PNG_IHDR_CHUNK_END)?;
    if &head[..8] != PNG_SIGNATURE || &head[8..12] != &[0, 0, 0, 13] || &head[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(head[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(head[20..24].try_into().ok()?);
    if width == 0 || height == 0 || width > PNG_MAX_DIM || height > PNG_MAX_DIM {
        return None;
    }
    let bit_depth = head[24];
    let color_type = head[25];
    let compression = head[26];
    let filter = head[27];
    let interlace = head[28];
    let valid_color_depth = matches!(
        (color_type, bit_depth),
        (0, 1 | 2 | 4 | 8 | 16) | (2, 8 | 16) | (3, 1 | 2 | 4 | 8) | (4, 8 | 16) | (6, 8 | 16)
    );
    if !valid_color_depth || compression != 0 || filter != 0 || interlace > 1 {
        return None;
    }
    let expected_crc = u32::from_be_bytes(head[29..33].try_into().ok()?);
    if crc32fast::hash(&head[12..29]) != expected_crc {
        return None;
    }
    Some((width, height))
}

fn image_dimensions_for_format(bytes: &[u8], format: image::ImageFormat) -> Option<(u32, u32)> {
    if format == image::ImageFormat::OpenExr {
        // The rectangle the decoder reads: an RGB(A) image's display window (the image crate's),
        // else the first layer's data window (decode_exr_channels).
        let meta =
            exr::meta::MetaData::read_from_buffered(std::io::Cursor::new(bytes), false).ok()?;
        let first = meta.headers.first()?;
        let rgb = meta.headers.iter().any(|header| {
            ["R", "G", "B"].iter().all(|name| {
                header
                    .channels
                    .list
                    .iter()
                    .any(|c| c.name.eq_case_insensitive(name))
            })
        });
        let size = if rgb {
            first.shared_attributes.display_window.size
        } else {
            first.layer_size
        };
        return Some((size.width() as u32, size.height() as u32));
    }
    if format == image::ImageFormat::Tiff
        && let Ok(Some((width, height, _))) = tiff_samples::decode(bytes)
    {
        return Some((width, height));
    }
    match image::ImageReader::with_format(std::io::Cursor::new(bytes), format).into_dimensions() {
        Ok(dims) => Some(dims),
        Err(_) if format == image::ImageFormat::Tga => {
            let patched = patch_tga_alpha_bits(bytes)?;
            image::ImageReader::with_format(std::io::Cursor::new(&patched), format)
                .into_dimensions()
                .ok()
        }
        Err(_) => None,
    }
}

/// Reads a Photoshop (`8BPS`) file's `(width, height)` from its 26-byte header
/// (height at byte 14, width at byte 18, big-endian).
fn psd_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let at = |i: usize| Some(u32::from_be_bytes(bytes.get(i..i + 4)?.try_into().ok()?));
    Some((at(18)?, at(14)?))
}

/// Whether `format` can legitimately place its dimension header past the initial 4 KiB file probe
/// (e.g. JPEG with large APP1/XMP/EXIF segments before SOF, TIFF with trailing IFD, or OpenEXR/HDR
/// with large headers). Fixed-offset formats (PNG, BMP, GIF, TGA, WebP, etc.) cannot succeed by
/// reading more bytes once the initial 4 KiB probe fails.
fn can_dimensions_exceed_probe(format: image::ImageFormat) -> bool {
    matches!(
        format,
        image::ImageFormat::Jpeg
            | image::ImageFormat::Tiff
            | image::ImageFormat::OpenExr
            | image::ImageFormat::Hdr
    )
}

/// An image's size from the start of its file ([`guid_only_header_len`]), read for the format
/// [`decode`] takes it as (its content, else its extension); `None` where the header does not
/// give it.
///
/// For PNG files, reads `IHDR` directly so arbitrarily large pre-`IDAT` ancillary chunks (such as
/// `>1 MiB` Photoshop XMP `iTXt` payloads) never cause `UnexpectedEof` on a capped prefix. For
/// other formats (e.g. JPEGs with `>1 MiB` APP1/XMP segments before SOF or TIFFs with non-`.tif`
/// extensions), retries on the full `bytes` slice when the caller provided more than the capped
/// prefix.
pub fn guid_only_image_size(source: &Path, bytes: &[u8]) -> Option<(u32, u32)> {
    let cap = guid_only_header_len(source).unwrap_or(usize::MAX);
    let prefix = &bytes[..bytes.len().min(cap)];
    if prefix.starts_with(b"8BPS")
        || source
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("psd"))
    {
        return psd_dimensions(prefix);
    }
    if prefix.starts_with(PNG_SIGNATURE) {
        return png_ihdr_dimensions(prefix);
    }
    let format = image::guess_format(prefix)
        .ok()
        .or_else(|| image::ImageFormat::from_path(source).ok())?;
    if let Some(dims) = image_dimensions_for_format(prefix, format) {
        return Some(dims);
    }
    if bytes.len() > prefix.len() {
        return image_dimensions_for_format(bytes, format);
    }
    None
}

/// Reads just enough of `path` to determine its image dimensions via [`guid_only_image_size`]:
/// probes a small initial prefix first (covering PNG `IHDR`, PSD, TGA, GIF, BMP, and typical
/// JPEGs without reading whole multi-megabyte assets), then extends to [`guid_only_header_len`],
/// and falls back to reading the remainder of the file only for formats whose dimension header can
/// legitimately sit past the initial probe (e.g. JPEGs with `>1 MiB` APP1/XMP metadata before SOF,
/// large-header EXR/HDR, or TIFFs with non-`.tif` extensions).
pub fn guid_only_image_size_from_file(path: &Path) -> Option<(u32, u32)> {
    use std::io::Read;
    const INITIAL_PROBE_LEN: usize = 4096;

    let mut file = std::fs::File::open(path).ok()?;
    let Some(cap) = guid_only_header_len(path) else {
        // TIFF files may store their IFD after image data, so read the whole file directly.
        let mut buf = Vec::new();
        file.read_to_end(&mut buf).ok()?;
        return guid_only_image_size(path, &buf);
    };

    let first_len = INITIAL_PROBE_LEN.min(cap);
    let mut buf = Vec::with_capacity(first_len);
    (&mut file)
        .take(first_len as u64)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.starts_with(b"8BPS")
        || path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("psd"))
    {
        return psd_dimensions(&buf);
    }
    if buf.starts_with(PNG_SIGNATURE) {
        return png_ihdr_dimensions(&buf);
    }
    let format = image::guess_format(&buf)
        .ok()
        .or_else(|| image::ImageFormat::from_path(path).ok())?;
    if let Some(dims) = image_dimensions_for_format(&buf, format) {
        return Some(dims);
    }
    if buf.len() < first_len || !can_dimensions_exceed_probe(format) {
        return None;
    }

    if cap > first_len {
        let remaining = (cap - first_len) as u64;
        let prev = buf.len();
        (&mut file).take(remaining).read_to_end(&mut buf).ok()?;
        if buf.len() == prev {
            return None;
        }
        if let Some(dims) = image_dimensions_for_format(&buf, format) {
            return Some(dims);
        }
        if buf.len() - prev < remaining as usize {
            return None;
        }
    }

    let prev = buf.len();
    file.read_to_end(&mut buf).ok()?;
    if buf.len() == prev {
        return None;
    }
    image_dimensions_for_format(&buf, format)
}

/// Normalizes non-standard TGA attribute-bit headers accepted by Unity but rejected by `image`:
/// - 24-bit truecolor TGAs with nonzero attribute bits (e.g. `0x08` on opaque RGB): clears the
///   low 4 attribute bits to `0`.
/// - 32-bit truecolor TGAs with partial attribute bits (`1..=7`, e.g. `0x01` written by some
///   exporters for BGRA8 specular maps): normalizes the low 4 bits to `8` so the full 8-bit alpha
///   channel is decoded as `Rgba8`.
pub(crate) fn patch_tga_alpha_bits(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < 18 || !matches!(bytes[2], 2 | 10) {
        return None;
    }
    let alpha_bits = bytes[17] & 0x0f;
    match bytes[16] {
        24 if alpha_bits != 0 => {
            let mut patched = bytes.to_vec();
            patched[17] &= !0x0f;
            Some(patched)
        }
        32 if (1..=7).contains(&alpha_bits) => {
            let mut patched = bytes.to_vec();
            patched[17] = (patched[17] & !0x0f) | 8;
            Some(patched)
        }
        _ => None,
    }
}

/// Whether an image of dimensions `(width, height)` has a measured auto-cubemap layout.
pub fn guid_only_cube_measured_dims(width: u32, height: u32) -> bool {
    cubemap::layout(width, height, 6).is_ok()
}

/// Whether an image whose `.meta` holds its GUID alone takes the texture importer's oldest
/// settings, which make it a cube map laid out automatically: only where that layout is measured
/// for its size ([`cubemap::UnmeasuredAutoCubemap`]); one whose size its header does not give, or
/// of another aspect, keeps the new-asset settings, as before (the runtime warns). One rule for the
/// import, the importer's settings and the sections written (tests/projects/guidonlymetas aspect.*).
pub fn guid_only_cube_measured(source: &Path, bytes: &[u8]) -> bool {
    guid_only_image_size(source, bytes).is_some_and(|(w, h)| guid_only_cube_measured_dims(w, h))
}

/// The screen gamma a PNG's gamma is corrected for, 2.2 in the PNG fixed point (gamma x 100000).
const PNG_SCREEN_GAMMA: f64 = 220_000.0;
/// The PNG fixed point's one.
const PNG_FP_1: f64 = 100_000.0;
/// How far from one (in the fixed point) the product of the file's and the screen's gamma must be
/// for a correction to apply: 5%.
const PNG_GAMMA_THRESHOLD: f64 = 5_000.0;
/// The gAMA values libpng accepts (x 100000); others are ignored (gamma.Gamma0, gamma.Gamma10).
const PNG_GAMMA_RANGE: std::ops::RangeInclusive<u32> = 16..=625_000_000;

/// The exponent a PNG's samples are raised to for its gamma `file_gamma` (the gAMA value x 100000;
/// an sRGB chunk stands for 45455), or `None` where none applies: a gamma libpng rejects
/// ([`PNG_GAMMA_RANGE`]), or one whose correction for the 2.2 screen gamma is within 5% of none.
/// The exponent is 1 / (file x screen), rounded in the PNG fixed point, as libpng computes it
/// (matches the Unity 6000.0.71f1 Editor for every 8-bit value at the gammas 1.0, 0.5, 2.2, 0.43,
/// 0.47, 0.45455, 0, 0.0001, and with an sRGB chunk, tests/projects/textureplatforms gamma.*; the
/// range's upper end is libpng's, unmeasured).
pub(super) fn png_gamma_exponent(file_gamma: u32) -> Option<f64> {
    if !PNG_GAMMA_RANGE.contains(&file_gamma) {
        return None;
    }
    let product = (PNG_SCREEN_GAMMA * f64::from(file_gamma) / PNG_FP_1 + 0.5).floor();
    if (product - PNG_FP_1).abs() <= PNG_GAMMA_THRESHOLD {
        return None;
    }
    let fixed = (1e15 / f64::from(file_gamma) / PNG_SCREEN_GAMMA + 0.5).floor();
    Some(fixed / PNG_FP_1)
}

/// The gamma an sRGB chunk stands for (1 / 2.2 in the PNG fixed point).
const PNG_SRGB_GAMMA: u32 = 45_455;

/// The gamma a PNG file declares before its palette and image data (x 100000): an sRGB chunk's,
/// which wins over a gAMA chunk on either side of it, else the first gAMA chunk's value. A chunk
/// after the palette is out of place and ignored, as libpng ignores it (gamma.Gamma100000Late;
/// an sRGB chunk there unmeasured).
fn png_file_gamma(bytes: &[u8]) -> Option<u32> {
    const SIGNATURE: usize = 8;
    let mut at = SIGNATURE;
    let mut gama = None;
    while let Some(header) = bytes.get(at..at + 8) {
        let len = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        let kind = &header[4..8];
        if kind == b"PLTE" || kind == b"IDAT" || kind == b"IEND" {
            break;
        }
        let data = bytes.get(at + 8..(at + 8).checked_add(len)?)?;
        match kind {
            b"sRGB" => return Some(PNG_SRGB_GAMMA),
            b"gAMA" if gama.is_none() && len == 4 => {
                gama = Some(u32::from_be_bytes(data.try_into().unwrap()))
            }
            _ => {}
        }
        at += 12 + len;
    }
    gama
}

/// `sample` of `max` (255 or 65535) raised to `exponent`, as the nearest byte; 0 and `max` stay.
fn gamma_corrected(sample: u16, max: u16, exponent: f64) -> u8 {
    if sample == 0 {
        return 0;
    }
    if sample >= max {
        return 255;
    }
    (255.0 * (f64::from(sample) / f64::from(max)).powf(exponent) + 0.5).floor() as u8
}

/// A PNG's pixels as RGBA bytes with its gamma applied to the colour (not the alpha): an 8-bit
/// image through a table of its 256 values, a 16-bit one at 16 bits before narrowing (matches the
/// Unity 6000.0.71f1 Editor, tests/projects/textureplatforms gamma.Gamma100000Deep; the 256 values
/// it holds are measured, the rounding of the others between them is not).
fn png_with_gamma(image: image::DynamicImage, exponent: f64) -> Vec<u8> {
    use image::DynamicImage::{ImageLuma16, ImageLumaA16, ImageRgb16, ImageRgba16};
    if matches!(
        image,
        ImageLuma16(_) | ImageLumaA16(_) | ImageRgb16(_) | ImageRgba16(_)
    ) {
        let table: Vec<u8> = (0..=u16::MAX)
            .map(|v| gamma_corrected(v, u16::MAX, exponent))
            .collect();
        let deep = image.into_rgba16().into_raw();
        let mut data = Vec::with_capacity(deep.len());
        for pixel in deep.chunks_exact(4) {
            for &c in &pixel[..3] {
                data.push(table[usize::from(c)]);
            }
            data.push(narrow_u16(pixel[3]));
        }
        return data;
    }
    let table: Vec<u8> = (0..=255u16)
        .map(|v| gamma_corrected(v, 255, exponent))
        .collect();
    let mut data = image.into_rgba8().into_raw();
    for pixel in data.chunks_exact_mut(4) {
        for c in &mut pixel[..3] {
            *c = table[usize::from(*c)];
        }
    }
    data
}

/// Decodes an image file; `remove_matte` applies to Photoshop files ([`psd::decode`]),
/// `png_gamma` to PNG files ([`png_gamma_exponent`]).
pub(super) fn decode(
    source: &Path,
    bytes: &[u8],
    remove_matte: bool,
    png_gamma: bool,
) -> Result<Image> {
    if is_git_lfs_pointer(bytes) {
        return Err(GitLfsPointerError.into());
    }
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if bytes.starts_with(b"8BPS") || (ext == "psd" && !bytes.is_empty()) {
        // Photoshop: Unity imports the flattened image.
        let (width, height, data) = psd::decode(bytes, remove_matte)?;
        return Ok(Image {
            width,
            height,
            format: TextureFormat::Rgba8,
            data,
        });
    }
    // The content decides (some projects have JPEGs named `.png`), the extension is the fallback.
    let format = match image::guess_format(bytes) {
        Ok(format) => format,
        Err(_) => match image::ImageFormat::from_extension(&ext) {
            Some(format) => format,
            None => bail!("unrecognized image format"),
        },
    };
    if format == image::ImageFormat::Tiff
        && let Some((width, height, data)) = tiff_samples::decode(bytes)?
    {
        return Ok(Image {
            width,
            height,
            format: TextureFormat::Rgba8,
            data,
        });
    }
    let exponent = if png_gamma && format == image::ImageFormat::Png {
        png_file_gamma(bytes).and_then(png_gamma_exponent)
    } else {
        None
    };
    let image = match image::load_from_memory_with_format(bytes, format) {
        Ok(image) => image,
        // The image crate reads only RGB(A) EXR layers; Unity also imports single-channel and
        // luminance ones.
        Err(_) if format == image::ImageFormat::OpenExr => return decode_exr_channels(bytes),
        // Nor colour-mapped TGA, nor truecolor TGA with non-standard attribute bits.
        Err(e) if format == image::ImageFormat::Tga => {
            if let Some(patched) = patch_tga_alpha_bits(bytes) {
                image::load_from_memory_with_format(&patched, format)?
            } else {
                return decode_color_mapped_tga(bytes).ok_or(e).map_err(Into::into);
            }
        }
        Err(e) => return Err(e.into()),
    };
    let (width, height) = (image.width(), image.height());
    Ok(match image {
        image::DynamicImage::ImageRgb32F(_) | image::DynamicImage::ImageRgba32F(_) => {
            let rgba = image.into_rgba32f();
            let mut data = Vec::with_capacity(rgba.len() * 4);
            for v in rgba.into_raw() {
                data.extend_from_slice(&v.to_le_bytes());
            }
            Image {
                width,
                height,
                format: TextureFormat::Rgba32F,
                data,
            }
        }
        _ => Image {
            width,
            height,
            format: TextureFormat::Rgba8,
            data: match exponent {
                Some(exponent) => png_with_gamma(image, exponent),
                None => image.into_rgba8().into_raw(),
            },
        },
    })
}

/// An EXR of any channel layout: R, G, B, A by name (`Y` for luminance, else the first channel
/// stands for red); missing colour channels are 0 (grey when only `Y`), missing alpha is 1.
fn decode_exr_channels(bytes: &[u8]) -> Result<Image> {
    use exr::prelude::{ReadChannels, ReadLayers};
    let image = exr::prelude::read()
        .no_deep_data()
        .largest_resolution_level()
        .all_channels()
        .first_valid_layer()
        .all_attributes()
        .from_buffered(std::io::Cursor::new(bytes))?;
    let layer = &image.layer_data;
    let (width, height) = (layer.size.width(), layer.size.height());
    let channels = &layer.channel_data.list;
    let find = |name: &str| channels.iter().find(|c| c.name.eq_case_insensitive(name));
    let luma = find("Y");
    let red = find("R").or(luma).or(channels.first());
    let (green, blue) = match (find("G"), find("B")) {
        (None, None) if luma.is_some() => (luma, luma),
        found => found,
    };
    let alpha = find("A");
    let mut data = Vec::with_capacity(width * height * 16);
    for i in 0..width * height {
        let sample = |c: Option<&exr::prelude::AnyChannel<exr::prelude::FlatSamples>>, default| {
            c.map_or(default, |c| c.sample_data.value_by_flat_index(i).to_f32())
        };
        for v in [
            sample(red, 0.0),
            sample(green, 0.0),
            sample(blue, 0.0),
            sample(alpha, 1.0),
        ] {
            data.extend_from_slice(&v.to_le_bytes());
        }
    }
    Ok(Image {
        width: width as u32,
        height: height as u32,
        format: TextureFormat::Rgba32F,
        data,
    })
}

/// A colour-mapped TGA (image type 1, or 9 when RLE-compressed) with 8- or 16-bit indices into a
/// 15/16/24/32-bit palette. `None` when the file is not one (or is truncated).
fn decode_color_mapped_tga(bytes: &[u8]) -> Option<Image> {
    let header = bytes.get(..18)?;
    let u16_at = |i: usize| u16::from_le_bytes([header[i], header[i + 1]]) as usize;
    let (id_len, map_type, image_type) = (header[0] as usize, header[1], header[2]);
    let (map_first, map_len, entry_bits) = (u16_at(3), u16_at(5), header[7] as usize);
    let (width, height, index_bits, descriptor) = (u16_at(12), u16_at(14), header[16], header[17]);
    if map_type != 1
        || !matches!(image_type, 1 | 9)
        || !matches!(index_bits, 8 | 16)
        || width == 0
        || height == 0
    {
        return None;
    }
    let entry_bytes = entry_bits.div_ceil(8);
    let palette_bytes = bytes.get(18 + id_len..18 + id_len + map_len * entry_bytes)?;
    let palette: Vec<[u8; 4]> = palette_bytes
        .chunks_exact(entry_bytes)
        .map(|e| match entry_bytes {
            4 => [e[2], e[1], e[0], e[3]],
            3 => [e[2], e[1], e[0], 255],
            _ => {
                // ARRRRRGG GGGBBBBB, little-endian.
                let v = u16::from_le_bytes([e[0], e[1]]);
                let c = |shift: u16| (((v >> shift) & 31) * 255 / 31) as u8;
                [c(10), c(5), c(0), 255]
            }
        })
        .collect();
    let mut data = &bytes[18 + id_len + map_len * entry_bytes..];
    let index_bytes = index_bits as usize / 8;
    let read_index = |data: &mut &[u8]| -> Option<usize> {
        let (index, rest) = data.split_at_checked(index_bytes)?;
        *data = rest;
        let index = if index_bytes == 1 {
            index[0] as usize
        } else {
            u16::from_le_bytes([index[0], index[1]]) as usize
        };
        index.checked_sub(map_first)
    };
    let mut pixels: Vec<[u8; 4]> = Vec::with_capacity(width * height);
    while pixels.len() < width * height {
        let (count, repeat) = if image_type == 9 {
            let (&packet, rest) = data.split_first()?;
            data = rest;
            ((packet & 0x7f) as usize + 1, packet & 0x80 != 0)
        } else {
            (width * height, false)
        };
        if repeat {
            let color = *palette.get(read_index(&mut data)?)?;
            pixels.extend(std::iter::repeat_n(color, count));
        } else {
            for _ in 0..count {
                pixels.push(*palette.get(read_index(&mut data)?)?);
            }
        }
    }
    pixels.truncate(width * height);
    // Rows are bottom-up unless descriptor bit 5 says top-down.
    if descriptor & 0x20 == 0 {
        pixels = pixels.chunks(width).rev().flatten().copied().collect();
    }
    Some(Image {
        width: width as u32,
        height: height as u32,
        format: TextureFormat::Rgba8,
        data: pixels.into_iter().flatten().collect(),
    })
}
