//! Pixel buffer representation, dimension math, resizing, dilation, and row/color transforms.

use super::{NpotScale, ResizeAlgorithm, TextureFormat, TextureSettings, astc, resize};
use anyhow::Result;
use rayon::prelude::*;
use std::sync::OnceLock;

/// The size after non-power-of-two scaling. Power-of-two sizes are kept.
pub fn npot_size(width: u32, height: u32, mode: NpotScale) -> (u32, u32) {
    if mode == NpotScale::None || (width.is_power_of_two() && height.is_power_of_two()) {
        return (width, height);
    }
    let scale = |v: u32| match mode {
        NpotScale::None => v,
        NpotScale::ToLarger => v.next_power_of_two(),
        NpotScale::ToSmaller => prev_power_of_two(v),
        // Mathf.ClosestPowerOfTwo: ties go to the larger.
        NpotScale::ToNearest => {
            let (lo, hi) = (prev_power_of_two(v), v.next_power_of_two());
            if v - lo < hi - v { lo } else { hi }
        }
    };
    (scale(width), scale(height))
}

fn prev_power_of_two(v: u32) -> u32 {
    if v == 0 {
        1
    } else {
        1 << (31 - v.leading_zeros())
    }
}

/// Computes the final imported 2D texture dimensions after NPOT scaling and `maxTextureSize`
/// clamping, matching [`super::import_texture`].
pub fn imported_2d_dimensions(width: u32, height: u32, settings: &TextureSettings) -> (u32, u32) {
    let (w, h) = npot_size(width, height, settings.npot_scale);
    fit_max_size(w, h, settings.max_size)
}

/// The size after the max-size clamp: when the larger side exceeds `max`, the image is scaled so
/// that side is exactly `max`, keeping the aspect ratio (each side at least 1).
pub fn fit_max_size(width: u32, height: u32, max: u32) -> (u32, u32) {
    let largest = width.max(height);
    if largest <= max {
        return (width, height);
    }
    let scale = max as f64 / largest as f64;
    let fit = |v: u32| ((v as f64 * scale).round() as u32).clamp(1, max);
    (fit(width), fit(height))
}

/// A decoded image: RGBA rows, top-down until [`Image::flip_rows`].
#[derive(Clone)]
pub(super) struct Image {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) format: TextureFormat,
    pub(super) data: Vec<u8>,
}

pub(super) fn read_f32(bytes: &[u8]) -> f32 {
    f32::from_le_bytes(bytes.try_into().unwrap())
}

impl Image {
    /// HDR colour in a gamma-space project: each colour channel through Unity's
    /// LinearToGammaSpace (the sRGB curve, values above 1 raised to 1/2.2). Measured on the
    /// 6000.0 Editor: an EXR cubemap's 0.18, 0.10 and 1.19 import as 0.46, 0.35 and 1.08.
    pub(super) fn linear_to_gamma(&mut self) {
        for texel in self.data.chunks_exact_mut(16) {
            for c in 0..3 {
                let at = c * 4;
                let v = f32::from_le_bytes(texel[at..at + 4].try_into().unwrap());
                let encoded = unbound_bundle::specular::linear_to_gamma_channel(v);
                texel[at..at + 4].copy_from_slice(&encoded.to_le_bytes());
            }
        }
    }

