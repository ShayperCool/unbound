//! `TextureImporter` `.meta` settings and per-platform override resolution.

use crate::{
    meta::{boolean, float, importer, int},
    sprite::SpriteSettings,
};
use serde::{Deserialize, Serialize};
use unbound_yaml::Value;

/// The TextureImporter's serialized version in the 6000.0 Editor's .meta files
/// (`crate::new_meta`).
pub(crate) const CURRENT_SERIALIZED_VERSION: i64 = 13;
/// `TextureImporter.serializedVersion` from which per-platform `platformSettings` replaced the
/// top-level legacy format, max-size, and compression fields.
const PLATFORM_SETTINGS_SERIALIZED_VERSION: i64 = 4;

/// The fileID of the Texture2D object of an imported texture.
pub const TEXTURE_FILE_ID: i64 = 2_800_000;

/// `textureType`. Pre-5.5 types without a modern equivalent (Advanced, Reflection, `-1`) read as
/// [`TextureType::Default`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextureType {
    Default,
    NormalMap,
    /// "Editor GUI and Legacy GUI".
    Gui,
    Sprite,
    Cursor,
    Cookie,
    Lightmap,
    SingleChannel,
    Shadowmask,
    DirectionalLightmap,
}

impl TextureType {
    pub fn from_meta(value: i64) -> Self {
        match value {
            1 => Self::NormalMap,
            2 => Self::Gui,
            4 => Self::Cookie,
            6 => Self::Lightmap,
            7 => Self::Cursor,
            8 => Self::Sprite,
            10 => Self::SingleChannel,
            11 => Self::Shadowmask,
            12 => Self::DirectionalLightmap,
            _ => Self::Default,
        }
    }

    /// Types whose sampler defaults to clamping and that are never rescaled to a power of two.
    fn is_ui(self) -> bool {
        matches!(self, Self::Sprite | Self::Gui | Self::Cursor)
    }
}

/// `textureShape`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextureShape {
    Texture2D,
    Cube,
    Texture2DArray,
    Texture3D,
}

/// `alphaUsage` (`TextureImporter.alphaSource`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AlphaSource {
    None,
    FromInput,
    FromGrayScale,
}

/// `nPOTScale`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NpotScale {
    None,
    ToNearest,
    ToLarger,
    ToSmaller,
}

/// `resizeAlgorithm` of a platform setting: the filter used to fit `maxTextureSize`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResizeAlgorithm {
    Mitchell,
    Bilinear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WrapMode {
    Repeat,
    Clamp,
    Mirror,
    MirrorOnce,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FilterMode {
    Point,
    Bilinear,
    Trilinear,
}

/// The pixel format of the imported data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextureFormat {
    /// 8-bit RGBA; colour channels are sRGB-encoded when [`super::ImportedTexture::srgb`].
    Rgba8,
    /// 32-bit float RGBA, little-endian (HDR/EXR sources); always linear.
    Rgba32F,
}

impl TextureFormat {
    pub fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Rgba8 => 4,
            Self::Rgba32F => 16,
        }
    }
}

