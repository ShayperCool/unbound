//! Android texture import policy, content-addressed compression and staging.
use super::{
    PackedAssetEntry, PackedSecondaryTexture, PackedSpriteMeta, PackedTextureMeta,
    android_incremental, hash_len_prefixed,
};
use crate::pack::textures::{
    ANDROID_TEXTURE_META_POLICY, encode_hdr_subresources_rgba16f, flatten_imported_subresources,
    hdr_encoding_tag, is_all_subresources_opaque, orient_subresource_for_block_compression,
    parse_texture_meta,
};
use crate::pack::{replace_packed_paths, resolve_unity_source_path};
use anyhow::{Result, bail};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use unbound_assets::Importer;
use unbound_project::Project;

/// Computes the Android `.utex` / `.skip` cache key using length-framed fields, producer source
/// identity, `TextureImporter::VERSION`, and project color-space (`gamma`) / lighting flags.
#[allow(clippy::too_many_arguments)]
fn android_tex_cache_key(
    cache_version: u32,
    utex_format_version: u32,
    importer_version: u32,
    source_identity: &str,
    mode_tag: &str,
    ext_lower: &str,
    flags: &[u8],
    max_size: u32,
    source_hash: &str,
    meta_bytes: &[u8],
) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&cache_version.to_le_bytes());
    hasher.update(&utex_format_version.to_le_bytes());
    hasher.update(&importer_version.to_le_bytes());
    hash_len_prefixed(&mut hasher, source_identity.as_bytes());
    hash_len_prefixed(&mut hasher, mode_tag.as_bytes());
    hash_len_prefixed(&mut hasher, ext_lower.as_bytes());
    hash_len_prefixed(&mut hasher, flags);
    hasher.update(&max_size.to_le_bytes());
    hash_len_prefixed(&mut hasher, source_hash.as_bytes());
    hash_len_prefixed(&mut hasher, meta_bytes);
    hasher.finalize().to_hex().to_string()
}

