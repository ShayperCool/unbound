//! 2D, generated, and raw-pixel texture import pipelines and mip chain generation.

use super::{
    AlphaSource, Image, ImportedTexture, MipLevel, TextureFormat, TextureSettings, TextureShape,
    TextureType, astc, cube_convolves, decode, import_cubemap, import_flipbook,
    imported_2d_dimensions, mipmaps, read_f32, resize, usage_mode,
};
use crate::{asset_name, meta::importer, sprite};
use anyhow::{Context, Result};
use std::path::Path;
use unbound_yaml::Value;

/// Imports a texture with already-read `settings` (`meta` supplies the sprite sheet).
pub fn import_texture(
    source: &Path,
    bytes: &[u8],
    meta: &Value,
    settings: TextureSettings,
) -> Result<ImportedTexture> {
    let image = decode(
        source,
        bytes,
        settings.remove_matte,
        !settings.ignore_png_gamma,
    )
    .context("decoding")?;
    import_image(source, image, meta, settings)
}

/// The texels of a script-made texture, rows bottom-up as Unity's colour buffers are.
pub enum GeneratedTexels {
    /// RGBA8 colour (TextureGenerator's `Color32` buffer).
    Rgba8(Vec<u8>),
    /// Linear RGBA float colour (its `Color` buffer) of a gamma-space project.
    LinearColor(Vec<[f32; 4]>),
}

/// A texture made from the caller's texels (`width` x `height`) instead of a file, imported as a
/// file with the `.meta`-shaped `meta` and its `settings` would be: TextureGenerator.GenerateTexture
/// (matches the Unity 6000.0.71f1 Editor, tests/projects/toolapis). `name` names the texture and
/// its messages.
///
/// Linear float colour (`GeneratedTexels::LinearColor`) is gamma-encoded and rounded to bytes for
/// the top level, whatever the texture's sRGB setting, and its mips are filtered from the floats:
/// an sRGB texture's from the linear colour, encoded per level; a linear texture's from the
/// gamma-encoded colour (tests/projects/toolapis g.colorOverload, g.colorOverloadLinear). Where
/// the import changes the top level's texels (resizing, dilation, alpha from gray or none, a
/// cookie, a normal map) the floats no longer describe it: those mips come from the bytes, which
/// is unmeasured, and a warning says so.
pub fn import_generated(
    name: &str,
    width: u32,
    height: u32,
    texels: GeneratedTexels,
    meta: &Value,
    settings: TextureSettings,
) -> Result<ImportedTexture> {
    let count = width as usize * height as usize;
    let (bytes, colors) = match texels {
        GeneratedTexels::Rgba8(bytes) => (bytes, None),
        GeneratedTexels::LinearColor(colors) => {
            anyhow::ensure!(
                colors.len() == count,
                "{} colours for a {width}x{height} image",
                colors.len()
            );
            let gamma: Vec<[f32; 4]> = colors.iter().map(|&c| gamma_color(c)).collect();
            let mut bytes = Vec::with_capacity(count * 4);
            for c in &gamma {
                bytes.extend_from_slice(&c.map(|v| mipmaps::quantize((v * 255.0) as f64)));
            }
            (bytes, Some((colors, gamma)))
        }
    };
    anyhow::ensure!(
        bytes.len() == count * 4,
        "{} texel bytes for a {width}x{height} RGBA8 image",
        bytes.len()
    );
    let top = colors.is_some().then(|| bytes.clone());
    let mut image = Image {
        width,
        height,
        format: TextureFormat::Rgba8,
        data: bytes,
    };
    // The import works on rows top-down, as files decode.
    image.flip_rows();
    let mut texture = import_image(Path::new(name), image, meta, settings)?;
    if let (Some((linear, gamma)), Some(top)) = (colors, top)
        && texture.mips.len() > 1
    {
        let settings = &texture.settings;
        let plain = texture.format == TextureFormat::Rgba8
            && settings.shape == TextureShape::Texture2D
            && settings.normal_from_height.is_none()
            && settings.texture_type != TextureType::NormalMap
            && texture.mips[0].data == top;
        if plain {
            let srgb = (settings.srgb || settings.single_channel_mip_srgb)
                && settings.texture_type != TextureType::Lightmap;
            let floats = if srgb { linear } else { gamma };
            let top = mipmaps::Level::from_floats(width, height, floats);
            let options = mip_options(settings);
            let encoding = mip_encoding(settings, None, srgb);
            let mut level = mipmaps::next_level(&top, &options, None);
            drop(top);
            for i in 1..texture.mips.len() {
                let next = (i + 1 < texture.mips.len())
                    .then(|| mipmaps::next_level(&level, &options, None));
                texture.mips[i].data = level.into_encode(i, TextureFormat::Rgba8, &encoding);
                if let Some(next) = next {
                    level = next;
                } else {
                    break;
                }
            }
        } else {
            tracing::warn!(
                "{name}: the mips of a texture generated from Color texels whose import changes them \
                 (resizing, dilation, alpha, a cookie or a normal map) are filtered from bytes; \
                 the Editor's filtering there is unmeasured"
            );
        }
    }
    Ok(texture)
}