/// The `TextureImporter` settings that affect the imported data, read from a `.meta`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextureSettings {
    pub texture_type: TextureType,
    pub shape: TextureShape,
    /// For [`TextureType::SingleChannel`]: 0 alpha (Unity makes an Alpha8 texture), 1 red (R8,
    /// or BC4 compressed). The imported data stays RGBA ([`super::ImportedTexture::reported_format`]
    /// names the format, [`super::ImportedTexture::gpu_channel`] what the GPU samples).
    pub single_channel_component: i32,
    /// Colour data is sRGB (`sRGBTexture`, formerly `!linearTexture`). Normal maps never are.
    pub srgb: bool,
    /// The `.meta`'s own sRGB flag, which normal maps keep (on) too.
    #[serde(default)]
    pub srgb_flag: bool,
    /// In the measured import profile, compressed automatic Single Channel red mips use the authored
    /// colour-space flag while their GPU format stays linear.
    #[serde(default)]
    pub single_channel_mip_srgb: bool,
    /// Byte fallback for an ineligible compressed size: Some(true) keeps RGBA32, Some(false)
    /// keeps RGB24. None keeps the selected compressed or float representation.
    #[serde(default)]
    pub compressed_fallback_alpha: Option<bool>,
    /// Set by the importer in a gamma-space project: HDR colour is stored gamma-encoded.
    #[serde(default)]
    pub gamma_hdr: bool,
    /// The measured Android 2D colour compression path stores HDR radiance as RGBM bytes.
    #[serde(default)]
    pub rgbm_encoding: bool,
    /// Set by the importer: how the build target stores this texture's HDR radiance when it is
    /// a lightmap or an HDR cubemap ([`unbound_compat::LightingEncodings`]).
    #[serde(default)]
    pub hdr_encoding: unbound_compat::HdrEncoding,
    /// Set by the importer for a build target whose normal maps are encoded XYZ (what
    /// `UNITY_NO_DXT5nm` shaders read) instead of DXT5nm (1, y, y, x).
    #[serde(default)]
    pub normal_maps_xyz: bool,
    pub alpha_source: AlphaSource,
    pub alpha_is_transparency: bool,
    /// The effective maximum size for the build target.
    pub max_size: u32,
    pub resize_algorithm: ResizeAlgorithm,
    /// Effective NPOT scaling: always `None` for sprites and GUI textures.
    pub npot_scale: NpotScale,
    pub mipmaps: bool,
    /// `mipMapMode`: 0 box, 1 Kaiser.
    pub mip_filter: i32,
    /// `borderMipMap`.
    #[serde(default)]
    pub border_mipmap: bool,
    /// `fadeOut`: the mip levels where fading to gray starts and ends.
    #[serde(default)]
    pub mip_fade: Option<(i32, i32)>,
    /// `mipMapsPreserveCoverage`: the `alphaTestReferenceValue` whose coverage the mips keep.
    #[serde(default)]
    pub preserve_coverage: Option<f32>,
    /// A normal map made from the image's height ("Create from Grayscale"): `heightScale` and
    /// `normalMapFilter` (0 standard, 1 Sobel).
    #[serde(default)]
    pub normal_from_height: Option<(f32, i32)>,
    /// `flipGreenChannel` of a normal map.
    #[serde(default)]
    pub flip_green: bool,
    /// Whether the chosen target format stores alpha (`None`: automatic). A negotiated RGBA
    /// fallback also sets this flag. With an alpha-less "Alpha Source: None", only an automatic
    /// format drops the input alpha.
    #[serde(default)]
    pub format_alpha: Option<bool>,
    pub is_readable: bool,
    pub wrap_u: WrapMode,
    pub wrap_v: WrapMode,
    pub wrap_w: WrapMode,
    pub filter: FilterMode,
    pub aniso: i32,
    pub mip_bias: f32,
    pub sprite: SpriteSettings,
    /// `generateCubemap` (a Cube shape's layout): 6 auto, 5 full cubemap, 2 cylindrical, 1 sphere.
    pub cubemap_layout: i32,
    /// `cubemapConvolution`: 0 none, 1 specular (glossy reflection), 2 diffuse.
    pub cubemap_convolution: i32,
    /// `flipbookColumns`, `flipbookRows`: the cells of a Texture2DArray or Texture3D shape.
    #[serde(default = "one_by_one")]
    pub flipbook: (u32, u32),
    /// The build target keeps the pixels as they are: an uncompressed format (RGBA32, ...), or
    /// compression off. Such a texture is never block-compressed.
    #[serde(default)]
    pub uncompressed: bool,
    /// The build target's explicit TextureImporterFormat (`None`: automatic).
    #[serde(default)]
    pub explicit_format: Option<i64>,
    /// The build target's `textureCompression` for an automatic format: 0 none, 1 normal, 2 high,
    /// 3 low quality.
    #[serde(default)]
    pub compression: i32,
    /// The selected platform's `compressionQuality`, clamped to Unity's 0..100 range.
    #[serde(default = "default_compression_quality")]
    pub compression_quality: i32,
    /// `crunchedCompression` of the build target.
    #[serde(default)]
    pub crunched: bool,
    /// Android's "Split Alpha Channel" (`allowsAlphaSplitting`) of the build target.
    #[serde(default)]
    pub split_alpha: bool,
    /// `pSDRemoveMatte`: take Photoshop's white matte out of a flattened image with transparency.
    #[serde(default)]
    pub remove_matte: bool,
    /// `ignorePngGamma`: a PNG's gamma (its gAMA chunk) is left out ([`super::decoder::png_gamma_exponent`]).
    #[serde(default)]
    pub ignore_png_gamma: bool,
    /// `ignoreMipmapLimit`: the quality level's texture mipmap limit leaves the texture whole.
    #[serde(default)]
    pub ignore_mipmap_limit: bool,
}

