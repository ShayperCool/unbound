//! Mip chain generation as Unity's TextureImporter does it: halving, border mips, coverage
//! preservation, per-level processing and the mip fade, every operation in 32-bit float in the
//! order that reproduces the Unity 6000.0.71f1 Editor's output (tests/projects/textureimport
//! matches every level byte for byte).
//!
//! * The chain is computed first, then every level is processed and rounded on its own, so
//!   rounding never accumulates down the chain and the fade does not feed the next level.
//! * The top level of a linear 8-bit texture stays in bytes: the first mip filters the bytes and
//!   scales by 1/255. An sRGB texture's top level is decoded to linear float through an
//!   sRGB-to-linear table first; a normal map made from height is converted to float (bytes
//!   times 1/255).
//! * Levels with an even width and height are halved by a box (the 2x2 sum times 1/4) or a
//!   Kaiser filter (two separable passes); a level with an odd side (1 included) is resampled with
//!   16.16 fixed-point bilinear filtering.
//! * Border mip maps replace the edge rows, then the edge columns, with pair averages.
//! * Preserve coverage bisects the alpha threshold until the level passes the alpha test about as
//!   often as the level above, then scales alpha by reference / threshold.
//! * Per level: normals from height, flip green, linear to gamma, the DXT5nm layout, the fade,
//!   then rounding to the nearest byte (halves up).
use super::{TextureFormat, read_f32};
use rayon::prelude::*;
use std::sync::OnceLock;

/// Minimum texel count before mipmap passes fan out across rayon worker threads.
const PAR_TEXEL_THRESHOLD: usize = 16_384;

/// 1/255 as bytes are multiplied by it (a float, not a division).
const INV_255: f32 = 1.0 / 255.0;

#[derive(Clone)]
enum LevelData {
    /// Raw 8-bit RGBA bytes kept without expanding to 16-byte float texels.
    Rgba8 { data: Vec<u8>, top: Top },
    /// 32-bit float RGBA texels.
    Float(Vec<[f32; 4]>),
}

/// One level of the chain: RGBA texels, rows bottom-up. A level `scale`d by 1/255 holds bytes
/// (integer values 0..255); every other level holds its values as they are.
#[derive(Clone)]
pub(super) struct Level {
    pub width: u32,
    pub height: u32,
    data: LevelData,
    scale: f32,
}

/// `mipmapFilter`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Filter {
    Box,
    Kaiser,
}

/// The importer settings the chain depends on.
#[derive(Debug, Clone, Copy)]
pub(super) struct Options {
    pub filter: Filter,
    /// `borderMipmap`.
    pub border: bool,
    /// `mipMapsPreserveCoverage`: `alphaTestReferenceValue`.
    pub coverage: Option<f32>,
}

/// How the top level enters the chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Top {
    /// 8-bit texels kept as bytes (a linear texture, or any texture without mips).
    Bytes,
    /// 8-bit sRGB colour decoded to linear float; alpha times 1/255.
    Srgb,
    /// 8-bit texels converted to float (times 1/255).
    Unorm,
}

/// How a level becomes the texture's data.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Encoding {
    /// Normals made from height: `(heightScale, sobel)`.
    pub height: Option<(f32, bool)>,
    /// A normal map (from height or not).
    pub normal_map: bool,
    /// The target stores normal maps as DXT5nm (1, y, y, x) rather than (x, y, z, 1).
    pub dxt5nm: bool,
    /// `flipGreenChannel` of a normal map.
    pub flip_green: bool,
    /// Linear colour back to gamma (an sRGB texture, or HDR colour in a gamma project).
    pub srgb: bool,
    /// `mipmapFadeDistanceStart` and `End`.
    pub fade: Option<(i32, i32)>,
}

impl Level {
    pub fn decode(width: u32, height: u32, data: &[u8], format: TextureFormat, top: Top) -> Self {
        match format {
            TextureFormat::Rgba8 => Self::from_bytes(width, height, data.to_vec(), format, top),
            TextureFormat::Rgba32F => Level {
                width,
                height,
                data: LevelData::Float(
                    data.as_chunks::<16>()
                        .0
                        .iter()
                        .map(|p| std::array::from_fn(|c| read_f32(&p[c * 4..c * 4 + 4])))
                        .collect(),
                ),
                scale: 1.0,
            },
        }
    }

    /// Creates a top level from owned raw bytes without expanding 8-bit texels to float.
    pub fn from_bytes(
        width: u32,
        height: u32,
        data: Vec<u8>,
        format: TextureFormat,
        top: Top,
    ) -> Self {
        match format {
            TextureFormat::Rgba8 => Level {
                width,
                height,
                data: LevelData::Rgba8 { data, top },
                scale: if top == Top::Bytes { INV_255 } else { 1.0 },
            },
            TextureFormat::Rgba32F => Self::decode(width, height, &data, format, top),
        }
    }

    /// Creates a top level from owned 32-bit float RGBA texels without a byte round-trip.
    pub fn from_floats(width: u32, height: u32, texels: Vec<[f32; 4]>) -> Self {
        Level {
            width,
            height,
            data: LevelData::Float(texels),
            scale: 1.0,
        }
    }

    fn bytes(&self) -> bool {
        self.scale != 1.0
    }

    fn len(&self) -> usize {
        self.width as usize * self.height as usize
    }

    #[inline]
    fn texel(&self, i: usize) -> [f32; 4] {
        match &self.data {
            LevelData::Float(texels) => texels[i],
            LevelData::Rgba8 { data, top } => decode_rgba8_texel(&data[i * 4..i * 4 + 4], *top),
        }
    }

    #[inline]
    fn alpha_scaled(&self, i: usize) -> f32 {
        match &self.data {
            LevelData::Float(texels) => texels[i][3] * self.scale,
            LevelData::Rgba8 { data, .. } => data[i * 4 + 3] as f32 * INV_255,
        }
    }

    fn floats_mut(&mut self) -> &mut [[f32; 4]] {
        match &mut self.data {
            LevelData::Float(texels) => texels,
            LevelData::Rgba8 { .. } => unreachable!("derived mip levels are float"),
        }
    }

