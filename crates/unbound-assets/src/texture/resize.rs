//! Resizing with the Mitchell resize algorithm, matching the Unity 6000.0.71f1 Editor's output:
//! stb_image_resize 0.97 on the stored values, four channels, edges clamped, no alpha weighting
//! (as with STBIR_FLAG_ALPHA_PREMULTIPLIED) and no colour space conversion. Each axis that
//! shrinks uses the Mitchell-Netravali filter (B = C = 1/3; for float images the variant
//! `(27 m(x) + 2) / 35`), every other axis the cubic B-spline. Bytes decode as v / 255 and
//! encode as `(int)(saturate(v) * 255 + 0.5)`; all filtering is float, in stb's order. The Editor
//! splits the output rows among `min(height / 16, job workers)` jobs; each resizes its band as an
//! stb region, which recomputes the vertical mapping in float, so a few bytes depend on the worker
//! count.
//! Every resized case of tests/projects/textureimport matches byte for byte.
use super::{Image, TextureFormat, read_f32};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kernel {
    CubicBSpline,
    Mitchell,
    /// The Mitchell variant used for HDR images.
    MitchellModified,
}

impl Kernel {
    fn at(self, x: f32) -> f32 {
        let x = x.abs();
        match self {
            Kernel::CubicBSpline => {
                if x < 1.0 {
                    (4.0 + x * x * (3.0 * x - 6.0)) / 6.0
                } else if x < 2.0 {
                    (8.0 + x * (-12.0 + x * (6.0 - x))) / 6.0
                } else {
                    0.0
                }
            }
            Kernel::Mitchell | Kernel::MitchellModified => {
                let m = if x < 1.0 {
                    (16.0 + x * x * (21.0 * x - 36.0)) / 18.0
                } else if x < 2.0 {
                    (32.0 + x * (-60.0 + x * (36.0 - 7.0 * x))) / 18.0
                } else {
                    return 0.0;
                };
                if self == Kernel::MitchellModified {
                    (m + 0.074_074_075) * 27.0 / 35.0
                } else {
                    m
                }
            }
        }
    }
}

/// Every kernel reaches two texels out.
const SUPPORT: f32 = 2.0;

/// The output texels one input texel scatters to (shrinking) or the input texels one output
/// texel gathers (enlarging), with their weights.
struct Contributor {
    n0: i32,
    n1: i32,
    weights: Vec<f32>,
}

fn upsampling(scale: f32) -> bool {
    scale > 1.0
}

/// `stbir__get_filter_pixel_margin`.
fn margin(scale: f32) -> i32 {
    let width = if upsampling(scale) {
        (SUPPORT * 2.0).ceil()
    } else {
        (SUPPORT * 2.0 / scale).ceil()
    };
    width as i32 / 2
}