fn default_compression_quality() -> i32 {
    50
}

fn one_by_one() -> (u32, u32) {
    (1, 1)
}

impl Default for TextureSettings {
    fn default() -> Self {
        Self::read(&Value::Null, "Standalone")
    }
}

impl TextureSettings {
    /// Resolves the target's HDR radiance encoding for this texture: lightmaps follow
    /// `lighting.lightmap`, non-normal cubemaps follow `lighting.cubemap`, and explicit formats
    /// or other texture types remain `HdrEncoding::Native`.
    pub fn resolve_hdr_encoding(
        &self,
        lighting: unbound_compat::LightingEncodings,
    ) -> unbound_compat::HdrEncoding {
        match self.texture_type {
            _ if self.explicit_format.is_some() => unbound_compat::HdrEncoding::Native,
            TextureType::Lightmap => lighting.lightmap,
            TextureType::NormalMap => unbound_compat::HdrEncoding::Native,
            _ if self.shape == TextureShape::Cube => lighting.cubemap,
            _ => unbound_compat::HdrEncoding::Native,
        }
    }

    /// Resolves whether floating-point HDR colour should be gamma-encoded on import for a
    /// project colour space (`gamma == true` when `m_ActiveColorSpace == 0`). Measured 2D HDR
    /// colour follows the project's colour space independently of the authored sRGB flag;
    /// other contexts follow `self.srgb` (matches [`super::TextureImporter::settings`]).
    pub fn resolve_gamma_hdr(&self, gamma: bool, measured_import_encoders: bool) -> bool {
        gamma
            && (self.srgb
                || (measured_import_encoders
                    && self.shape == TextureShape::Texture2D
                    && self.texture_type == TextureType::Default))
    }

    /// Reads the settings of a `.meta` (any layout from Unity 5.x on), with Unity's defaults for
    /// missing fields. `build_target` selects the platform override (`Standalone`, `Android`,
    /// `iPhone`, ...) applied when that platform is `overridden`.
    /// The settings a `.meta` gives the import, as a release outside the measured families reads
    /// them ([`Self::read_measured`]).
    pub fn read(meta: &Value, build_target: &str) -> Self {
        Self::read_measured(meta, build_target, false)
    }