    /// Float texels as bytes (each channel clamped to 0..1 and rounded).
    pub(super) fn into_bytes(self) -> Image {
        if self.format != TextureFormat::Rgba32F {
            return self;
        }
        let data = self
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| (f32::from_le_bytes(*c).clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
            .collect();
        Image {
            format: TextureFormat::Rgba8,
            data,
            ..self
        }
    }

    pub(super) fn set_opaque(&mut self) {
        match self.format {
            TextureFormat::Rgba8 => self
                .data
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .for_each(|p| p[3] = 255),
            TextureFormat::Rgba32F => self
                .data
                .as_chunks_mut::<16>()
                .0
                .iter_mut()
                .for_each(|p| p[12..].copy_from_slice(&1f32.to_le_bytes())),
        }
    }

    /// Alpha from the mean of the colour channels, rounded down (measured on the 6000.0 Editor).
    pub(super) fn alpha_from_gray(&mut self) {
        match self.format {
            TextureFormat::Rgba8 => self.data.as_chunks_mut::<4>().0.iter_mut().for_each(|p| {
                p[3] = ((p[0] as u32 + p[1] as u32 + p[2] as u32) / 3) as u8;
            }),
            TextureFormat::Rgba32F => self.data.as_chunks_mut::<16>().0.iter_mut().for_each(|p| {
                let c = |i: usize| read_f32(&p[i * 4..i * 4 + 4]);
                let mean = (c(0) + c(1) + c(2)) / 3.0;
                p[12..].copy_from_slice(&mean.to_le_bytes());
            }),
        }
    }

    /// A Cookie texture: the Editor keeps only its alpha (an Alpha8 texture: what the alpha
    /// source gives, so an opaque image's cookie is white; measured with the URP probe's
    /// cookie_directional scenario, tests/projects/urp). Every channel holds it here, so a
    /// shader reading the colour (as URP does from an RGBA texture) or the alpha sees the same
    /// value.
    pub(super) fn alpha_to_all_channels(&mut self) {
        match self.format {
            TextureFormat::Rgba8 => self.data.as_chunks_mut::<4>().0.iter_mut().for_each(|p| {
                *p = [p[3]; 4];
            }),
            TextureFormat::Rgba32F => self.data.as_chunks_mut::<16>().0.iter_mut().for_each(|p| {
                let alpha: [u8; 4] = p[12..].try_into().unwrap();
                for c in 0..3 {
                    p[c * 4..c * 4 + 4].copy_from_slice(&alpha);
                }
            }),
        }
    }

    pub(super) fn has_alpha(&self) -> bool {
        match self.format {
            TextureFormat::Rgba8 => !astc::is_opaque_rgba8(&self.data),
            TextureFormat::Rgba32F => self
                .data
                .as_chunks::<16>()
                .0
                .iter()
                .any(|p| read_f32(&p[12..]) < 1.0),
        }
    }

    /// "Alpha is transparency" (matching the Unity 6000.0.71f1 Editor's output in
    /// tests/projects/textureimport byte for byte): every fully transparent texel takes
    /// the colour of one visible texel (alpha > 0) and keeps alpha 0, so filtering does not
    /// bleed the colour hidden under transparent areas into the edges. The visible texel is
    /// found by jump flooding on the bottom-up image: each texel starts with itself if visible,
    /// then for steps k = min(max(w, h) / 2, 16), k / 2, ..., 1 looks at its own candidate and
    /// those of the texels k left, right, below and above (in that order), keeping the first
    /// one nearest in Manhattan distance. Texels the flood never reaches keep their colour.
    pub(super) fn dilate_transparent(&mut self) {
        if self.format != TextureFormat::Rgba8 {
            return;
        }
        let (w, h) = (self.width as usize, self.height as usize);
        // Rows are stored top-down here; the Editor floods bottom-up (y = 0 is the last row).
        dilate_rgba8(&mut self.data, w, h, true);
    }

    pub(super) fn resize(
        self,
        width: u32,
        height: u32,
        algorithm: ResizeAlgorithm,
    ) -> Result<Image> {
        Ok(match algorithm {
            ResizeAlgorithm::Mitchell => resize::mitchell(&self, width, height),
            ResizeAlgorithm::Bilinear => self.resample_bilinear(width, height),
        })
    }

    /// The Bilinear resize algorithm, measured on the 6000.0 Editor: each axis apart, x first,
    /// interpolating the two texels around each texel centre, bytes rounded down after each pass.
    pub(super) fn resample_bilinear(&self, width: u32, height: u32) -> Image {
        let taps = |n: u32, dn: u32| -> Vec<(usize, usize, f64)> {
            (0..dn)
                .map(|x| {
                    let u = (x as f64 + 0.5) * n as f64 / dn as f64 - 0.5;
                    let i = u.floor();
                    let clamp = |v: f64| v.clamp(0.0, n as f64 - 1.0) as usize;
                    (clamp(i), clamp(i + 1.0), u - i)
                })
                .collect()
        };
        let bpp = self.format.bytes_per_pixel();
        let w = self.width as usize;
        let dw = width as usize;
        let dh = height as usize;
        if w == 0 || self.height == 0 || dw == 0 || dh == 0 {
            return Image {
                width,
                height,
                format: self.format,
                data: vec![0u8; dw * dh * bpp],
            };
        }
        let x_taps = taps(self.width, width);
        let y_taps = taps(self.height, height);
        let mut data = vec![0u8; dw * dh * bpp];
        let row_bytes = dw * bpp;
        const BAND_ROWS: usize = 32;
        match self.format {
            TextureFormat::Rgba8 => {
                let src_px = self.data.as_chunks::<4>().0;
                let resample_row = |y: usize, dst: &mut [[u8; 4]]| {
                    let row = &src_px[y * w..(y + 1) * w];
                    for (&(a, b, t), out_px) in x_taps.iter().zip(dst.iter_mut()) {
                        let one_minus_t = 1.0 - t;
                        let pa = row[a];
                        let pb = row[b];
                        // `pa`, `pb` are non-negative and `t in [0, 1)`, so truncation equals floor.
                        *out_px = [
                            (pa[0] as f64 * one_minus_t + pb[0] as f64 * t) as u8,
                            (pa[1] as f64 * one_minus_t + pb[1] as f64 * t) as u8,
                            (pa[2] as f64 * one_minus_t + pb[2] as f64 * t) as u8,
                            (pa[3] as f64 * one_minus_t + pb[3] as f64 * t) as u8,
                        ];
                    }
                };
                let run_band = |(band_idx, band_out): (usize, &mut [u8])| {
                    let y_start = band_idx * BAND_ROWS;
                    let mut cache: [(Option<usize>, Vec<[u8; 4]>); 2] =
                        [(None, vec![[0u8; 4]; dw]), (None, vec![[0u8; 4]; dw])];
                    for (dy, out_row) in band_out.chunks_exact_mut(row_bytes).enumerate() {
                        let (ya, yb, t) = y_taps[y_start + dy];
                        let ia = if cache[0].0 == Some(ya) {
                            0
                        } else if cache[1].0 == Some(ya) {
                            1
                        } else {
                            let slot = if cache[0].0 == Some(yb) { 1 } else { 0 };
                            resample_row(ya, &mut cache[slot].1);
                            cache[slot].0 = Some(ya);
                            slot
                        };
                        let ib = if ya == yb {
                            ia
                        } else if cache[0].0 == Some(yb) {
                            0
                        } else if cache[1].0 == Some(yb) {
                            1
                        } else {
                            let slot = 1 - ia;
                            resample_row(yb, &mut cache[slot].1);
                            cache[slot].0 = Some(yb);
                            slot
                        };
                        let (row_a, row_b) = (&cache[ia].1, &cache[ib].1);
                        let one_minus_t = 1.0 - t;
                        for ((pa, pb), dst_px) in row_a
                            .iter()
                            .zip(row_b.iter())
                            .zip(out_row.as_chunks_mut::<4>().0)
                        {
                            *dst_px = [
                                (pa[0] as f64 * one_minus_t + pb[0] as f64 * t) as u8,
                                (pa[1] as f64 * one_minus_t + pb[1] as f64 * t) as u8,
                                (pa[2] as f64 * one_minus_t + pb[2] as f64 * t) as u8,
                                (pa[3] as f64 * one_minus_t + pb[3] as f64 * t) as u8,
                            ];
                        }
                    }
                };
                if dw * dh >= 16_384 && dh > BAND_ROWS {
                    data.par_chunks_mut(BAND_ROWS * row_bytes)
                        .enumerate()
                        .for_each(run_band);
                } else {
                    run_band((0, &mut data));
                }
            }
            TextureFormat::Rgba32F => {
                let src_px = self.data.as_chunks::<16>().0;
                let resample_row = |y: usize, dst: &mut [[f32; 4]]| {
                    let row = &src_px[y * w..(y + 1) * w];
                    for (&(a, b, t), out_px) in x_taps.iter().zip(dst.iter_mut()) {
                        let tf = t as f32;
                        let one_minus_t = 1.0 - tf;
                        let pa = row[a];
                        let pb = row[b];
                        *out_px = std::array::from_fn(|c| {
                            let va = read_f32(&pa[c * 4..c * 4 + 4]);
                            let vb = read_f32(&pb[c * 4..c * 4 + 4]);
                            va * one_minus_t + vb * tf
                        });
                    }
                };
                let run_band = |(band_idx, band_out): (usize, &mut [u8])| {
                    let y_start = band_idx * BAND_ROWS;
                    let mut cache: [(Option<usize>, Vec<[f32; 4]>); 2] =
                        [(None, vec![[0f32; 4]; dw]), (None, vec![[0f32; 4]; dw])];
                    for (dy, out_row) in band_out.chunks_exact_mut(row_bytes).enumerate() {
                        let (ya, yb, t) = y_taps[y_start + dy];
                        let ia = if cache[0].0 == Some(ya) {
                            0
                        } else if cache[1].0 == Some(ya) {
                            1
                        } else {
                            let slot = if cache[0].0 == Some(yb) { 1 } else { 0 };
                            resample_row(ya, &mut cache[slot].1);
                            cache[slot].0 = Some(ya);
                            slot
                        };
                        let ib = if ya == yb {
                            ia
                        } else if cache[0].0 == Some(yb) {
                            0
                        } else if cache[1].0 == Some(yb) {
                            1
                        } else {
                            let slot = 1 - ia;
                            resample_row(yb, &mut cache[slot].1);
                            cache[slot].0 = Some(yb);
                            slot
                        };
                        let (row_a, row_b) = (&cache[ia].1, &cache[ib].1);
                        let tf = t as f32;
                        let one_minus_t = 1.0 - tf;
                        for ((pa, pb), dst_px) in row_a
                            .iter()
                            .zip(row_b.iter())
                            .zip(out_row.as_chunks_mut::<16>().0)
                        {
                            for c in 0..4 {
                                let v = pa[c] * one_minus_t + pb[c] * tf;
                                dst_px[c * 4..c * 4 + 4].copy_from_slice(&v.to_le_bytes());
                            }
                        }
                    }
                };
                if dw * dh >= 16_384 && dh > BAND_ROWS {
                    data.par_chunks_mut(BAND_ROWS * row_bytes)
                        .enumerate()
                        .for_each(run_band);
                } else {
                    run_band((0, &mut data));
                }
            }
        }
        Image {
            width,
            height,
            format: self.format,
            data,
        }
    }

    /// sRGB bytes as linear float.
    pub(super) fn into_linear_float(self) -> Image {
        if self.format != TextureFormat::Rgba8 {
            return self;
        }
        let table = srgb_to_linear_table();
        let mut data = Vec::with_capacity(self.data.len() * 4);
        for p in self.data.as_chunks::<4>().0 {
            data.extend_from_slice(&table[p[0] as usize].to_le_bytes());
            data.extend_from_slice(&table[p[1] as usize].to_le_bytes());
            data.extend_from_slice(&table[p[2] as usize].to_le_bytes());
            data.extend_from_slice(&(p[3] as f32 / 255.0).to_le_bytes());
        }
        Image {
            width: self.width,
            height: self.height,
            format: TextureFormat::Rgba32F,
            data,
        }
    }

    /// Alpha-is-transparency of a flipbook as the 6000.0 Editor applies it: the jump flood of
    /// [`Image::dilate_transparent`] runs over the first `cell_w` x `cell_h` texels of the whole
    /// image in bottom-up row order, read as one cell-sized image; the texels after them keep
    /// their colour. (Each 64x64 cell of a 128x64 two-column flipbook is filled in its bottom 32
    /// rows only; measured texel for texel in tests/projects/texturearrays.)
    pub(super) fn dilate_flipbook_prefix(&mut self, cell_w: u32, cell_h: u32) {
        if self.format != TextureFormat::Rgba8 {
            return;
        }
        let len = (cell_w * cell_h) as usize * 4;
        self.flip_rows();
        dilate_rgba8(
            &mut self.data[..len],
            cell_w as usize,
            cell_h as usize,
            false,
        );
        self.flip_rows();
    }

    /// The `width` x `height` texels at (`x`, `y`) (top-down rows, as the image).
    pub(super) fn crop(&self, x: u32, y: u32, width: u32, height: u32) -> Image {
        let bpp = self.format.bytes_per_pixel();
        let mut data = Vec::with_capacity((width * height) as usize * bpp);
        for row in y..y + height {
            let start = ((row * self.width + x) as usize) * bpp;
            data.extend_from_slice(&self.data[start..start + width as usize * bpp]);
        }
        Image {
            width,
            height,
            format: self.format,
            data,
        }
    }

    /// Top-down to Unity's bottom-up row order.
    pub(super) fn flip_rows(&mut self) {
        flip_rows(
            &mut self.data,
            self.width as usize * self.format.bytes_per_pixel(),
        );
    }
}

/// Dilates transparent (alpha == 0) RGBA8 texels in place using the importer's jump flood
/// (`MAX_STEP = 16`). `top_down` selects whether `data` stores rows top-down (converted to Unity's
/// bottom-up order for the flood) or already bottom-up.
pub fn dilate_rgba8(data: &mut [u8], w: usize, h: usize, top_down: bool) {
    /// The importer's longest jump.
    const MAX_STEP: usize = 16;
    let index = |x: usize, y: usize| {
        let row = if top_down { h - 1 - y } else { y };
        row * w + x
    };
    crate::dilate::jump_flood_with(
        w,
        h,
        MAX_STEP,
        data,
        |data, x, y| data[index(x, y) * 4 + 3] != 0,
        |data, x, y, (sx, sy)| {
            let i = index(x, y) * 4;
            let s = index(sx as usize, sy as usize) * 4;
            let color: [u8; 3] = data[s..s + 3].try_into().unwrap();
            data[i..i + 3].copy_from_slice(&color);
            data[i + 3] = 0;
        },
    );
}

/// Reverses the order of the rows (each `row_bytes` long) of an image in place: bottom-up to
/// top-down and back.
pub fn flip_rows(data: &mut [u8], row_bytes: usize) {
    if row_bytes == 0 {
        return;
    }
    let rows = data.len() / row_bytes;
    for y in 0..rows / 2 {
        let (top, bottom) = data.split_at_mut((rows - 1 - y) * row_bytes);
        top[y * row_bytes..(y + 1) * row_bytes].swap_with_slice(&mut bottom[..row_bytes]);
    }
}

/// sRGB-encoded byte to linear float.
fn srgb_to_linear_table() -> &'static [f32; 256] {
    static TABLE: OnceLock<[f32; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        std::array::from_fn(|i| {
            let c = i as f32 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        })
    })
}
