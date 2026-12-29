//! Shared `.utex` texture subresource layout, HDR encoding, cache validation, and `.meta`
//! metadata parsing helpers across Android, iOS, and Desktop builders.

use anyhow::Result;
use std::fs;
use std::path::{Path, PathBuf};
use unbound_bundle::utex::{UtexDimension, UtexFormat};

/// Encodes an [`unbound_compat::HdrEncoding`] variant into a stable cache-key tag byte.
pub(crate) fn hdr_encoding_tag(enc: unbound_compat::HdrEncoding) -> u8 {
    match enc {
        unbound_compat::HdrEncoding::Native => 0,
        unbound_compat::HdrEncoding::DoubleLdr => 1,
        unbound_compat::HdrEncoding::Rgbm => 2,
    }
}

/// Validates that `path` exists, is at least 12 bytes, and starts with the `.utex` magic header,
/// returning its file byte length on success.
pub(crate) fn is_valid_utex_cache_file(path: &Path) -> Option<u64> {
    let mut f = fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    if len < 12 {
        return None;
    }
    let mut head = [0u8; 4];
    std::io::Read::read_exact(&mut f, &mut head).ok()?;
    unbound_bundle::utex::is_utex(&head).then_some(len)
}

/// Returns true when every RGBA8 pixel across all flattened subresources has alpha `255`.
pub(crate) fn is_all_subresources_opaque(flat_subs: &[(u32, u32, u16, &[u8])]) -> bool {
    flat_subs
        .iter()
        .all(|&(_, _, _, d)| d.chunks_exact(4).all(|p| p[3] == 255))
}

/// Converts flattened `Rgba32F` subresources into half-float `Rgba16F` and encodes them into a
/// layered `.utex` container. Returns `(encoded_utex_bytes, total_rgba16f_payload_bytes)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn encode_hdr_subresources_rgba16f(
    dim: UtexDimension,
    tw: u32,
    th: u32,
    layer_count: u32,
    mip_count: u16,
    wrap_u: u32,
    wrap_v: u32,
    wrap_w: u32,
    filter_mode: u32,
    flat_subs: &[(u32, u32, u16, &[u8])],
) -> Result<(Vec<u8>, usize)> {
    let mut subs = Vec::with_capacity(flat_subs.len());
    let mut total_bytes = 0usize;
    for &(mw, mh, _level_idx, slice_data) in flat_subs {
        let half = unbound_bundle::utex::rgba32f_to_rgba16f(slice_data);
        total_bytes += half.len();
        subs.push((mw, mh, half));
    }
    let encoded = unbound_bundle::utex::encode_layered(
        UtexFormat::Rgba16F,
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
        &subs,
    )?;
    Ok((encoded, total_bytes))
}

/// Returns slice bytes oriented for GPU block compression: 2D, array, and volume slices stay in
/// Unity's bottom-up row order, whereas cubemap faces (`UtexDimension::Cube`, `height > 1`) are
/// flipped from bottom-up CPU order (`import_cubemap`) to top-down D3D/Vulkan/Metal cubemap face
/// order so hardware `texCUBE` sampling matches Unity across Android, iOS, and Desktop packs.
pub(crate) fn orient_subresource_for_block_compression<'a>(
    dim: UtexDimension,
    height: u32,
    slice_data: &'a [u8],
) -> std::borrow::Cow<'a, [u8]> {
    if dim == UtexDimension::Cube && height > 1 {
        let mut flipped = slice_data.to_vec();
        let row = flipped.len() / height as usize;
        unbound_assets::texture::flip_rows(&mut flipped, row);
        std::borrow::Cow::Owned(flipped)
    } else {
        std::borrow::Cow::Borrowed(slice_data)
    }
}

