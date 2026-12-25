//! Imported texture output types, format reporting, GPU channel metadata, and mip accessors.

use super::{
    BlockFormat, FilterMode, ProjectCompression, TEXTURE_FILE_ID, TextureFormat, TextureSettings,
    TextureShape, TextureType, WrapMode, compress_blocks, crunch, decode_block_level,
    decode_block_mips, encode_crunch,
};
use crate::sprite::SpriteDef;
use anyhow::Result;
use serde::{Deserialize, Serialize};

/// One mip level, rows bottom-up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MipLevel {
    pub width: u32,
    pub height: u32,
    #[serde(with = "serde_bytes")]
    pub data: Vec<u8>,
}

/// An imported texture: its mip chain, sampler state and the sprites defined on it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImportedTexture {
    /// The Texture2D's name: the file name without extension.
    pub name: String,
    /// Size of the imported texture (mip 0).
    pub width: u32,
    pub height: u32,
    /// Size of the source image, before NPOT scaling and the max-size clamp. Sprite rects in the
    /// `.meta` are in this space.
    pub original_width: u32,
    pub original_height: u32,
    pub format: TextureFormat,
    /// Sample with an sRGB view (only meaningful in a linear-colour-space project).
    pub srgb: bool,
    /// Mip 0 first; a single level when mipmaps are disabled. Rows are bottom-up (see the module
    /// documentation). A cubemap holds each face's chain in turn (+X, -X, +Y, -Y, +Z, -Z), a
    /// Texture2DArray each slice's chain in turn, a Texture3D one level after another, each level
    /// all its depth slices (which halve with the level, at least 1).
    pub mips: Vec<MipLevel>,
    /// Images: 6 for a cubemap, the slices of a Texture2DArray, the depth of a Texture3D, else 1.
    pub layers: u32,
    pub wrap_u: WrapMode,
    pub wrap_v: WrapMode,
    pub wrap_w: WrapMode,
    pub filter: FilterMode,
    pub aniso: i32,
    pub mip_bias: f32,
    /// `Texture2D.isReadable`: CPU access (`GetPixels`) is allowed.
    pub is_readable: bool,
    /// Some pixel is not fully opaque.
    pub has_alpha: bool,
    /// Sprite sub-assets (empty unless the texture type is Sprite).
    pub sprites: Vec<SpriteDef>,
    pub settings: TextureSettings,
    /// [`TextureSettings::hash`].
    pub import_settings_hash: u64,
    /// The texture as the build target stores it, block-compressed ([`super::storage`]); then
    /// [`ImportedTexture::mips`] holds what the blocks decode to (BC6H and ASTC HDR: floats).
    pub blocks: Option<Blocks>,
    /// Encoded Crunch data; `blocks` contains its transcoded GPU blocks.
    #[serde(default)]
    pub crunched: Option<Crunched>,
    /// The build target stores the pixels uncompressed ([`Storage::Uncompressed`]).
    #[serde(default)]
    pub uncompressed: bool,
    /// Unity's `TextureUsageMode`, which says how shaders decode the texture: 1 a double LDR
    /// lightmap, 2 an RGBM lightmap, 5 RGBM, 7 double LDR (HDR radiance stored as bytes), 3 a
    /// DXT5nm and 4 a plain normal map; 0 otherwise.
    #[serde(default)]
    pub usage_mode: i32,
    /// Why the texture is not stored the way the build target stores it (a compressed format
    /// Unbound does not produce, [`Storage::Unsupported`]; blocks of Unbound's own encoder), for
    /// the warning given when it is loaded.
    #[serde(default)]
    pub approximation: Option<String>,
    /// The mips block-compressed to BC7 for the GPU alone (4x smaller than RGBA8), where the
    /// build target compresses in a format Unbound does not produce (crunch,
    /// unmeasured cases) and the GPU samples BC7; a 2D RGBA8 texture of a size divisible by 4.
    /// Scripts see the uncompressed [`ImportedTexture::mips`].
    pub bc7: Option<Vec<serde_bytes::ByteBuf>>,
    /// The format of a DDS, KTX or ASTC source taken as it is ([`super::ihv`]) where no block format
    /// says it (ARGB32 texels).
    #[serde(default)]
    pub source_format: Option<i32>,
    /// Auxiliary cache blob key holding CPU-readable `mips` when block-compressed data is stored
    /// in the main entry and `mips` are omitted on disk for fast GPU-only warm loads.
    #[serde(default)]
    pub mips_blob: Option<String>,
    /// Cached mip count per layer when `mips` are offloaded to [`Self::mips_blob`] or decoded
    /// lazily from [`Self::blocks`].
    #[serde(default)]
    pub stored_mip_count: u32,
    /// Whether [`Self::blocks`] stores rows top-down (imported cubemap faces) so on-demand CPU
    /// mip decoding flips rows back to Unity's bottom-up order.
    #[serde(default)]
    pub blocks_top_down: bool,
    /// Target mobile block format whose CPU software encoding was skipped for desktop rendering
    /// (`blocks` is `None` and `mips` holds uncompressed pixels directly). Reported by
    /// [`Self::reported_format`] and lazily encoded on demand if raw blocks are requested.
    #[serde(default)]
    pub deferred_block_format: Option<BlockFormat>,
    /// Target mobile Crunch format whose CPU software encoding was skipped for desktop rendering
    /// (`crunched` and `blocks` are `None` and `mips` holds uncompressed pixels directly).
    #[serde(default)]
    pub deferred_crunch_format: Option<crunch::CrunchFormat>,
}

