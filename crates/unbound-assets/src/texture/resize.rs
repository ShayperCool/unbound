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
use std::sync::OnceLock;

/// Bit-exact `u8 as f32 / 255.0` lookup table avoiding per-channel float divisions.
fn u8_to_f32_lut() -> &'static [f32; 256] {
    static LUT: OnceLock<[f32; 256]> = OnceLock::new();
    LUT.get_or_init(|| std::array::from_fn(|i| i as f32 / 255.0))
}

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

/// Flat storage for all filter contributors along one axis: avoids one heap allocation per
/// input/output texel while preserving identical weight ordering.
struct Contributors {
    /// `(n0, n1, weight_offset)` per contributor; weights live at `weights[offset..]` indexed by
    /// `(k - n0) as usize`.
    spans: Vec<(i32, i32, u32)>,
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
) -> Contributors {
    if upsampling(scale) {
        let radius = SUPPORT * scale;
        let max_taps = (SUPPORT * 2.0).ceil() as usize + 1;
        let mut spans = Vec::with_capacity(output);
        let mut weights = Vec::with_capacity(output * max_taps);
        for n in 0..output {
            let centre = n as f32 + 0.5;
            let lower = (centre - radius + shift) / scale;
            let upper = (centre + radius + shift) / scale;
            let in_centre = (centre + shift) / scale;
            let mut first = (lower as f64 + 0.5).floor() as i32;
            let last = (upper as f64 - 0.5).floor() as i32;
            let offset = weights.len();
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
            let slice = &mut weights[offset..];
            slice.iter_mut().for_each(|w| *w *= normalize);
            let mut n1 = last;
            for (idx, &w) in slice.iter().enumerate().rev() {
                if w != 0.0 {
                    break;
                }
                n1 = first + idx as i32 - 1;
            }
            spans.push((first, n1, offset as u32));
        }
        return Contributors { spans, weights };
    }
    let radius = SUPPORT / scale;
    let margin = margin(scale);
    let count = input + 2 * margin as usize;
    let width = (SUPPORT * 2.0).ceil() as usize;
    let mut spans = Vec::with_capacity(count);
    let mut weights = Vec::with_capacity(count * (width + 1));
    for n in 0..count as i32 {
        let centre = (n - margin) as f32 + 0.5;
        let lower = (centre - radius) * scale - shift;
        let upper = (centre + radius) * scale - shift;
        let out_centre = centre * scale - shift;
        let first = (lower as f64 + 0.5).floor() as i32;
        let last = (upper as f64 - 0.5).floor() as i32;
        let offset = weights.len();
        for i in 0..=last - first {
            weights.push(kernel.at(((i + first) as f32 + 0.5) - out_centre) * scale);
        }
        let slice = &weights[offset..];
        let mut n1 = last;
        for (idx, &w) in slice.iter().enumerate().rev() {
            if w != 0.0 {
                break;
            }
            n1 = first + idx as i32 - 1;
        }
        spans.push((first, n1, offset as u32));
    }
    // Every output texel's weights sum to 1 (exact same float addition order as scanning
    // contributors in ascending order, in O(input + output) time).
    let mut totals = vec![0f32; output];
    for &(n0, n1, offset) in &spans {
        let lo = n0.max(0);
        let hi = n1.min(output as i32 - 1);
        let base = offset as usize;
        for i in lo..=hi {
            totals[i as usize] += weights[base + (i - n0) as usize];
        }
    }
    let norms: Vec<f32> = totals.into_iter().map(|t| 1.0 / t).collect();
    for &(n0, n1, offset) in &spans {
        let lo = n0.max(0);
        let hi = n1.min(output as i32 - 1);
        let base = offset as usize;
        for i in lo..=hi {
            weights[base + (i - n0) as usize] *= norms[i as usize];
        }
    }
    // Leading zero weights and texels before the image are skipped.
    for idx in 0..spans.len() {
        let (mut n0, mut n1, offset) = spans[idx];
        let base = offset as usize;
        let end = spans
            .get(idx + 1)
            .map_or(weights.len(), |&(_, _, next_off)| next_off as usize);
        let wlen = end - base;
        let mut skip = weights[base..end].iter().take_while(|&&w| w == 0.0).count();
        n0 += skip as i32;
        while n0 < 0 {
            n0 += 1;
            skip += 1;
        }
        let range = (n1 - n0 + 1).max(0) as usize;
        // Shift left in place within this contributor's slice: `i <= i + skip` so reading
        // `base + i + skip` before writing `base + i` never overwrites an unread element.
        for i in 0..width.min(range) {
            if i + skip >= width {
                break;
            }
            let w = if i + skip < wlen {
                weights[base + i + skip]
            } else {
                0.0
            };
            if i < wlen {
                weights[base + i] = w;
            }
        }
        n1 = n1.min(output as i32 - 1);
        spans[idx] = (n0, n1, offset);
    }
    Contributors { spans, weights }
}