/// Flattens an [`unbound_assets::texture::ImportedTexture`] into the `.utex` v3 subresource order
/// `(dimension, layer_count, mip_count, Vec<(width, height, level_idx, slice_bytes)>)`.
///
/// For `Texture3D`, `unbound_assets::texture::volume_chain` packs each mip level's depth slices
/// back-to-back in a single `MipLevel::data` buffer (`w * h * depth_at_mip * bpp`), which this
/// helper splits into `depth_at_mip` individual 2D slices so `utex::encode_layered` receives the
/// exact expected slice count.
pub(crate) fn flatten_imported_subresources<'a>(
    imported: &'a unbound_assets::texture::ImportedTexture,
) -> Result<(UtexDimension, u32, u16, Vec<(u32, u32, u16, &'a [u8])>)> {
    if imported.mips.is_empty() {
        anyhow::bail!("imported texture has no mip levels");
    }
    match imported.settings.shape {
        unbound_assets::texture::TextureShape::Cube => {
            let layers = imported.layers.max(1);
            if layers == 6 && imported.mips.len() % 6 == 0 {
                let mip_count = (imported.mips.len() / 6).max(1) as u16;
                let subs = imported
                    .mips
                    .iter()
                    .enumerate()
                    .map(|(i, m)| {
                        (
                            m.width.max(1),
                            m.height.max(1),
                            (i % usize::from(mip_count)) as u16,
                            m.data.as_slice(),
                        )
                    })
                    .collect();
                return Ok((UtexDimension::Cube, 6, mip_count, subs));
            }
        }
        unbound_assets::texture::TextureShape::Texture2DArray => {
            let layers = imported.layers.max(1);
            if imported.mips.len() % (layers as usize) == 0 {
                let mip_count = (imported.mips.len() / (layers as usize)).max(1) as u16;
                let subs = imported
                    .mips
                    .iter()
                    .enumerate()
                    .map(|(i, m)| {
                        (
                            m.width.max(1),
                            m.height.max(1),
                            (i % usize::from(mip_count)) as u16,
                            m.data.as_slice(),
                        )
                    })
                    .collect();
                return Ok((UtexDimension::Tex2DArray, layers, mip_count, subs));
            }
        }
        unbound_assets::texture::TextureShape::Texture3D => {
            let depth = imported.layers.max(1);
            let mip_count = imported.mips.len().max(1) as u16;
            let bpp: usize = match imported.format {
                unbound_assets::texture::TextureFormat::Rgba32F => 16,
                unbound_assets::texture::TextureFormat::Rgba8 => 4,
            };
            let mut subs = Vec::new();
            for (level, mip) in imported.mips.iter().enumerate() {
                let mw = mip.width.max(1);
                let mh = mip.height.max(1);
                let d_l = (depth >> level).max(1) as usize;
                let slice_bytes = (mw as usize)
                    .checked_mul(mh as usize)
                    .and_then(|n| n.checked_mul(bpp))
                    .ok_or_else(|| anyhow::anyhow!("Texture3D slice byte count overflow"))?;
                let expected = slice_bytes
                    .checked_mul(d_l)
                    .ok_or_else(|| anyhow::anyhow!("Texture3D mip byte count overflow"))?;
                if mip.data.len() != expected {
                    anyhow::bail!(
                        "Texture3D mip {level} ({mw}x{mh}x{d_l}) byte length {} != expected {expected}",
                        mip.data.len()
                    );
                }
                for z in 0..d_l {
                    let start = z * slice_bytes;
                    subs.push((mw, mh, level as u16, &mip.data[start..start + slice_bytes]));
                }
            }
            return Ok((UtexDimension::Tex3D, depth, mip_count, subs));
        }
        unbound_assets::texture::TextureShape::Texture2D => {}
    }

    let mip_count = imported.mips.len().max(1) as u16;
    let subs = imported
        .mips
        .iter()
        .enumerate()
        .map(|(i, m)| (m.width.max(1), m.height.max(1), i as u16, m.data.as_slice()))
        .collect();
    Ok((UtexDimension::Tex2D, 1, mip_count, subs))
}

/// Target-specific policy controlling `.meta` texture/sprite metadata extraction.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TextureMetaPolicy {
    /// Unity `TextureImporter` platform override name (e.g. `"Android"`, `"Standalone"`).
    pub(crate) platform: &'static str,
    /// When true, scales sprite rects, 9-slice borders & pixels-per-unit to
    /// `imported_2d_dimensions` (`texture_rect` / `texture_pixels_per_unit`).
    pub(crate) scale_sprites_to_imported_dims: bool,
    /// `usage_mode` constant for `TextureType::NormalMap` (e.g. `NORMALMAP_PLAIN` vs
    /// `NORMALMAP_DXT5NM`).
    pub(crate) normalmap_usage_mode: i32,
}

