//! Flipbook (Texture2DArray / Texture3D) and cubemap import pipelines and specular convolution.

use super::{
    Image, ImportedTexture, MipLevel, TextureFormat, TextureSettings, TextureShape, cubemap,
    fit_max_size, mip_chain_with_columns, mipmaps, npot_size, read_f32, specular,
};
use crate::asset_name;
use anyhow::{Result, bail};
use std::path::Path;

/// A Texture2DArray or Texture3D: the image cut into `flipbookColumns` x `flipbookRows` cells of
/// floor(width / columns) x floor(height / rows) texels, the top-left cell first, then left to
/// right and top to bottom (measured with tests/projects/texturearrays). Each cell is processed
/// like a 2D texture of its size: alpha-is-transparency dilation, NPOT scaling, the max size and,
/// for an array, the 2D mip chain with every mip setting. A volume's mips are its own (see
/// [`volume_chain`]).
pub(super) fn import_flipbook(
    source: &Path,
    mut image: Image,
    settings: TextureSettings,
    dilate: bool,
) -> Result<ImportedTexture> {
    let (columns, rows) = settings.flipbook;
    let (cell_w, cell_h) = (image.width / columns.max(1), image.height / rows.max(1));
    if cell_w == 0 || cell_h == 0 {
        bail!(
            "a {columns}x{rows} flipbook does not fit the {}x{} image",
            image.width,
            image.height
        );
    }
    if dilate {
        image.dilate_flipbook_prefix(cell_w, cell_h);
    }
    let (original_width, original_height, format) = (image.width, image.height, image.format);
    let mut cells = Vec::with_capacity((columns * rows) as usize);
    for row in 0..rows {
        for column in 0..columns {
            let mut cell = image.crop(column * cell_w, row * cell_h, cell_w, cell_h);
            let (w, h) = npot_size(cell_w, cell_h, settings.npot_scale);
            let (w, h) = fit_max_size(w, h, settings.max_size);
            if (w, h) != (cell_w, cell_h) {
                cell = cell.resize(w, h, settings.resize_algorithm)?;
            }
            // An array's HDR colour is gamma-encoded per level by its 2D chain; a volume's here.
            if settings.shape == TextureShape::Texture3D
                && settings.gamma_hdr
                && cell.format == TextureFormat::Rgba32F
            {
                cell.linear_to_gamma();
            }
            cell.flip_rows();
            cells.push(cell);
        }
    }
    drop(image);
    let has_alpha = cells.iter().any(Image::has_alpha);
    let (width, height) = (cells[0].width, cells[0].height);
    let layers = cells.len() as u32;
    let mips = if settings.shape == TextureShape::Texture3D {
        if format == TextureFormat::Rgba32F && settings.mipmaps {
            tracing::warn!(
                "{}: the mips of a floating-point Texture3D are not measured; Unbound halves it \
                 like an 8-bit volume without the byte truncation",
                source.display()
            );
        }
        volume_chain(cells, settings.mipmaps)
    } else {
        let views = (settings.border_mipmap && settings.mipmaps)
            .then(|| flipbook_views(&cells, columns, rows));
        cells
            .into_iter()
            .enumerate()
            .flat_map(|(i, cell)| {
                mip_chain_with_columns(cell, &settings, views.as_ref().map(|v| &v[i][..]))
            })
            .collect()
    };
    Ok(ImportedTexture {
        name: asset_name(source),
        width,
        height,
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
        sprites: Vec::new(),
        import_settings_hash: settings.hash(),
        settings,
        layers,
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
    })
}