/// `stbir__calculate_filters` (with `stbir__normalize_downsample_coefficients`).
fn contributors(
    kernel: Kernel,
    scale: f32,
    shift: f32,
    input: usize,
    output: usize,
) -> Vec<Contributor> {
    if upsampling(scale) {
        let radius = SUPPORT * scale;
        return (0..output)
            .map(|n| {
                let centre = n as f32 + 0.5;
                let lower = (centre - radius + shift) / scale;
                let upper = (centre + radius + shift) / scale;
                let in_centre = (centre + shift) / scale;
                let mut first = (lower as f64 + 0.5).floor() as i32;
                let last = (upper as f64 - 0.5).floor() as i32;
                let mut weights = Vec::new();
                let mut total = 0f32;
                let mut i = 0;
                while i <= last - first {
                    let w = kernel.at(in_centre - ((i + first) as f32 + 0.5));
                    if i == 0 && w == 0.0 {
                        first += 1;
                        continue;
                    }
                    weights.push(w);
                    total += w;
                    i += 1;
                }
                let normalize = 1.0 / total;
                weights.iter_mut().for_each(|w| *w *= normalize);
                let mut n1 = last;
                for (i, &w) in weights.iter().enumerate().rev() {
                    if w != 0.0 {
                        break;
                    }
                    n1 = first + i as i32 - 1;
                }
                Contributor {
                    n0: first,
                    n1,
                    weights,
                }
            })
            .collect();
    }
    let radius = SUPPORT / scale;
    let margin = margin(scale);
    let mut contributors: Vec<Contributor> = (0..input as i32 + 2 * margin)
        .map(|n| {
            let centre = (n - margin) as f32 + 0.5;
            let lower = (centre - radius) * scale - shift;
            let upper = (centre + radius) * scale - shift;
            let out_centre = centre * scale - shift;
            let first = (lower as f64 + 0.5).floor() as i32;
            let last = (upper as f64 - 0.5).floor() as i32;
            let weights: Vec<f32> = (0..=last - first)
                .map(|i| kernel.at(((i + first) as f32 + 0.5) - out_centre) * scale)
                .collect();
            let mut n1 = last;
            for (i, &w) in weights.iter().enumerate().rev() {
                if w != 0.0 {
                    break;
                }
                n1 = first + i as i32 - 1;
            }
            Contributor {
                n0: first,
                n1,
                weights,
            }
        })
        .collect();
    // Every output texel's weights sum to 1.
    for i in 0..output as i32 {
        let mut total = 0f32;
        for c in &contributors {
            if (c.n0..=c.n1).contains(&i) {
                total += c.weights[(i - c.n0) as usize];
            } else if i < c.n0 {
                break;
            }
        }
        let normalize = 1.0 / total;
        for c in &mut contributors {
            if (c.n0..=c.n1).contains(&i) {
                c.weights[(i - c.n0) as usize] *= normalize;
            } else if i < c.n0 {
                break;
            }
        }
    }
    // Leading zero weights and texels before the image are skipped.
    let width = (SUPPORT * 2.0).ceil() as usize;
    for c in &mut contributors {
        let mut skip = c.weights.iter().take_while(|&&w| w == 0.0).count();
        c.n0 += skip as i32;
        while c.n0 < 0 {
            c.n0 += 1;
            skip += 1;
        }
        let range = (c.n1 - c.n0 + 1).max(0) as usize;
        let mut shifted = c.weights.clone();
        for i in 0..width.min(range) {
            if i + skip >= width {
                break;
            }
            let w = c.weights.get(i + skip).copied().unwrap_or(0.0);
            match shifted.get_mut(i) {
                Some(slot) => *slot = w,
                None => shifted.push(w),
            }
        }
        c.weights = shifted;
        c.n1 = c.n1.min(output as i32 - 1);
    }
    contributors
}

#[inline]
fn clamp_index(k: i32, len: usize) -> usize {
    k.clamp(0, len as i32 - 1) as usize
}

/// Decodes bottom-up row `bottom_up_y` of `image` (stored top-down) and resamples it horizontally
/// into `out_row`, matching stb's exact accumulation order.
fn resample_horizontal_row(
    image: &Image,
    bottom_up_y: usize,
    x_filters: &[Contributor],
    x_scale: f32,
    x_margin: i32,
    src_row: &mut [[f32; 4]],
    out_row: &mut [[f32; 4]],
) {
    let w = image.width as usize;
    let h = image.height as usize;
    let top_y = h - 1 - bottom_up_y;
    match image.format {
        TextureFormat::Rgba8 => {
            let bytes = &image.data[top_y * w * 4..(top_y + 1) * w * 4];
            for (dst, p) in src_row.iter_mut().zip(bytes.as_chunks::<4>().0) {
                *dst = p.map(|v| v as f32 / 255.0);
            }
        }
        TextureFormat::Rgba32F => {
            let bytes = &image.data[top_y * w * 16..(top_y + 1) * w * 16];
            for (dst, p) in src_row.iter_mut().zip(bytes.as_chunks::<16>().0) {
                *dst = std::array::from_fn(|c| read_f32(&p[c * 4..c * 4 + 4]));
            }
        }
    }
    out_row.fill([0.0; 4]);
    if upsampling(x_scale) {
        for (x, c) in x_filters.iter().enumerate() {
            for k in c.n0..=c.n1 {
                let v = src_row[clamp_index(k, w)];
                let weight = c.weights[(k - c.n0) as usize];
                for ch in 0..4 {
                    out_row[x][ch] += v[ch] * weight;
                }
            }
        }
    } else {
        for (n, c) in x_filters.iter().enumerate() {
            let v = src_row[clamp_index(n as i32 - x_margin, w)];
            for k in c.n0..=c.n1 {
                let weight = c.weights[(k - c.n0) as usize];
                let dst = &mut out_row[k as usize];
                for ch in 0..4 {
                    dst[ch] += v[ch] * weight;
                }
            }
        }
    }
}