pub(crate) const ANDROID_TEXTURE_META_POLICY: TextureMetaPolicy = TextureMetaPolicy {
    platform: "Android",
    scale_sprites_to_imported_dims: true,
    normalmap_usage_mode: unbound_assets::texture::usage_mode::NORMALMAP_PLAIN,
};

pub(crate) const DESKTOP_TEXTURE_META_POLICY: TextureMetaPolicy = TextureMetaPolicy {
    platform: "Standalone",
    scale_sprites_to_imported_dims: true,
    normalmap_usage_mode: unbound_assets::texture::usage_mode::NORMALMAP_DXT5NM,
};

pub(crate) struct ParsedSpriteMeta {
    pub(crate) file_id: i64,
    pub(crate) name: String,
    pub(crate) sprite_id: String,
    pub(crate) rect: [f32; 4],
    pub(crate) pivot: [f32; 2],
    pub(crate) border: [f32; 4],
    pub(crate) pixels_per_unit: f32,
    pub(crate) mesh_type: i32,
    pub(crate) polygon: bool,
}

pub(crate) struct ParsedSecondaryTexture {
    pub(crate) name: String,
    pub(crate) guid: String,
}

pub(crate) struct ParsedTextureMeta {
    pub(crate) srgb: bool,
    pub(crate) filter_mode: i32,
    pub(crate) wrap_u: i32,
    pub(crate) wrap_v: i32,
    pub(crate) wrap_w: i32,
    pub(crate) aniso_level: i32,
    pub(crate) readable: bool,
    pub(crate) alpha_is_transparency: bool,
    pub(crate) is_cubemap: bool,
    pub(crate) mipmaps: bool,
    pub(crate) usage_mode: i32,
    pub(crate) ignore_mipmap_limit: bool,
    pub(crate) sprites: Vec<ParsedSpriteMeta>,
    pub(crate) secondary_textures: Vec<ParsedSecondaryTexture>,
}