    /// The settings a `.meta` gives the import; `oldest_measured`: the release reads a section of
    /// no serialized version as its measured family does ([`platform_compression`]).
    pub fn read_measured(meta: &Value, build_target: &str, oldest_measured: bool) -> Self {
        let imp = importer(meta, "TextureImporter");
        let texture_type = TextureType::from_meta(int(imp, "textureType").unwrap_or(0));
        let shape = match int(imp, "textureShape").unwrap_or(1) {
            2 => TextureShape::Cube,
            4 => TextureShape::Texture2DArray,
            8 => TextureShape::Texture3D,
            _ => TextureShape::Texture2D,
        };
        let alpha_source = alpha_source_of(imp);
        let platform = resolve_platform_settings(imp, build_target, alpha_source, oldest_measured);
        let srgb_flag = match boolean(imp, "mipmaps.sRGBTexture") {
            Some(srgb) => srgb,
            None => !boolean(imp, "mipmaps.linearTexture").unwrap_or(false),
        };
        let srgb = srgb_flag && texture_type != TextureType::NormalMap
            // A cookie is one (alpha) channel, which no sRGB decode applies to; a Single Channel
            // texture of an automatic format stays linear even when marked sRGB (R8_UNorm in the
            // Unity 6000.0.71f1 Editor, tests/projects/urp texture-samples.jsonl SingleRedSrgb;
            // explicit formats are unmeasured and keep the setting).
            && texture_type != TextureType::Cookie
            && !(texture_type == TextureType::SingleChannel
                && platform.explicit_format.is_none());
        let npot_scale = if texture_type.is_ui() {
            NpotScale::None
        } else {
            match int(imp, "nPOTScale").unwrap_or(1) {
                0 => NpotScale::None,
                2 => NpotScale::ToLarger,
                3 => NpotScale::ToSmaller,
                _ => NpotScale::ToNearest,
            }
        };
        let max_size = platform.max_size;
        let resize_algorithm = platform.resize_algorithm;
        let uncompressed = platform.uncompressed;
        let compression = platform.compression;
        let crunched = platform.crunched;
        let compression_quality = platform.compression_quality;
        let split_alpha = platform.split_alpha;
        let format_alpha = platform.explicit_format.map(format_has_alpha);
        let normal_map = texture_type == TextureType::NormalMap;

        // Sampler state. `-1` (and `-100` for the mip bias) mean "the type's default". Settings of
        // their own serialized version (2 and later) hold a wrap key per axis; settings without one
        // are of version 1, whose `wrapMode` is every axis's and whose per-axis keys are not read.
        // A wrap neither holds reads Repeat whatever the type in a section of the release's
        // serialized version or of none (matches the Unity 6000.0.71f1 Editor,
        // tests/projects/importermeta change.GuiNoWrap, tests/projects/spritemeta texture/KeepWrap*,
        // Bare, CurrentWrap*), the type's default in a section of an older version (not measured).
        let versioned = matches!(imp.get("textureSettings"), Some(map) if map.get("serializedVersion").is_some());
        let wrap = |key: &str| -> WrapMode {
            let value = if versioned {
                int(imp, &format!("textureSettings.{key}"))
                    .or_else(|| int(imp, "textureSettings.wrapMode"))
            } else {
                int(imp, "textureSettings.wrapMode")
            };
            let older =
                int(imp, "serializedVersion").is_some_and(|v| v < CURRENT_SERIALIZED_VERSION);
            match value.unwrap_or(if older { -1 } else { 0 }) {
                0 => WrapMode::Repeat,
                1 => WrapMode::Clamp,
                2 => WrapMode::Mirror,
                3 => WrapMode::MirrorOnce,
                _ if texture_type.is_ui() => WrapMode::Clamp,
                _ => WrapMode::Repeat,
            }
        };
        // A Cube shape clamps on every axis, whatever its wrap settings say (a Repeat meta
        // imports as Clamp, Clamp, Clamp in the 6000.0 Editor: tests/projects/texturearrays).
        let wrap = |key: &str| {
            if shape == TextureShape::Cube {
                WrapMode::Clamp
            } else {
                wrap(key)
            }
        };
        let filter = match int(imp, "textureSettings.filterMode").unwrap_or(-1) {
            0 => FilterMode::Point,
            2 => FilterMode::Trilinear,
            _ => FilterMode::Bilinear,
        };
        let aniso = match int(imp, "textureSettings.aniso").unwrap_or(-1) {
            a if a < 0 => 1,
            a => a.min(16) as i32,
        };
        let mip_bias = match float(imp, "textureSettings.mipBias") {
            Some(b) if b != -1.0 && b != -100.0 => b,
            _ => 0.0,
        };

        TextureSettings {
            texture_type,
            shape,
            single_channel_component: int(imp, "singleChannelComponent").unwrap_or(0) as i32,
            srgb,
            srgb_flag,
            single_channel_mip_srgb: false,
            compressed_fallback_alpha: None,
            gamma_hdr: false,
            rgbm_encoding: false,
            hdr_encoding: unbound_compat::HdrEncoding::Native,
            normal_maps_xyz: false,
            alpha_source,
            alpha_is_transparency: boolean(imp, "alphaIsTransparency").unwrap_or(false),
            max_size,
            resize_algorithm,
            npot_scale,
            mipmaps: boolean(imp, "mipmaps.enableMipMap").unwrap_or(true),
            mip_filter: int(imp, "mipmaps.mipMapMode").unwrap_or(0) as i32,
            border_mipmap: boolean(imp, "mipmaps.borderMipMap").unwrap_or(false),
            mip_fade: boolean(imp, "mipmaps.fadeOut").unwrap_or(false).then(|| {
                (
                    int(imp, "mipmaps.mipMapFadeDistanceStart").unwrap_or(1) as i32,
                    int(imp, "mipmaps.mipMapFadeDistanceEnd").unwrap_or(3) as i32,
                )
            }),
            preserve_coverage: boolean(imp, "mipmaps.mipMapsPreserveCoverage")
                .unwrap_or(false)
                .then(|| float(imp, "mipmaps.alphaTestReferenceValue").unwrap_or(0.5)),
            normal_from_height: (normal_map
                && boolean(imp, "bumpmap.convertToNormalMap").unwrap_or(false))
            .then(|| {
                (
                    float(imp, "bumpmap.heightScale").unwrap_or(0.25),
                    int(imp, "bumpmap.normalMapFilter").unwrap_or(0) as i32,
                )
            }),
            flip_green: normal_map && boolean(imp, "bumpmap.flipGreenChannel").unwrap_or(false),
            format_alpha,
            is_readable: boolean(imp, "isReadable").unwrap_or(false),
            // A .meta written before the setting's rename keeps its former name.
            ignore_mipmap_limit: boolean(imp, "ignoreMipmapLimit")
                .or_else(|| boolean(imp, "ignoreMasterTextureLimit"))
                .unwrap_or(false),
            wrap_u: wrap("wrapU"),
            wrap_v: wrap("wrapV"),
            wrap_w: wrap("wrapW"),
            filter,
            aniso,
            mip_bias,
            sprite: SpriteSettings::read(imp, texture_type == TextureType::Sprite),
            cubemap_layout: int(imp, "generateCubemap").unwrap_or(6) as i32,
            cubemap_convolution: int(imp, "cubemapConvolution").unwrap_or(0) as i32,
            flipbook: (
                int(imp, "flipbookColumns").unwrap_or(1).max(1) as u32,
                int(imp, "flipbookRows").unwrap_or(1).max(1) as u32,
            ),
            uncompressed,
            explicit_format: platform.explicit_format,
            compression,
            compression_quality,
            crunched,
            split_alpha,
            remove_matte: boolean(imp, "pSDRemoveMatte").unwrap_or(false),
            ignore_png_gamma: boolean(imp, "ignorePngGamma").unwrap_or(false),
        }
    }