/// Encodes one completed bottom-up output row directly into top-down `data`.
fn write_output_row(
    data: &mut [u8],
    format: TextureFormat,
    dw: usize,
    dh: usize,
    bottom_up_y: usize,
    row: &[[f32; 4]],
) {
    let top_y = dh - 1 - bottom_up_y;
    match format {
        TextureFormat::Rgba8 => {
            let dst = &mut data[top_y * dw * 4..(top_y + 1) * dw * 4];
            for (out_px, t) in dst.as_chunks_mut::<4>().0.iter_mut().zip(row) {
                *out_px = t.map(|v| ((v.clamp(0.0, 1.0) * 255.0) as f64 + 0.5) as u8);
            }
        }
        TextureFormat::Rgba32F => {
            let dst = &mut data[top_y * dw * 16..(top_y + 1) * dw * 16];
            for (out_px, t) in dst.as_chunks_mut::<16>().0.iter_mut().zip(row) {
                for c in 0..4 {
                    out_px[c * 4..c * 4 + 4].copy_from_slice(&t[c].to_le_bytes());
                }
            }
        }
    }
}

/// The Editor's job worker count without `-job-worker-count`: the online
/// logical processors (`sysconf(_SC_NPROCESSORS_ONLN)`, not the affinity mask) less one, at least
/// 1 and at most 112. Resized bytes depend on it (measured with tests/projects/textureimport at
/// 1, 3 and the default 15 workers), so it is part of the texture cache key.
pub(crate) fn job_workers() -> usize {
    (online_processors().max(2) - 1).min(112)
}

#[cfg(unix)]
fn online_processors() -> usize {
    // SAFETY: sysconf only reads a system value.
    unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) }.max(1) as usize
}

/// Windows: the active logical processors of every processor group (not the affinity mask).
#[cfg(windows)]
fn online_processors() -> usize {
    const ALL_PROCESSOR_GROUPS: u16 = 0xffff;
    unsafe extern "system" {
        fn GetActiveProcessorCount(group: u16) -> u32;
    }
    // SAFETY: GetActiveProcessorCount only reads a system value.
    (unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) }).max(1) as usize
}