/// Parses `TextureImporter` settings, sprite slices, secondary textures, and lighting/normal-map
/// usage mode from `<asset_path>.meta` according to `policy`.
pub(crate) fn parse_texture_meta(
    asset_path: &Path,
    lighting: unbound_compat::LightingEncodings,
    policy: TextureMetaPolicy,
) -> Option<ParsedTextureMeta> {
    let meta_path = PathBuf::from(format!("{}.meta", asset_path.display()));
    let meta_text = fs::read_to_string(&meta_path).ok()?;
    let meta = unbound_yaml::parse_meta_value(&meta_text).ok()?;
    let settings = unbound_assets::texture::TextureSettings::read(&meta, policy.platform);
    let mut sprites = Vec::new();
    let mut secondary_textures = Vec::new();
    if let Some(imp) = meta.get("TextureImporter")
        && settings.texture_type == unbound_assets::texture::TextureType::Sprite
    {
        let dims =
            unbound_assets::texture::guid_only_image_size_from_file(asset_path).unwrap_or((1, 1));
        let imported_dims = if policy.scale_sprites_to_imported_dims {
            unbound_assets::texture::imported_2d_dimensions(dims.0, dims.1, &settings)
        } else {
            dims
        };
        let tex_name = asset_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let defs = unbound_assets::sprite::read_sprites(
            imp,
            &settings.sprite,
            tex_name,
            dims,
            imported_dims,
        );
        let is_polygon = settings.sprite.mode == unbound_assets::sprite::SpriteMode::Polygon;
        if let Some(first) = defs.first() {
            secondary_textures = first
                .secondary_textures
                .iter()
                .map(|t| ParsedSecondaryTexture {
                    name: t.name.clone(),
                    guid: t.guid.clone(),
                })
                .collect();
        }
        let scale_x = imported_dims.0 as f32 / dims.0.max(1) as f32;
        let scale_y = imported_dims.1 as f32 / dims.1.max(1) as f32;
        sprites.reserve(defs.len());
        for d in defs {
            let (rect, pixels_per_unit, border) = if policy.scale_sprites_to_imported_dims {
                let border = if imported_dims != dims {
                    [
                        d.border[0] * scale_x,
                        d.border[1] * scale_y,
                        d.border[2] * scale_x,
                        d.border[3] * scale_y,
                    ]
                } else {
                    d.border
                };
                (
                    [
                        d.texture_rect.x,
                        d.texture_rect.y,
                        d.texture_rect.width,
                        d.texture_rect.height,
                    ],
                    d.texture_pixels_per_unit,
                    border,
                )
            } else {
                (
                    [d.rect.x, d.rect.y, d.rect.width, d.rect.height],
                    d.pixels_per_unit,
                    d.border,
                )
            };
            sprites.push(ParsedSpriteMeta {
                file_id: d.file_id,
                name: d.name,
                sprite_id: d.sprite_id,
                rect,
                pivot: d.pivot,
                border,
                pixels_per_unit,
                mesh_type: d.mesh_type as i32,
                polygon: is_polygon,
            });
        }
    }
    let is_cubemap = settings.shape == unbound_assets::texture::TextureShape::Cube;
    let hdr_encoding = settings.resolve_hdr_encoding(lighting);
    let is_hdr_source = asset_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("exr") || e.eq_ignore_ascii_case("hdr"));
    let usage_mode = match settings.texture_type {
        unbound_assets::texture::TextureType::NormalMap => policy.normalmap_usage_mode,
        unbound_assets::texture::TextureType::Lightmap => match hdr_encoding {
            unbound_compat::HdrEncoding::DoubleLdr => {
                unbound_assets::texture::usage_mode::LIGHTMAP_DOUBLE_LDR
            }
            unbound_compat::HdrEncoding::Rgbm => unbound_assets::texture::usage_mode::LIGHTMAP_RGBM,
            unbound_compat::HdrEncoding::Native => 0,
        },
        _ if is_cubemap && is_hdr_source => match hdr_encoding {
            unbound_compat::HdrEncoding::DoubleLdr => {
                unbound_assets::texture::usage_mode::DOUBLE_LDR
            }
            unbound_compat::HdrEncoding::Rgbm => unbound_assets::texture::usage_mode::RGBM,
            unbound_compat::HdrEncoding::Native => 0,
        },
        _ => 0,
    };
    Some(ParsedTextureMeta {
        srgb: settings.srgb,
        filter_mode: settings.filter as i32,
        wrap_u: settings.wrap_u as i32,
        wrap_v: settings.wrap_v as i32,
        wrap_w: settings.wrap_w as i32,
        aniso_level: settings.aniso,
        readable: settings.is_readable,
        alpha_is_transparency: settings.alpha_is_transparency
            && settings.format_alpha != Some(false),
        is_cubemap,
        mipmaps: settings.mipmaps,
        usage_mode,
        ignore_mipmap_limit: settings.ignore_mipmap_limit,
        sprites,
        secondary_textures,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hdr_encoding_tag_values_are_stable() {
        assert_eq!(hdr_encoding_tag(unbound_compat::HdrEncoding::Native), 0);
        assert_eq!(hdr_encoding_tag(unbound_compat::HdrEncoding::DoubleLdr), 1);
        assert_eq!(hdr_encoding_tag(unbound_compat::HdrEncoding::Rgbm), 2);
    }

    #[test]
    fn texture_meta_policy_preserves_android_vs_desktop_normalmap_usage_mode() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_pack_tex_meta_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        fs::create_dir_all(&dir).unwrap();
        let tex = dir.join("normal.png");
        fs::write(&tex, b"not-a-real-png").unwrap();
        fs::write(
            dir.join("normal.png.meta"),
            "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nTextureImporter:\n  textureType: 1\n",
        )
        .unwrap();
        let lighting = unbound_compat::LightingEncodings {
            lightmap: unbound_compat::HdrEncoding::Native,
            cubemap: unbound_compat::HdrEncoding::Native,
        };
        let android = parse_texture_meta(&tex, lighting, ANDROID_TEXTURE_META_POLICY).unwrap();
        let desktop = parse_texture_meta(&tex, lighting, DESKTOP_TEXTURE_META_POLICY).unwrap();
        assert_eq!(
            android.usage_mode,
            unbound_assets::texture::usage_mode::NORMALMAP_PLAIN
        );
        assert_eq!(
            desktop.usage_mode,
            unbound_assets::texture::usage_mode::NORMALMAP_DXT5NM
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn encode_hdr_subresources_rgba16f_and_valid_utex_cache_check() {
        let pixel: [f32; 4] = [2.5, 0.5, 0.25, 1.0];
        let mut raw = Vec::with_capacity(16);
        for c in pixel {
            raw.extend_from_slice(&c.to_le_bytes());
        }
        let (encoded, half_bytes) = encode_hdr_subresources_rgba16f(
            UtexDimension::Tex2D,
            1,
            1,
            1,
            1,
            0,
            0,
            0,
            1,
            &[(1, 1, 0, raw.as_slice())],
        )
        .unwrap();
        assert_eq!(half_bytes, 8);
        let decoded = unbound_bundle::utex::decode(&encoded).unwrap();
        assert_eq!(decoded.format, UtexFormat::Rgba16F);

        let dir = std::env::temp_dir().join(format!(
            "unbound_pack_utex_valid_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        fs::create_dir_all(&dir).unwrap();
        let good = dir.join("ok.utex");
        let bad = dir.join("bad.utex");
        fs::write(&good, &encoded).unwrap();
        fs::write(&bad, b"short").unwrap();
        assert_eq!(is_valid_utex_cache_file(&good), Some(encoded.len() as u64));
        assert_eq!(is_valid_utex_cache_file(&bad), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn android_texture_meta_scales_sprite_rect_ppu_and_border_for_max_texture_size() {
        let dir = std::env::temp_dir().join(format!(
            "unbound_pack_sprite_scale_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        fs::create_dir_all(&dir).unwrap();
        let tex = dir.join("button.png");
        let img = image::RgbaImage::from_pixel(100, 1000, image::Rgba([255, 255, 255, 255]));
        img.save(&tex).unwrap();
        fs::write(
            dir.join("button.png.meta"),
            "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nTextureImporter:\n  textureType: 8\n  spriteMode: 1\n  spritePixelsToUnits: 100\n  spriteBorder: {x: 40, y: 50, z: 40, w: 50}\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 500\n    overridden: 0\n  - buildTarget: Android\n    maxTextureSize: 500\n    overridden: 1\n",
        )
        .unwrap();
        let lighting = unbound_compat::LightingEncodings {
            lightmap: unbound_compat::HdrEncoding::Native,
            cubemap: unbound_compat::HdrEncoding::Native,
        };
        let parsed = parse_texture_meta(&tex, lighting, ANDROID_TEXTURE_META_POLICY).unwrap();
        assert_eq!(parsed.sprites.len(), 1);
        let sp = &parsed.sprites[0];
        // 100x1000 -> 50x500 (scale 0.5x on both axes)
        assert!((sp.rect[2] - 50.0).abs() < 1e-3);
        assert!((sp.rect[3] - 500.0).abs() < 1e-3);
        assert!((sp.pixels_per_unit - 50.0).abs() < 1e-3);
        assert!((sp.border[0] - 20.0).abs() < 1e-3);
        assert!((sp.border[1] - 25.0).abs() < 1e-3);
        assert!((sp.border[2] - 20.0).abs() < 1e-3);
        assert!((sp.border[3] - 25.0).abs() < 1e-3);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn texture_meta_scales_sprite_rect_and_ppu_for_png_with_large_pre_idat_itxt() {
        fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(data);
            let mut crc = flate2::Crc::new();
            crc.update(kind);
            crc.update(data);
            out.extend_from_slice(&crc.sum().to_be_bytes());
        }

        let dir = std::env::temp_dir().join(format!(
            "unbound_pack_large_png_itxt_{}",
            crate::incremental::unique_tmp_suffix()
        ));
        fs::create_dir_all(&dir).unwrap();
        let tex = dir.join("portrait_sprite.png");

        // Build a valid 2048x2732 1-bit grayscale PNG with a 1.15 MiB iTXt XMP chunk before IDAT.
        let (w, h) = (2048u32, 2732u32);
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[1, 0, 0, 0, 0]);
        let row_bytes = 1 + (w as usize).div_ceil(8);
        let raw = vec![0u8; row_bytes * (h as usize)];
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut z, &raw).unwrap();
        let idat = z.finish().unwrap();

        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png_chunk(&mut png, b"IHDR", &ihdr);
        png_chunk(&mut png, b"pHYs", &[0, 0, 0x0B, 0x13, 0, 0, 0x0B, 0x13, 1]);
        let mut itxt = b"XML:com.adobe.xmp\0\0\0\0\0".to_vec();
        itxt.resize(1_150_000, b' ');
        png_chunk(&mut png, b"iTXt", &itxt);
        png_chunk(&mut png, b"IDAT", &idat);
        png_chunk(&mut png, b"IEND", &[]);
        fs::write(&tex, &png).unwrap();

        let meta_path = dir.join("portrait_sprite.png.meta");
        fs::write(
            &meta_path,
            "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nTextureImporter:\n  textureType: 8\n  spriteMode: 1\n  spritePixelsToUnits: 10\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 4096\n    overridden: 0\n  - buildTarget: Android\n    maxTextureSize: 1024\n    overridden: 1\n  - buildTarget: Standalone\n    maxTextureSize: 1024\n    overridden: 1\n",
        )
        .unwrap();

        let lighting = unbound_compat::LightingEncodings {
            lightmap: unbound_compat::HdrEncoding::Native,
            cubemap: unbound_compat::HdrEncoding::Native,
        };
        let expected_ppu = 10.0 * (1024.0 / 2732.0);
        for (label, policy) in [
            ("Android", ANDROID_TEXTURE_META_POLICY),
            ("Desktop", DESKTOP_TEXTURE_META_POLICY),
        ] {
            let parsed = parse_texture_meta(&tex, lighting, policy).unwrap();
            assert_eq!(parsed.sprites.len(), 1, "{label}");
            let sp = &parsed.sprites[0];
            assert!(
                (sp.rect[0] - 0.0).abs() < 1e-3,
                "{label}: rect={:?}",
                sp.rect
            );
            assert!(
                (sp.rect[1] - 0.0).abs() < 1e-3,
                "{label}: rect={:?}",
                sp.rect
            );
            assert!(
                (sp.rect[2] - 768.0).abs() < 1e-3,
                "{label}: rect={:?}",
                sp.rect
            );
            assert!(
                (sp.rect[3] - 1024.0).abs() < 1e-3,
                "{label}: rect={:?}",
                sp.rect
            );
            assert!(
                (sp.pixels_per_unit - expected_ppu).abs() < 1e-3,
                "{label}: ppu={} expected={expected_ppu}",
                sp.pixels_per_unit
            );
            // World size stays ~204.8 x 273.2 (width is 768/3.74817 = 204.9 due to integer rounding
            // of 767.625 -> 768; height is exact 273.2).
            let world_w = sp.rect[2] / sp.pixels_per_unit;
            let world_h = sp.rect[3] / sp.pixels_per_unit;
            assert!((world_w - 204.8).abs() < 0.2, "{label}: world_w={world_w}");
            assert!((world_h - 273.2).abs() < 1e-2, "{label}: world_h={world_h}");
        }

        // Control: unscaled maxTextureSize preserves full 2048x2732 rect and PPU=10.0.
        fs::write(
            &meta_path,
            "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nTextureImporter:\n  textureType: 8\n  spriteMode: 1\n  spritePixelsToUnits: 10\n  platformSettings:\n  - buildTarget: DefaultTexturePlatform\n    maxTextureSize: 4096\n    overridden: 0\n",
        )
        .unwrap();
        let unscaled = parse_texture_meta(&tex, lighting, ANDROID_TEXTURE_META_POLICY).unwrap();
        let sp = &unscaled.sprites[0];
        assert!((sp.rect[2] - 2048.0).abs() < 1e-3);
        assert!((sp.rect[3] - 2732.0).abs() < 1e-3);
        assert!((sp.pixels_per_unit - 10.0).abs() < 1e-3);

        // Also verify a JPEG with >1 MiB APP1 metadata before SOF0 scales accurately via
        // `guid_only_image_size_from_file`'s full-file fallback.
        let mut base_jpeg = Vec::new();
        let jpeg_img = image::RgbImage::from_pixel(1024, 512, image::Rgb([64, 128, 192]));
        image::DynamicImage::ImageRgb8(jpeg_img)
            .write_to(
                &mut std::io::Cursor::new(&mut base_jpeg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        let mut large_jpeg = Vec::with_capacity(base_jpeg.len() + 20 * 60_004);
        large_jpeg.extend_from_slice(&base_jpeg[..2]);
        let seg_payload = vec![b'X'; 60_000];
        let seg_len = (seg_payload.len() + 2) as u16;
        for _ in 0..20 {
            large_jpeg.extend_from_slice(&[0xFF, 0xE1]);
            large_jpeg.extend_from_slice(&seg_len.to_be_bytes());
            large_jpeg.extend_from_slice(&seg_payload);
        }
        large_jpeg.extend_from_slice(&base_jpeg[2..]);
        let jpg_tex = dir.join("large_xmp.jpg");
        fs::write(&jpg_tex, &large_jpeg).unwrap();
        fs::write(
            dir.join("large_xmp.jpg.meta"),
            "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nTextureImporter:\n  textureType: 8\n  spriteMode: 1\n  spritePixelsToUnits: 100\n  platformSettings:\n  - buildTarget: Android\n    maxTextureSize: 512\n    overridden: 1\n",
        )
        .unwrap();
        let jpg_parsed =
            parse_texture_meta(&jpg_tex, lighting, ANDROID_TEXTURE_META_POLICY).unwrap();
        assert_eq!(jpg_parsed.sprites.len(), 1);
        let jsp = &jpg_parsed.sprites[0];
        assert!((jsp.rect[2] - 512.0).abs() < 1e-3);
        assert!((jsp.rect[3] - 256.0).abs() < 1e-3);
        assert!((jsp.pixels_per_unit - 50.0).abs() < 1e-3);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn orient_subresource_for_block_compression_flips_only_cubemap_faces() {
        // 2x2 RGBA8 (row 0 = blue, row 1 = red).
        let rgba8 = vec![
            0, 0, 255, 255, 0, 0, 255, 255, // y=0
            255, 0, 0, 255, 255, 0, 0, 255, // y=1
        ];
        let rgba8_flipped = vec![
            255, 0, 0, 255, 255, 0, 0, 255, // y=0
            0, 0, 255, 255, 0, 0, 255, 255, // y=1
        ];
        let cube_out = orient_subresource_for_block_compression(UtexDimension::Cube, 2, &rgba8);
        assert!(matches!(cube_out, std::borrow::Cow::Owned(_)));
        assert_eq!(cube_out.as_ref(), rgba8_flipped.as_slice());

        // 2x2 RGBA32F (16 bpp) flips cleanly by row stride.
        let mut rgba32f = Vec::with_capacity(2 * 2 * 16);
        for v in [1.0f32, 1.0, 4.0, 4.0] {
            for c in [v, 0.0, 0.0, 1.0] {
                rgba32f.extend_from_slice(&c.to_le_bytes());
            }
        }
        let cube_hdr = orient_subresource_for_block_compression(UtexDimension::Cube, 2, &rgba32f);
        assert!(matches!(cube_hdr, std::borrow::Cow::Owned(_)));
        let top_r = f32::from_le_bytes(cube_hdr[0..4].try_into().unwrap());
        let bot_r = f32::from_le_bytes(cube_hdr[2 * 16..2 * 16 + 4].try_into().unwrap());
        assert_eq!(top_r, 4.0);
        assert_eq!(bot_r, 1.0);

        // Controls: 2D, 2DArray, 3D, and 1x1 cube mip borrow unchanged without copying.
        for (dim, h) in [
            (UtexDimension::Tex2D, 2),
            (UtexDimension::Tex2DArray, 2),
            (UtexDimension::Tex3D, 2),
            (UtexDimension::Cube, 1),
        ] {
            let out = orient_subresource_for_block_compression(dim, h, &rgba8);
            assert!(
                matches!(out, std::borrow::Cow::Borrowed(_)),
                "dim={dim:?} h={h} must borrow unchanged"
            );
            assert_eq!(out.as_ref(), rgba8.as_slice());
        }
    }
}