/// Cache blob kind and format version for offloaded CPU texture mip chains.
pub const TEXTURE_MIPS_BLOB_KIND: &str = "texture-mips";
pub const TEXTURE_MIPS_BLOB_VERSION: u32 = 1;

/// Compact source/import summary stored in the uncompressed cache entry header so
/// `texture-source` queries avoid reading or decompressing the full texture entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextureSourceHeader {
    pub width: u32,
    pub height: u32,
    pub original_width: u32,
    pub original_height: u32,
    pub has_alpha: bool,
    pub compressed_format: Option<i32>,
}

impl TextureSourceHeader {
    pub fn from_texture(texture: &ImportedTexture) -> Self {
        Self {
            width: texture.width,
            height: texture.height,
            original_width: texture.original_width,
            original_height: texture.original_height,
            has_alpha: texture.has_alpha,
            compressed_format: texture
                .effective_block_format()
                .map(BlockFormat::unity_format),
        }
    }
}

/// An import's block-compressed mip chain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Blocks {
    pub format: BlockFormat,
    /// Mip 0 first, each level whole 4x4 blocks.
    pub mips: Vec<serde_bytes::ByteBuf>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Crunched {
    pub format: crunch::CrunchFormat,
    pub data: serde_bytes::ByteBuf,
}

/// How the build target stores a texture's data.
#[derive(Debug, Clone, PartialEq)]
pub enum Storage {
    /// Uncompressed: its pixels as they are.
    Uncompressed,
    /// Uncompressed RGBA8, retaining four channels even when every texel is opaque.
    UncompressedRgba,
    /// Block-compressed in this format.
    Blocks(BlockFormat),
    /// A Crunch archive, also retained as ordinary GPU blocks after transcoding.
    Crunched(crunch::CrunchFormat),
    /// A compressed format Unbound does not produce (the reason): the pixels stay uncompressed.
    Unsupported(String),
}

/// Unity's `TextureFormat` values an import reports ([`ImportedTexture::reported_format`]).
pub mod unity_format {
    pub const ALPHA8: i32 = 1;
    pub const RGB24: i32 = 3;
    pub const RGBA32: i32 = 4;
    pub const RG16: i32 = 62;
    pub const R8: i32 = 63;
}

/// The channel a one-channel GPU format carries ([`ImportedTexture::gpu_channel`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuChannel {
    /// Alpha8: samples (0, 0, 0, a).
    Alpha,
    /// R8 or BC4: samples (r, 0, 0, 1).
    Red,
    /// RG16: samples (r, g, 0, 1); (r, g, 1, 1) through an sRGB view.
    RedGreen,
    /// RGB24: samples (r, g, b, 1).
    Opaque,
}

impl ImportedTexture {
    /// The Texture2D's fileID within the asset.
    pub const FILE_ID: i64 = TEXTURE_FILE_ID;