/// A linear colour gamma-encoded (alpha as it is).
pub(super) fn gamma_color(c: [f32; 4]) -> [f32; 4] {
    [
        mipmaps::linear_to_gamma(c[0]),
        mipmaps::linear_to_gamma(c[1]),
        mipmaps::linear_to_gamma(c[2]),
        c[3],
    ]
}

/// Imports a decoded image (rows top-down) of `source`.
fn import_image(
    source: &Path,
    mut image: Image,
    meta: &Value,
    mut settings: TextureSettings,
) -> Result<ImportedTexture> {
    settings.rgbm_encoding &= image.format == TextureFormat::Rgba32F;
    // An 8-bit lightmap is encoded as well (encode_lighting); other 8-bit textures keep their
    // bytes.
    if image.format != TextureFormat::Rgba32F && settings.texture_type != TextureType::Lightmap {
        settings.hdr_encoding = unbound_compat::HdrEncoding::Native;
    }
    if settings.rgbm_encoding || settings.hdr_encoding != unbound_compat::HdrEncoding::Native {
        // RGBM and double LDR conversion consume filtered linear radiance in either project
        // colour space (encode_lighting).
        settings.gamma_hdr = false;
    }
    if settings.hdr_encoding != unbound_compat::HdrEncoding::Native
        && image.format == TextureFormat::Rgba8
    {
        // An encoded 8-bit lightmap's radiance is its stored value (byte / 255, whatever its sRGB
        // setting), filtered into mips and encoded as floats are (tests/projects/
        // lightmapencoding LightmapLdr, mips/ldrLevel1).
        image.data = image
            .data
            .iter()
            .flat_map(|&b| (f32::from(b) / 255.0).to_le_bytes())
            .collect();
        image.format = TextureFormat::Rgba32F;
    }
    let (original_width, original_height) = (image.width, image.height);
    let (w, h) = imported_2d_dimensions(image.width, image.height, &settings);
    resolve_size_fallback(&mut settings, w, h, image.format);
    // HDR colour in a gamma project is gamma-encoded: a 2D texture's per level after resizing and
    // filtering (measured with tests/projects/textureimport), a cubemap's here before its faces
    // are cut (unmeasured order), a glossy-convolved cubemap's mips after the convolution
    // (import_cubemap; unmeasured).
    if settings.gamma_hdr
        && image.format == TextureFormat::Rgba32F
        && settings.shape == TextureShape::Cube
        && !cube_convolves(&image, &settings)?
    {
        image.linear_to_gamma();
    }

    match settings.alpha_source {
        // Only an automatic format leaves the alpha out; an explicit one with alpha keeps it.
        // Baked lightmaps, directional lightmaps, and shadowmasks keep theirs under "None" (the
        // Editor's lightmap alpha is 0 in unused texels, directional lightmaps store directionality
        // in alpha, and a shadowmask's unused fourth channel is 0: Unity 6000.0.71f1,
        // tests/projects/urp texture-formats.jsonl).
        AlphaSource::None
            if settings.format_alpha != Some(true)
                && !matches!(
                    settings.texture_type,
                    TextureType::Lightmap
                        | TextureType::Shadowmask
                        | TextureType::DirectionalLightmap
                ) =>
        {
            image.set_opaque()
        }
        AlphaSource::FromGrayScale => image.alpha_from_gray(),
        AlphaSource::None | AlphaSource::FromInput => {}
    }
    if settings.texture_type == TextureType::Cookie {
        image.alpha_to_all_channels();
    }
    // The Editor dilates whenever the texture's format stores alpha (an automatic one does
    // whenever the image has transparent texels to fill).
    let dilate = settings.alpha_is_transparency && settings.format_alpha != Some(false);
    if matches!(
        settings.shape,
        TextureShape::Texture2DArray | TextureShape::Texture3D
    ) {
        return import_flipbook(source, image, settings, dilate);
    }
    if dilate {
        image.dilate_transparent();
    }

    if settings.shape == TextureShape::Cube {
        return import_cubemap(source, image, settings, (original_width, original_height));
    }

    if (w, h) != (image.width, image.height) {
        image = image.resize(w, h, settings.resize_algorithm)?;
    }
    image.flip_rows();
    let format = settings.output_format(image.format);
    let mips = mip_chain(image, &settings);
    let has_alpha = match format {
        TextureFormat::Rgba8 => !astc::is_opaque_rgba8(&mips[0].data),
        TextureFormat::Rgba32F => mips[0]
            .data
            .as_chunks::<16>()
            .0
            .iter()
            .any(|p| read_f32(&p[12..]) < 1.0),
    };

    let name = asset_name(source);
    let mut sprites = sprite::read_sprites(
        importer(meta, "TextureImporter"),
        &settings.sprite,
        &name,
        (original_width, original_height),
        (mips[0].width, mips[0].height),
    );
    if !sprites.is_empty() {
        let rgba = (format == TextureFormat::Rgba8).then_some(&mips[0].data[..]);
        if rgba.is_none() {
            tracing::warn!(
                "{}: the alpha of a floating-point texture is not traced: its sprites get no \
                 traced Tight mesh or physics shape from it (Unbound traces 8-bit alpha only)",
                source.display()
            );
        }
        let polygon = settings.sprite.mode == sprite::SpriteMode::Polygon;
        for s in &mut sprites {
            sprite::build_geometry(s, mips[0].width, mips[0].height, rgba, polygon);
        }
    }
    let usage_mode = normal_map_usage(&settings);
    Ok(ImportedTexture {
        name,
        width: mips[0].width,
        height: mips[0].height,
        original_width,
        original_height,
        format,
        srgb: settings.srgb,
        mips,
        wrap_u: settings.wrap_u,
        wrap_v: settings.wrap_v,
        wrap_w: settings.wrap_w,
        filter: settings.filter,
        aniso: settings.aniso,
        mip_bias: settings.mip_bias,
        is_readable: settings.is_readable,
        has_alpha,
        sprites,
        import_settings_hash: settings.hash(),
        settings,
        layers: 1,
        blocks: None,
        crunched: None,
        uncompressed: false,
        usage_mode,
        approximation: None,
        bc7: None,
        source_format: None,
        mips_blob: None,
        stored_mip_count: 0,
        blocks_top_down: false,
        deferred_block_format: None,
        deferred_crunch_format: None,
    })
}