#[inline]
fn clamp_index(k: i32, len: usize) -> usize {
    k.clamp(0, len as i32 - 1) as usize
}

/// Decodes bottom-up row `bottom_up_y` of `src_data` and resamples it horizontally into `out_row`,
/// matching stb's exact accumulation order.
#[allow(clippy::too_many_arguments)]
fn resample_horizontal_row(
    src_data: &[u8],
    format: TextureFormat,
    w: usize,
    h: usize,
    top_down: bool,
    bottom_up_y: usize,
    x_filters: &Contributors,
    x_scale: f32,
    x_margin: i32,
    src_row: &mut [[f32; 4]],
    out_row: &mut [[f32; 4]],
) {
    let row_y = if top_down {
        h - 1 - bottom_up_y
    } else {
        bottom_up_y
    };
    match format {
        TextureFormat::Rgba8 => {
            let lut = u8_to_f32_lut();
            let bytes = &src_data[row_y * w * 4..(row_y + 1) * w * 4];
            for (dst, p) in src_row.iter_mut().zip(bytes.as_chunks::<4>().0) {
                *dst = [
                    lut[p[0] as usize],
                    lut[p[1] as usize],
                    lut[p[2] as usize],
                    lut[p[3] as usize],
                ];
            }
        }
        TextureFormat::Rgba32F => {
            let bytes = &src_data[row_y * w * 16..(row_y + 1) * w * 16];
            for (dst, p) in src_row.iter_mut().zip(bytes.as_chunks::<16>().0) {
                *dst = std::array::from_fn(|c| read_f32(&p[c * 4..c * 4 + 4]));
            }
        }
    }
    out_row.fill([0.0; 4]);
    if upsampling(x_scale) {
        for (x, &(n0, n1, offset)) in x_filters.spans.iter().enumerate() {
            let base = offset as usize;
            let dst = &mut out_row[x];
            for k in n0..=n1 {
                let v = src_row[clamp_index(k, w)];
                let weight = x_filters.weights[base + (k - n0) as usize];
                for ch in 0..4 {
                    dst[ch] += v[ch] * weight;
                }
            }
        }
    } else {
        for (n, &(n0, n1, offset)) in x_filters.spans.iter().enumerate() {
            let v = src_row[clamp_index(n as i32 - x_margin, w)];
            let base = offset as usize;
            for k in n0..=n1 {
                let weight = x_filters.weights[base + (k - n0) as usize];
                let dst = &mut out_row[k as usize];
                for ch in 0..4 {
                    dst[ch] += v[ch] * weight;
                }
            }
        }
    }
}