    /// The `format` the Editor reports for this import: its block format when block-compressed
    /// ([`super::storage`]); for an 8-bit import the target stores uncompressed with an automatic
    /// format (Unity 6000.0.71f1 Editor, tests/projects/urp texture-formats.jsonl, and
    /// tests/projects/texturecompression NpotOpaqueNormal, NpotNormal: a compressed setting on a
    /// size that is not compressed) a Cookie keeps its alpha alone (Alpha8), a Single Channel
    /// texture its channel (Alpha8 or R8), other textures RGB24 without transparent texels and
    /// RGBA32 with them (an 8-bit lightmap too: tests/projects/lightmapencoding LightmapLdr;
    /// double LDR bytes RGB24, RGBM bytes RGBA32). A Single Channel Alpha texture is Alpha8
    /// compressed too (texture-samples.jsonl SingleAlphaCompressed). None where Unbound keeps its
    /// RGBA32 or float answer: explicit uncompressed formats other than Alpha8, RGB24, RGBA32,
    /// RG16 and R8, compressed formats Unbound does not produce, HDR, normal maps, directional
    /// lightmaps and shadowmasks stored uncompressed (unmeasured).
    pub fn reported_format(&self) -> Option<i32> {
        if let Some(format) = self.source_format {
            return Some(format);
        }
        if let Some(archive) = &self.crunched {
            return Some(archive.format.unity_format());
        }
        if let Some(format) = self.deferred_crunch_format {
            return Some(format.unity_format());
        }
        if let Some(blocks) = &self.blocks {
            return Some(blocks.format.unity_format());
        }
        if let Some(format) = self.deferred_block_format {
            return Some(format.unity_format());
        }
        let s = &self.settings;
        if let Some(format) = self.explicit_byte_format() {
            return Some(format);
        }
        if self.uncompressed && self.format == TextureFormat::Rgba8 {
            if s.compressed_fallback_alpha == Some(false) {
                return Some(unity_format::RGB24);
            }
            match self.usage_mode {
                usage_mode::LIGHTMAP_DOUBLE_LDR | usage_mode::DOUBLE_LDR => {
                    return Some(unity_format::RGB24);
                }
                usage_mode::LIGHTMAP_RGBM | usage_mode::RGBM => {
                    return Some(unity_format::RGBA32);
                }
                _ => {}
            }
            if s.rgbm_encoding {
                return Some(unity_format::RGBA32);
            }
        }
        if self.opaque_fallback() {
            return Some(unity_format::RGB24);
        }
        if self.format != TextureFormat::Rgba8 || s.format_alpha.is_some() {
            return None;
        }
        if s.texture_type == TextureType::SingleChannel && s.single_channel_component == 0 {
            return Some(unity_format::ALPHA8);
        }
        if !self.uncompressed {
            return None;
        }
        match s.texture_type {
            TextureType::Cookie => Some(unity_format::ALPHA8),
            TextureType::SingleChannel => Some(unity_format::R8),
            TextureType::NormalMap | TextureType::Shadowmask | TextureType::DirectionalLightmap => {
                None
            }
            _ if self.has_alpha => Some(unity_format::RGBA32),
            _ => Some(unity_format::RGB24),
        }
    }

    /// The target block format of this import, whether already encoded in [`Self::blocks`] or
    /// deferred on the desktop rendering bypass ([`Self::deferred_block_format`]).
    pub fn effective_block_format(&self) -> Option<BlockFormat> {
        self.blocks
            .as_ref()
            .map(|b| b.format)
            .or(self.deferred_block_format)
    }

    /// Whether the target stores this texture in a block- or Crunch-compressed format (either
    /// encoded into [`Self::blocks`]/[`Self::crunched`] or deferred for desktop rendering).
    pub fn is_compressed(&self) -> bool {
        self.blocks.is_some()
            || self.crunched.is_some()
            || self.deferred_block_format.is_some()
            || self.deferred_crunch_format.is_some()
    }

    /// Materializes real block- or Crunch-compressed payloads for a texture whose mobile block
    /// encoding was deferred by the desktop rendering bypass. Expects [`Self::mips`] to be
    /// hydrated; no-op when [`Self::blocks`] is already populated or no deferred format is set.
    pub fn materialize_deferred_blocks(&mut self, project: &ProjectCompression) -> Result<()> {
        if self.blocks.is_some() {
            return Ok(());
        }
        if let Some(format) = self.deferred_crunch_format {
            let (archive, transcoded) = encode_crunch(self, format)?;
            self.blocks_top_down = false;
            self.blocks = Some(transcoded.blocks);
            self.crunched = Some(Crunched {
                format,
                data: serde_bytes::ByteBuf::from(archive),
            });
            self.deferred_crunch_format = None;
            self.deferred_block_format = None;
            return Ok(());
        }
        if let Some(format) = self.deferred_block_format {
            compress_blocks(self, format, project, false);
            self.deferred_block_format = None;
        }
        Ok(())
    }