    /// Consumes this level and encodes it as level `index` of the chain in `format` without
    /// cloning its texel buffer.
    pub fn into_encode(self, index: usize, format: TextureFormat, encoding: &Encoding) -> Vec<u8> {
        if self.bytes() {
            return self.into_encode_bytes(encoding);
        }
        let fade_params = encoding
            .fade
            .filter(|_| index > 0)
            .filter(|&(start, _)| index as i32 >= start)
            .map(|(start, end)| fade_factors(index as i32, start, end, encoding));
        if encoding.height.is_none() && format == TextureFormat::Rgba8 {
            if let LevelData::Rgba8 { mut data, top } = self.data {
                if fade_params.is_none()
                    && !encoding.normal_map
                    && encoding.srgb
                    && top == Top::Srgb
                {
                    let lut = srgb_roundtrip_lut();
                    if lut.iter().enumerate().any(|(i, &v)| v != i as u8) {
                        for p in data.as_chunks_mut::<4>().0 {
                            p[0] = lut[p[0] as usize];
                            p[1] = lut[p[1] as usize];
                            p[2] = lut[p[2] as usize];
                        }
                    }
                    return data;
                }
                let flip_green = encoding.normal_map && encoding.flip_green;
                let dxt5nm = encoding.normal_map && encoding.dxt5nm;
                let srgb = encoding.srgb;
                let use_srgb_lut = srgb && fade_params.is_none() && !dxt5nm;
                let srgb_lut = use_srgb_lut.then(linear_to_srgb_u8_lut);
                let encode_chunk = |chunk: &mut [u8]| {
                    for p in chunk.as_chunks_mut::<4>().0 {
                        let mut t = decode_rgba8_texel(p, top);
                        if flip_green {
                            t[1] = 1.0 - t[1];
                        }
                        if let Some(lut) = srgb_lut {
                            *p = [
                                linear_to_srgb_u8_with_lut(t[0], lut),
                                linear_to_srgb_u8_with_lut(t[1], lut),
                                linear_to_srgb_u8_with_lut(t[2], lut),
                                quantize((t[3] * 255.0) as f64),
                            ];
                            continue;
                        }
                        if srgb {
                            for c in 0..3 {
                                t[c] = linear_to_gamma(t[c]);
                            }
                        }
                        if dxt5nm {
                            t = [1.0, t[1], t[1], t[0]];
                        }
                        if let Some((is_dxt5nm, keep, half, blue, alpha)) = fade_params {
                            apply_fade_texel(&mut t, is_dxt5nm, keep, half, blue, alpha);
                        }
                        *p = t.map(|v| quantize((v * 255.0) as f64));
                    }
                };
                if data.len() >= PAR_TEXEL_THRESHOLD * 4 {
                    data.par_chunks_mut(4096 * 4).for_each(encode_chunk);
                } else {
                    encode_chunk(&mut data);
                }
                return data;
            }
        }
        let texels = match encoding.height {
            Some((scale, sobel)) => normals_from_height(&self, scale, sobel, encoding.dxt5nm),
            None => match self.data {
                LevelData::Float(texels) => texels,
                LevelData::Rgba8 { data, top } => data
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|p| decode_rgba8_texel(p, top))
                    .collect(),
            },
        };
        let flip_green = encoding.normal_map && encoding.flip_green;
        let dxt5nm = encoding.normal_map && encoding.dxt5nm && encoding.height.is_none();
        let srgb = encoding.srgb;
        let n = texels.len();
        match format {
            TextureFormat::Rgba8 => {
                let mut out = vec![0u8; n * 4];
                let simple = !flip_green && !dxt5nm && fade_params.is_none();
                let encode_chunk = |(src_chunk, dst_chunk): (&[[f32; 4]], &mut [u8])| {
                    if simple && srgb {
                        let lut = linear_to_srgb_u8_lut();
                        for (t, out_px) in src_chunk.iter().zip(dst_chunk.as_chunks_mut::<4>().0) {
                            *out_px = [
                                linear_to_srgb_u8_with_lut(t[0], lut),
                                linear_to_srgb_u8_with_lut(t[1], lut),
                                linear_to_srgb_u8_with_lut(t[2], lut),
                                quantize((t[3] * 255.0) as f64),
                            ];
                        }
                    } else if simple {
                        for (t, out_px) in src_chunk.iter().zip(dst_chunk.as_chunks_mut::<4>().0) {
                            *out_px = [
                                quantize((t[0] * 255.0) as f64),
                                quantize((t[1] * 255.0) as f64),
                                quantize((t[2] * 255.0) as f64),
                                quantize((t[3] * 255.0) as f64),
                            ];
                        }
                    } else {
                        let srgb_lut =
                            (srgb && fade_params.is_none() && !dxt5nm).then(linear_to_srgb_u8_lut);
                        for (&t0, out_px) in src_chunk.iter().zip(dst_chunk.as_chunks_mut::<4>().0)
                        {
                            let mut t = t0;
                            if flip_green {
                                t[1] = 1.0 - t[1];
                            }
                            if let Some(lut) = srgb_lut {
                                *out_px = [
                                    linear_to_srgb_u8_with_lut(t[0], lut),
                                    linear_to_srgb_u8_with_lut(t[1], lut),
                                    linear_to_srgb_u8_with_lut(t[2], lut),
                                    quantize((t[3] * 255.0) as f64),
                                ];
                                continue;
                            }
                            if srgb {
                                for c in 0..3 {
                                    t[c] = linear_to_gamma(t[c]);
                                }
                            }
                            if dxt5nm {
                                t = [1.0, t[1], t[1], t[0]];
                            }
                            if let Some((is_dxt5nm, keep, half, blue, alpha)) = fade_params {
                                apply_fade_texel(&mut t, is_dxt5nm, keep, half, blue, alpha);
                            }
                            *out_px = t.map(|v| quantize((v * 255.0) as f64));
                        }
                    }
                };
                if n >= PAR_TEXEL_THRESHOLD {
                    texels
                        .par_chunks(4096)
                        .zip(out.par_chunks_mut(4096 * 4))
                        .for_each(encode_chunk);
                } else {
                    encode_chunk((&texels, &mut out));
                }
                out
            }
            TextureFormat::Rgba32F => {
                let mut out = vec![0u8; n * 16];
                let encode_chunk = |(src_chunk, dst_chunk): (&[[f32; 4]], &mut [u8])| {
                    for (&t0, out_px) in src_chunk.iter().zip(dst_chunk.as_chunks_mut::<16>().0) {
                        let mut t = t0;
                        if flip_green {
                            t[1] = 1.0 - t[1];
                        }
                        if srgb {
                            for c in 0..3 {
                                t[c] = linear_to_gamma(t[c]);
                            }
                        }
                        if dxt5nm {
                            t = [1.0, t[1], t[1], t[0]];
                        }
                        if let Some((is_dxt5nm, keep, half, blue, alpha)) = fade_params {
                            apply_fade_texel(&mut t, is_dxt5nm, keep, half, blue, alpha);
                        }
                        for c in 0..4 {
                            out_px[c * 4..c * 4 + 4].copy_from_slice(&t[c].to_le_bytes());
                        }
                    }
                };
                if n >= PAR_TEXEL_THRESHOLD {
                    texels
                        .par_chunks(4096)
                        .zip(out.par_chunks_mut(4096 * 16))
                        .for_each(encode_chunk);
                } else {
                    encode_chunk((&texels, &mut out));
                }
                out
            }
        }
    }

    /// A byte level is stored as it is: flip green is 255 - green and DXT5nm a swizzle.
    fn into_encode_bytes(self, encoding: &Encoding) -> Vec<u8> {
        match self.data {
            LevelData::Rgba8 { mut data, .. } => {
                if encoding.normal_map && (encoding.flip_green || encoding.dxt5nm) {
                    for p in data.as_chunks_mut::<4>().0 {
                        if encoding.flip_green {
                            p[1] = 255 - p[1];
                        }
                        if encoding.dxt5nm {
                            *p = [255, p[1], p[1], p[0]];
                        }
                    }
                }
                data
            }
            LevelData::Float(texels) => texels
                .iter()
                .flat_map(|t| {
                    let mut p = t.map(|v| v as u8);
                    if encoding.normal_map && encoding.flip_green {
                        p[1] = 255 - p[1];
                    }
                    if encoding.normal_map && encoding.dxt5nm {
                        p = [255, p[1], p[1], p[0]];
                    }
                    p
                })
                .collect(),
        }
    }
}

#[inline]
fn decode_rgba8_texel(p: &[u8], top: Top) -> [f32; 4] {
    match top {
        Top::Bytes => [p[0] as f32, p[1] as f32, p[2] as f32, p[3] as f32],
        Top::Srgb => {
            let table = srgb_to_linear();
            [
                table[p[0] as usize],
                table[p[1] as usize],
                table[p[2] as usize],
                p[3] as f32 * INV_255,
            ]
        }
        Top::Unorm => [
            p[0] as f32 * INV_255,
            p[1] as f32 * INV_255,
            p[2] as f32 * INV_255,
            p[3] as f32 * INV_255,
        ],
    }
}

/// A 0..255 value rounded to the nearest byte (halves up).
pub(super) fn quantize(v: f64) -> u8 {
    ((v + 0.5) as f32).clamp(0.0, 255.0) as u8
}

/// Exact byte round-trip LUT for `quantize(linear_to_gamma(srgb_to_linear[i]) * 255.0)`.
fn srgb_roundtrip_lut() -> &'static [u8; 256] {
    static LUT: OnceLock<[u8; 256]> = OnceLock::new();
    LUT.get_or_init(|| {
        let table = srgb_to_linear();
        std::array::from_fn(|i| quantize((linear_to_gamma(table[i]) * 255.0) as f64))
    })
}

/// The sRGB-to-linear decoding table of the 256 byte values, in float.
fn srgb_to_linear() -> &'static [f32; 256] {
    static TABLE: OnceLock<[f32; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        std::array::from_fn(|i| {
            let v = i as f32 * INV_255;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        })
    })
}

/// Gamma decoding of a float channel, including HDR radiance above one.
pub(super) fn gamma_to_linear(v: f32) -> f32 {
    if v <= 0.040_45 {
        v / 12.92
    } else if v < 1.0 {
        ((v + 0.055) / 1.055).powf(2.4)
    } else if v == 1.0 {
        1.0
    } else {
        v.powf(2.2)
    }
}