/// What each slice's first border mip reads its edge columns from, as the 6000.0 Editor does
/// it: the whole flipbook image (bottom-up rows), read from the slice's bottom-left texel on as
/// if its rows were a cell wide, so a column steps by the cell's width instead of the image's.
/// Measured texel for texel at the first level of tests/projects/texturearrays's border case;
/// lower levels read their own slice. The cells here are the processed (possibly resized) ones
/// put back in their grid; with resized cells this is unmeasured. Texels past the image's end
/// (only the top row's cells can reach there) repeat its last texel.
fn flipbook_views(cells: &[Image], columns: u32, rows: u32) -> Vec<Vec<u8>> {
    let (cw, ch) = (cells[0].width as usize, cells[0].height as usize);
    let bpp = cells[0].format.bytes_per_pixel();
    let (columns, rows) = (columns as usize, rows as usize);
    let width = cw * columns;
    let mut whole = vec![0u8; width * ch * rows * bpp];
    for (i, cell) in cells.iter().enumerate() {
        // Slice i is column i % columns of row i / columns from the top; rows are bottom-up.
        let (cx, cy) = (i % columns, rows - 1 - i / columns);
        for y in 0..ch {
            let to = ((cy * ch + y) * width + cx * cw) * bpp;
            whole[to..to + cw * bpp].copy_from_slice(&cell.data[y * cw * bpp..(y + 1) * cw * bpp]);
        }
    }
    let texels = whole.len() / bpp;
    (0..cells.len())
        .map(|i| {
            let (cx, cy) = (i % columns, rows - 1 - i / columns);
            let origin = cy * ch * width + cx * cw;
            (0..cw * ch)
                .flat_map(|t| {
                    let at = (origin + t).min(texels - 1) * bpp;
                    whole[at..at + bpp].to_vec()
                })
                .collect()
        })
        .collect()
}

/// A Texture3D's mip chain from its (bottom-up) depth slices: each level is the one above halved
/// along x, then y, then z, every pass the truncating mean `(a + b) >> 1` of a pair of bytes (an
/// axis of size 1 is kept; an odd last texel is dropped). The colour space and the mip filter do
/// not change it. Measured exactly at every level of tests/projects/texturearrays's volumes.
fn volume_chain(slices: Vec<Image>, mipmaps: bool) -> Vec<MipLevel> {
    let (mut w, mut h, mut d) = (slices[0].width, slices[0].height, slices.len() as u32);
    let format = slices[0].format;
    let data: Vec<u8> = slices.into_iter().flat_map(|s| s.data).collect();
    let count = if mipmaps {
        32 - w.max(h).max(d).leading_zeros()
    } else {
        1
    };
    let mut levels = vec![MipLevel {
        width: w,
        height: h,
        data,
    }];
    for _ in 1..count {
        let mut level = levels.last().unwrap().data.clone();
        for axis in 0..3 {
            (level, w, h, d) = halve_axis(&level, (w, h, d), axis, format);
        }
        levels.push(MipLevel {
            width: w,
            height: h,
            data: level,
        });
    }
    levels
}

/// One pass of [`volume_chain`]: `data` (w x h x d texels) halved along `axis` (0 x, 1 y, 2 z).
fn halve_axis(
    data: &[u8],
    (w, h, d): (u32, u32, u32),
    axis: usize,
    format: TextureFormat,
) -> (Vec<u8>, u32, u32, u32) {
    let size = [w, h, d];
    if size[axis] == 1 {
        return (data.to_vec(), w, h, d);
    }
    let mut out_size = size;
    out_size[axis] = size[axis] / 2;
    let [ow, oh, od] = out_size;
    let bpp = format.bytes_per_pixel();
    let index = |x: u32, y: u32, z: u32| ((z * h + y) * w + x) as usize * bpp;
    let mut out = Vec::with_capacity((ow * oh * od) as usize * bpp);
    for z in 0..od {
        for y in 0..oh {
            for x in 0..ow {
                let mut first = [x, y, z];
                first[axis] *= 2;
                let mut second = first;
                second[axis] += 1;
                let a = &data[index(first[0], first[1], first[2])..][..bpp];
                let b = &data[index(second[0], second[1], second[2])..][..bpp];
                match format {
                    TextureFormat::Rgba8 => out.extend(
                        a.iter()
                            .zip(b)
                            .map(|(&a, &b)| ((a as u16 + b as u16) >> 1) as u8),
                    ),
                    TextureFormat::Rgba32F => {
                        for c in 0..4 {
                            let at = c * 4..c * 4 + 4;
                            let v = (read_f32(&a[at.clone()]) + read_f32(&b[at])) * 0.5;
                            out.extend_from_slice(&v.to_le_bytes());
                        }
                    }
                }
            }
        }
    }
    (out, ow, oh, od)
}