/// Reads compact `TextureImporter` settings and sprite slices from `<asset>.meta` so Android can
/// import textures and sprites without unpacking `.meta` files on device.
pub fn parse_packed_texture_meta(
    asset_path: &Path,
    lighting: unbound_compat::LightingEncodings,
) -> Option<PackedTextureMeta> {
    let parsed = parse_texture_meta(asset_path, lighting, ANDROID_TEXTURE_META_POLICY)?;
    Some(PackedTextureMeta {
        srgb: parsed.srgb,
        filter_mode: parsed.filter_mode,
        wrap_u: parsed.wrap_u,
        wrap_v: parsed.wrap_v,
        wrap_w: parsed.wrap_w,
        aniso_level: parsed.aniso_level,
        readable: parsed.readable,
        alpha_is_transparency: parsed.alpha_is_transparency,
        is_cubemap: parsed.is_cubemap,
        mipmaps: parsed.mipmaps,
        usage_mode: parsed.usage_mode,
        ignore_mipmap_limit: parsed.ignore_mipmap_limit,
        sprites: parsed
            .sprites
            .into_iter()
            .map(|s| PackedSpriteMeta {
                file_id: s.file_id,
                name: s.name,
                sprite_id: s.sprite_id,
                rect: s.rect,
                pivot: s.pivot,
                border: s.border,
                pixels_per_unit: s.pixels_per_unit,
                mesh_type: s.mesh_type,
                polygon: s.polygon,
            })
            .collect(),
        secondary_textures: parsed
            .secondary_textures
            .into_iter()
            .map(|t| PackedSecondaryTexture {
                name: t.name,
                guid: t.guid,
            })
            .collect(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AndroidTextureCompression {
    /// Follows `ProjectSettings/ProjectSettings.asset`
    /// `m_BuildTargetDefaultTextureCompressionFormat` for `"Android"` (ASTC when configured
    /// to `3` (`ASTC`) or `0` (`Unknown`), ETC2 when configured to `1` / `2` or unset —
    /// matching Unity 6000.0.71f1).
    Auto,
    Etc2,
    Astc4x4,
    Astc5x5,
    Astc6x6,
    Astc8x8,
    Astc10x10,
    Astc12x12,
    AstcAuto,
    None,
}

impl AndroidTextureCompression {
    pub fn parse(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" | "project" => Ok(Self::Auto),
            "etc2" | "etc" => Ok(Self::Etc2),
            "astc" | "astc_auto" | "astc-auto" => Ok(Self::AstcAuto),
            "astc4x4" | "astc_4x4" | "astc-4x4" => Ok(Self::Astc4x4),
            "astc5x5" | "astc_5x5" | "astc-5x5" => Ok(Self::Astc5x5),
            "astc6x6" | "astc_6x6" | "astc-6x6" => Ok(Self::Astc6x6),
            "astc8x8" | "astc_8x8" | "astc-8x8" => Ok(Self::Astc8x8),
            "astc10x10" | "astc_10x10" | "astc-10x10" => Ok(Self::Astc10x10),
            "astc12x12" | "astc_12x12" | "astc-12x12" => Ok(Self::Astc12x12),
            "none" | "off" | "rgba" => Ok(Self::None),
            other => bail!(
                "unsupported Android texture compression '{other}' (expected auto, etc2, astc, astc4x4, astc5x5, astc6x6, astc8x8, astc10x10, astc12x12, or none)"
            ),
        }
    }

    /// Resolves [`Self::Auto`] against `ProjectSettings/ProjectSettings.asset`
    /// `m_BuildTargetDefaultTextureCompressionFormat` for `"Android"` (Unity 6000.0.71f1):
    /// `3` (`ASTC`) or `0` (`Unknown`) -> [`Self::AstcAuto`]; `1` (`ETC`), `2` (`ETC2`), or
    /// unset -> [`Self::Etc2`].
    pub fn resolve_for_project(
        self,
        project_compression: &unbound_assets::texture::ProjectCompression,
    ) -> Self {
        match self {
            Self::Auto => {
                if project_compression.is_android_astc_default("Android") {
                    Self::AstcAuto
                } else {
                    Self::Etc2
                }
            }
            other => other,
        }
    }

    fn cache_tag(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Etc2 => "etc2",
            Self::Astc4x4 => "astc4x4",
            Self::Astc5x5 => "astc5x5",
            Self::Astc6x6 => "astc6x6",
            Self::Astc8x8 => "astc8x8",
            Self::Astc10x10 => "astc10x10",
            Self::Astc12x12 => "astc12x12",
            Self::AstcAuto => "astc",
            Self::None => "none",
        }
    }
}

/// Parsed Android `TextureImporter` metadata controlling downscaling, NPOT scaling, opacity,
/// block format selection, and host import routing.
#[derive(Debug, Clone)]
struct AndroidTextureMeta {
    settings: unbound_assets::texture::TextureSettings,
    has_meta: bool,
    dilate: bool,
    requires_host_import: bool,
}

impl AndroidTextureMeta {
    fn from_meta_bytes(meta_bytes: &[u8], oldest_measured: bool) -> Self {
        let parsed = if meta_bytes.is_empty() {
            None
        } else {
            std::str::from_utf8(meta_bytes)
                .ok()
                .and_then(|text| unbound_yaml::parse_meta_value(text).ok())
        };
        let has_meta = parsed.is_some();
        let val = parsed.unwrap_or(unbound_yaml::Value::Null);
        let settings = unbound_assets::texture::TextureSettings::read_measured(
            &val,
            "Android",
            oldest_measured,
        );
        let dilate = settings.alpha_is_transparency && settings.format_alpha != Some(false);
        let requires_host_import = settings.shape
            != unbound_assets::texture::TextureShape::Texture2D
            || matches!(
                settings.texture_type,
                unbound_assets::texture::TextureType::Lightmap
                    | unbound_assets::texture::TextureType::Shadowmask
                    | unbound_assets::texture::TextureType::DirectionalLightmap
                    | unbound_assets::texture::TextureType::Cookie
                    | unbound_assets::texture::TextureType::SingleChannel
            )
            || (settings.texture_type == unbound_assets::texture::TextureType::NormalMap
                && (settings.normal_from_height.is_some() || settings.flip_green))
            || settings.alpha_source == unbound_assets::texture::AlphaSource::FromGrayScale
            || settings.remove_matte;
        Self {
            settings,
            has_meta,
            dilate,
            requires_host_import,
        }
    }

    #[cfg(test)]
    fn read(source_path: &Path) -> Self {
        Self::read_measured(source_path, false)
    }

    #[cfg(test)]
    fn read_measured(source_path: &Path, oldest_measured: bool) -> Self {
        let meta_path = PathBuf::from(format!("{}.meta", source_path.display()));
        let meta_bytes = fs::read(&meta_path).unwrap_or_default();
        Self::from_meta_bytes(&meta_bytes, oldest_measured)
    }

    /// True when Unity's Android import contract discards alpha (normal maps encoded XYZ via
    /// `NORMALMAP_PLAIN`, `AlphaSource::None` on non-lighting textures, or explicit alpha-less
    /// target formats like `ETC2_RGB`/`RGB24`).
    ///
    /// Preserves alpha for `Lightmap` (RGBM multiplier), `Shadowmask` (4th occlusion channel),
    /// `DirectionalLightmap`, and explicit alpha-bearing formats (including legacy `ASTC_RGBA_*`).
    fn force_opaque(&self) -> bool {
        use unbound_assets::texture::{AlphaSource, TextureType};
        match self.settings.texture_type {
            TextureType::NormalMap => return true,
            TextureType::Lightmap | TextureType::Shadowmask | TextureType::DirectionalLightmap => {
                return false;
            }
            _ => {}
        }
        self.settings.format_alpha == Some(false)
            || (self.settings.alpha_source == AlphaSource::None
                && self.settings.format_alpha != Some(true))
    }

    /// True for non-color / baked textures (normal maps, lightmaps, shadowmasks, cookies, single
    /// channel) that should always be packed as `.utex` rather than leaking raw `.png` payloads.
    fn is_baked_or_data_texture(&self) -> bool {
        matches!(
            self.settings.texture_type,
            unbound_assets::texture::TextureType::NormalMap
                | unbound_assets::texture::TextureType::Lightmap
                | unbound_assets::texture::TextureType::Shadowmask
                | unbound_assets::texture::TextureType::DirectionalLightmap
                | unbound_assets::texture::TextureType::Cookie
                | unbound_assets::texture::TextureType::SingleChannel
        )
    }

    fn effective_max_size(&self) -> Option<u32> {
        (self.has_meta && self.settings.max_size >= 16).then_some(self.settings.max_size)
    }
}

/// Reads `(uncompressed, dilate_alpha, max_size)` from `<asset>.meta` using the shared
/// `TextureImporter` `.meta` parser in `unbound_assets::texture::TextureSettings`.
#[cfg(test)]
fn texture_meta_compression_flags(source_path: &Path) -> (bool, bool, Option<u32>) {
    let meta = AndroidTextureMeta::read(source_path);
    if !meta.has_meta {
        return (false, false, None);
    }
    (
        meta.settings.uncompressed,
        meta.dilate,
        meta.effective_max_size(),
    )
}

/// Minimum texel area required before applying mobile block compression so tiny icons/strips
/// (e.g., 1×37 gradients or 8×8 icons) stay compact PNGs instead of paying `.utex` header overhead.
const MIN_ANDROID_BLOCK_COMPRESS_PIXELS: u64 = 256;

/// Maps an explicit mobile Unity `TextureImporterFormat` code (from Android `.meta` overrides)
/// to its exact `.utex` v3 LDR block-compressed format without altering the authored ASTC block
/// footprint.
///
/// Preserves Unity's normal-map contract by rejecting alpha-bearing ETC2 overrides on normal maps
/// (which encode XYZ into opaque channels).
fn explicit_android_block_format(
    explicit_format: Option<i64>,
    texture_type: unbound_assets::texture::TextureType,
) -> Option<unbound_bundle::utex::UtexFormat> {
    use unbound_bundle::utex::UtexFormat;
    match explicit_format? {
        // ETC_RGB4 (34), ETC2_RGB (45), ETC_RGB4Crunched (64)
        34 | 45 | 64 => Some(UtexFormat::Etc2Rgb8),
        // ETC2_RGBA1 (46), ETC2_RGBA8 (47), ETC2_RGBA8Crunched (65)
        46 | 47 | 65 if texture_type != unbound_assets::texture::TextureType::NormalMap => {
            Some(UtexFormat::Etc2Rgba8)
        }
        // ASTC LDR square footprints (48..=53) and legacy ASTC_RGBA_* (54..=59).
        48 | 54 => Some(UtexFormat::Astc4x4),
        49 | 55 => Some(UtexFormat::Astc5x5),
        50 | 56 => Some(UtexFormat::Astc6x6),
        51 | 57 => Some(UtexFormat::Astc8x8),
        52 | 58 => Some(UtexFormat::Astc10x10),
        53 | 59 => Some(UtexFormat::Astc12x12),
        _ => None,
    }
}

/// Maps an explicit Unity `TextureImporterFormat` HDR ASTC override (`ASTC_HDR_4x4..12x12`,
/// codes `66..=71`) to its exact `.utex` v3 HDR block format.
fn explicit_android_hdr_block_format(
    explicit_format: Option<i64>,
) -> Option<unbound_bundle::utex::UtexFormat> {
    use unbound_bundle::utex::UtexFormat;
    match explicit_format? {
        66 => Some(UtexFormat::AstcHdr4x4),
        67 => Some(UtexFormat::AstcHdr5x5),
        68 => Some(UtexFormat::AstcHdr6x6),
        69 => Some(UtexFormat::AstcHdr8x8),
        70 => Some(UtexFormat::AstcHdr10x10),
        71 => Some(UtexFormat::AstcHdr12x12),
        _ => None,
    }
}

/// Matches Unity 6000.0.71f1's Android mipmapped-NPOT eligibility rule: non-power-of-two textures
/// with mipmaps enabled (`enableMipMap: 1`, `nPOTScale: 0`) remain uncompressed (both LDR and
/// HDR), while mipless NPOT textures (`enableMipMap: 0`, e.g. Sprites) may block-compress.
fn android_npot_mipmap_blocks_compression(width: u32, height: u32, mipmaps: bool) -> bool {
    mipmaps && (!width.is_power_of_two() || !height.is_power_of_two())
}

/// Maps `TextureSettings` to the ASTC channel swizzle mode expected by `astc::Encoder`:
/// `1` = SingleChannel Red (`RRR1`), `2` = SingleChannel Alpha (`000A`), `0` = RGBA.
fn android_astc_channel(settings: &unbound_assets::texture::TextureSettings) -> u8 {
    if settings.texture_type == unbound_assets::texture::TextureType::SingleChannel {
        if settings.single_channel_component == 1 {
            1
        } else {
            2
        }
    } else {
        0
    }
}

/// Resolves Unity 6000.0.71f1's exact target LDR block format for an Android texture from the
/// effective build compression mode, explicit Android `.meta` override, `textureCompression`
/// tier (`0` Uncompressed, `1` Normal, `2` High, `3` Low), opacity, and `textureType`.
///
/// Matches the Unity 6000.0.71f1 Editor (`tests/projects/texturecompression`):
/// - Explicit `.meta` Android overrides (`ASTC_4x4..12x12`, legacy `ASTC_RGBA_*`, `ETC`/`ETC2`)
///   are preserved verbatim without upgrading or downgrading the block footprint; unsupported
///   explicit formats (e.g. `EAC_R`, `EAC_RG`, or alpha-bearing ETC2 on a `NormalMap`) stay
///   lossless uncompressed (`None`) rather than falling through to automatic lossy compression.
/// - Automatic under ASTC (`AstcAuto`): `Compressed` (`1`, including NormalMaps, Sprites, Default,
///   SingleChannel) -> `Astc6x6`, `CompressedHQ` (`2`) -> `Astc4x4`, `CompressedLQ` (`3`) ->
///   `Astc8x8`, `Uncompressed` (`0`) or `Cookie` -> `None`.
/// - Automatic under ETC/ETC2 (`Etc2`): `SingleChannel` and `Cookie` stay lossless uncompressed
///   (`None`); opaque / NormalMap -> `Etc2Rgb8`; alpha -> `Etc2Rgba8`.
/// - Fixed CLI ASTC overrides (`Astc4x4..Astc12x12`) honor `textureCompression: 0` and `Cookie`
///   when no explicit `.meta` override is authored.
fn resolve_android_target_block_format(
    mode: AndroidTextureCompression,
    opaque: bool,
    explicit_format: Option<i64>,
    compression_tier: i32,
    texture_type: unbound_assets::texture::TextureType,
) -> Option<unbound_bundle::utex::UtexFormat> {
    use unbound_assets::texture::TextureType;
    use unbound_bundle::utex::UtexFormat;

    match mode {
        AndroidTextureCompression::None => None,
        AndroidTextureCompression::Auto | AndroidTextureCompression::Etc2 => {
            if explicit_format.is_some() {
                return explicit_android_block_format(explicit_format, texture_type);
            }
            if compression_tier == 0
                || matches!(
                    texture_type,
                    TextureType::SingleChannel | TextureType::Cookie
                )
            {
                return None;
            }
            if opaque {
                Some(UtexFormat::Etc2Rgb8)
            } else {
                Some(UtexFormat::Etc2Rgba8)
            }
        }
        AndroidTextureCompression::AstcAuto => {
            if explicit_format.is_some() {
                return explicit_android_block_format(explicit_format, texture_type);
            }
            if texture_type == TextureType::Cookie {
                return None;
            }
            match compression_tier {
                0 => None,
                // High Quality: 4x4 (8 bpp).
                2 => Some(UtexFormat::Astc4x4),
                // Low Quality: 8x8 (2 bpp).
                3 => Some(UtexFormat::Astc8x8),
                // Normal Quality (default, including NormalMap/Sprite/Default/SingleChannel):
                // 6x6 (3.56 bpp), matching Unity 6000.0.71f1 AndroidASTC.
                _ => Some(UtexFormat::Astc6x6),
            }
        }
        AndroidTextureCompression::Astc4x4
        | AndroidTextureCompression::Astc5x5
        | AndroidTextureCompression::Astc6x6
        | AndroidTextureCompression::Astc8x8
        | AndroidTextureCompression::Astc10x10
        | AndroidTextureCompression::Astc12x12 => {
            if (compression_tier == 0 || texture_type == TextureType::Cookie)
                && explicit_format.is_none()
            {
                return None;
            }
            Some(match mode {
                AndroidTextureCompression::Astc4x4 => UtexFormat::Astc4x4,
                AndroidTextureCompression::Astc5x5 => UtexFormat::Astc5x5,
                AndroidTextureCompression::Astc6x6 => UtexFormat::Astc6x6,
                AndroidTextureCompression::Astc8x8 => UtexFormat::Astc8x8,
                AndroidTextureCompression::Astc10x10 => UtexFormat::Astc10x10,
                AndroidTextureCompression::Astc12x12 => UtexFormat::Astc12x12,
                _ => unreachable!(),
            })
        }
    }
}

/// Selects the Android block-compressed `.utex` format for 4-aligned / block-aligned 2D textures
/// (including all power-of-two textures `16..4096`), matching Unity 6000.0.71f1's exact format
/// selection without ever downgrading ASTC 6×6 to 8×8 or upgrading ASTC 6×6 to 4×4 on POT sizes.
///
/// Non-4-aligned and non-block-aligned NPOT textures (e.g., `301×151` sprites) return `None` here
/// so [`select_android_npot_block_format`] handles them with the NPOT PNG-vs-UTEX size check.
fn select_android_block_format(
    mode: AndroidTextureCompression,
    width: u32,
    height: u32,
    opaque: bool,
    explicit_format: Option<i64>,
    compression_tier: i32,
    texture_type: unbound_assets::texture::TextureType,
) -> Option<unbound_bundle::utex::UtexFormat> {
    use unbound_bundle::utex::UtexFormat;

    let area = u64::from(width) * u64::from(height);
    if area < MIN_ANDROID_BLOCK_COMPRESS_PIXELS || width < 4 || height < 4 {
        return None;
    }
    let fmt = resolve_android_target_block_format(
        mode,
        opaque,
        explicit_format,
        compression_tier,
        texture_type,
    )?;
    let aligned_4 = width % 4 == 0 && height % 4 == 0;
    let bd = fmt.block_dim();
    let aligned_block = width >= bd && height >= bd && width % bd == 0 && height % bd == 0;
    match fmt {
        UtexFormat::Etc2Rgb8 | UtexFormat::Etc2Rgba8 => aligned_4.then_some(fmt),
        // ASTC natively encodes partial edge blocks (including POT dimensions like 512/1024/2048
        // for ASTC 5x5 / 6x6 / 10x10 / 12x12); `unbound-render`'s `resolve_block_packet` uploads
        // ASTC natively for any positive `(width, height)` when `TEXTURE_COMPRESSION_ASTC` is
        // supported, and safely software-decodes to exact logical `(width, height)` RGBA8 when
        // ASTC hardware support is absent.
        _ => (aligned_4 || aligned_block).then_some(fmt),
    }
}

/// Selects a mobile block-compressed `.utex` format for non-4-aligned / non-block-aligned (NPOT)
/// 2D textures (such as `Sprite`, `Gui`, and `nPOTScale: 0` textures with `textureCompression != 0`).
///
/// `unbound-render`'s `resolve_block_packet` checks `can_upload_blocks`: ASTC uploads natively for
/// any positive `(width, height)` whenever `TEXTURE_COMPRESSION_ASTC` is supported (software-decoding
/// via `decode_blocks_mobile` only when ASTC is absent), whereas ETC2 still requires 4×4-aligned
/// dimensions (`width % 4 == 0 && height % 4 == 0` and `TEXTURE_COMPRESSION_ETC2`) and transparently
/// software-decodes unaligned packets to exact logical `(width, height)` RGBA8 before calling
/// `wgpu::Device::create_texture`, preserving exact Sprite rects, PPU, and 9-slice borders.
fn select_android_npot_block_format(
    mode: AndroidTextureCompression,
    width: u32,
    height: u32,
    opaque: bool,
    explicit_format: Option<i64>,
    compression_tier: i32,
    texture_type: unbound_assets::texture::TextureType,
) -> Option<unbound_bundle::utex::UtexFormat> {
    if width < 4
        || height < 4
        || u64::from(width) * u64::from(height) < MIN_ANDROID_BLOCK_COMPRESS_PIXELS
    {
        return None;
    }
    resolve_android_target_block_format(
        mode,
        opaque,
        explicit_format,
        compression_tier,
        texture_type,
    )
}

/// Encodes one RGBA8 2D subresource into the selected mobile `.utex` block format using the
/// requested ASTC channel swizzle (`0` = RGBA, `1` = SingleChannel Red `RRR1`,
/// `2` = SingleChannel Alpha `000A`).
/// Returns `None` if input dimensions do not match or block encoding fails, so callers never
/// write raw RGBA bytes under a compressed `.utex` format tag.
fn compress_android_block_slice_channel(
    fmt: unbound_bundle::utex::UtexFormat,
    rgba: &[u8],
    width: u32,
    height: u32,
    compression_quality: i32,
    astc_channel: u8,
) -> Option<Vec<u8>> {
    use unbound_bundle::utex::UtexFormat;
    if width == 0 || height == 0 {
        return None;
    }
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if rgba.len() < expected {
        return None;
    }
    match fmt {
        UtexFormat::Etc2Rgb8 => Some(unbound_assets::texture::compress_etc2_rgb8(
            rgba, width, height,
        )),
        UtexFormat::Etc2Rgba8 => Some(unbound_assets::texture::compress_etc2_rgba8(
            rgba, width, height,
        )),
        UtexFormat::Astc4x4 => {
            if astc_channel == 0 {
                Some(
                    unbound_assets::texture::compress_astc_rgba(
                        rgba,
                        width,
                        height,
                        4,
                        compression_quality,
                    )
                    .unwrap_or_else(|| {
                        unbound_assets::texture::compress_astc_4x4(rgba, width, height)
                    }),
                )
            } else {
                unbound_assets::texture::compress_astc_rgba_channel(
                    rgba,
                    width,
                    height,
                    4,
                    compression_quality,
                    astc_channel,
                )
            }
        }
        UtexFormat::Astc5x5 => unbound_assets::texture::compress_astc_rgba_channel(
            rgba,
            width,
            height,
            5,
            compression_quality,
            astc_channel,
        ),
        UtexFormat::Astc6x6 => unbound_assets::texture::compress_astc_rgba_channel(
            rgba,
            width,
            height,
            6,
            compression_quality,
            astc_channel,
        ),
        UtexFormat::Astc8x8 => unbound_assets::texture::compress_astc_rgba_channel(
            rgba,
            width,
            height,
            8,
            compression_quality,
            astc_channel,
        ),
        UtexFormat::Astc10x10 => unbound_assets::texture::compress_astc_rgba_channel(
            rgba,
            width,
            height,
            10,
            compression_quality,
            astc_channel,
        ),
        UtexFormat::Astc12x12 => unbound_assets::texture::compress_astc_rgba_channel(
            rgba,
            width,
            height,
            12,
            compression_quality,
            astc_channel,
        ),
        _ => None,
    }
}

/// Encodes one RGBA8 2D subresource into the selected mobile `.utex` block format (RGBA channel
/// swizzle `0`).
#[cfg(test)]
fn compress_android_block_slice(
    fmt: unbound_bundle::utex::UtexFormat,
    rgba: &[u8],
    width: u32,
    height: u32,
    compression_quality: i32,
) -> Option<Vec<u8>> {
    compress_android_block_slice_channel(fmt, rgba, width, height, compression_quality, 0)
}

/// Builds the Unity-compatible 2D RGBA8 mip chain for Android `.utex` packing using the exact
/// `TextureImporter` mipmap settings (`enableMipMap`, `sRGBTexture`, `mipmapFilter`,
/// `borderMipmap`, `mipMapsPreserveCoverage`, `mipmapFadeDistanceStart/End`), preserving plain
/// XYZ normal maps (`UNITY_NO_DXT5nm`).
fn build_android_2d_mip_chain(
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    settings: &unbound_assets::texture::TextureSettings,
    srgb: bool,
) -> Vec<unbound_assets::texture::MipLevel> {
    let mut mip_settings = settings.clone();
    mip_settings.srgb = srgb;
    mip_settings.normal_maps_xyz = true;
    unbound_assets::texture::generate_2d_mip_chain_rgba8(width, height, rgba, &mip_settings)
}

/// Block-compresses every subresource slice (full mip chain / cube faces / array layers) into the
/// selected Android `.utex` block format, orienting cubemap faces top-down before block encoding.
/// Returns `None` if any subresource fails compression.
fn encode_android_block_subresources<'a>(
    fmt: unbound_bundle::utex::UtexFormat,
    dim: unbound_bundle::utex::UtexDimension,
    subs: impl ExactSizeIterator<Item = (u32, u32, &'a [u8])>,
    compression_quality: i32,
    astc_channel: u8,
) -> Option<Vec<(u32, u32, Vec<u8>)>> {
    let mut out = Vec::with_capacity(subs.len());
    for (mw, mh, slice_data) in subs {
        let oriented = orient_subresource_for_block_compression(dim, mh, slice_data);
        let blocks = compress_android_block_slice_channel(
            fmt,
            oriented.as_ref(),
            mw,
            mh,
            compression_quality,
            astc_channel,
        )?;
        out.push((mw, mh, blocks));
    }
    Some(out)
}

fn resized_image_pack_path(old_pack_path: &str, target_ext: &str) -> String {
    let cur_ext = Path::new(old_pack_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    let matches = match (cur_ext.as_deref(), target_ext) {
        (Some("png"), "png") => true,
        (Some("jpg" | "jpeg"), "jpg") => true,
        _ => false,
    };
    if matches {
        old_pack_path.to_string()
    } else {
        format!("{old_pack_path}.{target_ext}")
    }
}

/// Encodes bottom-row-first RGBA8 pixels (from `unbound_assets::image_io::decode_for_path` /
/// `resize_pixels`) into a standard top-row-first PNG image.
fn encode_resized_png_rgba8(rgba: &[u8], w: u32, h: u32, opaque: bool) -> Option<Vec<u8>> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::{ColorType, ImageEncoder};

    let row_bytes = (w as usize).checked_mul(4)?;
    let expected = row_bytes.checked_mul(h as usize)?;
    if rgba.len() != expected || row_bytes == 0 {
        return None;
    }

    let mut out = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut out, CompressionType::Best, FilterType::Adaptive);
    if opaque {
        let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
        for row in rgba.chunks_exact(row_bytes).rev() {
            for px in row.chunks_exact(4) {
                rgb.extend_from_slice(&px[..3]);
            }
        }
        encoder
            .write_image(&rgb, w, h, ColorType::Rgb8.into())
            .ok()?;
    } else {
        let mut top_down = Vec::with_capacity(expected);
        for row in rgba.chunks_exact(row_bytes).rev() {
            top_down.extend_from_slice(row);
        }
        encoder
            .write_image(&top_down, w, h, ColorType::Rgba8.into())
            .ok()?;
    }
    Some(out)
}

/// Encodes bottom-row-first opaque RGBA8 pixels into a standard top-row-first JPEG image.
fn encode_resized_jpeg_opaque(rgba: &[u8], w: u32, h: u32) -> Option<Vec<u8>> {
    use image::codecs::jpeg::JpegEncoder;
    use image::{ColorType, ImageEncoder};

    let row_bytes = (w as usize).checked_mul(4)?;
    let expected = row_bytes.checked_mul(h as usize)?;
    if rgba.len() != expected || row_bytes == 0 {
        return None;
    }

    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for row in rgba.chunks_exact(row_bytes).rev() {
        for px in row.chunks_exact(4) {
            rgb.extend_from_slice(&px[..3]);
        }
    }
    let mut out = Vec::new();
    let encoder = JpegEncoder::new_with_quality(&mut out, 90);
    encoder
        .write_image(&rgb, w, h, ColorType::Rgb8.into())
        .ok()?;
    Some(out)
}

/// Computes the compressed size of `raw` under standard ZIP DEFLATE (level 6),
/// matching how `apk_pack` stores `.utex` entries inside Android APKs.
fn deflate_size_for_apk(raw: &[u8]) -> usize {
    use flate2::{Compression, write::DeflateEncoder};
    use std::io::Write;
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
    if enc.write_all(raw).is_ok()
        && let Ok(out) = enc.finish()
    {
        return out.len();
    }
    raw.len()
}

/// Collects Unity asset paths and folder prefixes (`"Assets/Dir/"`) whose sprites are packed into
/// at least one build-included `SpriteAtlas` (V1 `.spriteatlas` or V2 `.spriteatlasv2`) whose
/// resolved Android texture settings are uncompressed (`textureCompression: 0` or an explicit
/// uncompressed Android format).
///
/// Unity applies the atlas's compression settings to the packed sprites in builds instead of the
/// loose source texture `.meta`'s `textureCompression`. Keeping those sprites uncompressed during
/// Android texture packing avoids introducing ETC2/ASTC block artefacts on UI atlases explicitly
/// configured as uncompressed.
fn collect_uncompressed_android_sprite_atlas_scope(
    project: &Project,
    oldest_measured: bool,
) -> (BTreeSet<String>, Vec<String>) {
    let mut exact_paths = BTreeSet::new();
    let mut folder_prefixes = Vec::new();
    if project
        .settings
        .build_mode_atlases(["_.spriteatlas", "_.spriteatlasv2"])
        .is_none()
    {
        return (exact_paths, folder_prefixes);
    }

    let db = project.asset_db();
    let Some(mode_atlases) = project
        .settings
        .build_mode_atlases(db.iter().filter(|a| !a.is_folder).map(|a| a.path.as_str()))
    else {
        return (exact_paths, folder_prefixes);
    };

    let mut defs_by_guid: BTreeMap<
        unbound_yaml::Guid,
        unbound_assets::sprite_atlas::definition::AtlasDefinition,
    > = BTreeMap::new();
    let mut ordered_guids = Vec::new();

    for atlas_path in &mode_atlases.paths {
        let Some(asset) = db.by_path(atlas_path) else {
            continue;
        };
        let Ok(text) = fs::read_to_string(&asset.file) else {
            continue;
        };
        let is_v2 = atlas_path.len() > ".spriteatlasv2".len()
            && atlas_path.is_char_boundary(atlas_path.len() - ".spriteatlasv2".len())
            && atlas_path[atlas_path.len() - ".spriteatlasv2".len()..]
                .eq_ignore_ascii_case(".spriteatlasv2");
        let parsed = if is_v2 {
            let meta_path = PathBuf::from(format!("{}.meta", asset.file.display()));
            let Ok(meta_text) = fs::read_to_string(&meta_path) else {
                tracing::warn!(
                    path = %meta_path.display(),
                    "skipping V2 SpriteAtlas with unreadable .meta during Android texture packing"
                );
                continue;
            };
            let Ok(meta_val) = unbound_yaml::parse_meta_value(&meta_text) else {
                tracing::warn!(
                    path = %meta_path.display(),
                    "skipping V2 SpriteAtlas with malformed .meta YAML during Android texture packing"
                );
                continue;
            };
            let file_name = asset
                .file
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            unbound_assets::sprite_atlas::definition::read_v2(&text, &meta_val, file_name)
        } else {
            unbound_assets::sprite_atlas::definition::read_v1(&text)
        };
        match parsed {
            Ok(def) => {
                ordered_guids.push(asset.guid);
                defs_by_guid.insert(asset.guid, def);
            }
            Err(err) => {
                tracing::warn!(
                    path = %asset.file.display(),
                    error = %err,
                    "skipping malformed SpriteAtlas during Android texture packing"
                );
            }
        }
    }

    for guid in &ordered_guids {
        let Some(def) = defs_by_guid.get(guid) else {
            continue;
        };
        if !def.include_in_build || def.variant_without_master {
            continue;
        }
        let tex_settings = unbound_assets::texture::TextureSettings::read_measured(
            &def.texture_meta,
            "Android",
            oldest_measured,
        );
        if !tex_settings.uncompressed {
            continue;
        }
        let packables: &[(unbound_yaml::Guid, i64)] = match def.variant {
            Some((master_guid, _)) => defs_by_guid
                .get(&master_guid)
                .map(|m| m.packables.as_slice())
                .unwrap_or(&[]),
            None => def.packables.as_slice(),
        };
        for &(p_guid, _) in packables {
            let Some(packable) = db.by_guid(p_guid) else {
                continue;
            };
            if packable.is_folder {
                let mut prefix = packable.path.trim_end_matches('/').to_string();
                prefix.push('/');
                folder_prefixes.push(prefix);
            } else {
                exact_paths.insert(packable.path.clone());
            }
        }
    }
    folder_prefixes.sort();
    folder_prefixes.dedup();
    (exact_paths, folder_prefixes)
}

fn has_psd_magic(path: &Path) -> bool {
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 4];
    std::io::Read::read_exact(&mut f, &mut magic).is_ok() && &magic == b"8BPS"
}