/// Linear to sRGB gamma of one channel, in float.
pub(super) fn linear_to_gamma(v: f32) -> f32 {
    // The exponents are one float step above the nearest to 1/2.4 and 1/2.2 (as measured).
    const LDR: f32 = f32::from_bits(0x3ed5_5556);
    const HDR: f32 = f32::from_bits(0x3ee8_ba2f);
    if v <= 0.0 {
        0.0
    } else if v <= 0.003_130_8 {
        v * 12.92
    } else if v < 1.0 {
        v.powf(LDR) * 1.055 - 0.055
    } else if v == 1.0 {
        1.0
    } else {
        v.powf(HDR)
    }
}

/// Bit-exact quantized `quantize((linear_to_gamma(v) * 255.0) as f64)` lookup table for
/// `v in (0.003_130_8, 1.0)`. Each bucket covers `2^15` IEEE-754 float bits (~0.39% relative
/// width), strictly narrower than the minimum ~0.94% gap between adjacent sRGB byte thresholds,
/// so every bucket contains at most one transition bit pattern `(base, threshold_bits)`.
const SRGB_LUT_MIN_BITS: u32 = 0.003_130_8_f32.to_bits();
const SRGB_LUT_ONE_BITS: u32 = 1.0_f32.to_bits();
const SRGB_LUT_SHIFT: u32 = 15;
const SRGB_LUT_LEN: usize =
    ((SRGB_LUT_ONE_BITS - SRGB_LUT_MIN_BITS) >> SRGB_LUT_SHIFT) as usize + 1;

fn linear_to_srgb_u8_lut() -> &'static [(u8, u32); SRGB_LUT_LEN] {
    static LUT: OnceLock<Box<[(u8, u32); SRGB_LUT_LEN]>> = OnceLock::new();
    LUT.get_or_init(|| {
        let eval = |bits: u32| quantize((linear_to_gamma(f32::from_bits(bits)) * 255.0) as f64);
        let mut table = Box::new([(0u8, u32::MAX); SRGB_LUT_LEN]);
        for (i, slot) in table.iter_mut().enumerate() {
            let raw_lo = SRGB_LUT_MIN_BITS + ((i as u32) << SRGB_LUT_SHIFT);
            let lo = raw_lo.max(SRGB_LUT_MIN_BITS + 1);
            let hi = (raw_lo + ((1u32 << SRGB_LUT_SHIFT) - 1)).min(SRGB_LUT_ONE_BITS - 1);
            if lo > hi {
                *slot = (255, u32::MAX);
                continue;
            }
            let base = eval(lo);
            let top = eval(hi);
            assert!(
                top <= base.saturating_add(1),
                "sRGB bucket {i} spans multiple byte thresholds ({base}..={top})"
            );
            if top == base {
                *slot = (base, u32::MAX);
            } else {
                let mut a = lo;
                let mut b = hi;
                while a < b {
                    let mid = a + ((b - a) >> 1);
                    if eval(mid) >= top {
                        b = mid;
                    } else {
                        a = mid + 1;
                    }
                }
                *slot = (base, a);
            }
        }
        table
    })
}

#[inline(always)]
fn linear_to_srgb_u8_with_lut(v: f32, lut: &[(u8, u32); SRGB_LUT_LEN]) -> u8 {
    if !(v > 0.0) {
        return 0;
    }
    if v <= 0.003_130_8 {
        return quantize(((v * 12.92) * 255.0) as f64);
    }
    if v >= 1.0 {
        return 255;
    }
    let bits = v.to_bits();
    let (base, thresh) = lut[((bits - SRGB_LUT_MIN_BITS) >> SRGB_LUT_SHIFT) as usize];
    base + u8::from(bits >= thresh)
}

#[cfg(test)]
#[inline(always)]
pub(super) fn linear_to_srgb_u8(v: f32) -> u8 {
    linear_to_srgb_u8_with_lut(v, linear_to_srgb_u8_lut())
}

fn fade_factors(
    index: i32,
    start: i32,
    end: i32,
    encoding: &Encoding,
) -> (bool, f32, f32, f32, f32) {
    let t = if end == start {
        1.0
    } else {
        let t = (index - start) as f32 / (end - start) as f32;
        if t < 0.0 { 0.0 } else { t.min(1.0) }
    };
    let dxt5nm = encoding.normal_map && encoding.dxt5nm;
    let flat = !encoding.normal_map || encoding.dxt5nm;
    let (blue, alpha) = if flat { (0.5, 0.5) } else { (1.0, 0.0) };
    (dxt5nm, 1.0 - t, 0.5 * t, blue * t, alpha * t)
}

#[inline]
fn apply_fade_texel(
    texel: &mut [f32; 4],
    dxt5nm: bool,
    keep: f32,
    half: f32,
    blue: f32,
    alpha: f32,
) {
    if !dxt5nm {
        texel[0] = texel[0] * keep + half;
    }
    texel[1] = texel[1] * keep + half;
    texel[2] = texel[2] * keep + blue;
    if dxt5nm {
        texel[3] = texel[3] * keep + alpha;
    }
}

/// Computes the next mip level down from `src` (halving, border mips and coverage preservation).
/// `columns` overrides the edge-column source for border mipmaps (used for the first mip of a
/// flipbook slice).
pub(super) fn next_level(src: &Level, options: &Options, columns: Option<&Level>) -> Level {
    let mut next = if src.width % 2 == 1 || src.height % 2 == 1 {
        bilinear(src)
    } else if options.filter == Filter::Kaiser {
        kaiser(src)
    } else {
        halve_box(src)
    };
    if options.border {
        border(src, columns.unwrap_or(src), &mut next);
    }
    if let Some(reference) = options.coverage {
        preserve_coverage(src, &mut next, reference);
    }
    next
}

fn half_size(level: &Level) -> (usize, usize) {
    (
        (level.width as usize / 2).max(1),
        (level.height as usize / 2).max(1),
    )
}

fn float_level(width: usize, height: usize, texels: Vec<[f32; 4]>) -> Level {
    Level {
        width: width as u32,
        height: height as u32,
        data: LevelData::Float(texels),
        scale: 1.0,
    }
}