/// Whether a cubemap's mips are glossy-convolved ("Convolution Type: Specular").
fn convolves(settings: &TextureSettings) -> bool {
    settings.shape == TextureShape::Cube && settings.cubemap_convolution == 1 && settings.mipmaps
}

/// A cubemap image's face size as cut, its size after scaling, and its mip count.
fn cube_size(
    image: &Image,
    settings: &TextureSettings,
    layout: cubemap::Layout,
) -> (u32, u32, u32) {
    let face = cubemap::face_size(image.width, image.height, layout);
    // A cube's faces are the next power of two up from the layout's face, whatever nPOTScale
    // says (Unity 6000.0.71f1, tests/projects/cubemapimport: 40 -> 64, 80 -> 128, 108 -> 128).
    let size = face.max(1).next_power_of_two();
    let (size, _) = fit_max_size(size, size, settings.max_size);
    let levels = if settings.mipmaps {
        32 - size.leading_zeros()
    } else {
        1
    };
    (face, size, levels)
}

/// Whether a cubemap image will be glossy-convolved (it has mips to convolve).
pub(super) fn cube_convolves(image: &Image, settings: &TextureSettings) -> Result<bool> {
    if !convolves(settings) {
        return Ok(false);
    }
    let layout = cubemap::layout(image.width, image.height, settings.cubemap_layout)?;
    Ok(cube_size(image, settings, layout).2 > 1)
}

/// Upper bound on the intermediate face size when projecting a LatLong or SphereMap cubemap prior
/// to downscaling to `maxTextureSize`, bounding peak single-face RAM (256 MiB for RGBA32F) on
/// extreme panoramas while covering 4K/8K HDRIs at full native face resolution.
const MAX_PROJECTED_CUBEMAP_FACE: u32 = 4096;