/// `image` (rows top-down) resized to `width` x `height`. The Editor resizes the bottom-up
/// image; float rounding is not symmetric, so the rows are taken bottom-up here too.
///
/// Streams source rows horizontally on demand and flushes each output row as soon as its last
/// vertical contributor has been accumulated, avoiding full-image float scratch buffers while
/// preserving bit-exact float summation order.
pub(super) fn mitchell(image: &Image, width: u32, height: u32) -> Image {
    let (w, h) = (image.width as usize, image.height as usize);
    let (dw, dh) = (width as usize, height as usize);
    let bpp = image.format.bytes_per_pixel();
    if w == 0 || h == 0 || dw == 0 || dh == 0 {
        return Image {
            width,
            height,
            format: image.format,
            data: vec![0u8; dw * dh * bpp],
        };
    }

    let shrink = if image.format == TextureFormat::Rgba32F {
        Kernel::MitchellModified
    } else {
        Kernel::Mitchell
    };
    let kernel = |n: usize, dn: usize| {
        if dn < n { shrink } else { Kernel::CubicBSpline }
    };

    let x_scale = dw as f32 / w as f32;
    let x_margin = margin(x_scale);
    let x_filters = contributors(kernel(w, dw), x_scale, 0.0, w, dw);

    let jobs = (dh / 16).min(job_workers());
    let bands: Vec<(usize, usize)> = if jobs < 2 {
        vec![(0, dh)]
    } else {
        let per = dh / jobs;
        (0..jobs)
            .map(|j| (j * per, if j + 1 == jobs { dh - j * per } else { per }))
            .collect()
    };

    let mut data = vec![0u8; dw * dh * bpp];
    let mut src_row = vec![[0f32; 4]; w];
    // For vertical upsampling each output row gathers at most 2 * SUPPORT + 1 = 5 contiguous
    // source rows; an 8-slot direct-mapped cache avoids redundant horizontal passes.
    const UPSAMPLE_CACHE: usize = 8;
    let mut up_cache: Vec<(Option<usize>, Vec<[f32; 4]>)> = Vec::new();
    let mut up_out: Vec<[f32; 4]> = Vec::new();

    // For vertical downsampling each source row scatters into at most ~5 output rows; reuse those
    // row accumulators across the whole resize.
    let mut down_cached_sy: Option<usize> = None;
    let mut down_hrow: Vec<[f32; 4]> = Vec::new();
    let mut active: Vec<(usize, Vec<[f32; 4]>)> = Vec::new();
    let mut free_rows: Vec<Vec<[f32; 4]>> = Vec::new();

    let v_kernel = kernel(h, dh);
    for (start, count) in bands {
        let (scale, shift) = if jobs < 2 {
            (count as f32 / h as f32, 0.0)
        } else {
            let t0 = start as f32 / dh as f32;
            let t1 = (start + count) as f32 / dh as f32;
            (
                (count as f32 / h as f32) / (t1 - t0),
                t0 * count as f32 / (t1 - t0),
            )
        };
        let v_filters = contributors(v_kernel, scale, shift, h, count);
        if upsampling(scale) {
            if up_cache.is_empty() {
                up_cache = (0..UPSAMPLE_CACHE)
                    .map(|_| (None, vec![[0f32; 4]; dw]))
                    .collect();
                up_out = vec![[0f32; 4]; dw];
            }
            for (y_in_band, c) in v_filters.iter().enumerate() {
                up_out.fill([0.0; 4]);
                for k in c.n0..=c.n1 {
                    let sy = clamp_index(k, h);
                    let slot = &mut up_cache[sy % UPSAMPLE_CACHE];
                    if slot.0 != Some(sy) {
                        resample_horizontal_row(
                            image,
                            sy,
                            &x_filters,
                            x_scale,
                            x_margin,
                            &mut src_row,
                            &mut slot.1,
                        );
                        slot.0 = Some(sy);
                    }
                    let weight = c.weights[(k - c.n0) as usize];
                    for (dst, src) in up_out.iter_mut().zip(&slot.1) {
                        for ch in 0..4 {
                            dst[ch] += src[ch] * weight;
                        }
                    }
                }
                write_output_row(&mut data, image.format, dw, dh, start + y_in_band, &up_out);
            }
        } else {
            if down_hrow.is_empty() {
                down_hrow = vec![[0f32; 4]; dw];
            }
            let v_margin = margin(scale);
            let mut last_n = vec![usize::MAX; count];
            for (n, c) in v_filters.iter().enumerate() {
                for k in c.n0..=c.n1 {
                    last_n[k as usize] = n;
                }
            }
            for (n, c) in v_filters.iter().enumerate() {
                if c.n0 > c.n1 {
                    continue;
                }
                let sy = clamp_index(n as i32 - v_margin, h);
                if down_cached_sy != Some(sy) {
                    resample_horizontal_row(
                        image,
                        sy,
                        &x_filters,
                        x_scale,
                        x_margin,
                        &mut src_row,
                        &mut down_hrow,
                    );
                    down_cached_sy = Some(sy);
                }
                for k in c.n0..=c.n1 {
                    let ku = k as usize;
                    let weight = c.weights[(k - c.n0) as usize];
                    let pos = match active.iter().position(|(row_k, _)| *row_k == ku) {
                        Some(pos) => pos,
                        None => {
                            let buf = free_rows.pop().unwrap_or_else(|| vec![[0f32; 4]; dw]);
                            active.push((ku, buf));
                            active.len() - 1
                        }
                    };
                    let acc = &mut active[pos].1;
                    for (dst, src) in acc.iter_mut().zip(&down_hrow) {
                        for ch in 0..4 {
                            dst[ch] += src[ch] * weight;
                        }
                    }
                    if last_n[ku] == n {
                        let (_, mut finished) = active.swap_remove(pos);
                        write_output_row(&mut data, image.format, dw, dh, start + ku, &finished);
                        finished.fill([0.0; 4]);
                        free_rows.push(finished);
                    }
                }
            }
            debug_assert!(active.is_empty());
        }
    }

    Image {
        width,
        height,
        format: image.format,
        data,
    }
}