/// Box halving: ((p00 + p10) + p01) + p11, times 1/4 (and 1/255 for bytes).
fn halve_box(src: &Level) -> Level {
    let (w, (dw, dh)) = (src.width as usize, half_size(src));
    let scale = 0.25 * src.scale;
    let mut texels = vec![[0f32; 4]; dw * dh];
    let parallel = dw * dh >= PAR_TEXEL_THRESHOLD && dh >= 4;
    match &src.data {
        LevelData::Float(buf) => {
            let row_fn = |(y, out_row): (usize, &mut [[f32; 4]])| {
                let r0 = &buf[(2 * y) * w..(2 * y) * w + 2 * dw];
                let r1 = &buf[(2 * y + 1) * w..(2 * y + 1) * w + 2 * dw];
                for (x, dst) in out_row.iter_mut().enumerate() {
                    let (p00, p10) = (r0[2 * x], r0[2 * x + 1]);
                    let (p01, p11) = (r1[2 * x], r1[2 * x + 1]);
                    *dst = [
                        (((p00[0] + p10[0]) + p01[0]) + p11[0]) * scale,
                        (((p00[1] + p10[1]) + p01[1]) + p11[1]) * scale,
                        (((p00[2] + p10[2]) + p01[2]) + p11[2]) * scale,
                        (((p00[3] + p10[3]) + p01[3]) + p11[3]) * scale,
                    ];
                }
            };
            if parallel {
                texels.par_chunks_mut(dw).enumerate().for_each(row_fn);
            } else {
                texels.chunks_mut(dw).enumerate().for_each(row_fn);
            }
        }
        LevelData::Rgba8 { data, top } => {
            let chunks = data.as_chunks::<4>().0;
            match top {
                Top::Srgb => {
                    let table = srgb_to_linear();
                    let row_fn = |(y, out_row): (usize, &mut [[f32; 4]])| {
                        let r0 = &chunks[(2 * y) * w..(2 * y) * w + 2 * dw];
                        let r1 = &chunks[(2 * y + 1) * w..(2 * y + 1) * w + 2 * dw];
                        for (x, dst) in out_row.iter_mut().enumerate() {
                            let (p00, p10) = (r0[2 * x], r0[2 * x + 1]);
                            let (p01, p11) = (r1[2 * x], r1[2 * x + 1]);
                            *dst = [
                                (((table[p00[0] as usize] + table[p10[0] as usize])
                                    + table[p01[0] as usize])
                                    + table[p11[0] as usize])
                                    * scale,
                                (((table[p00[1] as usize] + table[p10[1] as usize])
                                    + table[p01[1] as usize])
                                    + table[p11[1] as usize])
                                    * scale,
                                (((table[p00[2] as usize] + table[p10[2] as usize])
                                    + table[p01[2] as usize])
                                    + table[p11[2] as usize])
                                    * scale,
                                (((p00[3] as f32 * INV_255 + p10[3] as f32 * INV_255)
                                    + p01[3] as f32 * INV_255)
                                    + p11[3] as f32 * INV_255)
                                    * scale,
                            ];
                        }
                    };
                    if parallel {
                        texels.par_chunks_mut(dw).enumerate().for_each(row_fn);
                    } else {
                        texels.chunks_mut(dw).enumerate().for_each(row_fn);
                    }
                }
                Top::Bytes => {
                    // Sums of four u8 values are exact integers in 0..=1020, so integer addition
                    // before f32 conversion is bit-identical to three f32 additions.
                    let row_fn = |(y, out_row): (usize, &mut [[f32; 4]])| {
                        let r0 = &chunks[(2 * y) * w..(2 * y) * w + 2 * dw];
                        let r1 = &chunks[(2 * y + 1) * w..(2 * y + 1) * w + 2 * dw];
                        for (x, dst) in out_row.iter_mut().enumerate() {
                            let (p00, p10) = (r0[2 * x], r0[2 * x + 1]);
                            let (p01, p11) = (r1[2 * x], r1[2 * x + 1]);
                            *dst = [
                                (p00[0] as u32 + p10[0] as u32 + p01[0] as u32 + p11[0] as u32)
                                    as f32
                                    * scale,
                                (p00[1] as u32 + p10[1] as u32 + p01[1] as u32 + p11[1] as u32)
                                    as f32
                                    * scale,
                                (p00[2] as u32 + p10[2] as u32 + p01[2] as u32 + p11[2] as u32)
                                    as f32
                                    * scale,
                                (p00[3] as u32 + p10[3] as u32 + p01[3] as u32 + p11[3] as u32)
                                    as f32
                                    * scale,
                            ];
                        }
                    };
                    if parallel {
                        texels.par_chunks_mut(dw).enumerate().for_each(row_fn);
                    } else {
                        texels.chunks_mut(dw).enumerate().for_each(row_fn);
                    }
                }
                Top::Unorm => {
                    let row_fn = |(y, out_row): (usize, &mut [[f32; 4]])| {
                        let r0 = &chunks[(2 * y) * w..(2 * y) * w + 2 * dw];
                        let r1 = &chunks[(2 * y + 1) * w..(2 * y + 1) * w + 2 * dw];
                        for (x, dst) in out_row.iter_mut().enumerate() {
                            let (p00, p10) = (r0[2 * x], r0[2 * x + 1]);
                            let (p01, p11) = (r1[2 * x], r1[2 * x + 1]);
                            *dst = [
                                (((p00[0] as f32 * INV_255 + p10[0] as f32 * INV_255)
                                    + p01[0] as f32 * INV_255)
                                    + p11[0] as f32 * INV_255)
                                    * scale,
                                (((p00[1] as f32 * INV_255 + p10[1] as f32 * INV_255)
                                    + p01[1] as f32 * INV_255)
                                    + p11[1] as f32 * INV_255)
                                    * scale,
                                (((p00[2] as f32 * INV_255 + p10[2] as f32 * INV_255)
                                    + p01[2] as f32 * INV_255)
                                    + p11[2] as f32 * INV_255)
                                    * scale,
                                (((p00[3] as f32 * INV_255 + p10[3] as f32 * INV_255)
                                    + p01[3] as f32 * INV_255)
                                    + p11[3] as f32 * INV_255)
                                    * scale,
                            ];
                        }
                    };
                    if parallel {
                        texels.par_chunks_mut(dw).enumerate().for_each(row_fn);
                    } else {
                        texels.chunks_mut(dw).enumerate().for_each(row_fn);
                    }
                }
            }
        }
    }
    float_level(dw, dh, texels)
}

#[inline]
fn kaiser_horiz_row(src: &Level, j: usize, dst: &mut [[f32; 4]], weights: &[f32; 8]) {
    let w = src.width as usize;
    let dw = dst.len();
    let scale = src.scale;
    let interior_start = if w >= 8 { 2 } else { dw };
    let interior_end = if w >= 8 { dw.saturating_sub(2) } else { dw };
    let taps = |x: usize| -> [usize; 8] {
        std::array::from_fn(|k| mirror(2 * x as isize - 3 + k as isize, w))
    };
    match &src.data {
        LevelData::Float(buf) => {
            let row = &buf[j * w..(j + 1) * w];
            for x in 0..interior_start.min(dw) {
                let mut acc = [0f32; 4];
                for (k, i) in taps(x).into_iter().enumerate() {
                    let v = row[i];
                    let wk = weights[k];
                    for c in 0..4 {
                        acc[c] += wk * v[c] * scale;
                    }
                }
                dst[x] = acc;
            }
            for x in interior_start..interior_end {
                let slice = &row[2 * x - 3..2 * x + 5];
                let mut acc = [0f32; 4];
                for k in 0..8 {
                    let v = slice[k];
                    let wk = weights[k];
                    for c in 0..4 {
                        acc[c] += wk * v[c] * scale;
                    }
                }
                dst[x] = acc;
            }
            for x in interior_end.max(interior_start)..dw {
                let mut acc = [0f32; 4];
                for (k, i) in taps(x).into_iter().enumerate() {
                    let v = row[i];
                    let wk = weights[k];
                    for c in 0..4 {
                        acc[c] += wk * v[c] * scale;
                    }
                }
                dst[x] = acc;
            }
        }
        LevelData::Rgba8 { data, top } => {
            let row = &data.as_chunks::<4>().0[j * w..(j + 1) * w];
            let srgb_table = (*top == Top::Srgb).then(srgb_to_linear);
            let decode = |p: [u8; 4]| -> [f32; 4] {
                match top {
                    Top::Bytes => [p[0] as f32, p[1] as f32, p[2] as f32, p[3] as f32],
                    Top::Srgb => {
                        let t = srgb_table.unwrap();
                        [
                            t[p[0] as usize],
                            t[p[1] as usize],
                            t[p[2] as usize],
                            p[3] as f32 * INV_255,
                        ]
                    }
                    Top::Unorm => [
                        p[0] as f32 * INV_255,
                        p[1] as f32 * INV_255,
                        p[2] as f32 * INV_255,
                        p[3] as f32 * INV_255,
                    ],
                }
            };
            for x in 0..interior_start.min(dw) {
                let mut acc = [0f32; 4];
                for (k, i) in taps(x).into_iter().enumerate() {
                    let v = decode(row[i]);
                    let wk = weights[k];
                    for c in 0..4 {
                        acc[c] += wk * v[c] * scale;
                    }
                }
                dst[x] = acc;
            }
            for x in interior_start..interior_end {
                let slice = &row[2 * x - 3..2 * x + 5];
                let mut acc = [0f32; 4];
                for k in 0..8 {
                    let v = decode(slice[k]);
                    let wk = weights[k];
                    for c in 0..4 {
                        acc[c] += wk * v[c] * scale;
                    }
                }
                dst[x] = acc;
            }
            for x in interior_end.max(interior_start)..dw {
                let mut acc = [0f32; 4];
                for (k, i) in taps(x).into_iter().enumerate() {
                    let v = decode(row[i]);
                    let wk = weights[k];
                    for c in 0..4 {
                        acc[c] += wk * v[c] * scale;
                    }
                }
                dst[x] = acc;
            }
        }
    }
}