struct TexCandidate {
    index: usize,
    old_pack_path: String,
    source_path: PathBuf,
    ext_lower: String,
    srgb: Option<bool>,
    is_cubemap: bool,
    ext_requires_host_decode: bool,
    force_uncompressed: bool,
}

struct TexJob {
    index: usize,
    old_pack_path: String,
    source_path: PathBuf,
    srgb: bool,
    meta: AndroidTextureMeta,
}

/// Plan one candidate inside its Rayon worker, retaining the metadata for encoding.
struct TexturePlan {
    job: TexJob,
    use_importer: bool,
    is_png: bool,
    meta_bytes: Vec<u8>,
    hash_hex: String,
}

fn plan_texture(
    cand: TexCandidate,
    mode: AndroidTextureCompression,
    lighting: unbound_compat::LightingEncodings,
    gamma: bool,
    measured_import_encoders: bool,
    oldest_measured: bool,
) -> Option<TexturePlan> {
    use unbound_bundle::utex::UTEX_FORMAT_VERSION;
    const ANDROID_UTEX_CACHE_VERSION: u32 = 29;
    let meta_bytes = fs::read(PathBuf::from(format!(
        "{}.meta",
        cand.source_path.display()
    )))
    .unwrap_or_default();
    let mut meta = AndroidTextureMeta::from_meta_bytes(&meta_bytes, oldest_measured);
    // Unity SpriteAtlas only packs `TextureType::Sprite` (textureType: 8) assets;
    // non-Sprite textures inside a folder-packed atlas directory keep their own settings.
    if cand.force_uncompressed
        && meta.settings.texture_type == unbound_assets::texture::TextureType::Sprite
    {
        meta.settings.uncompressed = true;
    }
    let use_importer = cand.ext_requires_host_decode
        || cand.is_cubemap
        || meta.requires_host_import
        || has_psd_magic(&cand.source_path);
    let srgb = cand.srgb.unwrap_or(meta.settings.srgb);
    let job = TexJob {
        index: cand.index,
        old_pack_path: cand.old_pack_path,
        source_path: cand.source_path,
        srgb,
        meta,
    };
    let source_hash = android_incremental::hash_file_blake3(&job.source_path).ok()?;
    let explicit_fmt_tag = job
        .meta
        .settings
        .explicit_format
        .unwrap_or(-1)
        .clamp(-1, 254) as i16;
    let explicit_fmt_bytes = explicit_fmt_tag.to_le_bytes();
    let png_strip_ver_bytes = crate::png_strip::PNG_STRIP_CACHE_VERSION.to_le_bytes();
    let hash_hex = android_tex_cache_key(
        ANDROID_UTEX_CACHE_VERSION,
        u32::from(UTEX_FORMAT_VERSION),
        unbound_assets::TextureImporter::VERSION,
        unbound_runtime::shader_declarations::ASSET_IMPORTERS_IDENTITY,
        mode.cache_tag(),
        &cand.ext_lower,
        &[
            u8::from(job.srgb),
            u8::from(job.meta.dilate),
            u8::from(job.meta.settings.uncompressed),
            u8::from(job.meta.settings.is_readable),
            u8::from(use_importer),
            u8::from(gamma),
            u8::from(measured_import_encoders),
            u8::from(oldest_measured),
            u8::from(job.meta.settings.mipmaps),
            hdr_encoding_tag(lighting.lightmap),
            hdr_encoding_tag(lighting.cubemap),
            job.meta.settings.npot_scale as u8,
            job.meta.settings.texture_type as u8,
            job.meta.settings.alpha_source as u8,
            u8::from(job.meta.force_opaque()),
            job.meta.settings.compression.clamp(0, 255) as u8,
            job.meta.settings.compression_quality.clamp(0, 100) as u8,
            explicit_fmt_bytes[0],
            explicit_fmt_bytes[1],
            png_strip_ver_bytes[0],
            png_strip_ver_bytes[1],
            png_strip_ver_bytes[2],
            png_strip_ver_bytes[3],
        ],
        job.meta.effective_max_size().unwrap_or(0),
        &source_hash,
        &meta_bytes,
    );
    Some(TexturePlan {
        job,
        use_importer,
        is_png: cand.ext_lower == "png",
        meta_bytes,
        hash_hex,
    })
}