    /// The one channel the GPU samples of an 8-bit import that keeps a single channel, as the
    /// Unity 6000.0.71f1 Editor samples it (tests/projects/urp texture-samples.jsonl): a Single
    /// Channel texture its alpha (Alpha8, compressed or not) or its red (R8, or BC4 compressed),
    /// a Cookie its alpha where it imports as Alpha8 (uncompressed; compressed cookies are
    /// unmeasured and keep their alpha in every channel); explicit Alpha8, R8, RG16 and RGB24
    /// imports their channels (RGB24 opaque). None for other textures and explicit formats.
    pub fn gpu_channel(&self) -> Option<GpuChannel> {
        if self
            .blocks
            .as_ref()
            .is_some_and(|b| b.format.is_astc() || b.format.is_eac())
            || self.deferred_block_format.is_some()
        {
            return None;
        }
        match self.explicit_byte_format() {
            Some(unity_format::ALPHA8) => return Some(GpuChannel::Alpha),
            Some(unity_format::R8) => return Some(GpuChannel::Red),
            Some(unity_format::RG16) => return Some(GpuChannel::RedGreen),
            Some(unity_format::RGB24) => return Some(GpuChannel::Opaque),
            Some(unity_format::RGBA32) => return None,
            _ => {}
        }
        let s = &self.settings;
        if self.format != TextureFormat::Rgba8 || s.format_alpha.is_some() {
            return None;
        }
        match s.texture_type {
            TextureType::SingleChannel if s.single_channel_component == 0 => {
                Some(GpuChannel::Alpha)
            }
            TextureType::SingleChannel => Some(GpuChannel::Red),
            TextureType::Cookie if self.reported_format() == Some(unity_format::ALPHA8) => {
                Some(GpuChannel::Alpha)
            }
            _ => None,
        }
    }

    /// An RGB block format's uncompressed byte fallback has opaque alpha too.
    pub(super) fn opaque_fallback(&self) -> bool {
        self.uncompressed
            && self.format == TextureFormat::Rgba8
            && (self.settings.compressed_fallback_alpha == Some(false)
                || (self.settings.format_alpha == Some(false)
                    && self.settings.explicit_format.is_some_and(|f| {
                        BlockFormat::from_unity_format(f as i32)
                            .is_some_and(|b| b.is_etc() && !b.is_eac())
                            || matches!(
                                crunch::CrunchFormat::from_unity(f as i32),
                                Some(crunch::CrunchFormat::Dxt1 | crunch::CrunchFormat::Etc1)
                            )
                    })))
    }

    /// The format of an 8-bit import whose build target names an uncompressed byte format
    /// explicitly (TextureImporterFormat Alpha8, RGB24, RGBA32, RG16 and R8 are the TextureFormat
    /// of the same value: tests/projects/texturecompression HeightR8, NormalsRG16, SmoothRGB24,
    /// NoiseRGBA32).
    fn explicit_byte_format(&self) -> Option<i32> {
        let format = self.settings.explicit_format? as i32;
        (self.format == TextureFormat::Rgba8
            && self.uncompressed
            && matches!(
                format,
                unity_format::ALPHA8
                    | unity_format::RGB24
                    | unity_format::RGBA32
                    | unity_format::RG16
                    | unity_format::R8
            ))
        .then_some(format)
    }

    /// The sprite with `file_id`.
    pub fn sprite(&self, file_id: i64) -> Option<&SpriteDef> {
        self.sprites.iter().find(|s| s.file_id == file_id)
    }

    /// Unity's TextureDimension: 2 a 2D texture, 3 a Texture3D, 4 a cubemap, 5 a Texture2DArray.
    pub fn dimension(&self) -> i32 {
        match self.settings.shape {
            TextureShape::Texture2D => 2,
            TextureShape::Texture3D => 3,
            TextureShape::Cube => 4,
            TextureShape::Texture2DArray => 5,
        }
    }

    /// Mip levels of each image (of the volume, for a Texture3D).
    pub fn mip_count(&self) -> usize {
        if !self.mips.is_empty() {
            if self.settings.shape == TextureShape::Texture3D {
                self.mips.len()
            } else {
                self.mips.len() / self.layers.max(1) as usize
            }
        } else {
            self.stored_mip_count as usize
        }
    }