/// Kaiser halving: the Kaiser kernel over the 8 texels around each pair (edges mirrored),
/// x then y, each pass accumulating in float.
fn kaiser(src: &Level) -> Level {
    let h = src.height as usize;
    let (dw, dh) = half_size(src);
    let weights = kaiser_weights();
    const ROW_CACHE: usize = 16;
    const BAND_ROWS: usize = 32;
    let mut texels = vec![[0f32; 4]; dw * dh];
    let run_band = |(band_idx, band_out): (usize, &mut [[f32; 4]])| {
        let y_start = band_idx * BAND_ROWS;
        let band_h = band_out.len() / dw;
        let mut cache: Vec<(Option<usize>, Vec<[f32; 4]>)> = (0..ROW_CACHE)
            .map(|_| (None, vec![[0f32; 4]; dw]))
            .collect();
        for dy in 0..band_h {
            let y = y_start + dy;
            let y_taps: [usize; 8] =
                std::array::from_fn(|k| mirror(2 * y as isize - 3 + k as isize, h));
            for &j in &y_taps {
                let slot = &mut cache[j % ROW_CACHE];
                if slot.0 != Some(j) {
                    kaiser_horiz_row(src, j, &mut slot.1, weights);
                    slot.0 = Some(j);
                }
            }
            let out_row = &mut band_out[dy * dw..(dy + 1) * dw];
            for (x, dst) in out_row.iter_mut().enumerate() {
                let mut acc = [0f32; 4];
                for (k, &j) in y_taps.iter().enumerate() {
                    let v = cache[j % ROW_CACHE].1[x];
                    let wk = weights[k];
                    for c in 0..4 {
                        acc[c] += wk * v[c];
                    }
                }
                *dst = acc;
            }
        }
    };
    if dw * dh >= PAR_TEXEL_THRESHOLD && dh > BAND_ROWS {
        texels
            .par_chunks_mut(BAND_ROWS * dw)
            .enumerate()
            .for_each(run_band);
    } else {
        run_band((0, &mut texels));
    }
    float_level(dw, dh, texels)
}

/// A texel index mirrored into 0..n (the edge texel repeats).
fn mirror(mut i: isize, n: usize) -> usize {
    let n = n as isize;
    while i < 0 || i >= n {
        i = if i < 0 {
            let j = -i - 1;
            if j < n { j } else { 2 * n - 1 - j }
        } else {
            2 * n - 1 - i
        };
    }
    i as usize
}

/// Kaiser-windowed sinc (width 2, alpha 4) at source offsets -3.5 .. 3.5, computed in double,
/// rounded to float and normalized by their float sum.
fn kaiser_weights() -> &'static [f32; 8] {
    static WEIGHTS: OnceLock<[f32; 8]> = OnceLock::new();
    WEIGHTS.get_or_init(|| {
        fn bessel0(half: f64) -> f64 {
            let (mut sum, mut term, mut i) = (1.0, 1.0, 1.0);
            loop {
                term *= half / i;
                let square = term * term;
                sum += square;
                i += 1.0;
                if square <= sum * 1e-16 {
                    return sum;
                }
            }
        }
        // pi is the float one, widened to double.
        const PI: f64 = std::f32::consts::PI as f64;
        let raw: [f32; 8] = std::array::from_fn(|k| {
            let x = (k as f32 - 4.0) + 0.5;
            let half = x * 0.5;
            let sinc = if half != 0.0 {
                let d = half as f64 * PI;
                d.sin() / d
            } else {
                1.0
            };
            let t = x as f64 * 0.25;
            let window = bessel0((1.0 - t * t).sqrt() * 4.0 * 0.5) / bessel0(2.0);
            (sinc * window) as f32
        });
        let sum = raw.iter().fold(0f32, |s, &w| s + w);
        raw.map(|w| w / sum)
    })
}

/// 16.16 fixed-point positions of the destination texels along one axis:
/// the first position and the step.
fn fixed_steps(n: usize, dn: usize) -> (u32, u32) {
    if dn < n {
        let step = ((n as u32) << 16) / dn as u32;
        ((step >> 1).wrapping_sub(0x8000), step)
    } else {
        let divisor = if dn == 1 { 1 } else { dn as u32 - 1 };
        (0, (((n as u32) << 16) - 0x10000) / divisor)
    }
}

/// A level with an odd side halved by resampling: bilinear in 16.16 fixed point, the next row
/// and column clamped at the last, interpolated in float.
fn bilinear(src: &Level) -> Level {
    let (w, h) = (src.width as usize, src.height as usize);
    let (dw, dh) = half_size(src);
    let (x0, x_step) = fixed_steps(w, dw);
    let (y0, y_step) = fixed_steps(h, dh);
    const FRACTION: f32 = 1.0 / 65536.0;
    let x_taps: Vec<(usize, usize, f32)> = (0..dw)
        .map(|x| {
            let x_pos = x0.wrapping_add(x_step.wrapping_mul(x as u32));
            let i = (x_pos >> 16) as usize;
            let j = if w <= 1 {
                i
            } else if x + 1 < dw || i + 1 < w {
                i + 1
            } else {
                i
            };
            (i, j, (x_pos & 0xffff) as f32 * FRACTION)
        })
        .collect();
    let mut texels = vec![[0f32; 4]; dw * dh];
    let scale = src.scale;
    let is_bytes = src.bytes();
    let srgb_table =
        matches!(src.data, LevelData::Rgba8 { top: Top::Srgb, .. }).then(srgb_to_linear);
    let run_row = |(y, out_row): (usize, &mut [[f32; 4]])| {
        let y_pos = y0.wrapping_add(y_step.wrapping_mul(y as u32));
        let row = (y_pos >> 16) as usize;
        let next_row = if row == h - 1 { row } else { row + 1 };
        let ty = (y_pos & 0xffff) as f32 * FRACTION;
        let one_minus_ty = 1.0 - ty;
        match &src.data {
            LevelData::Float(buf) => {
                let r0 = &buf[row * w..(row + 1) * w];
                let r1 = &buf[next_row * w..(next_row + 1) * w];
                for (&(i, j, tx), dst) in x_taps.iter().zip(out_row.iter_mut()) {
                    let one_minus_tx = 1.0 - tx;
                    let (mut a0, mut b0) = (r0[i], r0[j]);
                    let (mut a1, mut b1) = (r1[i], r1[j]);
                    if is_bytes {
                        a0 = a0.map(|v| v * scale);
                        b0 = b0.map(|v| v * scale);
                        a1 = a1.map(|v| v * scale);
                        b1 = b1.map(|v| v * scale);
                    }
                    *dst = std::array::from_fn(|c| {
                        let top = a0[c] * one_minus_tx + b0[c] * tx;
                        let bottom = a1[c] * one_minus_tx + b1[c] * tx;
                        top * one_minus_ty + bottom * ty
                    });
                }
            }
            LevelData::Rgba8 { data, top } => {
                let chunks = data.as_chunks::<4>().0;
                let r0 = &chunks[row * w..(row + 1) * w];
                let r1 = &chunks[next_row * w..(next_row + 1) * w];
                let load = |p: [u8; 4]| -> [f32; 4] {
                    match top {
                        Top::Bytes => [
                            p[0] as f32 * scale,
                            p[1] as f32 * scale,
                            p[2] as f32 * scale,
                            p[3] as f32 * scale,
                        ],
                        Top::Srgb => {
                            let t = srgb_table.unwrap();
                            [
                                t[p[0] as usize],
                                t[p[1] as usize],
                                t[p[2] as usize],
                                p[3] as f32 * INV_255,
                            ]
                        }
                        Top::Unorm => [
                            p[0] as f32 * INV_255,
                            p[1] as f32 * INV_255,
                            p[2] as f32 * INV_255,
                            p[3] as f32 * INV_255,
                        ],
                    }
                };
                for (&(i, j, tx), dst) in x_taps.iter().zip(out_row.iter_mut()) {
                    let one_minus_tx = 1.0 - tx;
                    let (a0, b0) = (load(r0[i]), load(r0[j]));
                    let (a1, b1) = (load(r1[i]), load(r1[j]));
                    *dst = std::array::from_fn(|c| {
                        let t_val = a0[c] * one_minus_tx + b0[c] * tx;
                        let b_val = a1[c] * one_minus_tx + b1[c] * tx;
                        t_val * one_minus_ty + b_val * ty
                    });
                }
            }
        }
    };
    if dw * dh >= PAR_TEXEL_THRESHOLD && dh >= 4 {
        texels.par_chunks_mut(dw).enumerate().for_each(run_row);
    } else {
        texels.chunks_mut(dw).enumerate().for_each(run_row);
    }
    float_level(dw, dh, texels)
}

/// Border mip maps: the edge rows, then the edge columns (which win at the corners), become the
/// mean of texels 2i and 2i + 1 of the level above's edge (the columns those of `columns`, the
/// level above itself but for a flipbook slice's first level).
fn border(src: &Level, columns: &Level, dst: &mut Level) {
    let (w, h) = (src.width as usize, src.height as usize);
    let (dw, dh) = (dst.width as usize, dst.height as usize);
    let pair = |a: [f32; 4], b: [f32; 4]| -> [f32; 4] {
        std::array::from_fn(|c| (a[c] + b[c]) * 0.5 * src.scale)
    };
    let dst_texels = dst.floats_mut();
    for (dy, sy) in [(0, 0), (dh - 1, h - 1)] {
        for x in 0..dw {
            let (a, b) = ((2 * x).min(w - 1), (2 * x + 1).min(w - 1));
            dst_texels[dy * dw + x] = pair(src.texel(sy * w + a), src.texel(sy * w + b));
        }
    }
    for (dx, sx) in [(0, 0), (dw - 1, w - 1)] {
        for y in 0..dh {
            let (a, b) = ((2 * y).min(h - 1), (2 * y + 1).min(h - 1));
            dst_texels[y * dw + dx] = pair(columns.texel(a * w + sx), columns.texel(b * w + sx));
        }
    }
}