    pub(super) fn output_format(&self, source: TextureFormat) -> TextureFormat {
        if self.compressed_fallback_alpha.is_some() {
            TextureFormat::Rgba8
        } else {
            source
        }
    }

    /// A stable hash of the settings, for callers that key derived data on them.
    pub fn hash(&self) -> u64 {
        let bytes = postcard::to_allocvec(self).expect("settings serialize");
        let hash = blake3::hash(&bytes);
        u64::from_le_bytes(hash.as_bytes()[..8].try_into().unwrap())
    }
}

fn alpha_source_of(imp: &Value) -> AlphaSource {
    match int(imp, "alphaUsage") {
        Some(0) => AlphaSource::None,
        Some(2) => AlphaSource::FromGrayScale,
        Some(_) => AlphaSource::FromInput,
        None if boolean(imp, "grayScaleToAlpha") == Some(true) => AlphaSource::FromGrayScale,
        None => AlphaSource::FromInput,
    }
}

/// Resolved per-target platform import parameters.
struct ResolvedPlatformSettings {
    max_size: u32,
    resize_algorithm: ResizeAlgorithm,
    explicit_format: Option<i64>,
    compression: i32,
    compression_quality: i32,
    crunched: bool,
    split_alpha: bool,
    uncompressed: bool,
}

/// Looks up the overridden `build_target` entry and the `DefaultTexturePlatform` entry in
/// `platformSettings` (or legacy `buildTargetSettings`).
fn find_platform_entries<'a>(
    imp: &'a Value,
    build_target: &str,
) -> (Option<&'a Value>, Option<&'a Value>) {
    let entries = imp
        .get("platformSettings")
        .or_else(|| imp.get("buildTargetSettings"))
        .and_then(Value::as_seq)
        .unwrap_or_default();
    let entry = |target: &str, require_override: bool| {
        entries.iter().find(|e| {
            e.get("buildTarget").and_then(Value::as_str) == Some(target)
                // `buildTargetSettings` (pre-5.5) lists only overridden targets.
                && (!require_override || boolean(e, "overridden").unwrap_or(true))
        })
    };
    (
        entry(build_target, true),
        entry("DefaultTexturePlatform", false),
    )
}