    /// Whether this texture carries GPU-uploadable block data (`blocks` or `bc7`) so its decoded
    /// CPU `mips` can be offloaded into a separate lazy cache blob.
    pub fn can_offload_mips(&self) -> bool {
        let gpu_blocks = self.blocks.as_ref().is_some_and(|b| {
            b.format.is_bc()
                || b.format.is_astc()
                || (b.format.is_etc() && !b.format.is_eac() && b.format != BlockFormat::Etc2Rgba1)
        });
        gpu_blocks || (self.blocks.is_none() && self.bc7.is_some())
    }

    /// Whether CPU `mips` can be reconstructed deterministically from [`Self::blocks`] on demand,
    /// avoiding eager CPU decode and redundant `texture-mips` disk blobs during shallow imports.
    pub fn can_decode_mips_from_blocks(&self) -> bool {
        let Some(blocks) = &self.blocks else {
            return false;
        };
        if !self.can_offload_mips() {
            return false;
        }
        matches!(
            self.settings.shape,
            TextureShape::Texture2D | TextureShape::Cube
        ) && self.layers.max(1) as usize * self.mip_count() == blocks.mips.len()
    }

    /// Loads CPU `mips` from [`Self::mips_blob`] or decodes them on demand from [`Self::blocks`]
    /// if they were omitted for shallow GPU loading.
    pub fn ensure_mips(&mut self, cache: &crate::AssetCache) -> Result<()> {
        if !self.mips.is_empty() {
            return Ok(());
        }
        if let Some(key) = self.mips_blob.as_deref() {
            self.mips = cache.get_blob(TEXTURE_MIPS_BLOB_KIND, key)?;
        } else if self.can_decode_mips_from_blocks()
            && let Some(blocks) = &self.blocks
        {
            self.mips = decode_block_mips(
                blocks,
                self.width,
                self.height,
                self.layers,
                self.mip_count(),
                self.blocks_top_down,
            );
        }
        Ok(())
    }

    /// Returns layer 0, mip 0 RGBA8 bytes without mutating `self.mips`, decoding only mip 0 from
    /// stored GPU blocks when `self.mips` is empty and no separate `mips_blob` is required.
    pub fn decode_mip0(
        &self,
        cache: &crate::AssetCache,
    ) -> Result<Option<std::borrow::Cow<'_, [u8]>>> {
        if let Some(level0) = self.mips.first() {
            return Ok(Some(std::borrow::Cow::Borrowed(&level0.data)));
        }
        if self.mips_blob.is_none()
            && self.can_decode_mips_from_blocks()
            && let Some(blocks) = &self.blocks
            && let Some(level0) = blocks.mips.first()
        {
            let w = self.width.max(1);
            let h = self.height.max(1);
            return Ok(Some(std::borrow::Cow::Owned(decode_block_level(
                blocks.format,
                level0,
                w,
                h,
                self.blocks_top_down,
            ))));
        }
        if let Some(key) = self.mips_blob.as_deref() {
            let mips: Vec<MipLevel> = cache.get_blob(TEXTURE_MIPS_BLOB_KIND, key)?;
            return Ok(mips
                .into_iter()
                .next()
                .map(|m| std::borrow::Cow::Owned(m.data)));
        }
        Ok(None)
    }

    /// The mip `mip` of image `layer` (a Texture3D's level holds every depth slice; its only
    /// image is 0).
    pub fn level(&self, layer: usize, mip: usize) -> Option<&MipLevel> {
        let count = self.mip_count();
        if mip >= count || layer >= self.layers.max(1) as usize {
            return None;
        }
        if self.settings.shape == TextureShape::Texture3D {
            return (layer == 0).then(|| self.mips.get(mip)).flatten();
        }
        self.mips.get(layer * count + mip)
    }
}

/// Unity's `TextureUsageMode` values of HDR radiance stored as bytes.
pub mod usage_mode {
    pub const LIGHTMAP_DOUBLE_LDR: i32 = 1;
    pub const LIGHTMAP_RGBM: i32 = 2;
    pub const NORMALMAP_DXT5NM: i32 = 3;
    pub const NORMALMAP_PLAIN: i32 = 4;
    pub const RGBM: i32 = 5;
    pub const DOUBLE_LDR: i32 = 7;
}