/// The preserve-coverage step: when the level passes the alpha test (alpha above the
/// reference) less often than the level above, the alpha threshold is bisected between 0 and the
/// reference until the coverages agree within 0.5% or the bounds meet, and alpha is scaled by
/// reference / threshold (at most 1). A level that cannot reach the coverage keeps its alpha.
fn preserve_coverage(src: &Level, dst: &mut Level, reference: f32) {
    if !(reference > 0.0 && reference < 1.0) {
        return;
    }
    const CLOSE: f32 = 1.005;
    let src_len = src.len();
    let src_count = (0..src_len)
        .filter(|&i| src.alpha_scaled(i) > reference)
        .count() as f32;
    let ratio = |a: f32, b: f32| a.max(b) / a.min(b);
    let desired = (1.0 / src_len as f32) * src_count;
    let dst_texels = dst.floats_mut();
    let count_dst = |threshold: f32| dst_texels.iter().filter(|t| t[3] > threshold).count() as f32;
    let per_texel = 1.0 / dst_texels.len() as f32;
    let coverage = |threshold: f32| count_dst(threshold) * per_texel;
    let current = coverage(reference);
    if current >= desired {
        return;
    }
    let most = coverage(0.0);
    if desired >= most || !(ratio(current, most) >= CLOSE) {
        return;
    }
    // `high` passes too few texels, `low` enough; the coverages at the bounds.
    let (mut high, mut low) = (reference, 0f32);
    let (mut at_high, mut at_low) = (current, most);
    loop {
        if !(ratio(high, low) >= CLOSE) {
            break;
        }
        let mid = (high + low) * 0.5;
        let at_mid = coverage(mid);
        if CLOSE > ratio(at_mid, desired) {
            low = mid;
            break;
        }
        if desired < at_mid {
            at_low = at_mid;
        }
        let spread = if at_mid <= desired {
            high = mid;
            at_high = at_mid;
            ratio(at_mid, at_low)
        } else {
            low = mid;
            ratio(at_high, at_low)
        };
        if !(spread >= CLOSE) {
            break;
        }
    }
    if low == 0.0 {
        return;
    }
    let scale = reference / low;
    dst_texels.iter_mut().for_each(|t| {
        let a = t[3] * scale;
        t[3] = if a > 1.0 { 1.0 } else { a };
    });
}