/// A cubemap: its faces cut from (or projected out of) the image, scaled as a texture of the
/// face size would be, each with its mips (glossy-convolved when `cubemapConvolution` says so).
pub(super) fn import_cubemap(
    source: &Path,
    image: Image,
    settings: TextureSettings,
    original: (u32, u32),
) -> Result<ImportedTexture> {
    let layout = cubemap::layout(image.width, image.height, settings.cubemap_layout)?;
    let (face, size, levels) = cube_size(&image, &settings, layout);
    let convolve = convolves(&settings) && levels > 1;
    // A gamma project's convolved HDR cube is gamma-encoded after the convolution (the others
    // were before their faces were cut, import_texture).
    let gamma = settings.gamma_hdr && image.format == TextureFormat::Rgba32F;
    let natural = face.max(1).next_power_of_two();
    let faces = if matches!(
        layout,
        cubemap::Layout::LatLong | cubemap::Layout::SphereMap
    ) && size < natural
    {
        // Project at the natural face size one face at a time and resize down to `size` so
        // sub-texel HDR features (e.g. a bright sun disk in a 4K panorama downscaled to 32x32)
        // are filtered into the cubemap instead of skipped by sparse point sampling (matches the
        // Unity 6000.0.71f1 Editor).
        let proj_size = natural.min(MAX_PROJECTED_CUBEMAP_FACE).max(size);
        (0..6)
            .map(|fi| {
                let projected = cubemap::project_face(&image, layout, fi, proj_size);
                projected.resize(size, size, settings.resize_algorithm)
            })
            .collect::<Result<Vec<_>>>()?
    } else {
        let mut faces = cubemap::faces(&image, layout, size);
        if faces[0].width != size {
            faces = faces
                .into_iter()
                .map(|f| f.resize(size, size, settings.resize_algorithm))
                .collect::<Result<_>>()?;
        }
        faces
    };
    drop(image);
    let has_alpha = faces.iter().any(Image::has_alpha);
    let srgb = settings.srgb;
    let chains: Vec<Vec<Image>> = if convolve {
        // Byte faces are convolved as linear light whatever their sRGB setting and stored
        // gamma-encoded again; float faces stay linear (measured: tests/projects/reflectionprobes
        // import.*).
        let bytes = faces[0].format == TextureFormat::Rgba8;
        let linear: Vec<Image> = faces.into_iter().map(Image::into_linear_float).collect();
        let mut chains = specular::convolve(&linear);
        if bytes || gamma {
            chains.iter_mut().flatten().for_each(Image::linear_to_gamma);
        }
        if bytes {
            chains = chains
                .into_iter()
                .map(|chain| chain.into_iter().map(Image::into_bytes).collect())
                .collect();
        }
        chains
    } else {
        faces
            .into_iter()
            .map(|f| {
                let face_srgb = srgb && f.format == TextureFormat::Rgba8 && levels > 1;
                let top = if face_srgb {
                    mipmaps::Top::Srgb
                } else {
                    mipmaps::Top::Bytes
                };
                let encoding = mipmaps::Encoding {
                    srgb: face_srgb,
                    ..Default::default()
                };
                let options = mipmaps::Options {
                    filter: mipmaps::Filter::Box,
                    border: false,
                    coverage: None,
                };
                let format = f.format;
                let mut chain = vec![f];
                if levels > 1 {
                    let top = mipmaps::Level::decode(
                        chain[0].width,
                        chain[0].height,
                        &chain[0].data,
                        format,
                        top,
                    );
                    let mut level = mipmaps::next_level(&top, &options, None);
                    drop(top);
                    for i in 1..levels as usize {
                        let next = (i + 1 < levels as usize)
                            .then(|| mipmaps::next_level(&level, &options, None));
                        let (w, h) = (level.width, level.height);
                        chain.push(Image {
                            width: w,
                            height: h,
                            format,
                            data: level.into_encode(i, format, &encoding),
                        });
                        if let Some(next) = next {
                            level = next;
                        } else {
                            break;
                        }
                    }
                }
                chain
            })
            .collect()
    };
    let format = chains[0][0].format;
    let mips = chains
        .into_iter()
        .flatten()
        .map(|mut level| {
            level.flip_rows();
            MipLevel {
                width: level.width,
                height: level.height,
                data: level.data,
            }
        })
        .collect();
    Ok(ImportedTexture {
        name: asset_name(source),
        width: size,
        height: size,
        original_width: original.0,
        original_height: original.1,
        format,
        srgb: srgb && format == TextureFormat::Rgba8,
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
        layers: 6,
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
    })
}

/// A cube's mip chain as the texture importer convolves a cubemap for glossy reflection
/// (Convolution Type: Specular): `faces` are six square faces of `size` texels a side, linear
/// RGBA floats in Unity's order (+x, -x, +y, -y, +z, -z), rows from the top. Every level down
/// to one texel, level by level, each face's texels in the same layout.
pub fn convolve_cube(size: u32, faces: &[Vec<f32>; 6]) -> Vec<[Vec<f32>; 6]> {
    let images: Vec<Image> = faces
        .iter()
        .map(|face| Image {
            width: size,
            height: size,
            format: TextureFormat::Rgba32F,
            data: face.iter().flat_map(|v| v.to_le_bytes()).collect(),
        })
        .collect();
    let chains = specular::convolve(&images);
    let levels = chains.first().map_or(0, Vec::len);
    (0..levels)
        .map(|level| {
            std::array::from_fn(|face| {
                chains[face][level]
                    .data
                    .chunks_exact(4)
                    .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                    .collect()
            })
        })
        .collect()
}