/// A normal map's usage mode: DXT5nm-encoded (x in alpha, y in green) on targets whose shaders
/// unpack that, plain XYZ on the others; 0 for other textures. Editor previews pick their
/// material by it (tests/projects/editorpreviewtexture pixels/7,1).
fn normal_map_usage(settings: &TextureSettings) -> i32 {
    match settings.texture_type {
        TextureType::NormalMap if settings.normal_maps_xyz => usage_mode::NORMALMAP_PLAIN,
        TextureType::NormalMap => usage_mode::NORMALMAP_DXT5NM,
        _ => 0,
    }
}

/// Keeps the compressed-size byte fallback only where the final size and format need it (an
/// image of `w` x `h` in `format`).
fn resolve_size_fallback(settings: &mut TextureSettings, w: u32, h: u32, format: TextureFormat) {
    settings.compressed_fallback_alpha = settings.compressed_fallback_alpha.filter(|alpha| {
        let invalid_mips = settings.mipmaps && (!w.is_power_of_two() || !h.is_power_of_two());
        if *alpha {
            // Automatic HDR remains ETC2 rather than following an ASTC project default.
            invalid_mips && (format == TextureFormat::Rgba8 || settings.explicit_format.is_some())
        } else {
            format == TextureFormat::Rgba32F && (invalid_mips || w % 4 != 0 || h % 4 != 0)
        }
    });
    if let Some(alpha) = settings.compressed_fallback_alpha {
        // Filter full radiance before narrowing each level; compressed HDR size fallbacks
        // do not apply HDR gamma conversion. ASTC keeps alpha; BC6H's RGB fallback drops it.
        settings.gamma_hdr = false;
        if format == TextureFormat::Rgba32F {
            settings.srgb = false;
        }
        settings.format_alpha = Some(alpha);
    }
}