/// Normal map from height: height is the sum of red, green and blue times
/// `(10^heightScale * 0.01 - 0.01) * (width + height) / 3`; the slope is the central difference
/// (times 4) or the Sobel sum, wrapping at the edges. The normal is (-dx, -dy, 1) normalized,
/// stored as DXT5nm (1, y, y, x) or as (x, y, z, 1), each component times 0.5 plus 0.5.
fn normals_from_height(
    level: &Level,
    height_scale: f32,
    sobel: bool,
    dxt5nm: bool,
) -> Vec<[f32; 4]> {
    let (w, h) = (level.width as usize, level.height as usize);
    let k = 10f32.powf(height_scale) * 0.01 + -0.01;
    let k = (w + h) as f32 * k / 3.0;
    let n = w * h;
    let parallel = n >= PAR_TEXEL_THRESHOLD && h >= 4;
    let scale = level.scale;
    let is_bytes = level.bytes();
    let heights: Vec<f32> = match &level.data {
        LevelData::Float(buf) => {
            if parallel {
                buf.par_iter()
                    .map(|t| {
                        if is_bytes {
                            ((t[0] * scale + t[1] * scale) + t[2] * scale) * k
                        } else {
                            ((t[0] + t[1]) + t[2]) * k
                        }
                    })
                    .collect()
            } else {
                buf.iter()
                    .map(|t| {
                        if is_bytes {
                            ((t[0] * scale + t[1] * scale) + t[2] * scale) * k
                        } else {
                            ((t[0] + t[1]) + t[2]) * k
                        }
                    })
                    .collect()
            }
        }
        LevelData::Rgba8 { data, top } => {
            let chunks = data.as_chunks::<4>().0;
            let srgb_table = (*top == Top::Srgb).then(srgb_to_linear);
            let h_of = |p: &[u8; 4]| -> f32 {
                match top {
                    Top::Bytes => {
                        ((p[0] as f32 * scale + p[1] as f32 * scale) + p[2] as f32 * scale) * k
                    }
                    Top::Srgb => {
                        let t = srgb_table.unwrap();
                        ((t[p[0] as usize] + t[p[1] as usize]) + t[p[2] as usize]) * k
                    }
                    Top::Unorm => {
                        ((p[0] as f32 * INV_255 + p[1] as f32 * INV_255) + p[2] as f32 * INV_255)
                            * k
                    }
                }
            };
            if parallel {
                chunks.par_iter().map(h_of).collect()
            } else {
                chunks.iter().map(h_of).collect()
            }
        }
    };
    let mut out = vec![[0f32; 4]; n];
    #[inline(always)]
    fn encode_normal(dx: f32, dy: f32, dxt5nm: bool) -> [f32; 4] {
        let length = ((dy * dy + dx * dx) + 1.0).sqrt();
        let (nx, ny) = (-dx / length, -dy / length);
        let encode = |v: f32| (v + 1.0) * 0.5;
        if dxt5nm {
            [1.0, encode(ny), encode(ny), encode(nx)]
        } else {
            [encode(nx), encode(ny), encode(1.0 / length), 1.0]
        }
    }
    let run_row = |(y, out_row): (usize, &mut [[f32; 4]])| {
        let ym1 = if y == 0 { h - 1 } else { y - 1 };
        let yp1 = if y + 1 == h { 0 } else { y + 1 };
        let r_m1 = &heights[ym1 * w..(ym1 + 1) * w];
        let r_0 = &heights[y * w..(y + 1) * w];
        let r_p1 = &heights[yp1 * w..(yp1 + 1) * w];
        if sobel {
            let compute = |xm1: usize, x: usize, xp1: usize| -> [f32; 4] {
                let (a, c) = (r_m1[xm1], r_p1[xm1]);
                let (d, e) = (r_m1[xp1], r_p1[xp1]);
                let left = ((r_0[xm1] * -2.0 - a) - c) + d;
                let dx = ((r_0[xp1] + r_0[xp1]) + left) + e;
                let below = ((r_m1[x] * -2.0 - a) - d) + c;
                let dy = ((r_p1[x] + r_p1[x]) + below) + e;
                encode_normal(dx, dy, dxt5nm)
            };
            if w == 1 {
                out_row[0] = compute(0, 0, 0);
            } else {
                out_row[0] = compute(w - 1, 0, 1);
                for x in 1..w - 1 {
                    out_row[x] = compute(x - 1, x, x + 1);
                }
                out_row[w - 1] = compute(w - 2, w - 1, 0);
            }
        } else {
            let compute = |xm1: usize, x: usize, xp1: usize| -> [f32; 4] {
                let dx = r_0[xp1] * 4.0 - r_0[xm1] * 4.0;
                let dy = r_p1[x] * 4.0 - r_m1[x] * 4.0;
                encode_normal(dx, dy, dxt5nm)
            };
            if w == 1 {
                out_row[0] = compute(0, 0, 0);
            } else {
                out_row[0] = compute(w - 1, 0, 1);
                for x in 1..w - 1 {
                    out_row[x] = compute(x - 1, x, x + 1);
                }
                out_row[w - 1] = compute(w - 2, w - 1, 0);
            }
        }
    };
    if parallel {
        out.par_chunks_mut(w).enumerate().for_each(run_row);
    } else {
        out.chunks_mut(w).enumerate().for_each(run_row);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srgb_mip0_lut_is_bit_exact_with_float_roundtrip() {
        let data: Vec<u8> = (0..256u16)
            .flat_map(|i| {
                [
                    i as u8,
                    (255 - i) as u8,
                    ((i * 7) & 255) as u8,
                    (i & 255) as u8,
                ]
            })
            .collect();
        let encoding = Encoding {
            srgb: true,
            ..Encoding::default()
        };
        let fast = Level::from_bytes(16, 16, data.clone(), TextureFormat::Rgba8, Top::Srgb)
            .into_encode(0, TextureFormat::Rgba8, &encoding);
        let expected: Vec<u8> = data
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| {
                let mut t = decode_rgba8_texel(p, Top::Srgb);
                for c in 0..3 {
                    t[c] = linear_to_gamma(t[c]);
                }
                t.map(|v| quantize((v * 255.0) as f64))
            })
            .collect();
        assert_eq!(fast, expected);
    }

    #[test]
    fn specialized_halve_box_is_bit_exact_with_generic_texel_loop() {
        let data: Vec<u8> = (0..64u16)
            .flat_map(|i| {
                [
                    ((i * 17) & 255) as u8,
                    ((i * 31 + 9) & 255) as u8,
                    ((i * 53 + 3) & 255) as u8,
                    ((i * 71) & 255) as u8,
                ]
            })
            .collect();
        for top in [Top::Bytes, Top::Srgb, Top::Unorm] {
            let level = Level::from_bytes(8, 8, data.clone(), TextureFormat::Rgba8, top);
            let fast = halve_box(&level);
            let LevelData::Float(got) = fast.data else {
                panic!("expected float level");
            };
            let scale = 0.25 * level.scale;
            let mut expected = Vec::with_capacity(16);
            for y in 0..4 {
                for x in 0..4 {
                    let at = |dx: usize, dy: usize| level.texel((2 * y + dy) * 8 + 2 * x + dx);
                    let (p00, p10, p01, p11) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
                    expected.push(std::array::from_fn(|c| {
                        (((p00[c] + p10[c]) + p01[c]) + p11[c]) * scale
                    }));
                }
            }
            for (g, e) in got.iter().zip(&expected) {
                assert_eq!(g.map(f32::to_bits), e.map(f32::to_bits), "top={top:?}");
            }
        }
    }

    fn pattern_rgba8(w: usize, h: usize) -> Vec<u8> {
        (0..w * h)
            .flat_map(|i| {
                let x = i % w;
                let y = i / w;
                [
                    ((x * 17 + y * 31 + 5) & 255) as u8,
                    ((x * 29 ^ y * 13 + 11) & 255) as u8,
                    ((x * 7 + y * 53 + 19) & 255) as u8,
                    ((x * 3 + y * 41 + 7) & 255) as u8,
                ]
            })
            .collect()
    }

    fn pattern_floats(w: usize, h: usize) -> Vec<[f32; 4]> {
        pattern_rgba8(w, h)
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| p.map(|v| v as f32 * INV_255))
            .collect()
    }

    fn assert_levels_bit_exact(got: &[[f32; 4]], expected: &[[f32; 4]], label: &str) {
        assert_eq!(got.len(), expected.len(), "{label}: length mismatch");
        for (i, (g, e)) in got.iter().zip(expected).enumerate() {
            assert_eq!(
                g.map(f32::to_bits),
                e.map(f32::to_bits),
                "{label}: mismatch at texel {i}"
            );
        }
    }

    #[test]
    fn parallel_halve_box_is_bit_exact_with_scalar_reference() {
        // 260x260 -> 130x130 = 16_900 >= PAR_TEXEL_THRESHOLD (16_384).
        let (w, h) = (260usize, 260usize);
        let (dw, dh) = (w / 2, h / 2);
        let data = pattern_rgba8(w, h);
        let mut cases: Vec<(&str, Level)> = vec![
            (
                "Bytes",
                Level::from_bytes(
                    w as u32,
                    h as u32,
                    data.clone(),
                    TextureFormat::Rgba8,
                    Top::Bytes,
                ),
            ),
            (
                "Srgb",
                Level::from_bytes(
                    w as u32,
                    h as u32,
                    data.clone(),
                    TextureFormat::Rgba8,
                    Top::Srgb,
                ),
            ),
            (
                "Unorm",
                Level::from_bytes(w as u32, h as u32, data, TextureFormat::Rgba8, Top::Unorm),
            ),
            (
                "Float",
                Level::from_floats(w as u32, h as u32, pattern_floats(w, h)),
            ),
        ];
        for (label, level) in cases.drain(..) {
            let fast = halve_box(&level);
            let LevelData::Float(got) = fast.data else {
                panic!("expected float level");
            };
            let scale = 0.25 * level.scale;
            let mut expected = Vec::with_capacity(dw * dh);
            for y in 0..dh {
                for x in 0..dw {
                    let at = |dx: usize, dy: usize| level.texel((2 * y + dy) * w + 2 * x + dx);
                    let (p00, p10, p01, p11) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
                    expected.push(std::array::from_fn(|c| {
                        (((p00[c] + p10[c]) + p01[c]) + p11[c]) * scale
                    }));
                }
            }
            assert_levels_bit_exact(&got, &expected, &format!("halve_box {label}"));
        }
    }

    #[test]
    fn parallel_and_edge_kaiser_are_bit_exact_with_scalar_reference() {
        let weights = kaiser_weights();
        let scalar_kaiser = |src: &Level| -> Vec<[f32; 4]> {
            let (w, h) = (src.width as usize, src.height as usize);
            let (dw, dh) = half_size(src);
            let scale = src.scale;
            let mut horiz = vec![[0f32; 4]; dw * h];
            for j in 0..h {
                for x in 0..dw {
                    let mut acc = [0f32; 4];
                    for k in 0..8 {
                        let i = mirror(2 * x as isize - 3 + k as isize, w);
                        let v = src.texel(j * w + i);
                        for c in 0..4 {
                            acc[c] += weights[k] * v[c] * scale;
                        }
                    }
                    horiz[j * dw + x] = acc;
                }
            }
            let mut out = vec![[0f32; 4]; dw * dh];
            for y in 0..dh {
                for x in 0..dw {
                    let mut acc = [0f32; 4];
                    for k in 0..8 {
                        let j = mirror(2 * y as isize - 3 + k as isize, h);
                        let v = horiz[j * dw + x];
                        for c in 0..4 {
                            acc[c] += weights[k] * v[c];
                        }
                    }
                    out[y * dw + x] = acc;
                }
            }
            out
        };

        // Edge widths exercising kaiser_horiz_row w < 8, w == 8, w == 10, plus parallel band path
        // (260x260 -> 130x130 = 16_900 >= PAR_TEXEL_THRESHOLD and dh = 130 > BAND_ROWS = 32).
        for &(w, h) in &[(6usize, 6usize), (8, 8), (10, 10), (260, 260)] {
            let data = pattern_rgba8(w, h);
            for top in [Top::Bytes, Top::Srgb, Top::Unorm] {
                let src =
                    Level::from_bytes(w as u32, h as u32, data.clone(), TextureFormat::Rgba8, top);
                let LevelData::Float(got) = kaiser(&src).data else {
                    panic!("expected float level");
                };
                let expected = scalar_kaiser(&src);
                assert_levels_bit_exact(&got, &expected, &format!("kaiser {w}x{h} {top:?}"));
            }
            let fsrc = Level::from_floats(w as u32, h as u32, pattern_floats(w, h));
            let LevelData::Float(got) = kaiser(&fsrc).data else {
                panic!("expected float level");
            };
            let expected = scalar_kaiser(&fsrc);
            assert_levels_bit_exact(&got, &expected, &format!("kaiser {w}x{h} Float"));
        }
    }

    #[test]
    fn parallel_bilinear_is_bit_exact_with_scalar_reference() {
        // 257x259 -> 128x129 = 16_512 >= PAR_TEXEL_THRESHOLD (16_384).
        let (w, h) = (257usize, 259usize);
        let scalar_bilinear = |src: &Level| -> Vec<[f32; 4]> {
            let (w, h) = (src.width as usize, src.height as usize);
            let (dw, dh) = half_size(src);
            let (x0, x_step) = fixed_steps(w, dw);
            let (y0, y_step) = fixed_steps(h, dh);
            const FRACTION: f32 = 1.0 / 65536.0;
            let mut out = Vec::with_capacity(dw * dh);
            for y in 0..dh {
                let y_pos = y0.wrapping_add(y_step.wrapping_mul(y as u32));
                let row = (y_pos >> 16) as usize;
                let next_row = if row == h - 1 { row } else { row + 1 };
                let ty = (y_pos & 0xffff) as f32 * FRACTION;
                let one_minus_ty = 1.0 - ty;
                for x in 0..dw {
                    let x_pos = x0.wrapping_add(x_step.wrapping_mul(x as u32));
                    let i = (x_pos >> 16) as usize;
                    let j = if w <= 1 {
                        i
                    } else if x + 1 < dw || i + 1 < w {
                        i + 1
                    } else {
                        i
                    };
                    let tx = (x_pos & 0xffff) as f32 * FRACTION;
                    let one_minus_tx = 1.0 - tx;
                    let sample = |r: usize, c: usize| {
                        let t = src.texel(r * w + c);
                        if src.bytes() {
                            t.map(|v| v * src.scale)
                        } else {
                            t
                        }
                    };
                    let (a0, b0) = (sample(row, i), sample(row, j));
                    let (a1, b1) = (sample(next_row, i), sample(next_row, j));
                    out.push(std::array::from_fn(|c| {
                        let top = a0[c] * one_minus_tx + b0[c] * tx;
                        let bot = a1[c] * one_minus_tx + b1[c] * tx;
                        top * one_minus_ty + bot * ty
                    }));
                }
            }
            out
        };

        let data = pattern_rgba8(w, h);
        for top in [Top::Bytes, Top::Srgb, Top::Unorm] {
            let src =
                Level::from_bytes(w as u32, h as u32, data.clone(), TextureFormat::Rgba8, top);
            let LevelData::Float(got) = bilinear(&src).data else {
                panic!("expected float level");
            };
            let expected = scalar_bilinear(&src);
            assert_levels_bit_exact(&got, &expected, &format!("bilinear {top:?}"));
        }
        let fsrc = Level::from_floats(w as u32, h as u32, pattern_floats(w, h));
        let LevelData::Float(got) = bilinear(&fsrc).data else {
            panic!("expected float level");
        };
        let expected = scalar_bilinear(&fsrc);
        assert_levels_bit_exact(&got, &expected, "bilinear Float");
    }

    #[test]
    fn parallel_and_edge_normals_from_height_are_bit_exact_with_scalar_reference() {
        let scalar_normals =
            |level: &Level, height_scale: f32, sobel: bool, dxt5nm: bool| -> Vec<[f32; 4]> {
                let (w, h) = (level.width as usize, level.height as usize);
                let k = (w + h) as f32 * (10f32.powf(height_scale) * 0.01 + -0.01) / 3.0;
                let heights: Vec<f32> = (0..w * h)
                    .map(|i| {
                        let t = level.texel(i);
                        if level.bytes() {
                            ((t[0] * level.scale + t[1] * level.scale) + t[2] * level.scale) * k
                        } else {
                            ((t[0] + t[1]) + t[2]) * k
                        }
                    })
                    .collect();
                let at = |x: isize, y: isize| {
                    heights
                        [y.rem_euclid(h as isize) as usize * w + x.rem_euclid(w as isize) as usize]
                };
                let mut out = Vec::with_capacity(w * h);
                for y in 0..h as isize {
                    for x in 0..w as isize {
                        let (dx, dy) = if sobel {
                            let (a, c) = (at(x - 1, y - 1), at(x - 1, y + 1));
                            let (d, e) = (at(x + 1, y - 1), at(x + 1, y + 1));
                            let left = ((at(x - 1, y) * -2.0 - a) - c) + d;
                            let dx = ((at(x + 1, y) + at(x + 1, y)) + left) + e;
                            let below = ((at(x, y - 1) * -2.0 - a) - d) + c;
                            let dy = ((at(x, y + 1) + at(x, y + 1)) + below) + e;
                            (dx, dy)
                        } else {
                            (
                                at(x + 1, y) * 4.0 - at(x - 1, y) * 4.0,
                                at(x, y + 1) * 4.0 - at(x, y - 1) * 4.0,
                            )
                        };
                        let length = ((dy * dy + dx * dx) + 1.0).sqrt();
                        let (nx, ny) = (-dx / length, -dy / length);
                        let enc = |v: f32| (v + 1.0) * 0.5;
                        out.push(if dxt5nm {
                            [1.0, enc(ny), enc(ny), enc(nx)]
                        } else {
                            [enc(nx), enc(ny), enc(1.0 / length), 1.0]
                        });
                    }
                }
                out
            };

        // Edge widths w=1, w=2 plus parallel threshold 128x128 (16_384 texels).
        for &(w, h) in &[(1usize, 5usize), (2, 5), (128, 128)] {
            let data = pattern_rgba8(w, h);
            for (sobel, dxt5nm) in [(true, false), (true, true), (false, false), (false, true)] {
                let src = Level::from_bytes(
                    w as u32,
                    h as u32,
                    data.clone(),
                    TextureFormat::Rgba8,
                    Top::Unorm,
                );
                let got = normals_from_height(&src, 0.25, sobel, dxt5nm);
                let expected = scalar_normals(&src, 0.25, sobel, dxt5nm);
                assert_levels_bit_exact(
                    &got,
                    &expected,
                    &format!("normals {w}x{h} sobel={sobel} dxt5nm={dxt5nm}"),
                );
            }
        }
    }

    #[test]
    fn parallel_into_encode_is_bit_exact_with_scalar_reference() {
        let (w, h) = (128usize, 128usize); // 16_384 == PAR_TEXEL_THRESHOLD
        let data = pattern_rgba8(w, h);
        let floats = pattern_floats(w, h);

        let scalar_encode =
            |texels: &[[f32; 4]], index: usize, format: TextureFormat, enc: &Encoding| -> Vec<u8> {
                let fade_params = enc
                    .fade
                    .filter(|_| index > 0)
                    .filter(|&(start, _)| index as i32 >= start)
                    .map(|(start, end)| fade_factors(index as i32, start, end, enc));
                let flip_green = enc.normal_map && enc.flip_green;
                let dxt5nm = enc.normal_map && enc.dxt5nm;
                let mut out = Vec::new();
                for &t0 in texels {
                    let mut t = t0;
                    if flip_green {
                        t[1] = 1.0 - t[1];
                    }
                    if enc.srgb {
                        for c in 0..3 {
                            t[c] = linear_to_gamma(t[c]);
                        }
                    }
                    if dxt5nm {
                        t = [1.0, t[1], t[1], t[0]];
                    }
                    if let Some((is_dxt5nm, keep, half, blue, alpha)) = fade_params {
                        apply_fade_texel(&mut t, is_dxt5nm, keep, half, blue, alpha);
                    }
                    match format {
                        TextureFormat::Rgba8 => out.extend(t.map(|v| quantize((v * 255.0) as f64))),
                        TextureFormat::Rgba32F => {
                            for c in 0..4 {
                                out.extend(t[c].to_le_bytes());
                            }
                        }
                    }
                }
                out
            };

        let encodings = [
            Encoding {
                srgb: true,
                ..Encoding::default()
            },
            Encoding {
                srgb: false,
                normal_map: true,
                flip_green: true,
                dxt5nm: true,
                fade: Some((1, 4)),
                ..Encoding::default()
            },
            Encoding {
                srgb: true,
                fade: Some((1, 4)),
                ..Encoding::default()
            },
        ];

        for (ci, enc) in encodings.iter().enumerate() {
            // Rgba8 input -> Rgba8 output (parallel in-place chunk path).
            let top = if enc.srgb { Top::Srgb } else { Top::Unorm };
            let decoded: Vec<[f32; 4]> = data
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| decode_rgba8_texel(p, top))
                .collect();
            let got_u8 =
                Level::from_bytes(w as u32, h as u32, data.clone(), TextureFormat::Rgba8, top)
                    .into_encode(2, TextureFormat::Rgba8, enc);
            assert_eq!(
                got_u8,
                scalar_encode(&decoded, 2, TextureFormat::Rgba8, enc),
                "Rgba8 into_encode case {ci}"
            );

            // Float input -> Rgba8 & Rgba32F output (parallel zip-chunk path).
            for fmt in [TextureFormat::Rgba8, TextureFormat::Rgba32F] {
                let got_f =
                    Level::from_floats(w as u32, h as u32, floats.clone()).into_encode(2, fmt, enc);
                assert_eq!(
                    got_f,
                    scalar_encode(&floats, 2, fmt, enc),
                    "Float into_encode case {ci} fmt={fmt:?}"
                );
            }
        }
    }
}