/// Encodes one completed bottom-up output row directly into `data` (top-down or bottom-up).
fn write_output_row(
    data: &mut [u8],
    format: TextureFormat,
    dw: usize,
    dh: usize,
    top_down: bool,
    bottom_up_y: usize,
    row: &[[f32; 4]],
) {
    let dst_y = if top_down {
        dh - 1 - bottom_up_y
    } else {
        bottom_up_y
    };
    match format {
        TextureFormat::Rgba8 => {
            let dst = &mut data[dst_y * dw * 4..(dst_y + 1) * dw * 4];
            for (out_px, t) in dst.as_chunks_mut::<4>().0.iter_mut().zip(row) {
                *out_px = t.map(|v| ((v.clamp(0.0, 1.0) * 255.0) as f64 + 0.5) as u8);
            }
        }
        TextureFormat::Rgba32F => {
            let dst = &mut data[dst_y * dw * 16..(dst_y + 1) * dw * 16];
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
    mitchell_with_parallelism(image, width, height, true)
}

/// Resizes bottom-up RGBA8 texels directly without cloning or flipping rows.
pub(super) fn mitchell_bottom_up(
    src_data: &[u8],
    src_width: u32,
    src_height: u32,
    width: u32,
    height: u32,
) -> Vec<u8> {
    mitchell_raw(
        src_data,
        src_width,
        src_height,
        TextureFormat::Rgba8,
        width,
        height,
        false,
        true,
    )
}

fn mitchell_with_parallelism(
    image: &Image,
    width: u32,
    height: u32,
    allow_parallel: bool,
) -> Image {
    let data = mitchell_raw(
        &image.data,
        image.width,
        image.height,
        image.format,
        width,
        height,
        true,
        allow_parallel,
    );
    Image {
        width,
        height,
        format: image.format,
        data,
    }
}

#[allow(clippy::too_many_arguments)]
fn mitchell_raw(
    src_data: &[u8],
    src_width: u32,
    src_height: u32,
    format: TextureFormat,
    width: u32,
    height: u32,
    top_down: bool,
    allow_parallel: bool,
) -> Vec<u8> {
    let (w, h) = (src_width as usize, src_height as usize);
    let (dw, dh) = (width as usize, height as usize);
    let bpp = format.bytes_per_pixel();
    if w == 0 || h == 0 || dw == 0 || dh == 0 {
        return vec![0u8; dw * dh * bpp];
    }

    let shrink = if format == TextureFormat::Rgba32F {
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
    let v_kernel = kernel(h, dh);
    let row_bytes = dw * bpp;

    let run_band = |start: usize, count: usize, band_data: &mut [u8]| {
        let mut src_row = vec![[0f32; 4]; w];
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
        // When `top_down`, `band_data` stores top-down rows covering bottom-up range
        // `start..start + count`, so bottom-up row `start + k` sits at local row `count - 1 - k`.
        // When `!top_down`, bottom-up row `start + k` sits directly at local row `k`.
        if upsampling(scale) {
            const UPSAMPLE_CACHE: usize = 8;
            let mut up_cache: Vec<(Option<usize>, Vec<[f32; 4]>)> = (0..UPSAMPLE_CACHE)
                .map(|_| (None, vec![[0f32; 4]; dw]))
                .collect();
            let mut up_out = vec![[0f32; 4]; dw];
            for (y_in_band, &(n0, n1, offset)) in v_filters.spans.iter().enumerate() {
                let base = offset as usize;
                up_out.fill([0.0; 4]);
                for k in n0..=n1 {
                    let sy = clamp_index(k, h);
                    let slot = &mut up_cache[sy % UPSAMPLE_CACHE];
                    if slot.0 != Some(sy) {
                        resample_horizontal_row(
                            src_data,
                            format,
                            w,
                            h,
                            top_down,
                            sy,
                            &x_filters,
                            x_scale,
                            x_margin,
                            &mut src_row,
                            &mut slot.1,
                        );
                        slot.0 = Some(sy);
                    }
                    let weight = v_filters.weights[base + (k - n0) as usize];
                    for (dst, src) in up_out.iter_mut().zip(&slot.1) {
                        for ch in 0..4 {
                            dst[ch] += src[ch] * weight;
                        }
                    }
                }
                write_output_row(band_data, format, dw, count, top_down, y_in_band, &up_out);
            }
        } else {
            let mut down_cached_sy: Option<usize> = None;
            let mut down_hrow = vec![[0f32; 4]; dw];
            let mut active: Vec<(usize, Vec<[f32; 4]>)> = Vec::new();
            let mut free_rows: Vec<Vec<[f32; 4]>> = Vec::new();
            let v_margin = margin(scale);
            let mut last_n = vec![usize::MAX; count];
            for (n, &(n0, n1, _)) in v_filters.spans.iter().enumerate() {
                for k in n0..=n1 {
                    last_n[k as usize] = n;
                }
            }
            for (n, &(n0, n1, offset)) in v_filters.spans.iter().enumerate() {
                if n0 > n1 {
                    continue;
                }
                let sy = clamp_index(n as i32 - v_margin, h);
                if down_cached_sy != Some(sy) {
                    resample_horizontal_row(
                        src_data,
                        format,
                        w,
                        h,
                        top_down,
                        sy,
                        &x_filters,
                        x_scale,
                        x_margin,
                        &mut src_row,
                        &mut down_hrow,
                    );
                    down_cached_sy = Some(sy);
                }
                let base = offset as usize;
                for k in n0..=n1 {
                    let ku = k as usize;
                    let weight = v_filters.weights[base + (k - n0) as usize];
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
                        write_output_row(band_data, format, dw, count, top_down, ku, &finished);
                        finished.fill([0.0; 4]);
                        free_rows.push(finished);
                    }
                }
            }
            debug_assert!(active.is_empty());
        }
    };

    if allow_parallel && bands.len() >= 2 && (w * h >= 512 * 512 || dw * dh >= 256 * 256) {
        use rayon::prelude::*;
        let mut slices: Vec<(usize, usize, &mut [u8])> = Vec::with_capacity(bands.len());
        let mut rest = data.as_mut_slice();
        if top_down {
            for &(start, count) in bands.iter().rev() {
                let (head, tail) = rest.split_at_mut(count * row_bytes);
                slices.push((start, count, head));
                rest = tail;
            }
        } else {
            for &(start, count) in &bands {
                let (head, tail) = rest.split_at_mut(count * row_bytes);
                slices.push((start, count, head));
                rest = tail;
            }
        }
        debug_assert!(rest.is_empty());
        slices
            .into_par_iter()
            .for_each(|(start, count, slice)| run_band(start, count, slice));
    } else {
        for &(start, count) in &bands {
            let (slice_start, slice_end) = if top_down {
                ((dh - (start + count)) * row_bytes, (dh - start) * row_bytes)
            } else {
                (start * row_bytes, (start + count) * row_bytes)
            };
            run_band(start, count, &mut data[slice_start..slice_end]);
        }
    }

    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contributors_linear_normalization_matches_quadratic_reference() {
        for &(input, output) in &[(64, 32), (100, 33), (513, 127), (17, 17), (1, 1)] {
            let scale = output as f32 / input as f32;
            let got = contributors(Kernel::Mitchell, scale, 0.0, input, output);
            for i in 0..output as i32 {
                let mut sum = 0f32;
                for &(n0, n1, offset) in &got.spans {
                    if (n0..=n1).contains(&i) {
                        sum += got.weights[offset as usize + (i - n0) as usize];
                    }
                }
                assert!(
                    (sum - 1.0).abs() < 1e-5,
                    "({input}->{output}) i={i} sum={sum}"
                );
            }
        }
    }

    #[test]
    fn mitchell_parallel_bands_match_dimensions_and_edges() {
        // Exercises parallel band split (>= 512x512 input) with odd NPOT dimensions.
        let (w, h) = (513u32, 515u32);
        let data: Vec<u8> = (0..(w * h) as usize)
            .flat_map(|i| {
                let (x, y) = (i % w as usize, i / w as usize);
                [
                    ((x * 7 + y * 3) & 255) as u8,
                    ((x * 5 ^ y * 11) & 255) as u8,
                    ((x + y * 13) & 255) as u8,
                    if (x + y) % 5 == 0 { 0 } else { 255 },
                ]
            })
            .collect();
        let src = Image {
            width: w,
            height: h,
            format: TextureFormat::Rgba8,
            data,
        };
        let resized = mitchell_with_parallelism(&src, 257, 259, true);
        let serial = mitchell_with_parallelism(&src, 257, 259, false);
        assert_eq!((resized.width, resized.height), (257, 259));
        assert_eq!(resized.data.len(), 257 * 259 * 4);
        assert_eq!(
            resized.data, serial.data,
            "parallel Mitchell band split must match serial path byte-for-byte"
        );
        // Degenerate 1x1 target.
        let one = mitchell(&src, 1, 1);
        assert_eq!(one.data.len(), 4);
    }

    #[test]
    fn contributors_upsampling_capacity_is_linear_in_output() {
        for &(input, output) in &[(1usize, 4096usize), (1, 16384), (3, 4096)] {
            let scale = output as f32 / input as f32;
            let got = contributors(Kernel::CubicBSpline, scale, 0.0, input, output);
            assert!(
                got.weights.capacity() <= output * 8,
                "upsampling ({input}->{output}) over-allocated weights capacity {} (expected O(output))",
                got.weights.capacity()
            );
            assert_eq!(got.spans.len(), output);
            for (n, &(n0, n1, offset)) in got.spans.iter().enumerate() {
                let count = (n1 - n0 + 1).max(0) as usize;
                let sum: f32 = got.weights[offset as usize..offset as usize + count]
                    .iter()
                    .sum();
                assert!(
                    (sum - 1.0).abs() < 1e-5,
                    "({input}->{output}) n={n} sum={sum}"
                );
            }
        }
    }
}