/// Whether the importer section uses `platformSettings` (`serializedVersion >= 4`) rather than the
/// pre-5.5 top-level format/size/compression fields.
fn uses_platform_settings(imp: &Value) -> bool {
    int(imp, "serializedVersion").is_some_and(|v| v >= PLATFORM_SETTINGS_SERIALIZED_VERSION)
}

/// Whether a `TextureImporterFormat` value represents a block-compressed format (DXT, BC4-7,
/// PVRTC, ETC/EAC, ATC, ASTC, and their crunched forms).
fn is_compressed_format(format: i64) -> bool {
    matches!(format, 10 | 12 | 24..=61 | 64..=71)
}

/// Whether a legacy `TextureImporterFormat` value enables crunch compression.
fn is_crunched_legacy_format(format: i64) -> bool {
    matches!(format, -5 | 28 | 29 | 64 | 65)
}

/// Resolves the platform settings for `build_target`.
///
/// For `serializedVersion >= 4`, an overridden entry for `build_target` takes precedence; otherwise
/// `DefaultTexturePlatform` is used (synthesized at Unity's defaults: `maxTextureSize = 2048`,
/// `resizeAlgorithm = Mitchell`, `textureFormat = Automatic`, `textureCompression = Compressed`,
/// `compressionQuality = 50`, `crunchedCompression = false` when absent from `platformSettings`).
/// Top-level legacy fields (`maxTextureSize`, `compressionQuality`, `textureFormat`) are only
/// applied to the default platform when their corresponding `*Set` flag is nonzero (matching the
/// Unity 6000.0.71f1 Editor, `tests/projects/textureemptyplatform`).
///
/// For older or unversioned sections, missing platform entries fall back to the top-level keys; a
/// section of no serialized version without a matching platform entry reads uncompressed in
/// measured families (`oldest_measured`, `tests/projects/spritemeta`).
fn resolve_platform_settings(
    imp: &Value,
    build_target: &str,
    alpha_source: AlphaSource,
    oldest_measured: bool,
) -> ResolvedPlatformSettings {
    let (overridden, default_entry) = find_platform_entries(imp, build_target);
    let modern = uses_platform_settings(imp);

    let (
        mut max_size,
        resize_algorithm,
        explicit_format,
        compression,
        mut compression_quality,
        crunched,
        split_alpha,
    ) = if modern {
        let chosen = overridden.or(default_entry);
        let mut max_size = chosen
            .and_then(|e| int(e, "maxTextureSize"))
            .unwrap_or(2048);
        let resize_algorithm = match chosen.and_then(|e| int(e, "resizeAlgorithm")) {
            Some(1) => ResizeAlgorithm::Bilinear,
            _ => ResizeAlgorithm::Mitchell,
        };
        let mut explicit_format = chosen
            .and_then(|e| int(e, "textureFormat"))
            .filter(|&f| f >= 0);
        let mut compression = chosen
            .and_then(|e| int(e, "textureCompression"))
            .unwrap_or(1);
        let mut compression_quality = chosen
            .and_then(|e| int(e, "compressionQuality"))
            .unwrap_or(50);
        let mut crunched = chosen
            .and_then(|e| boolean(e, "crunchedCompression"))
            .unwrap_or(false);
        let split_alpha = chosen
            .and_then(|e| boolean(e, "allowsAlphaSplitting"))
            .unwrap_or(false);

        // Legacy top-level setters apply to the default platform only when flagged.
        if overridden.is_none() {
            if boolean(imp, "maxTextureSizeSet") == Some(true)
                && let Some(size) = int(imp, "maxTextureSize")
            {
                max_size = size;
            }
            if boolean(imp, "compressionQualitySet") == Some(true)
                && let Some(quality) = int(imp, "compressionQuality")
            {
                compression_quality = quality;
            }
            if boolean(imp, "textureFormatSet") == Some(true)
                && let Some(old_fmt) = int(imp, "textureFormat")
            {
                explicit_format = None;
                crunched = false;
                match old_fmt {
                    -2 => {
                        explicit_format = Some(if alpha_source == AlphaSource::None {
                            7
                        } else {
                            2
                        });
                    }
                    -1 | -7 => compression = 1,
                    -5 => {
                        compression = 1;
                        crunched = true;
                    }
                    f if is_compressed_format(f) => {
                        compression = if f == 25 { 2 } else { 1 };
                        if is_crunched_legacy_format(f) {
                            crunched = true;
                        }
                    }
                    _ => compression = 0,
                }
            }
        }
        (
            max_size,
            resize_algorithm,
            explicit_format,
            compression,
            compression_quality,
            crunched,
            split_alpha,
        )
    } else {
        let chosen = overridden.or(default_entry);
        let global_max = int(imp, "maxTextureSize").unwrap_or(2048);
        let max_size = chosen
            .and_then(|e| int(e, "maxTextureSize"))
            .unwrap_or(global_max);
        let resize_algorithm = match chosen.and_then(|e| int(e, "resizeAlgorithm")) {
            Some(1) => ResizeAlgorithm::Bilinear,
            _ => ResizeAlgorithm::Mitchell,
        };
        let explicit_format = chosen
            .and_then(|e| int(e, "textureFormat"))
            .or_else(|| int(imp, "textureFormat"))
            .filter(|&f| f >= 0);
        let compression = match chosen {
            Some(entry) => int(entry, "textureCompression")
                .or_else(|| int(imp, "textureCompression"))
                .unwrap_or(1),
            None if oldest_measured && is_oldest_section(imp) => 0,
            None => int(imp, "textureCompression").unwrap_or(1),
        };
        let compression_quality = chosen
            .and_then(|e| int(e, "compressionQuality"))
            .or_else(|| int(imp, "compressionQuality"))
            .unwrap_or(50);
        let crunched = chosen
            .and_then(|e| boolean(e, "crunchedCompression"))
            .or_else(|| boolean(imp, "crunchedCompression"))
            .unwrap_or(false);
        let split_alpha = chosen
            .and_then(|e| boolean(e, "allowsAlphaSplitting"))
            .unwrap_or(false);
        (
            max_size,
            resize_algorithm,
            explicit_format,
            compression,
            compression_quality,
            crunched,
            split_alpha,
        )
    };

    max_size = max_size.clamp(1, 16384);
    compression_quality = compression_quality.clamp(0, 100);
    let uncompressed = match explicit_format {
        Some(format) => !is_compressed_format(format),
        None => compression == 0,
    };

    ResolvedPlatformSettings {
        max_size: max_size as u32,
        resize_algorithm,
        explicit_format,
        compression: compression as i32,
        compression_quality: compression_quality as i32,
        crunched,
        split_alpha,
        uncompressed,
    }
}

/// The build target's explicit TextureImporterFormat; `None` for `Automatic`.
pub fn platform_format(imp: &Value, build_target: &str) -> Option<i64> {
    resolve_platform_settings(imp, build_target, alpha_source_of(imp), false).explicit_format
}

/// Whether a TextureImporterFormat has an alpha channel.
fn format_has_alpha(format: i64) -> bool {
    // Alpha8, ARGB16, RGBA32, ARGB32, DXT5, RGBA16, RGBAHalf, RGBAFloat, BC7, DXT5 crunched,
    // PVRTC RGBA, ETC2 with alpha, ASTC (LDR 48..=53, legacy ASTC_RGBA 54..=59, HDR 66..=71),
    // ETC2 RGBA crunched, RGBA64.
    matches!(
        format,
        1 | 2 | 4 | 5 | 12 | 13 | 17 | 20 | 25 | 29 | 31 | 33 | 46 | 47 | 48..=59 | 65..=71 | 74
    )
}

/// Whether a texture section is of the oldest layout: one of no serialized version.
fn is_oldest_section(imp: &Value) -> bool {
    imp.as_map().is_some() && imp.get("serializedVersion").is_none()
}