/// A 2D texture made of RGBA8 texels (rows bottom-up) instead of a file, such as a sprite atlas
/// page: its mip chain and sampler state from `settings` (no resizing, dilation or sprites).
/// [`super::TextureImporter::store`] then stores it as the build target does.
pub fn import_pixels(
    name: &str,
    width: u32,
    height: u32,
    texels: Vec<u8>,
    mut settings: TextureSettings,
) -> ImportedTexture {
    resolve_size_fallback(&mut settings, width, height, TextureFormat::Rgba8);
    let image = Image {
        width,
        height,
        format: TextureFormat::Rgba8,
        data: texels,
    };
    let mips = mip_chain(image, &settings);
    let has_alpha = !astc::is_opaque_rgba8(&mips[0].data);
    ImportedTexture {
        name: name.to_string(),
        width,
        height,
        original_width: width,
        original_height: height,
        format: TextureFormat::Rgba8,
        srgb: settings.srgb,
        mips,
        wrap_u: settings.wrap_u,
        wrap_v: settings.wrap_v,
        wrap_w: settings.wrap_w,
        filter: settings.filter,
        aniso: settings.aniso,
        mip_bias: settings.mip_bias,
        is_readable: settings.is_readable,
        has_alpha,
        sprites: Vec::new(),
        import_settings_hash: settings.hash(),
        settings,
        layers: 1,
        blocks: None,
        crunched: None,
        uncompressed: false,
        usage_mode: 0,
        approximation: None,
        bc7: None,
        source_format: None,
        mips_blob: None,
        stored_mip_count: 0,
        blocks_top_down: false,
        deferred_block_format: None,
        deferred_crunch_format: None,
    }
}

/// RGBA8 texels (rows bottom-up) resized with the importer's Mitchell filter, as the Editor
/// scales a variant sprite atlas's pages from its master's (matches the Unity 6000.0.71f1
/// Editor, tests/projects/spriteatlas).
pub fn resize_pixels(
    width: u32,
    height: u32,
    texels: &[u8],
    to_width: u32,
    to_height: u32,
) -> Vec<u8> {
    resize::mitchell_bottom_up(texels, width, height, to_width, to_height)
}

/// The imported mip chain of a 2D texture (just its top level without mipmaps).
fn mip_chain(image: Image, settings: &TextureSettings) -> Vec<MipLevel> {
    mip_chain_with_columns(image, settings, None)
}

