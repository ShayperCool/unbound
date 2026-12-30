//! The texture importer: decodes an image and applies `TextureImporter` settings the way Unity's
//! importer does, producing the mip chain the GPU texture is created from.
//!
//! Processing order (as in Unity): decode → alpha source → alpha-is-transparency dilation →
//! non-power-of-two scaling → max-size clamp → vertical flip → mipmaps.
//!
//! **Row order.** Unity stores textures bottom-up: row 0 of every mip level is the *bottom* row of
//! the image, so `GetPixel(0, 0)` and UV `(0, 0)` are the bottom-left corner, and sprite rects are
//! measured from the bottom-left. [`ImportedTexture`] keeps that order; a renderer that expects
//! top-down rows either flips the data or samples with `v' = 1 - v`.
//!
//! Block compression ([`bcn`]): on the Standalone target a 2D texture of power-of-two size is
//! stored in the format the Editor picks ([`ImportedTexture::blocks`]), and its pixels are what
//! those blocks decode to. Unmeasured ASTC profiles, crunch and other unmeasured cases keep
//! their pixels uncompressed. Cubemaps are imported as their six faces ([`ImportedTexture::layers`]);
//! Texture2DArray and Texture3D shapes as the cells of their flipbook (`flipbookColumns` x
//! `flipbookRows`), each slice processed like a 2D texture of the cell's size.

mod astc;
mod bcn;
mod compression;
pub mod crunch;
mod cubemap;
pub(crate) mod decoder;
mod encode;
pub mod etc;
pub mod ihv;
mod imported;
mod importer;
pub mod layered;
mod mipmaps;
mod pipeline;
mod pixels;
pub(crate) mod psd;
mod resize;
mod rgbm;
mod settings;
mod shapes;
mod specular;
#[cfg(test)]
mod tests;
pub(crate) mod tiff_samples;

pub use astc::{decode_f32 as decode_blocks_f32, decode_hdr_block};
pub use bcn::{
    BlockFormat, compress_editor_level, compress_level, compress_runtime_level, decode_bc6h_f32,
    decode_level as decode_blocks, decode_level_as_gpu,
};
pub use compression::{
    COMPRESSION_ASTC, COMPRESSION_ETC, COMPRESSION_ETC2, COMPRESSION_UNKNOWN,
    ForceExactMobileCompressionGuard, MobileCompressionBypass, ProjectCompression,
    desktop_mobile_compression_bypass, set_desktop_mobile_compression_bypass, storage,
};
pub use decoder::{
    EXTENSIONS, GIT_LFS_POINTER_PREFIX, GitLfsPointerError, ImageHeaderKind,
    guid_only_cube_measured, guid_only_cube_measured_dims, guid_only_header_len,
    guid_only_image_size, guid_only_image_size_from_file, has_valid_image_header,
    inspect_image_header, is_git_lfs_pointer, is_git_lfs_pointer_error,
};
pub use encode::{
    compress_astc_4x4, compress_astc_hdr_rgba_f32, compress_astc_rgba, compress_astc_rgba_channel,
    compress_bc7, compress_bcn_level, compress_etc2_rgb8, compress_etc2_rgba8,
    compress_ldr_block_level, decode_block_texel, encode_lighting,
};
pub use imported::{
    Blocks, Crunched, GpuChannel, ImportedTexture, MipLevel, Storage, TEXTURE_MIPS_BLOB_KIND,
    TEXTURE_MIPS_BLOB_VERSION, TextureSourceHeader, unity_format, usage_mode,
};
pub use importer::TextureImporter;
pub use pipeline::{
    GeneratedTexels, generate_2d_mip_chain_rgba8, import_generated, import_pixels, import_texture,
    resize_pixels,
};
pub use pixels::{dilate_rgba8, fit_max_size, flip_rows, imported_2d_dimensions, npot_size};
pub(crate) use settings::CURRENT_SERIALIZED_VERSION;
pub use settings::{
    AlphaSource, FilterMode, NpotScale, ResizeAlgorithm, TEXTURE_FILE_ID, TextureFormat,
    TextureSettings, TextureShape, TextureType, WrapMode, platform_format,
};
pub use shapes::convolve_cube;
pub use unbound_bundle::specular::convolve_default_reflection_rgba16f;

use compression::{force_exact_mobile_active, normalize_bypassed_mips};
#[cfg(test)]
use decoder::png_gamma_exponent;
use decoder::{decode, narrow_u16};
use encode::{
    compress_blocks, decode_block_level, decode_block_mips, encode_crunch, stored_as_bytes,
};
#[cfg(test)]
use pipeline::gamma_color;
use pipeline::mip_chain_with_columns;
use pixels::{Image, read_f32};
use shapes::{cube_convolves, import_cubemap, import_flipbook};

#[cfg(test)]
use crate::Importer;
#[cfg(test)]
use std::path::Path;
#[cfg(test)]
use unbound_yaml::Value;