/// Host-compresses and downscales eligible packed Android textures:
/// - Applies Android `nPOTScale` (for non-UI textures) and `maxTextureSize` downscaling for all 2D
///   textures, matching `ANDROID_TEXTURE_META_POLICY.scale_sprites_to_imported_dims = true` so
///   9-slice sprites stay pixel-aligned while NPOT normal maps and diffuse textures become
///   power-of-two block-compressible textures.
/// - Encodes eligible non-readable, non-uncompressed textures into GPU-aligned ETC2 (`Etc2Rgb8`
///   4 bpp for opaque/normal maps/`AlphaSource::None`, `Etc2Rgba8` 8 bpp for alpha) or ASTC
///   (`Astc4x4`/`Astc6x6`/`Astc8x8`) raw `.utex` containers (stored DEFLATE-compressed inside the
///   APK zip without redundant LZ4 `UTZ1` pre-wrapping, which shrinks APK size and removes
///   runtime LZ4 decode overhead).
/// - Packs baked/data textures (normal maps, lightmaps, shadowmasks, cookies, single-channel) and
///   large non-JPEG uncompressed/non-4×4 textures (>= 256 KiB or >= 512 px) into
///   lossless raw `Rgba8` `.utex` so oversized raw `.png` files never leak into the APK
///   or stall on-device PNG decoding.
/// - Small downscaled non-block-aligned / uncompressed sprites stay compact `.resized.png`/`.resized.jpg`.
///
/// Results (including negative `.skip` markers) are cached by content hash under
/// `<project-data>/android-tex-cache/`.
pub fn compress_android_textures_incremental(
    project: &Project,
    packed_assets: &mut Vec<String>,
    asset_index: &mut [PackedAssetEntry],
    staged_asset_sources: &mut BTreeMap<String, PathBuf>,
    mode: AndroidTextureCompression,
) -> Result<()> {
    use rayon::prelude::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use unbound_bundle::utex::{UtexDimension, UtexFormat};

    const SKIP_MARKER: &[u8] = b"v29-skip";
    const LARGE_RAW_TEXTURE_BYTES: usize = 256 * 1024;
    const LARGE_RAW_TEXTURE_DIM: u32 = 512;
    const OVERSIZED_PNG_BUDGET_BYTES: usize = 512 * 1024;
    let project_compression = unbound_assets::texture::ProjectCompression::read(&project.root);
    let mode = mode.resolve_for_project(&project_compression);
    let lighting = project.settings.lighting_encodings("Android");
    let gamma = !crate::shader_precompile::project_uses_linear_color_space(project);
    let measured_import_encoders =
        unbound_compat::TextureCompressionRules::for_version(project.version)
            .measured_import_encoders;
    let oldest_measured = unbound_compat::MeasuredFamily::of(project.version).is_some();
    let (atlas_uncompressed_paths, atlas_uncompressed_prefixes) =
        collect_uncompressed_android_sprite_atlas_scope(project, oldest_measured);

    let mut candidates = Vec::new();
    for (idx, entry) in asset_index.iter().enumerate() {
        if entry.kind != "texture"
            || crate::asset_discovery::is_streaming_assets_unity_path(&entry.unity_path)
        {
            continue;
        }
        let ext_lower = Path::new(&entry.unity_path)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        let ext_requires_host_decode = matches!(ext_lower.as_str(), "psd" | "exr" | "hdr");
        if !ext_requires_host_decode
            && !matches!(
                ext_lower.as_str(),
                "png" | "jpg" | "jpeg" | "tga" | "bmp" | "gif" | "tif" | "tiff"
            )
        {
            continue;
        }
        let source_path = resolve_unity_source_path(project, &entry.unity_path);
        if !source_path.is_file() {
            continue;
        }
        let srgb = entry.texture.as_ref().map(|t| t.srgb);
        let is_cubemap = entry.texture.as_ref().is_some_and(|t| t.is_cubemap);
        let force_uncompressed = atlas_uncompressed_paths.contains(&entry.unity_path)
            || atlas_uncompressed_prefixes
                .iter()
                .any(|prefix| entry.unity_path.starts_with(prefix));
        candidates.push(TexCandidate {
            index: idx,
            old_pack_path: entry.pack_path.clone(),
            source_path,
            ext_lower,
            srgb,
            is_cubemap,
            ext_requires_host_decode,
            force_uncompressed,
        });
    }
    let mut checked_pack_paths: BTreeSet<String> =
        candidates.iter().map(|c| c.old_pack_path.clone()).collect();

    let cache_dir = project.unbound_dir().join("android-tex-cache");
    if !candidates.is_empty() {
        fs::create_dir_all(&cache_dir)?;
    }
    let cached_hits = AtomicUsize::new(0);
    let total_rgba_bytes = AtomicUsize::new(0);
    let total_compressed_bytes = AtomicUsize::new(0);
    let downscaled_non_block_count = AtomicUsize::new(0);
    let downscaled_src_bytes = AtomicUsize::new(0);
    let downscaled_out_bytes = AtomicUsize::new(0);
    let stripped_png_count = AtomicUsize::new(0);
    let stripped_src_bytes = AtomicUsize::new(0);
    let stripped_out_bytes = AtomicUsize::new(0);

    enum EncodedTex {
        Utex(Vec<u8>),
        ResizedPng(Vec<u8>),
        ResizedJpg(Vec<u8>),
        StrippedPng(Vec<u8>),
    }

    let encode_via_importer = |job: &TexJob,
                               source_bytes: &[u8],
                               meta_bytes: &[u8],
                               encoded_stats: &mut Option<(u64, u64)>|
     -> Option<EncodedTex> {
        let meta_val = std::str::from_utf8(meta_bytes)
            .ok()
            .and_then(|t| unbound_yaml::parse_meta_value(t).ok())
            .unwrap_or(unbound_yaml::Value::Null);
        let mut settings = unbound_assets::texture::TextureSettings::read_measured(
            &meta_val,
            "Android",
            oldest_measured,
        );
        settings.uncompressed = true;
        settings.normal_maps_xyz = true;
        settings.gamma_hdr = settings.resolve_gamma_hdr(gamma, measured_import_encoders);
        settings.hdr_encoding = settings.resolve_hdr_encoding(lighting);
        if settings.texture_type == unbound_assets::texture::TextureType::Sprite {
            settings.npot_scale = unbound_assets::texture::NpotScale::None;
        }
        let mut imported = match unbound_assets::texture::import_texture(
            &job.source_path,
            source_bytes,
            &meta_val,
            settings,
        ) {
            Ok(img) => img,
            Err(err) => {
                tracing::warn!(
                    "Android .utex import failed for {}: {err:#}",
                    job.source_path.display()
                );
                return None;
            }
        };
        unbound_assets::texture::encode_lighting(&mut imported);
        let top = imported.mips.first()?;
        let tw = top.width.max(1);
        let th = top.height.max(1);
        let (dim, layer_count, mip_count, flat_subs) =
            match flatten_imported_subresources(&imported) {
                Ok(v) => v,
                Err(err) => {
                    tracing::warn!(
                        "Android .utex subresource layout failed for {}: {err:#}",
                        job.source_path.display()
                    );
                    return None;
                }
            };
        let wrap_u = imported.wrap_u as u32;
        let wrap_v = imported.wrap_v as u32;
        let wrap_w = imported.wrap_w as u32;
        let filter_mode = imported.filter as u32;

        if imported.format == unbound_assets::texture::TextureFormat::Rgba32F {
            // Honor explicit Android `.meta` `ASTC_HDR_4x4..12x12` overrides (codes 66..=71) when
            // compression is enabled and the texture is not uncompressed/3D/mipmapped-NPOT;
            // otherwise preserve unclamped HDR radiance (> 1.0) in compact RGBA16F (.utex).
            let explicit_hdr_astc = if mode != AndroidTextureCompression::None
                && dim != UtexDimension::Tex3D
                && !job.meta.settings.uncompressed
                && !android_npot_mipmap_blocks_compression(tw, th, job.meta.settings.mipmaps)
            {
                explicit_android_hdr_block_format(job.meta.settings.explicit_format)
            } else {
                None
            };
            if let Some(hdr_fmt) = explicit_hdr_astc
                && let Some(out_subs) = flat_subs
                    .iter()
                    .map(|&(mw, mh, _level_idx, slice_data)| {
                        let oriented =
                            orient_subresource_for_block_compression(dim, mh, slice_data);
                        unbound_assets::texture::compress_astc_hdr_rgba_f32(
                            oriented.as_ref(),
                            mw,
                            mh,
                            hdr_fmt.block_dim(),
                            job.meta.settings.compression_quality,
                        )
                        .map(|blocks| (mw, mh, blocks))
                    })
                    .collect::<Option<Vec<_>>>()
            {
                match unbound_bundle::utex::encode_layered(
                    hdr_fmt,
                    false,
                    dim,
                    tw,
                    th,
                    layer_count,
                    mip_count,
                    wrap_u,
                    wrap_v,
                    wrap_w,
                    filter_mode,
                    &out_subs,
                ) {
                    Ok(b) => {
                        // Emit raw `UTEX` for Android APKs so APK ZIP DEFLATE compresses once
                        // without `DEFLATE(UTZ1(UTEX))` double-compression or a runtime LZ4 pass.
                        let rgba_len = (tw as usize) * (th as usize) * 8 * (layer_count as usize);
                        let packed_len = b.len();
                        *encoded_stats = Some((rgba_len as u64, packed_len as u64));
                        total_rgba_bytes.fetch_add(rgba_len, Ordering::Relaxed);
                        total_compressed_bytes.fetch_add(packed_len, Ordering::Relaxed);
                        return Some(EncodedTex::Utex(b));
                    }
                    Err(err) => {
                        tracing::warn!(
                            "Android HDR ASTC .utex encode failed for {}: {err:#}",
                            job.source_path.display()
                        );
                    }
                }
            }
            match encode_hdr_subresources_rgba16f(
                dim,
                tw,
                th,
                layer_count,
                mip_count,
                wrap_u,
                wrap_v,
                wrap_w,
                filter_mode,
                &flat_subs,
            ) {
                Ok((b, _)) => {
                    let rgba_len = (tw as usize) * (th as usize) * 8 * (layer_count as usize);
                    let packed_len = b.len();
                    *encoded_stats = Some((rgba_len as u64, packed_len as u64));
                    total_rgba_bytes.fetch_add(rgba_len, Ordering::Relaxed);
                    total_compressed_bytes.fetch_add(packed_len, Ordering::Relaxed);
                    Some(EncodedTex::Utex(b))
                }
                Err(err) => {
                    tracing::warn!(
                        "Android HDR .utex encode failed for {}: {err:#}",
                        job.source_path.display()
                    );
                    None
                }
            }
        } else {
            // `import_texture` + `encode_lighting` already enforce Unity's alpha contract on
            // `flat_subs` (stripping alpha on `AlphaSource::None` color textures while preserving
            // RGBM Lightmap alpha and Shadowmask's 4th channel).
            let opaque = job.meta.settings.texture_type
                == unbound_assets::texture::TextureType::NormalMap
                || is_all_subresources_opaque(&flat_subs);
            let target_fmt = if dim != UtexDimension::Tex3D
                && !job.meta.settings.uncompressed
                && !android_npot_mipmap_blocks_compression(tw, th, job.meta.settings.mipmaps)
            {
                select_android_block_format(
                    mode,
                    tw,
                    th,
                    opaque,
                    job.meta.settings.explicit_format,
                    job.meta.settings.compression,
                    job.meta.settings.texture_type,
                )
                .or_else(|| {
                    select_android_npot_block_format(
                        mode,
                        tw,
                        th,
                        opaque,
                        job.meta.settings.explicit_format,
                        job.meta.settings.compression,
                        job.meta.settings.texture_type,
                    )
                })
            } else {
                None
            };
            let astc_channel = android_astc_channel(&job.meta.settings);
            let encoded_blocks = target_fmt.and_then(|fmt| {
                encode_android_block_subresources(
                    fmt,
                    dim,
                    flat_subs.iter().map(|&(mw, mh, _, data)| (mw, mh, data)),
                    job.meta.settings.compression_quality,
                    astc_channel,
                )
                .map(|out_subs| (fmt, out_subs))
            });
            let (fmt, subs): (UtexFormat, Vec<(u32, u32, Vec<u8>)>) =
                if let Some((fmt, out_subs)) = encoded_blocks {
                    (fmt, out_subs)
                } else {
                    // Uncompressed `.utex` `Rgba8` uploads as 4-channel `Rgba8Unorm` without a
                    // per-view swizzle. Apply Unity 6000.0's `SingleChannel` channel semantics
                    // (`Alpha8` -> `[0, 0, 0, A]`, `R8` / `EAC_R` -> `[R, 0, 0, 255]`) in-place
                    // unless an explicit multi-channel format overrides it.
                    let single_channel_red = if job.meta.settings.texture_type
                        == unbound_assets::texture::TextureType::SingleChannel
                    {
                        match job.meta.settings.explicit_format {
                            Some(1) => Some(false),
                            Some(41 | 63) => Some(true),
                            None => Some(job.meta.settings.single_channel_component == 1),
                            Some(_) => None,
                        }
                    } else {
                        None
                    };
                    let out_subs = flat_subs
                        .iter()
                        .map(|&(mw, mh, _, d)| {
                            let mut bytes = d.to_vec();
                            if let Some(is_red) = single_channel_red {
                                for px in bytes.chunks_exact_mut(4) {
                                    if is_red {
                                        px[1] = 0;
                                        px[2] = 0;
                                        px[3] = 255;
                                    } else {
                                        px[0] = 0;
                                        px[1] = 0;
                                        px[2] = 0;
                                    }
                                }
                            }
                            (mw, mh, bytes)
                        })
                        .collect();
                    (UtexFormat::Rgba8, out_subs)
                };
            match unbound_bundle::utex::encode_layered(
                fmt,
                imported.srgb,
                dim,
                tw,
                th,
                layer_count,
                mip_count,
                wrap_u,
                wrap_v,
                wrap_w,
                filter_mode,
                &subs,
            ) {
                Ok(b) => {
                    let packed_len = b.len();
                    let rgba_len = (tw as usize) * (th as usize) * 4 * (layer_count as usize);
                    *encoded_stats = Some((rgba_len as u64, packed_len as u64));
                    total_rgba_bytes.fetch_add(rgba_len, Ordering::Relaxed);
                    total_compressed_bytes.fetch_add(packed_len, Ordering::Relaxed);
                    Some(EncodedTex::Utex(b))
                }
                Err(err) => {
                    tracing::warn!(
                        "Android layered .utex encode failed for {}: {err:#}",
                        job.source_path.display()
                    );
                    None
                }
            }
        }
    };

    let results: Vec<Option<(usize, String, String, PathBuf, bool)>> = candidates
        .into_par_iter()
        .map(|cand| {
            let TexturePlan {
                job,
                use_importer,
                is_png,
                meta_bytes,
                hash_hex,
            } = plan_texture(
                cand,
                mode,
                lighting,
                gamma,
                measured_import_encoders,
                oldest_measured,
            )?;
            let cache_file = cache_dir.join(format!("{hash_hex}.utex"));
            let resized_png_file = cache_dir.join(format!("{hash_hex}.resized.png"));
            let resized_jpg_file = cache_dir.join(format!("{hash_hex}.resized.jpg"));
            let stripped_png_file = cache_dir.join(format!("{hash_hex}.stripped.png"));
            let stats_file = cache_dir.join(format!("{hash_hex}.stats"));
            let skip_file = cache_dir.join(format!("{hash_hex}.skip"));

            if fs::read(&skip_file)
                .ok()
                .is_some_and(|b| b.as_slice() == SKIP_MARKER)
            {
                cached_hits.fetch_add(1, Ordering::Relaxed);
                return None;
            }

            if let Ok(mut f) = fs::File::open(&cache_file) {
                let mut header = [0u8; 8];
                if std::io::Read::read_exact(&mut f, &mut header).is_ok()
                    && unbound_bundle::utex::is_utex(&header)
                {
                    cached_hits.fetch_add(1, Ordering::Relaxed);
                    if let Ok(sb) = fs::read(&stats_file)
                        && sb.len() == 16
                    {
                        let rgba = u64::from_le_bytes(sb[0..8].try_into().unwrap()) as usize;
                        let comp = u64::from_le_bytes(sb[8..16].try_into().unwrap()) as usize;
                        total_rgba_bytes.fetch_add(rgba, Ordering::Relaxed);
                        total_compressed_bytes.fetch_add(comp, Ordering::Relaxed);
                    } else if let Ok(meta) = f.metadata() {
                        total_compressed_bytes.fetch_add(meta.len() as usize, Ordering::Relaxed);
                    }
                    let new_pack_path = format!("{}.utex", job.old_pack_path);
                    return Some((
                        job.index,
                        job.old_pack_path,
                        new_pack_path,
                        cache_file,
                        true,
                    ));
                }
            }

            if let Ok(meta) = fs::metadata(&resized_png_file)
                && meta.len() > 0
            {
                cached_hits.fetch_add(1, Ordering::Relaxed);
                downscaled_non_block_count.fetch_add(1, Ordering::Relaxed);
                if let Ok(src_meta) = fs::metadata(&job.source_path) {
                    downscaled_src_bytes.fetch_add(src_meta.len() as usize, Ordering::Relaxed);
                }
                downscaled_out_bytes.fetch_add(meta.len() as usize, Ordering::Relaxed);
                let new_pack_path = resized_image_pack_path(&job.old_pack_path, "png");
                return Some((
                    job.index,
                    job.old_pack_path,
                    new_pack_path,
                    resized_png_file,
                    false,
                ));
            }

            if let Ok(meta) = fs::metadata(&resized_jpg_file)
                && meta.len() > 0
            {
                cached_hits.fetch_add(1, Ordering::Relaxed);
                downscaled_non_block_count.fetch_add(1, Ordering::Relaxed);
                if let Ok(src_meta) = fs::metadata(&job.source_path) {
                    downscaled_src_bytes.fetch_add(src_meta.len() as usize, Ordering::Relaxed);
                }
                downscaled_out_bytes.fetch_add(meta.len() as usize, Ordering::Relaxed);
                let new_pack_path = resized_image_pack_path(&job.old_pack_path, "jpg");
                return Some((
                    job.index,
                    job.old_pack_path,
                    new_pack_path,
                    resized_jpg_file,
                    false,
                ));
            }

            if let Some(stripped_len) =
                crate::png_strip::is_valid_png_cache_file(&stripped_png_file)
            {
                cached_hits.fetch_add(1, Ordering::Relaxed);
                stripped_png_count.fetch_add(1, Ordering::Relaxed);
                if let Ok(src_meta) = fs::metadata(&job.source_path) {
                    stripped_src_bytes.fetch_add(src_meta.len() as usize, Ordering::Relaxed);
                }
                stripped_out_bytes.fetch_add(stripped_len as usize, Ordering::Relaxed);
                return Some((
                    job.index,
                    job.old_pack_path.clone(),
                    job.old_pack_path,
                    stripped_png_file,
                    false,
                ));
            }

            let source_bytes = fs::read(&job.source_path).ok()?;
            let mut encoded_stats: Option<(u64, u64)> = None;
            let maybe_encoded: Option<EncodedTex> = (|| {
                if use_importer {
                    return encode_via_importer(
                        &job,
                        &source_bytes,
                        &meta_bytes,
                        &mut encoded_stats,
                    )
                    .or_else(|| {
                        is_png
                            .then(|| crate::png_strip::strip_png_metadata(&source_bytes))
                            .flatten()
                            .map(EncodedTex::StrippedPng)
                    });
                }

                let Ok(mut decoded) =
                    unbound_assets::image_io::decode_for_path(&job.source_path, &source_bytes)
                else {
                    // Fallback to full `TextureImporter` decode for exotic PNG/TIFF/TGA encodings
                    // (e.g. 24-bit TGA with attribute bits) so valid textures never silently leak.
                    return encode_via_importer(
                        &job,
                        &source_bytes,
                        &meta_bytes,
                        &mut encoded_stats,
                    )
                    .or_else(|| {
                        is_png
                            .then(|| crate::png_strip::strip_png_metadata(&source_bytes))
                            .flatten()
                            .map(EncodedTex::StrippedPng)
                    });
                };
                let (mut w, mut h) = (decoded.width, decoded.height);
                // Apply Unity's `imported_2d_dimensions` (`nPOTScale` + `maxTextureSize`) for all
                // >= 16×16 or oversized 2D textures. Tiny (< 16×16) textures within `maxTextureSize`
                // are left untouched so small icons skip cleanly.
                let (final_w, final_h) = if w < 16 || h < 16 {
                    if let Some(max_size) = job.meta.effective_max_size()
                        && w.max(h) > max_size
                    {
                        unbound_assets::texture::fit_max_size(w, h, max_size)
                    } else {
                        (w, h)
                    }
                } else {
                    unbound_assets::texture::imported_2d_dimensions(w, h, &job.meta.settings)
                };
                let resize_target = ((final_w, final_h) != (w, h)).then_some((final_w, final_h));
                let force_opaque = job.meta.force_opaque();
                let mut opaque = force_opaque
                    || decoded.jpeg
                    || decoded.rgba.chunks_exact(4).all(|p| p[3] == 255);
                if force_opaque {
                    for px in decoded.rgba.chunks_exact_mut(4) {
                        px[3] = 255;
                    }
                }
                let block_eligible = !job.meta.settings.uncompressed
                    && !android_npot_mipmap_blocks_compression(
                        final_w,
                        final_h,
                        job.meta.settings.mipmaps,
                    );
                let target_block_fmt = if block_eligible {
                    select_android_block_format(
                        mode,
                        final_w,
                        final_h,
                        opaque,
                        job.meta.settings.explicit_format,
                        job.meta.settings.compression,
                        job.meta.settings.texture_type,
                    )
                } else {
                    None
                };
                let target_npot_block_fmt =
                    if target_block_fmt.is_none() && !decoded.jpeg && block_eligible {
                        select_android_npot_block_format(
                            mode,
                            final_w,
                            final_h,
                            opaque,
                            job.meta.settings.explicit_format,
                            job.meta.settings.compression,
                            job.meta.settings.texture_type,
                        )
                    } else {
                        None
                    };
                let stripped_png = if target_block_fmt.is_none() && is_png {
                    crate::png_strip::strip_png_metadata(&source_bytes)
                } else {
                    None
                };
                let effective_source_len =
                    stripped_png.as_ref().map_or(source_bytes.len(), Vec::len);
                let is_oversized_raw = effective_source_len >= LARGE_RAW_TEXTURE_BYTES
                    || final_w.max(final_h) >= LARGE_RAW_TEXTURE_DIM;
                let consider_uncompressed_utex = target_block_fmt.is_none()
                    && target_npot_block_fmt.is_none()
                    && !decoded.jpeg
                    && final_w >= 4
                    && final_h >= 4
                    && u64::from(final_w) * u64::from(final_h) >= MIN_ANDROID_BLOCK_COMPRESS_PIXELS
                    && (job.meta.is_baked_or_data_texture() || is_oversized_raw);
                if target_block_fmt.is_none()
                    && target_npot_block_fmt.is_none()
                    && !consider_uncompressed_utex
                    && resize_target.is_none()
                {
                    return stripped_png.map(EncodedTex::StrippedPng);
                }
                if !opaque && job.meta.dilate {
                    // Dilate transparent texel RGB into alpha == 0 pixels before downscaling and
                    // block compression (matching Unity's alphaIsTransparency importer order) so
                    // resampling, bilinear filtering, and 4×4 ETC2/ASTC blocks do not bleed dark
                    // halos around transparent edges.
                    unbound_assets::texture::dilate_rgba8(
                        &mut decoded.rgba,
                        w as usize,
                        h as usize,
                        false,
                    );
                }
                if let Some((rw, rh)) = resize_target {
                    decoded.rgba =
                        unbound_assets::texture::resize_pixels(w, h, &decoded.rgba, rw, rh);
                    w = rw;
                    h = rh;
                    if force_opaque {
                        for px in decoded.rgba.chunks_exact_mut(4) {
                            px[3] = 255;
                        }
                    }
                }
                opaque = opaque || decoded.rgba.chunks_exact(4).all(|p| p[3] == 255);
                let block_eligible = !job.meta.settings.uncompressed
                    && !android_npot_mipmap_blocks_compression(w, h, job.meta.settings.mipmaps);
                let target_block_fmt = if block_eligible {
                    select_android_block_format(
                        mode,
                        w,
                        h,
                        opaque,
                        job.meta.settings.explicit_format,
                        job.meta.settings.compression,
                        job.meta.settings.texture_type,
                    )
                } else {
                    None
                };
                let target_npot_block_fmt =
                    if target_block_fmt.is_none() && !decoded.jpeg && block_eligible {
                        select_android_npot_block_format(
                            mode,
                            w,
                            h,
                            opaque,
                            job.meta.settings.explicit_format,
                            job.meta.settings.compression,
                            job.meta.settings.texture_type,
                        )
                    } else {
                        None
                    };
                let mut rgba_opt = Some(decoded.rgba);
                let mut mip_chain_opt: Option<Vec<unbound_assets::texture::MipLevel>> = None;
                let wrap_u = job.meta.settings.wrap_u as u32;
                let wrap_v = job.meta.settings.wrap_v as u32;
                let wrap_w = job.meta.settings.wrap_w as u32;
                let filter_mode = job.meta.settings.filter as u32;
                let astc_channel = android_astc_channel(&job.meta.settings);

                if let Some((fmt, blocks)) = target_block_fmt.and_then(|fmt| {
                    let mips = mip_chain_opt.get_or_insert_with(|| {
                        let base = rgba_opt.take().expect("decoded RGBA8 pixels");
                        build_android_2d_mip_chain(w, h, base, &job.meta.settings, job.srgb)
                    });
                    encode_android_block_subresources(
                        fmt,
                        UtexDimension::Tex2D,
                        mips.iter()
                            .map(|m| (m.width.max(1), m.height.max(1), m.data.as_slice())),
                        job.meta.settings.compression_quality,
                        astc_channel,
                    )
                    .map(|blocks| (fmt, blocks))
                }) {
                    let mips = mip_chain_opt.as_ref().expect("mip chain built");
                    let mip_count = blocks.len().max(1) as u16;
                    let rgba_len: usize = mips.iter().map(|m| m.data.len()).sum();
                    match unbound_bundle::utex::encode_layered(
                        fmt,
                        job.srgb,
                        UtexDimension::Tex2D,
                        w,
                        h,
                        1,
                        mip_count,
                        wrap_u,
                        wrap_v,
                        wrap_w,
                        filter_mode,
                        &blocks,
                    ) {
                        Ok(b) => {
                            let comp_len = b.len();
                            encoded_stats = Some((rgba_len as u64, comp_len as u64));
                            total_rgba_bytes.fetch_add(rgba_len, Ordering::Relaxed);
                            total_compressed_bytes.fetch_add(comp_len, Ordering::Relaxed);
                            Some(EncodedTex::Utex(b))
                        }
                        Err(err) => {
                            tracing::warn!(
                                "Android 2D .utex encode failed for {}: {err:#}",
                                job.source_path.display()
                            );
                            None
                        }
                    }
                } else if let Some((fmt, blocks)) = target_npot_block_fmt.and_then(|fmt| {
                    let mips = mip_chain_opt.get_or_insert_with(|| {
                        let base = rgba_opt.take().expect("decoded RGBA8 pixels");
                        build_android_2d_mip_chain(w, h, base, &job.meta.settings, job.srgb)
                    });
                    encode_android_block_subresources(
                        fmt,
                        UtexDimension::Tex2D,
                        mips.iter()
                            .map(|m| (m.width.max(1), m.height.max(1), m.data.as_slice())),
                        job.meta.settings.compression_quality,
                        astc_channel,
                    )
                    .map(|blocks| (fmt, blocks))
                }) {
                    // Non-block-aligned (NPOT) compressible textures decode to exact (w, h) RGBA8
                    // via `resolve_block_packet` -> `decode_blocks_mobile` on GPU upload. Emit the
                    // compressed `.utex` whenever it strictly shrinks the payload (or is required
                    // for baked/data textures or >= 512 KiB oversized PNGs), while keeping small
                    // flat PNGs when PNG already beats block compression.
                    let mips = mip_chain_opt.as_ref().expect("mip chain built");
                    let base_rgba = mips[0].data.as_slice();
                    let force_baked = job.meta.is_baked_or_data_texture();
                    let fallback_png = if !force_baked && resize_target.is_some() {
                        encode_resized_png_rgba8(base_rgba, w, h, opaque)
                    } else {
                        None
                    };
                    let stripped_fallback =
                        if fallback_png.is_none() && !force_baked && resize_target.is_none() {
                            stripped_png
                        } else {
                            None
                        };
                    let reference_len = fallback_png
                        .as_ref()
                        .or(stripped_fallback.as_ref())
                        .map_or(source_bytes.len(), Vec::len);
                    let mip_count = blocks.len().max(1) as u16;
                    let rgba_len: usize = mips.iter().map(|m| m.data.len()).sum();
                    match unbound_bundle::utex::encode_layered(
                        fmt,
                        job.srgb,
                        UtexDimension::Tex2D,
                        w,
                        h,
                        1,
                        mip_count,
                        wrap_u,
                        wrap_v,
                        wrap_w,
                        filter_mode,
                        &blocks,
                    ) {
                        Ok(b) => {
                            // Compare against APK-compressed (DEFLATE) size because `.utex` is
                            // DEFLATEd inside the APK while `.png` is stored uncompressed in
                            // `noCompress`.
                            let apk_len = deflate_size_for_apk(&b);
                            if force_baked
                                || reference_len >= OVERSIZED_PNG_BUDGET_BYTES
                                || apk_len < reference_len
                            {
                                let comp_len = b.len();
                                encoded_stats = Some((rgba_len as u64, comp_len as u64));
                                total_rgba_bytes.fetch_add(rgba_len, Ordering::Relaxed);
                                total_compressed_bytes.fetch_add(comp_len, Ordering::Relaxed);
                                Some(EncodedTex::Utex(b))
                            } else {
                                fallback_png
                                    .map(EncodedTex::ResizedPng)
                                    .or_else(|| stripped_fallback.map(EncodedTex::StrippedPng))
                            }
                        }
                        Err(err) => {
                            tracing::warn!(
                                "Android NPOT 2D .utex encode failed for {}: {err:#}",
                                job.source_path.display()
                            );
                            fallback_png
                                .map(EncodedTex::ResizedPng)
                                .or_else(|| stripped_fallback.map(EncodedTex::StrippedPng))
                        }
                    }
                } else if consider_uncompressed_utex
                    || target_block_fmt.is_some()
                    || target_npot_block_fmt.is_some()
                {
                    let base_rgba = mip_chain_opt
                        .as_ref()
                        .map(|m| m[0].data.as_slice())
                        .or(rgba_opt.as_deref())
                        .expect("decoded RGBA8 pixels");
                    let force_baked = job.meta.is_baked_or_data_texture();
                    let fallback_png = if !force_baked && resize_target.is_some() {
                        encode_resized_png_rgba8(base_rgba, w, h, opaque)
                    } else {
                        None
                    };
                    let stripped_fallback =
                        if fallback_png.is_none() && !force_baked && resize_target.is_none() {
                            stripped_png.or_else(|| {
                                is_png
                                    .then(|| crate::png_strip::strip_png_metadata(&source_bytes))
                                    .flatten()
                            })
                        } else {
                            None
                        };
                    let reference_len = fallback_png
                        .as_ref()
                        .or(stripped_fallback.as_ref())
                        .map_or(source_bytes.len(), Vec::len);
                    // For oversized (>= 512 KiB) uncompressed/readable PNGs without ICC/HDR/APNG
                    // chunks, try optimal lossless PNG re-encoding first so opaque or poorly
                    // compressed PNGs can drop cleanly below 512 KiB instead of expanding into a
                    // larger lossless `UTZ1(Rgba8)` `.utex`.
                    if !force_baked
                        && resize_target.is_none()
                        && is_png
                        && reference_len >= OVERSIZED_PNG_BUDGET_BYTES
                        && !crate::png_strip::has_color_profile_or_apng_chunk(&source_bytes)
                        && let Some(reencoded) = encode_resized_png_rgba8(base_rgba, w, h, opaque)
                        && reencoded.len() < OVERSIZED_PNG_BUDGET_BYTES
                        && reencoded.len() < reference_len
                    {
                        return Some(EncodedTex::StrippedPng(reencoded));
                    }
                    let mips = mip_chain_opt.take().unwrap_or_else(|| {
                        let base = rgba_opt.take().expect("decoded RGBA8 pixels");
                        build_android_2d_mip_chain(w, h, base, &job.meta.settings, job.srgb)
                    });
                    let mip_count = mips.len().max(1) as u16;
                    let rgba_len: usize = mips.iter().map(|m| m.data.len()).sum();
                    let mip_subs: Vec<(u32, u32, Vec<u8>)> = mips
                        .into_iter()
                        .map(|m| (m.width.max(1), m.height.max(1), m.data))
                        .collect();
                    match unbound_bundle::utex::encode_layered(
                        UtexFormat::Rgba8,
                        job.srgb,
                        UtexDimension::Tex2D,
                        w,
                        h,
                        1,
                        mip_count,
                        wrap_u,
                        wrap_v,
                        wrap_w,
                        filter_mode,
                        &mip_subs,
                    ) {
                        Ok(b) => {
                            // Always pack baked/data textures (normal maps, etc.) and textures
                            // meeting the 512 KiB oversized-PNG budget or shrinking under APK
                            // DEFLATE; keep smaller compact PNGs for detailed < 512 KiB
                            // isReadable/uncompressed textures so APK size never regresses.
                            let apk_len = deflate_size_for_apk(&b);
                            if force_baked
                                || reference_len >= OVERSIZED_PNG_BUDGET_BYTES
                                || apk_len < reference_len
                            {
                                let comp_len = b.len();
                                encoded_stats = Some((rgba_len as u64, comp_len as u64));
                                total_rgba_bytes.fetch_add(rgba_len, Ordering::Relaxed);
                                total_compressed_bytes.fetch_add(comp_len, Ordering::Relaxed);
                                Some(EncodedTex::Utex(b))
                            } else {
                                fallback_png
                                    .map(EncodedTex::ResizedPng)
                                    .or_else(|| stripped_fallback.map(EncodedTex::StrippedPng))
                            }
                        }
                        Err(err) => {
                            tracing::warn!(
                                "Android lossless .utex encode failed for {}: {err:#}",
                                job.source_path.display()
                            );
                            fallback_png
                                .map(EncodedTex::ResizedPng)
                                .or_else(|| stripped_fallback.map(EncodedTex::StrippedPng))
                        }
                    }
                } else if decoded.jpeg && opaque {
                    let base_rgba = rgba_opt.as_deref().expect("decoded RGBA8 pixels");
                    let encoded = encode_resized_jpeg_opaque(base_rgba, w, h)
                        .map(EncodedTex::ResizedJpg)
                        .or_else(|| {
                            encode_resized_png_rgba8(base_rgba, w, h, true)
                                .map(EncodedTex::ResizedPng)
                        })?;
                    Some(encoded)
                } else if resize_target.is_some() {
                    let base_rgba = rgba_opt.as_deref().expect("decoded RGBA8 pixels");
                    let bytes = encode_resized_png_rgba8(base_rgba, w, h, opaque)?;
                    Some(EncodedTex::ResizedPng(bytes))
                } else {
                    stripped_png.map(EncodedTex::StrippedPng)
                }
            })();

            match maybe_encoded {
                Some(EncodedTex::Utex(encoded)) => {
                    android_incremental::atomic_write_bytes(&cache_file, &encoded).ok()?;
                    if let Some((rgba, comp)) = encoded_stats {
                        let mut sb = [0u8; 16];
                        sb[0..8].copy_from_slice(&rgba.to_le_bytes());
                        sb[8..16].copy_from_slice(&comp.to_le_bytes());
                        let _ = android_incremental::atomic_write_bytes(&stats_file, &sb);
                    }
                    let new_pack_path = format!("{}.utex", job.old_pack_path);
                    Some((
                        job.index,
                        job.old_pack_path,
                        new_pack_path,
                        cache_file,
                        true,
                    ))
                }
                Some(EncodedTex::ResizedPng(encoded)) => {
                    downscaled_non_block_count.fetch_add(1, Ordering::Relaxed);
                    downscaled_src_bytes.fetch_add(source_bytes.len(), Ordering::Relaxed);
                    downscaled_out_bytes.fetch_add(encoded.len(), Ordering::Relaxed);
                    android_incremental::atomic_write_bytes(&resized_png_file, &encoded).ok()?;
                    let new_pack_path = resized_image_pack_path(&job.old_pack_path, "png");
                    Some((
                        job.index,
                        job.old_pack_path,
                        new_pack_path,
                        resized_png_file,
                        false,
                    ))
                }
                Some(EncodedTex::ResizedJpg(encoded)) => {
                    downscaled_non_block_count.fetch_add(1, Ordering::Relaxed);
                    downscaled_src_bytes.fetch_add(source_bytes.len(), Ordering::Relaxed);
                    downscaled_out_bytes.fetch_add(encoded.len(), Ordering::Relaxed);
                    android_incremental::atomic_write_bytes(&resized_jpg_file, &encoded).ok()?;
                    let new_pack_path = resized_image_pack_path(&job.old_pack_path, "jpg");
                    Some((
                        job.index,
                        job.old_pack_path,
                        new_pack_path,
                        resized_jpg_file,
                        false,
                    ))
                }
                Some(EncodedTex::StrippedPng(encoded)) => {
                    stripped_png_count.fetch_add(1, Ordering::Relaxed);
                    stripped_src_bytes.fetch_add(source_bytes.len(), Ordering::Relaxed);
                    stripped_out_bytes.fetch_add(encoded.len(), Ordering::Relaxed);
                    android_incremental::atomic_write_bytes(&stripped_png_file, &encoded).ok()?;
                    Some((
                        job.index,
                        job.old_pack_path.clone(),
                        job.old_pack_path,
                        stripped_png_file,
                        false,
                    ))
                }
                None => {
                    let _ = android_incremental::atomic_write_bytes(&skip_file, SKIP_MARKER);
                    None
                }
            }
        })
        .collect();

    let mut replaced: BTreeMap<String, String> = BTreeMap::new();
    let mut compressed_count = 0usize;
    for res in results.into_iter().flatten() {
        let (idx, old_pack, new_pack, cache_file, is_utex) = res;
        checked_pack_paths.insert(new_pack.clone());
        staged_asset_sources.remove(&old_pack);
        staged_asset_sources.insert(new_pack.clone(), cache_file);
        asset_index[idx].pack_path = new_pack.clone();
        if old_pack != new_pack {
            replaced.insert(old_pack, new_pack);
        }
        if is_utex {
            compressed_count += 1;
        }
    }
    if !replaced.is_empty() {
        replace_packed_paths(packed_assets, &replaced);
    }

    // Also strip non-rendering metadata from any remaining non-StreamingAssets `.png` files
    // staged outside `asset_index` (e.g., meta-less or non-texture PNG assets).
    let extra_png_jobs: Vec<(String, PathBuf)> = staged_asset_sources
        .iter()
        .filter(|(pack_rel, src_path)| {
            if checked_pack_paths.contains(pack_rel.as_str()) {
                return false;
            }
            let unity_rel = pack_rel
                .strip_prefix("assets/")
                .unwrap_or(pack_rel.as_str());
            if crate::asset_discovery::is_streaming_assets_unity_path(unity_rel) {
                return false;
            }
            Path::new(unity_rel)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("png"))
                && src_path.is_file()
        })
        .map(|(pack_rel, src_path)| (pack_rel.clone(), src_path.clone()))
        .collect();
    if !extra_png_jobs.is_empty() {
        fs::create_dir_all(&cache_dir)?;
        let stripped_extras: Vec<(String, crate::png_strip::StrippedPngFile)> = extra_png_jobs
            .into_par_iter()
            .filter_map(|(pack_rel, src_path)| {
                crate::png_strip::strip_png_file_cached(&src_path, &cache_dir)
                    .map(|res| (pack_rel, res))
            })
            .collect();
        for (pack_rel, res) in stripped_extras {
            stripped_png_count.fetch_add(1, Ordering::Relaxed);
            stripped_src_bytes.fetch_add(res.source_bytes as usize, Ordering::Relaxed);
            stripped_out_bytes.fetch_add(res.stripped_bytes as usize, Ordering::Relaxed);
            staged_asset_sources.insert(pack_rel, res.path);
        }
    }

    if compressed_count > 0 {
        let rgba_mb = total_rgba_bytes.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
        let gpu_mb = total_compressed_bytes.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
        println!(
            "Compressed {compressed_count} Android texture(s) to {} ({:.1} MB GPU vs {:.1} MB RGBA8, {} cached)",
            mode.cache_tag(),
            gpu_mb,
            rgba_mb,
            cached_hits.load(Ordering::Relaxed),
        );
    }
    let resized_count = downscaled_non_block_count.load(Ordering::Relaxed);
    if resized_count > 0 {
        let src_mb = downscaled_src_bytes.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
        let out_mb = downscaled_out_bytes.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
        println!(
            "Downscaled {resized_count} non-block Android texture(s) to maxTextureSize ({src_mb:.1} MB -> {out_mb:.1} MB)",
        );
    }
    let stripped_count = stripped_png_count.load(Ordering::Relaxed);
    if stripped_count > 0 {
        let src_mb = stripped_src_bytes.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
        let out_mb = stripped_out_bytes.load(Ordering::Relaxed) as f64 / (1024.0 * 1024.0);
        println!(
            "Stripped metadata from {stripped_count} PNG(s) ({src_mb:.2} MB -> {out_mb:.2} MB)",
        );
    }
    Ok(())
}

#[cfg(test)]
fn compress_android_textures(
    project: &Project,
    unbound_assets: &Path,
    packed_assets: &mut Vec<String>,
    asset_index: &mut [PackedAssetEntry],
    mode: AndroidTextureCompression,
) -> Result<()> {
    let mut staged_asset_sources: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut orig_packs: Vec<String> = Vec::new();
    for e in asset_index.iter() {
        let p = unbound_assets.join(&e.pack_path);
        if p.is_file() {
            staged_asset_sources.insert(e.pack_path.clone(), p);
            orig_packs.push(e.pack_path.clone());
        }
    }
    compress_android_textures_incremental(
        project,
        packed_assets,
        asset_index,
        &mut staged_asset_sources,
        mode,
    )?;
    for (pack_rel, src_path) in &staged_asset_sources {
        let dst = unbound_assets.join(pack_rel);
        if src_path != &dst {
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(src_path, &dst)?;
        }
    }
    for old_pack in orig_packs {
        if !staged_asset_sources.contains_key(&old_pack) {
            let _ = fs::remove_file(unbound_assets.join(&old_pack));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