/// Builds the Unity-compatible 2D RGBA8 mip chain from bottom-up `texels` according to `settings`
/// (`mipmaps`, `srgb`, `mip_filter`, `border_mipmap`, `preserve_coverage`, `mip_fade`,
/// `normal_maps_xyz`). Moves `texels` with zero copy when `settings.mipmaps` is false (or `1x1`).
pub fn generate_2d_mip_chain_rgba8(
    width: u32,
    height: u32,
    texels: Vec<u8>,
    settings: &TextureSettings,
) -> Vec<MipLevel> {
    let image = Image {
        width,
        height,
        format: TextureFormat::Rgba8,
        data: texels,
    };
    mip_chain(image, settings)
}

/// [`mip_chain`] whose first border mip reads its edge columns from `first_columns` (bottom-up
/// texels of the image's size and format).
pub(super) fn mip_chain_with_columns(
    image: Image,
    settings: &TextureSettings,
    first_columns: Option<&[u8]>,
) -> Vec<MipLevel> {
    let format = image.format;
    let height = settings
        .normal_from_height
        .filter(|_| format == TextureFormat::Rgba8)
        .map(|(scale, filter)| (scale, filter == 1));
    let levels = settings.mipmaps && (image.width > 1 || image.height > 1);
    // The Editor filters sRGB colour in linear light (only when there are mips to make) and
    // makes normals from float heights; other 8-bit textures keep their top level in bytes. A
    // lightmap's stored values are its radiance: filtered as stored, whatever its sRGB setting
    // (tests/projects/lightmapencoding mips/ldrLevel1).
    let srgb = (settings.srgb || settings.single_channel_mip_srgb)
        && settings.texture_type != TextureType::Lightmap
        && format == TextureFormat::Rgba8
        && levels
        && height.is_none();
    let top = if height.is_some() {
        mipmaps::Top::Unorm
    } else if srgb {
        mipmaps::Top::Srgb
    } else {
        mipmaps::Top::Bytes
    };
    let mut columns = first_columns
        .map(|data| mipmaps::Level::decode(image.width, image.height, data, format, top));
    let mut current =
        mipmaps::Level::from_bytes(image.width, image.height, image.data, format, top);
    let options = mip_options(settings);
    let hdr_gamma = settings.gamma_hdr && format == TextureFormat::Rgba32F;
    let encoding = mip_encoding(settings, height, srgb || hdr_gamma);
    let output_format = settings.output_format(format);
    let mut out = Vec::new();
    let mut i = 0;
    loop {
        let first_cols = columns.take();
        let next = (levels && (current.width > 1 || current.height > 1))
            .then(|| mipmaps::next_level(&current, &options, first_cols.as_ref()));
        drop(first_cols);
        let (width, height) = (current.width, current.height);
        out.push(MipLevel {
            width,
            height,
            data: current.into_encode(i, output_format, &encoding),
        });
        match next {
            Some(next) => {
                current = next;
                i += 1;
            }
            None => break,
        }
    }
    out
}

/// The chain's filtering settings.
fn mip_options(settings: &TextureSettings) -> mipmaps::Options {
    mipmaps::Options {
        filter: if settings.mip_filter == 1 {
            mipmaps::Filter::Kaiser
        } else {
            mipmaps::Filter::Box
        },
        border: settings.border_mipmap,
        coverage: settings.preserve_coverage,
    }
}

/// How the chain's levels are encoded: `height` a normal map made from height, `srgb` linear
/// colour back to gamma.
fn mip_encoding(
    settings: &TextureSettings,
    height: Option<(f32, bool)>,
    srgb: bool,
) -> mipmaps::Encoding {
    mipmaps::Encoding {
        height,
        normal_map: settings.texture_type == TextureType::NormalMap,
        dxt5nm: !settings.normal_maps_xyz,
        flip_green: settings.flip_green,
        srgb,
        fade: settings.mip_fade,
    }
}
